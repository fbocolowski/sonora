//! Apple Music Lossless provider using native FairPlay ALAC/AAC playback.
//!
//! Uses the exact same Apple Music catalog, library, search, playlist, radio, and editing API
//! as [`crate::AppleProvider`], paired with native Apple Account sign-in (with 2FA) and
//! on-demand FairPlay runtime provisioning for Lossless (24-bit/48 kHz) and Hi-Res Lossless
//! (up to 24-bit/192 kHz) ALAC streams on Linux (`x86_64` and `aarch64`).

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow, bail};
use async_trait::async_trait;
use engine::{self, Fetch, Loudness};
use fairplay::FairPlay;
use fairplay::stream::decoder::FairPlaySource;
use fairplay::stream::hls::{self, CbcsMedia};
use music::cenc::Media;
use music::features::{
    AiMarks, ArtistBios, EditableLibrary, EditorsPicks, FolderEdits, IsrcLookup, Keeps,
    NewReleases, Pins, PlaylistArrival, PlaylistFolders, PlaylistOrder, PublicService, Qualities,
    Radio, ServiceIds, ShelfPages, SongArrival, Stations,
};
use music::vault::Shelf;
use music::{
    Arrival, Ask, Catalog, Encoding, Features, InputSource, MusicApi as _, MusicProvider, Offer,
    PlaybackFactory, PromptSink, ProviderSession, Quality, Shape, SignIn, SignInPrompt, TrackId,
    UserProfile,
};
use rodio::Source as _;
use serde_json::Value;
use sound::decode::{self, Decoded};

use crate::client::AppleClient;
use crate::{ai, entitled, links, stream};

const SLUG: &str = "applelossless";
const NAME: &str = "Apple Music Lossless";

const QUALITIES: &[Offer] = &[
    Offer {
        quality: Quality::HiRes,
        encoding: Encoding::Alac { depth: 24 },
        up_to: true,
    },
    Offer {
        quality: Quality::Lossless,
        encoding: Encoding::Alac { depth: 24 },
        up_to: true,
    },
    Offer {
        quality: Quality::High,
        encoding: Encoding::Aac { kbps: 256 },
        up_to: false,
    },
];

pub struct AppleLosslessProvider;

impl AppleLosslessProvider {
    pub fn new() -> Self {
        Self
    }
}

impl Default for AppleLosslessProvider {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl MusicProvider for AppleLosslessProvider {
    fn name(&self) -> &'static str {
        NAME
    }

