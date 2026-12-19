//! Streaming FairPlay CBCS + fMP4 + Symphonia ALAC/AAC decoder implementing `rodio::Source`.
//!
//! Runs HTTP download, fMP4 parsing, FairPlay CBCS sample decryption, and Symphonia decoding on
//! a dedicated [`crate::FFI_STACK_SIZE`] (8 MiB) worker thread so the engine's audio thread
//! never runs FairPlay FFI on a small stack and never blocks on network/key fetches.

use std::io::{self, Read};
use std::num::NonZero;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread;
use std::time::Duration;

use rodio::Source;
use rodio::source::SeekError;
use symphonia::core::audio::GenericAudioBufferRef;
use symphonia::core::codecs::audio::well_known::{CODEC_ID_AAC, CODEC_ID_ALAC};
use symphonia::core::codecs::audio::{AudioCodecParameters, AudioDecoder, AudioDecoderOptions};
use symphonia::core::codecs::registry::RegisterableAudioDecoder as _;
use symphonia::core::packet::PacketRef;
use symphonia::default::codecs::{AacDecoder, AlacDecoder};

use super::cbcs::{self, SampleDecryptor};
use super::fmp4::{self, Init};
use super::hls::{self, CbcsMedia};
use super::{Error, Result};
use crate::{Canceller, FFI_STACK_SIZE};

/// Decoded stream parameters resolved from the fMP4 init segment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StreamSpec {
    pub sample_rate: u32,
    pub channels: u16,
    pub bits: u8,
    pub duration: Option<Duration>,
}

/// A `rodio::Source` producing interleaved `f32` PCM decoded from an encrypted Apple Music
/// enhanced-HLS ALAC or AAC stream.
pub struct FairPlaySource {
    rx: Receiver<Vec<f32>>,
    current: Vec<f32>,
    pos: usize,
    channels: NonZero<u16>,
    sample_rate: NonZero<u32>,
    duration: Option<Duration>,
    cancelled: Arc<AtomicBool>,
    decrypt_cancel: Canceller,
}

impl Drop for FairPlaySource {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        self.decrypt_cancel.cancel();
    }
}

impl Iterator for FairPlaySource {
    type Item = f32;

    fn next(&mut self) -> Option<Self::Item> {
        while self.pos >= self.current.len() {
            match self.rx.recv() {
                Ok(chunk) => {
                    self.current = chunk;
                    self.pos = 0;
                }
                Err(_) => return None,
            }
        }
        let sample = self.current[self.pos];
        self.pos += 1;
        Some(sample)
    }
}

impl Source for FairPlaySource {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> NonZero<u16> {
        self.channels
    }

    fn sample_rate(&self) -> NonZero<u32> {
        self.sample_rate
    }

    fn total_duration(&self) -> Option<Duration> {
        self.duration
    }

    fn try_seek(&mut self, _pos: Duration) -> std::result::Result<(), SeekError> {
        Err(SeekError::NotSupported {
            underlying_source: "FairPlay HLS stream reopens on seek",
        })
    }
}