    fn slug(&self) -> &'static str {
        SLUG
    }

    fn link(&self, link: &str) -> Option<music::link::Linked> {
        links::read(link)
    }

    fn reach(&self) -> Option<String> {
        Some("music.apple.com".to_owned())
    }

    fn sign_in_options(&self) -> Vec<SignIn> {
        vec![SignIn::Credentials {
            server: String::new(),
            username: String::new(),
            password: String::new(),
        }]
    }

    fn stored(&self) -> bool {
        fairplay::is_supported() && FairPlay::has_saved_session(&fairplay::setup::paths())
    }

    fn public_art(&self) -> bool {
        true
    }

    fn protected(&self) -> bool {
        true
    }

    async fn restore(&self) -> Result<Option<ProviderSession>> {
        if !fairplay::is_supported() {
            return Ok(None);
        }
        let paths = fairplay::setup::paths();
        if !FairPlay::has_saved_session(&paths) {
            return Ok(None);
        }

        let http = music::tls::client();
        let paths = match fairplay::setup::ensure_runtime(&http, &|_| {}).await {
            Ok(paths) => paths,
            Err(error) if music::trouble::offline(&format!("{error:#}")) => return Err(error),
            Err(error) => {
                log::warn!("applelossless: runtime setup unavailable during restore: {error:#}");
                return Ok(None);
            }
        };

        let fp = match tokio::task::spawn_blocking(move || FairPlay::start_saved(&paths))
            .await
            .context("FairPlay restore worker failed")?
        {
            Ok(fp) => fp,
            Err(fairplay::Error::NotSignedIn(why)) => {
                log::warn!("applelossless: saved session expired: {why}");
                return Ok(None);
            }
            Err(error) => {
                log::warn!("applelossless: cannot start saved FairPlay session: {error}");
                return Ok(None);
            }
        };

        let Some(token) = fp.media_user_token() else {
            log::warn!("applelossless: saved FairPlay session has no media-user-token");
            return Ok(None);
        };

        match AppleClient::connect(&token).await {
            Ok(client) => {
                entitled(&client).await?;
                let profile = client.profile().await?;
                Ok(Some(build_session(client, fp, profile)))
            }
            Err(error) if music::trouble::offline(&format!("{error:#}")) => Err(error),
            Err(error) => {
                log::warn!("applelossless: stored Apple session is no longer usable: {error:#}");
                Ok(None)
            }
        }
    }

    async fn sign_in(
        &self,
        method: SignIn,
        prompt: PromptSink,
        mut input: InputSource,
    ) -> Result<ProviderSession> {
        if !fairplay::is_supported() {
            bail!("Apple Music Lossless (FairPlay) is supported on Linux x86_64 and aarch64");
        }
        let (email, password) = match method {
            SignIn::Credentials {
                username, password, ..
            } => (username, password),
            _ => bail!("Apple Music Lossless signs in with your Apple Account and password"),
        };

        let http = music::tls::client();
        let prompt_setup = prompt.clone();
        let paths = fairplay::setup::ensure_runtime(&http, &move |msg| {
            prompt_setup(SignInPrompt::Status(msg));
        })
        .await
        .context("could not prepare Apple Music Lossless runtime")?;

        prompt(SignInPrompt::Status(
            "Signing in to Apple Music...".to_owned(),
        ));

        let (code_tx, code_rx) = std::sync::mpsc::channel::<String>();
        let forward = tokio::spawn(async move {
            while let Some(code) = input.recv().await {
                if code_tx.send(code).is_err() {
                    break;
                }
            }
        });
        struct AbortOnDrop(tokio::task::AbortHandle);
        impl Drop for AbortOnDrop {
            fn drop(&mut self) {
                self.0.abort();
            }
        }
        let _guard = AbortOnDrop(forward.abort_handle());

        let code_rx = Arc::new(Mutex::new(code_rx));
        let prompt_2fa = prompt.clone();

        let fp = tokio::task::spawn_blocking(move || {
            FairPlay::sign_in(&paths, &email, &password, move |_kind| {
                prompt_2fa(SignInPrompt::Challenge(
                    "Enter the 6-digit verification code Apple sent to your trusted device."
                        .to_owned(),
                ));
                let code = code_rx
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .recv()
                    .unwrap_or_default();
                if !code.trim().is_empty() {
                    prompt_2fa(SignInPrompt::Status(
                        "Verifying code with Apple...".to_owned(),
                    ));
                }
                code
            })
        })
        .await
        .context("FairPlay sign-in task failed")?
        .map_err(|e| anyhow!("{e}"))?;

        let token = fp
            .media_user_token()
            .context("Apple sign-in completed, but no Media-User-Token was returned")?;

        let client = AppleClient::connect(&token)
            .await
            .context("cannot reach Apple Music with this account")?;
        entitled(&client).await?;
        let profile = client.profile().await?;

        Ok(build_session(client, fp, profile))
    }

    fn sign_out(&self) {
        if let Err(e) = FairPlay::sign_out(&fairplay::setup::paths()) {
            log::warn!("applelossless: could not clear saved FairPlay session: {e}");
        }
    }
}

fn build_session(client: AppleClient, fairplay: Arc<FairPlay>, profile: UserProfile) -> ProviderSession {
    let api = Arc::new(client.clone());
    let marks = Arc::new(ai::Marks::new(client.http().clone()));
    ProviderSession {
        profile,
        playback: playback_factory(client, fairplay),
        shape: Shape::Catalog(Catalog::Editable),
        authenticated: true,
        features: Features::default()
            .fact(ArtistBios)
            .with::<dyn Radio>(api.clone())
            .with::<dyn NewReleases>(api.clone())
            .with::<dyn Stations>(api.clone())
            .with::<dyn EditorsPicks>(api.clone())
            .with::<dyn ShelfPages>(api.clone())
            .with::<dyn Pins>(api.clone())
            .with::<dyn EditableLibrary>(api.clone())
            .with::<dyn PlaylistFolders>(api.clone())
            .with::<dyn PlaylistOrder>(api.clone())
            .with::<dyn FolderEdits>(api.clone())
            .with::<dyn IsrcLookup>(api.clone())
            .with::<dyn AiMarks>(marks)
            .fact(Keeps)
            .fact(Qualities(QUALITIES))
            .fact(SongArrival(Arrival::NewestFirst))
            .fact(PlaylistArrival(Arrival::OldestFirst))
            .fact(PublicService {
                domain: "music.apple.com",
                ids: ServiceIds::Page,
            }),
        api,
    }
}

fn playback_factory(client: AppleClient, fairplay: Arc<FairPlay>) -> Arc<dyn PlaybackFactory> {
    engine::factory(move |config| AppleLossless {
        client: client.clone(),
        fairplay: fairplay.clone(),
        shelf: config.vault.as_ref().map(|vault| vault.shelf(SLUG)),
    })
}

struct AppleLossless {
    client: AppleClient,
    fairplay: Arc<FairPlay>,
    shelf: Option<Shelf>,
}

#[derive(Clone)]
enum LoadedKind {
    FairPlay {
        adam_id: String,
        media: CbcsMedia,
        encoding: Encoding,
        decoded_bits: Arc<AtomicU8>,
    },
    Plain(Media),
}

#[derive(Clone)]
struct Loaded {
    kind: LoadedKind,
    duration: Option<Duration>,
    loudness: Option<Loudness>,
}

#[async_trait]
impl Fetch for AppleLossless {
    type Loaded = Loaded;

    fn name(&self) -> &'static str {
        SLUG
    }

    fn shelf(&self) -> Option<&Shelf> {
        self.shelf.as_ref()
    }

    fn plays_offline(&self) -> bool {
        false
    }

    async fn load(&self, track: &TrackId, ask: Ask) -> Result<Loaded> {
        let id = track.require_provider()?;

        // Library tracks may map to a catalog song or be unencrypted user uploads.
        let catalog_id = if AppleClient::is_mine(id) {
            self.client.catalog_copy("songs", id).await.ok().flatten()
        } else {
            Some(id.to_owned())
        };

        let Some(adam_id) = catalog_id else {
            let (prepared, details) = tokio::join!(
                stream::prepare(
                    self.client.http(),
                    id,
                    self.client.user_token(),
                    ask.quality,
                    self.shelf.as_ref(),
                ),
                self.client.playback_details(id),
            );
            let prepared = prepared?;
            return Ok(Loaded {
                kind: LoadedKind::Plain(prepared.media),
                duration: prepared.duration.or(details.duration),
                loudness: details.loudness,
            });
        };

        let (resolved, details) = tokio::join!(
            resolve_fairplay(&self.client, &self.fairplay, &adam_id, ask.quality),
            self.client.playback_details(&adam_id),
        );
        let (media, encoding, hls_duration) = resolved?;

        Ok(Loaded {
            kind: LoadedKind::FairPlay {
                adam_id,
                media,
                encoding,
                decoded_bits: Arc::new(AtomicU8::new(0)),
            },
            duration: details.duration.or(hls_duration),
            loudness: details.loudness,
        })
    }

    fn length(&self, loaded: &Loaded) -> Option<Duration> {
        loaded.duration
    }

    fn loudness(&self, loaded: &Loaded) -> Option<Loudness> {
        loaded.loudness
    }

    fn encoding(&self, loaded: &Loaded) -> Option<Encoding> {
        match &loaded.kind {
            LoadedKind::FairPlay {
                encoding,
                decoded_bits,
                ..
            } => {
                let actual_bits = decoded_bits.load(Ordering::Acquire);
                Some(match *encoding {
                    Encoding::Alac { depth } => Encoding::Alac {
                        depth: if actual_bits > 0 { actual_bits } else { depth },
                    },
                    other => other,
                })
            }
            LoadedKind::Plain(_) => None,
        }
    }

    async fn downloaded(&self, loaded: &Loaded) {
        if let LoadedKind::Plain(media) = &loaded.kind {
            media.finished().await;
        }
    }

    fn progress(&self, loaded: &Loaded) -> Option<f32> {
        match &loaded.kind {
            LoadedKind::Plain(media) => media.progress(),
            LoadedKind::FairPlay { .. } => None,
        }
    }

    fn reopen_to_seek(&self) -> bool {
        true
    }

    fn open(&self, track: &TrackId, loaded: &Loaded, at: Duration) -> Option<Decoded> {
        let id = track.provider()?;
        match &loaded.kind {
            LoadedKind::Plain(media) => {
                let mut builder = decode::builder()
                    .with_data(decode::Media::new(media.reader()))
                    .with_seekable(true);
                if let Some(total) = media.total() {
                    builder = builder.with_byte_len(total);
                }
                let mut decoder = match builder.build() {
                    Ok(decoder) => decoder,
                    Err(error) => {
                        log::warn!("applelossless: cannot decode uploaded track {id}: {error}");
                        return None;
                    }
                };
                if !at.is_zero()
                    && let Err(error) = decoder.try_seek(at)
                {
                    log::warn!("applelossless: cannot seek uploaded track {id}: {error}");
                }
                Some(Decoded::new(decoder))
            }
            LoadedKind::FairPlay {
                adam_id,
                media,
                decoded_bits,
                ..
            } => {
                let opening = Instant::now();
                let decryptor = self.fairplay.decryptor();
                let cancel = decryptor.canceller();
                match FairPlaySource::open(media.clone(), adam_id.clone(), decryptor, cancel, at) {
                    Ok((source, spec)) => {
                        if spec.bits > 0 {
                            decoded_bits.store(spec.bits, Ordering::Release);
                        }
                        log::info!(
                            "applelossless: opened {adam_id} ({} Hz, {} ch, {}-bit) in {:.2}s",
                            spec.sample_rate,
                            spec.channels,
                            spec.bits,
                            opening.elapsed().as_secs_f32()
                        );
                        Some(Decoded::from_source(source))
                    }
                    Err(error) => {
                        log::warn!("applelossless: cannot open FairPlay stream {adam_id}: {error}");
                        None
                    }
                }
            }
        }
    }
}