impl FairPlaySource {
    /// Opens an Apple Music FairPlay CBCS fMP4 stream at `at` (0 for track start),
    /// spawning an 8 MiB-stack worker thread for HTTP + FairPlay decryption + ALAC/AAC decode.
    pub fn open<D>(
        media: CbcsMedia,
        adam_id: String,
        mut decryptor: D,
        decrypt_cancel: Canceller,
        at: Duration,
    ) -> Result<(Self, StreamSpec)>
    where
        D: SampleDecryptor + Send + 'static,
    {
        let (spec_tx, spec_rx) = mpsc::sync_channel::<Result<StreamSpec>>(1);
        let (pcm_tx, pcm_rx) = mpsc::sync_channel::<Vec<f32>>(16);
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancelled = cancelled.clone();

        thread::Builder::new()
            .name("sonora-fairplay-decode".into())
            .stack_size(FFI_STACK_SIZE)
            .spawn(move || {
                let http = match reqwest::blocking::Client::builder()
                    .connect_timeout(Duration::from_secs(10))
                    .build()
                {
                    Ok(c) => c,
                    Err(e) => {
                        let _ = spec_tx.send(Err(Error::Http(e.to_string())));
                        return;
                    }
                };
                run_worker(
                    http,
                    media,
                    adam_id,
                    &mut decryptor,
                    at,
                    worker_cancelled,
                    spec_tx,
                    pcm_tx,
                );
            })
            .map_err(Error::Io)?;

        let spec = spec_rx
            .recv()
            .map_err(|_| Error::Decode("FairPlay decoder thread exited before init".into()))??;

        let channels = NonZero::new(spec.channels)
            .ok_or_else(|| Error::Decode("stream has 0 channels".into()))?;
        let sample_rate = NonZero::new(spec.sample_rate)
            .ok_or_else(|| Error::Decode("stream has 0 sample rate".into()))?;

        Ok((
            Self {
                rx: pcm_rx,
                current: Vec::new(),
                pos: 0,
                channels,
                sample_rate,
                duration: spec.duration,
                cancelled,
                decrypt_cancel,
            },
            spec,
        ))
    }
}

#[allow(clippy::too_many_arguments)]
fn run_worker<D: SampleDecryptor>(
    http: reqwest::blocking::Client,
    media: CbcsMedia,
    adam_id: String,
    decryptor: &mut D,
    at: Duration,
    cancelled: Arc<AtomicBool>,
    spec_tx: SyncSender<Result<StreamSpec>>,
    pcm_tx: SyncSender<Vec<f32>>,
) {
    let setup = open_reader(&http, &media, &adam_id, decryptor, at, &cancelled);
    let (mut reader, mut segment, start_secs, segment_start) = match setup {
        Ok(v) => v,
        Err(e) => {
            let _ = spec_tx.send(Err(e));
            return;
        }
    };

    let init = reader.init().clone();
    let mut decoder = match build_decoder(&init) {
        Ok(d) => d,
        Err(e) => {
            let _ = spec_tx.send(Err(e));
            return;
        }
    };

    let duration = if init.duration > 0 && init.timescale > 0 {
        Some(Duration::from_secs_f64(
            init.duration as f64 / f64::from(init.timescale),
        ))
    } else {
        let total: f64 = media.durations.iter().sum();
        (total > 0.0).then(|| Duration::from_secs_f64(total))
    };

    let spec = StreamSpec {
        sample_rate: init.sample_rate,
        channels: u16::from(init.channels),
        bits: init.bits,
        duration,
    };
    if spec_tx.send(Ok(spec)).is_err() {
        return;
    }

    let is_aac = init.codec == *b"mp4a";
    let skip_ts = ((start_secs - segment_start).max(0.0) * f64::from(init.timescale)) as u64;
    let priming = if is_aac && segment == 0 {
        init.priming
    } else {
        0
    };
    let mut skip_frames = ts_to_frames(skip_ts.saturating_add(priming), init.sample_rate, init.timescale);
    let mut armed_key: Option<String> = None;
    let mut batch_data = Vec::new();
    let mut decrypt_buf = Vec::new();
    let mut pcm_scratch = Vec::new();

    while !cancelled.load(Ordering::Acquire) {
        let info = match reader.next_batch(&mut batch_data) {
            Ok(Some(info)) => info,
            Ok(None) => break,
            Err(e) => {
                if !cancelled.load(Ordering::Acquire) {
                    log::warn!("fairplay stream read error: {e}");
                }
                break;
            }
        };

        if info.first_in_fragment {
            if init.tenc.is_some()
                && let Err(e) = select_key(
                    decryptor,
                    &media,
                    &adam_id,
                    segment,
                    info.sample_description_index,
                    &mut armed_key,
                )
            {
                if !cancelled.load(Ordering::Acquire) {
                    log::warn!("fairplay key error: {e}");
                }
                break;
            }
            segment += 1;
        }

        for sample_idx in info.samples.clone() {
            if cancelled.load(Ordering::Acquire) {
                return;
            }
            let packet = match decrypt_sample(
                &reader,
                decryptor,
                &media,
                &adam_id,
                sample_idx,
                info.data_base,
                &batch_data,
                &mut decrypt_buf,
                &mut armed_key,
            ) {
                Ok(p) => p,
                Err(e) => {
                    if !cancelled.load(Ordering::Acquire) {
                        log::warn!("fairplay decrypt error: {e}");
                    }
                    return;
                }
            };

            let pkt = PacketRef::new(
                0,
                symphonia::core::units::Timestamp::ZERO,
                symphonia::core::units::Duration::ZERO,
                &packet,
            );
            match decoder.decode_ref(&pkt) {
                Ok(buf) => {
                    pcm_scratch.clear();
                    append_interleaved_f32(&buf, &mut pcm_scratch);
                    let ch = usize::from(spec.channels).max(1);
                    let decoded_frames = pcm_scratch.len() / ch;
                    let start_sample = if skip_frames > 0 {
                        let drop_frames = skip_frames.min(decoded_frames as u64);
                        skip_frames -= drop_frames;
                        (drop_frames as usize) * ch
                    } else {
                        0
                    };
                    if start_sample < pcm_scratch.len() {
                        let out = pcm_scratch[start_sample..].to_vec();
                        if pcm_tx.send(out).is_err() {
                            return;
                        }
                    }
                }
                Err(e) => {
                    log::debug!("fairplay symphonia decode skipped packet: {e}");
                }
            }
        }
    }
}

fn open_reader<D: SampleDecryptor>(
    http: &reqwest::blocking::Client,
    media: &CbcsMedia,
    adam_id: &str,
    decryptor: &mut D,
    at: Duration,
    cancelled: &Arc<AtomicBool>,
) -> Result<(fmp4::Reader<RangeStream>, usize, f64, f64)> {
    let start_secs = at.as_secs_f64();
    let (mut segment, mut segment_start) = if start_secs > 0.0 && !media.ranges.is_empty() {
        segment_for_time(media, start_secs)
    } else {
        (0, 0.0)
    };

    // Warm the track key in the background so segment 1 decrypts without stalling.
    for key in &media.key_uris {
        if !key.eq_ignore_ascii_case(hls::PREFETCH_KEY) {
            decryptor.warm_key(adam_id, key);
            break;
        }
    }

    if segment == 0 {
        let stream = RangeStream::new(http.clone(), media.file_url.clone(), 0, None, cancelled.clone());
        let reader = fmp4::Reader::new_reader(stream)?;
        return Ok((reader, 0, start_secs, 0.0));
    }

    let (init_at, init_len) = media
        .init_range
        .ok_or_else(|| Error::Playlist("no init byte range to seek with".into()))?;
    let init_bytes = fetch_range(http, &media.file_url, init_at, init_len)?;
    let init = fmp4::Reader::new_reader(io::Cursor::new(init_bytes))?.init().clone();

    if init.codec == *b"mp4a"
        && segment > 0
        && init.sample_rate > 0
        && start_secs - segment_start < 1024.0 / f64::from(init.sample_rate)
    {
        segment -= 1;
        segment_start -= media.durations[segment];
    }

    let byte_start = media.ranges[segment].0;
    let stream = RangeStream::new(
        http.clone(),
        media.file_url.clone(),
        byte_start,
        None,
        cancelled.clone(),
    );
    let reader = fmp4::Reader::resume(stream, init, byte_start);
    Ok((reader, segment, start_secs, segment_start))
}