async fn resolve_fairplay(
    client: &AppleClient,
    fairplay: &Arc<FairPlay>,
    adam_id: &str,
    quality: Quality,
) -> Result<(CbcsMedia, Encoding, Option<Duration>)> {
    // Prefer the device-authenticated FairPlay HLS URL (carries 96/192 kHz Hi-Res ALAC).
    let fp = fairplay.clone();
    let id_owned = adam_id.to_owned();
    let device_hls = tokio::task::spawn_blocking(move || fp.hls_url(&id_owned))
        .await
        .ok()
        .flatten();

    let master_url = match device_hls {
        Some(url) => url,
        None => catalog_enhanced_hls(client, adam_id)
            .await?
            .with_context(|| format!("Apple Music returned no HLS stream for track {adam_id}"))?,
    };

    let master = hls::fetch_master(client.http(), &master_url)
        .await
        .map_err(|e| anyhow!("cannot read Apple Music HLS master playlist: {e}"))?;

    let (variant_url, encoding) = select_variant(&master, quality)
        .with_context(|| format!("no playable ALAC or AAC variant for track {adam_id}"))?;

    let media = hls::fetch_media(client.http(), &variant_url)
        .await
        .map_err(|e| anyhow!("cannot read Apple Music media playlist: {e}"))?;

    let total_secs: f64 = media.durations.iter().sum();
    let duration = (total_secs > 0.0).then(|| Duration::from_secs_f64(total_secs));

    Ok((media, encoding, duration))
}

fn select_variant(master: &hls::Master, quality: Quality) -> Option<(String, Encoding)> {
    let alac = |hi_res| {
        master.select_alac(hi_res).map(|v| {
            let depth = if v.bits > 0 { v.bits } else { 16 };
            (v.url, Encoding::Alac { depth })
        })
    };
    let aac = || {
        master.select_aac().map(|v| {
            let kbps = if v.bitrate_kbps > 0 {
                v.bitrate_kbps
            } else {
                256
            };
            (v.url, Encoding::Aac { kbps })
        })
    };

    match quality {
        Quality::HiRes => alac(true).or_else(|| alac(false)).or_else(aac),
        Quality::Lossless => alac(false).or_else(aac),
        Quality::High | Quality::Normal | Quality::Low => aac().or_else(|| alac(false)),
    }
}

async fn catalog_enhanced_hls(client: &AppleClient, adam_id: &str) -> Result<Option<String>> {
    let body = client
        .get(
            &client.catalog(&format!("songs/{adam_id}")),
            &[("extend", "extendedAssetUrls")],
        )
        .await?;
    let json: Value = serde_json::from_str(&body)?;
    Ok(json
        .pointer("/data/0/attributes/extendedAssetUrls/enhancedHls")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned))
}