fn segment_for_time(media: &CbcsMedia, secs: f64) -> (usize, f64) {
    let mut t = 0.0;
    for (i, &dur) in media.durations.iter().enumerate() {
        if t + dur > secs || i + 1 == media.ranges.len() {
            return (i, t);
        }
        t += dur;
    }
    (0, 0.0)
}

fn fetch_range(
    http: &reqwest::blocking::Client,
    url: &str,
    start: u64,
    len: u64,
) -> Result<Vec<u8>> {
    let end = start.saturating_add(len).saturating_sub(1);
    let resp = http
        .get(url)
        .header(reqwest::header::RANGE, format!("bytes={start}-{end}"))
        .send()
        .map_err(|e| Error::Http(e.to_string()))?;
    let status = resp.status().as_u16();
    if status != 200 && status != 206 {
        return Err(Error::Status(status));
    }
    resp.bytes()
        .map(|b| b.to_vec())
        .map_err(|e| Error::Http(e.to_string()))
}

fn select_key<D: SampleDecryptor>(
    decryptor: &mut D,
    media: &CbcsMedia,
    adam_id: &str,
    segment: usize,
    description: u32,
    armed: &mut Option<String>,
) -> Result<()> {
    let key = media
        .key_for_description(description)
        .or_else(|| media.key_for(segment))
        .ok_or_else(|| Error::Playlist("no FairPlay key for this segment".into()))?
        .to_owned();
    if armed.as_deref() != Some(&key) {
        *armed = None;
        decryptor.open_key(hls::key_adam_id(adam_id, &key), &key)?;
        *armed = Some(key);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn decrypt_sample<D: SampleDecryptor>(
    reader: &fmp4::Reader<RangeStream>,
    decryptor: &mut D,
    media: &CbcsMedia,
    adam_id: &str,
    sample_idx: usize,
    data_base: usize,
    batch_data: &[u8],
    decrypt_buf: &mut Vec<u8>,
    armed: &mut Option<String>,
) -> Result<Vec<u8>> {
    let sample = &reader.current_samples()[sample_idx];
    let range = sample.range.start - data_base..sample.range.end - data_base;
    if range.end > batch_data.len() || range.start > range.end {
        return Err(Error::Decrypt(format!(
            "sample {sample_idx} ({}..{}) outside batch ({} bytes)",
            range.start,
            range.end,
            batch_data.len()
        )));
    }
    let Some(tenc) = reader.init().tenc.as_ref() else {
        return Ok(batch_data[range].to_vec());
    };
    let mut packet = batch_data[range.clone()].to_vec();
    for attempt in 0..2 {
        match cbcs::decrypt_sample_buf(
            decryptor,
            tenc,
            &mut packet,
            &sample.subsamples,
            decrypt_buf,
        ) {
            Ok(()) => return Ok(packet),
            Err(Error::StaleKey) if attempt == 0 => {
                log::info!("fairplay: key refreshed during playback, reopening");
                let key = armed
                    .take()
                    .or_else(|| media.key_uris.last().cloned())
                    .ok_or(Error::StaleKey)?;
                decryptor.open_key(hls::key_adam_id(adam_id, &key), &key)?;
                *armed = Some(key);
                packet.copy_from_slice(&batch_data[range.clone()]);
            }
            Err(e) => return Err(e),
        }
    }
    unreachable!()
}

fn build_decoder(init: &Init) -> Result<Box<dyn AudioDecoder>> {
    let mut params = AudioCodecParameters::new();
    params
        .with_sample_rate(init.sample_rate)
        .with_extra_data(init.codec_config.clone().into_boxed_slice());

    let opts = AudioDecoderOptions::default();
    match &init.codec {
        b"alac" => {
            params.for_codec(CODEC_ID_ALAC);
            AlacDecoder::try_registry_new(&params, &opts)
                .map_err(|e| Error::Decode(format!("ALAC decoder init failed: {e}")))
        }
        b"mp4a" => {
            params.for_codec(CODEC_ID_AAC);
            AacDecoder::try_registry_new(&params, &opts)
                .map_err(|e| Error::Decode(format!("AAC decoder init failed: {e}")))
        }
        other => Err(Error::Unavailable(format!(
            "unsupported FairPlay codec {:?}",
            String::from_utf8_lossy(other)
        ))),
    }
}

fn ts_to_frames(ts: u64, sample_rate: u32, timescale: u32) -> u64 {
    if timescale == 0 || sample_rate == 0 {
        return 0;
    }
    ((u128::from(ts) * u128::from(sample_rate)) / u128::from(timescale)) as u64
}

fn append_interleaved_f32(buf: &GenericAudioBufferRef<'_>, out: &mut Vec<f32>) {
    use symphonia::core::audio::Audio as _;
    use symphonia::core::audio::conv::IntoSample as _;

    let frames = buf.frames();
    let channels = buf.spec().channels().count();
    out.reserve(frames * channels);

    macro_rules! push_buf {
        ($b:expr) => {{
            for frame in 0..frames {
                for ch in 0..channels {
                    let s: f32 = $b.plane(ch).unwrap()[frame].into_sample();
                    out.push(s);
                }
            }
        }};
    }

    match buf {
        GenericAudioBufferRef::U8(b) => push_buf!(b),
        GenericAudioBufferRef::U16(b) => push_buf!(b),
        GenericAudioBufferRef::U24(b) => push_buf!(b),
        GenericAudioBufferRef::U32(b) => push_buf!(b),
        GenericAudioBufferRef::S8(b) => push_buf!(b),
        GenericAudioBufferRef::S16(b) => push_buf!(b),
        GenericAudioBufferRef::S24(b) => push_buf!(b),
        GenericAudioBufferRef::S32(b) => push_buf!(b),
        GenericAudioBufferRef::F32(b) => push_buf!(b),
        GenericAudioBufferRef::F64(b) => push_buf!(b),
    }
}

/// Resumable HTTP byte-range reader for Apple CDN fMP4 files.
struct RangeStream {
    http: reqwest::blocking::Client,
    url: String,
    offset: u64,
    end: Option<u64>,
    resp: Option<reqwest::blocking::Response>,
    cancelled: Arc<AtomicBool>,
}

impl RangeStream {
    fn new(
        http: reqwest::blocking::Client,
        url: String,
        offset: u64,
        end: Option<u64>,
        cancelled: Arc<AtomicBool>,
    ) -> Self {
        Self {
            http,
            url,
            offset,
            end,
            resp: None,
            cancelled,
        }
    }

    fn connect(&mut self) -> io::Result<()> {
        let mut req = self.http.get(&self.url);
        if self.offset > 0 || self.end.is_some() {
            let header = match self.end {
                Some(end) => format!("bytes={}-{end}", self.offset),
                None => format!("bytes={}-", self.offset),
            };
            req = req.header(reqwest::header::RANGE, header);
        }
        let resp = req
            .send()
            .map_err(|e| io::Error::other(Error::Http(e.to_string())))?;
        let status = resp.status().as_u16();
        if status != 200 && status != 206 {
            return Err(io::Error::other(Error::Status(status)));
        }
        self.resp = Some(resp);
        Ok(())
    }
}

impl Read for RangeStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.cancelled.load(Ordering::Acquire) {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "FairPlay stream cancelled",
            ));
        }
        for attempt in 0..3 {
            if self.resp.is_none() {
                self.connect()?;
            }
            let resp = self.resp.as_mut().unwrap();
            match resp.read(buf) {
                Ok(n) => {
                    self.offset += n as u64;
                    return Ok(n);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if attempt < 2 && !self.cancelled.load(Ordering::Acquire) => {
                    log::warn!("fairplay CDN read error at byte {} ({e}), resuming", self.offset);
                    self.resp = None;
                    thread::sleep(Duration::from_millis(300 * (attempt + 1) as u64));
                }
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::other("FairPlay CDN stream exhausted retries"))
    }
}
