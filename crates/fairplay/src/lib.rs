//! FairPlay ALAC/AAC lossless streaming for Apple Music on Linux (`x86_64` and `aarch64`).
//!
//! Uses Apple's Android FairPlay libraries loaded through `libhybris` on Linux, and compiles
//! cleanly as an unsupported stub on other platforms so Sonora stays cross-platform.

#[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
mod android;
#[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
mod ffi;
#[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
mod session;
#[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
pub mod setup;
#[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
mod signin;
#[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
mod signout;

pub mod stream;

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// Stack size for threads that call into FairPlay (start, sign-in, key opening, decryption).
pub const FFI_STACK_SIZE: usize = 8 << 20;

/// True when FairPlay lossless playback is supported on this platform.
pub const fn is_supported() -> bool {
    cfg!(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))
}

static PROCESS_STARTED: AtomicBool = AtomicBool::new(false);

/// True once Apple's Android libraries have been loaded in this process.
pub fn is_started() -> bool {
    PROCESS_STARTED.load(Ordering::Acquire)
}

/// If FairPlay was started in this process, terminates via `_exit` after flushing stdio
/// so Apple's C++ static destructors cannot hang shutdown. Otherwise returns normally.
pub fn exit_if_started(code: i32) {
    #[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
    if is_started() {
        use std::io::Write as _;
        let _ = std::io::stdout().flush();
        let _ = std::io::stderr().flush();
        // SAFETY: stdio was flushed above and FairPlay's C++ static destructors can block exit.
        unsafe { libc::_exit(code) };
    }
    #[cfg(not(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64"))))]
    let _ = code;
}

#[derive(Debug)]
pub enum Error {
    Busy { pid: Option<u32> },
    NotSignedIn(String),
    Setup(String),
    Native(String),
    Cancelled,
    Nul(&'static str),
    Io(std::io::Error),
    Unsupported,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Busy { pid: Some(p) } => write!(
                f,
                "another Sonora process is using the FairPlay session (pid {p}); quit it to stream here"
            ),
            Self::Busy { pid: None } => write!(
                f,
                "another Sonora process is using the FairPlay session; quit it to stream here"
            ),
            Self::NotSignedIn(msg) => write!(f, "not signed in to Apple Music Lossless: {msg}"),
            Self::Setup(msg) => write!(f, "FairPlay setup: {msg}"),
            Self::Native(msg) => write!(f, "{msg}"),
            Self::Cancelled => write!(f, "Sign-in cancelled"),
            Self::Nul(what) => write!(f, "{what} contains a NUL byte"),
            Self::Io(e) => write!(f, "io: {e}"),
            Self::Unsupported => write!(
                f,
                "Apple Music Lossless (FairPlay) is supported on Linux x86_64 and aarch64"
            ),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
pub(crate) fn wait_while<'a, T>(
    cv: &Condvar,
    guard: MutexGuard<'a, T>,
    pred: impl FnMut(&mut T) -> bool,
) -> MutexGuard<'a, T> {
    cv.wait_while(guard, pred)
        .unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn wait_timeout_while<'a, T>(
    cv: &Condvar,
    guard: MutexGuard<'a, T>,
    dur: Duration,
    pred: impl FnMut(&mut T) -> bool,
) -> MutexGuard<'a, T> {
    cv.wait_timeout_while(guard, dur, pred)
        .unwrap_or_else(PoisonError::into_inner)
        .0
}

#[derive(Default)]
struct CancelState {
    cancelled: AtomicBool,
    mu: Mutex<()>,
    cv: Condvar,
}

/// Cancels FairPlay key retries from any thread.
#[derive(Clone, Default)]
pub struct Canceller(Arc<CancelState>);

impl Canceller {
    pub fn cancel(&self) {
        self.0.cancelled.store(true, Ordering::Release);
        let _g = lock(&self.0.mu);
        self.0.cv.notify_all();
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.cancelled.load(Ordering::Acquire)
    }

    #[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
    fn sleep(&self, delay: Duration) -> bool {
        if self.is_cancelled() {
            return false;
        }
        let guard = lock(&self.0.mu);
        let _g = wait_timeout_while(&self.0.cv, guard, delay, |_| !self.is_cancelled());
        !self.is_cancelled()
    }
}

#[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
pub use linux_impl::{Decryptor, FairPlay};

#[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
mod linux_impl {
    use super::*;
    use crate::setup::Paths;
    use std::collections::VecDeque;
    use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_ulong, c_void};
    use std::fs::File;
    use std::os::unix::ffi::OsStrExt as _;
    use std::path::{Path, PathBuf};
    use std::ptr::{self, NonNull};
    use std::sync::{Weak, mpsc};
    use std::thread;
    use std::time::Instant;

    pub(crate) const PREFETCH_KEY: &CStr = c"skd://itunes.apple.com/P000000000/s1/e1";
    const PREFETCH_KEY_STR: &str = "skd://itunes.apple.com/P000000000/s1/e1";
    pub(crate) const SIGN_IN_CANCELLED: &str = "Sign-in cancelled";
    const SIGNING_IN: &str =
        "FairPlay is busy signing in to Apple Music; try again when the sign-in ends";

    const MAX_CACHED_KEYS: usize = 64;
    const OPEN_KEY_RETRY_DELAYS: [Duration; 3] = [
        Duration::from_millis(350),
        Duration::from_millis(1000),
        Duration::from_millis(2500),
    ];
    const OPEN_KEY_BUDGET: Duration = Duration::from_secs(25);

    pub(crate) fn spawn_ffi(
        name: &str,
        f: impl FnOnce() + Send + 'static,
    ) -> std::io::Result<thread::JoinHandle<()>> {
        thread::Builder::new()
            .name(name.into())
            .stack_size(FFI_STACK_SIZE)
            .spawn(f)
    }

    #[derive(Default)]
    struct FfiLock {
        state: Mutex<FfiState>,
        changed: Condvar,
    }

    #[derive(Default)]
    struct FfiState {
        busy: bool,
        signing_in: bool,
    }

    struct FfiGuard<'a> {
        lock: &'a FfiLock,
        sign_in: bool,
    }

    impl FfiLock {
        fn lock(&self) -> MutexGuard<'_, FfiState> {
            lock(&self.state)
        }

        fn is_signing_in(&self) -> bool {
            self.lock().signing_in
        }

        fn enter(&self) -> Option<FfiGuard<'_>> {
            let mut st = self.lock();
            while st.busy && !st.signing_in {
                st = self
                    .changed
                    .wait(st)
                    .unwrap_or_else(PoisonError::into_inner);
            }
            if st.signing_in {
                return None;
            }
            st.busy = true;
            Some(FfiGuard {
                lock: self,
                sign_in: false,
            })
        }

        fn enter_sign_in(&self) -> FfiGuard<'_> {
            let mut st = wait_while(&self.changed, self.lock(), |s| s.signing_in);
            st.signing_in = true;
            let mut st = wait_while(&self.changed, st, |s| s.busy);
            st.busy = true;
            FfiGuard {
                lock: self,
                sign_in: true,
            }
        }
    }

    impl Drop for FfiGuard<'_> {
        fn drop(&mut self) {
            let mut st = self.lock.lock();
            st.busy = false;
            if self.sign_in {
                st.signing_in = false;
            }
            drop(st);
            self.lock.changed.notify_all();
        }
    }

    #[derive(Debug, PartialEq, Eq)]
    enum KeyFailure {
        SigningIn,
        Failed,
        Cancelled,
    }

    #[derive(Clone, Copy)]
    struct KeyContext {
        handle: NonNull<c_void>,
        epoch: c_uint,
    }

    // SAFETY: opaque handle owned by Apple's library, only used under FfiLock.
    unsafe impl Send for KeyContext {}

    #[derive(Default)]
    struct KeyCache {
        entries: Vec<(String, String, KeyContext, u64)>,
        clock: u64,
    }

    impl KeyCache {
        fn find(&self, adam: &str, uri: &str) -> Option<usize> {
            self.entries
                .iter()
                .position(|(a, u, _, _)| a == adam && u == uri)
        }

        fn get(&mut self, adam: &str, uri: &str) -> Option<KeyContext> {
            let i = self.find(adam, uri)?;
            self.clock += 1;
            self.entries[i].3 = self.clock;
            Some(self.entries[i].2)
        }

        fn contains(&self, adam: &str, uri: &str) -> bool {
            self.find(adam, uri).is_some()
        }

        fn insert(&mut self, adam: String, uri: String, ctx: KeyContext) {
            self.clock += 1;
            if let Some(i) = self.find(&adam, &uri) {
                self.entries[i].2 = ctx;
                self.entries[i].3 = self.clock;
                return;
            }
            if self.entries.len() >= MAX_CACHED_KEYS
                && let Some((idx, _)) = self
                    .entries
                    .iter()
                    .enumerate()
                    .filter(|(_, (a, u, _, _))| {
                        !(a == "0" && u.eq_ignore_ascii_case(PREFETCH_KEY_STR))
                    })
                    .min_by_key(|(_, (_, _, _, used))| *used)
            {
                self.entries.swap_remove(idx);
            }
            self.entries.push((adam, uri, ctx, self.clock));
        }

        fn evict_stale(&mut self, stale_epoch: c_uint) {
            self.entries
                .retain(|(_, _, ctx, _)| ctx.epoch > stale_epoch);
        }
    }

    type FfiJob = Box<dyn FnOnce() + Send>;

    #[derive(Default)]
    struct FfiWorker(Mutex<Option<mpsc::SyncSender<FfiJob>>>);

    impl FfiWorker {
        fn run<R: Send + 'static>(
            &self,
            name: &str,
            f: impl FnOnce() -> R + Send + 'static,
        ) -> Option<R> {
            let (done_tx, done_rx) = mpsc::sync_channel(1);
            let mut job: Option<FfiJob> = Some(Box::new(move || {
                let _ = done_tx.send(f());
            }));
            for _ in 0..2 {
                let tx = {
                    let mut slot = lock(&self.0);
                    if slot.is_none() {
                        let (tx, rx) = mpsc::sync_channel::<FfiJob>(1);
                        spawn_ffi(name, move || {
                            while let Ok(job) = rx.recv() {
                                job();
                            }
                        })
                        .ok()?;
                        *slot = Some(tx);
                    }
                    slot.clone()?
                };
                match tx.send(job.take()?) {
                    Ok(()) => return done_rx.recv().ok(),
                    Err(mpsc::SendError(unsent)) => {
                        *lock(&self.0) = None;
                        job = Some(unsent);
                    }
                }
            }
            None
        }
    }

    type WarmJob = (String, String, Canceller, bool);

    #[derive(Default)]
    struct WarmQueue {
        jobs: VecDeque<WarmJob>,
        started: bool,
        closed: bool,
    }

    #[derive(Default)]
    struct WarmWorker(Arc<(Mutex<WarmQueue>, Condvar)>);

    impl Drop for WarmWorker {
        fn drop(&mut self) {
            let mut q = lock(&self.0.0);
            q.closed = true;
            q.jobs.clear();
            drop(q);
            self.0.1.notify_all();
        }
    }

    impl WarmWorker {
        fn run_loop(state: Arc<(Mutex<WarmQueue>, Condvar)>, weak: Weak<FairPlay>) {
            loop {
                let job = {
                    let mut q = wait_while(&state.1, lock(&state.0), |q| {
                        !q.closed && q.jobs.is_empty()
                    });
                    if q.closed {
                        return;
                    }
                    q.jobs.pop_front()
                };
                let Some((adam, uri, cancel, prefetch)) = job else {
                    continue;
                };
                let Some(fp) = weak.upgrade() else { return };
                if cancel.is_cancelled() || fp.has_cached_key(&adam, &uri) {
                    continue;
                }
                let begun = Instant::now();
                let ok = fp.open_key_str(&adam, &uri, &cancel).is_ok();
                let kind = if prefetch { "prefetch" } else { "track" };
                log::debug!(
                    "FairPlay {kind} key warm-up finished in {:?} (ok={ok})",
                    begun.elapsed()
                );
            }
        }

        fn enqueue(
            &self,
            fp: &Arc<FairPlay>,
            adam: &str,
            uri: &str,
            cancel: Canceller,
            prefetch: bool,
        ) {
            if cancel.is_cancelled() || fp.has_cached_key(adam, uri) || fp.ffi.is_signing_in() {
                return;
            }
            let mut q = lock(&self.0.0);
            if q.closed {
                return;
            }
            q.jobs.retain(|(_, _, c, _)| !c.is_cancelled());
            if let Some((_, _, existing_cancel, existing_prefetch)) =
                q.jobs.iter_mut().find(|(a, u, _, _)| a == adam && u == uri)
            {
                *existing_cancel = cancel;
                *existing_prefetch = *existing_prefetch && prefetch;
                return;
            }
            q.jobs
                .push_back((adam.to_owned(), uri.to_owned(), cancel, prefetch));
            let start = !q.started;
            if start {
                q.started = true;
            }
            drop(q);
            self.0.1.notify_one();
            if start {
                let (state, weak) = (self.0.clone(), Arc::downgrade(fp));
                if let Err(e) =
                    spawn_ffi("sonora-fairplay-warm", move || Self::run_loop(state, weak))
                {
                    lock(&self.0.0).started = false;
                    log::warn!("could not start FairPlay key warm-up worker: {e}");
                }
            }
        }
    }

    type Ask = Arc<dyn Fn(&str) -> String + Send + Sync>;

    static ASK: Mutex<Option<Ask>> = Mutex::new(None);

    struct AskGuard;

    impl AskGuard {
        fn install(ask: Ask) -> AskGuard {
            *lock(&ASK) = Some(ask);
            AskGuard
        }
    }

    impl Drop for AskGuard {
        fn drop(&mut self) {
            *lock(&ASK) = None;
        }
    }

    struct Started {
        api: Option<&'static ffi::Api>,
        fairplay: Option<Arc<FairPlay>>,
    }

    static STARTED: Mutex<Started> = Mutex::new(Started {
        api: None,
        fairplay: None,
    });

    /// The process-wide FairPlay session.
    pub struct FairPlay {
        api: &'static ffi::Api,
        ffi: FfiLock,
        keys: Mutex<KeyCache>,
        ffi_worker: FfiWorker,
        warm_worker: WarmWorker,
        base_dir: PathBuf,
        _lock: File,
    }

    impl std::fmt::Debug for FairPlay {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("FairPlay")
                .field("base_dir", &self.base_dir)
                .finish_non_exhaustive()
        }
    }

    impl FairPlay {
        /// Restores an existing saved FairPlay session without prompting for credentials.
        pub fn start_saved(paths: &Paths) -> Result<Arc<Self>, Error> {
            start_session(paths, None).map_err(|e| match e {
                Error::Native(why) if why == SIGN_IN_CANCELLED => Error::NotSignedIn(
                    "Apple asked to sign in again; sign in to Apple Music Lossless".into(),
                ),
                e => e,
            })
        }

        /// Signs in with an Apple ID and password, calling `ask_code` when Apple requests a
        /// 6-digit 2FA verification code (returning an empty string cancels).
        pub fn sign_in(
            paths: &Paths,
            email: &str,
            password: &str,
            ask_code: impl Fn(&str) -> String + Send + Sync + 'static,
        ) -> Result<Arc<Self>, Error> {
            if let Some(left) = signin::paused_for(&paths.base_dir) {
                return Err(Error::Native(signin::paused_message(left)));
            }
            let login = signin::Login {
                email: signin::Secret::new(email.trim()),
                password: signin::Secret::new(password),
            };
            let ask: Ask = Arc::new(move |kind: &str| {
                let raw = ask_code(kind);
                signin::verification_digits(&raw)
            });

            match start_session(paths, Some((&login, ask))) {
                Ok(fp) => {
                    session::write_session_ready(&paths.base_dir)?;
                    signin::note_outcome(&paths.base_dir, true, None);
                    Ok(fp)
                }
                Err(Error::Native(raw)) if raw == SIGN_IN_CANCELLED => Err(Error::Cancelled),
                Err(Error::Native(raw)) => {
                    let failure = signin::classify(&raw);
                    signin::note_outcome(&paths.base_dir, false, Some(failure.kind));
                    Err(Error::Native(failure.message))
                }
                Err(e) => Err(e),
            }
        }

        /// Clears the saved Apple Music Lossless session on disk.
        pub fn sign_out(paths: &Paths) -> Result<(), Error> {
            if let Some(fp) = lock(&STARTED).fairplay.clone() {
                lock(&fp.keys).entries.clear();
            }
            signout::clear_session(&paths.base_dir, false)?;
            Ok(())
        }

        /// True if a saved FairPlay session marker exists on disk.
        pub fn has_saved_session(paths: &Paths) -> bool {
            paths.base_dir.join(session::SESSION_READY).is_file()
        }

        pub fn decryptor(self: &Arc<Self>) -> Decryptor {
            Decryptor {
                fairplay: self.clone(),
                key: None,
                cancel: Canceller::default(),
            }
        }

        pub fn media_user_token(&self) -> Option<String> {
            session::read_trimmed(&self.base_dir.join("MUSIC_TOKEN"))
        }

        pub fn storefront_id(&self) -> Option<String> {
            session::read_trimmed(&self.base_dir.join("STOREFRONT_ID"))
                .map(|raw| session::normalize_storefront(&raw).to_owned())
                .filter(|id| !id.is_empty())
        }

        /// Asks Apple's FairPlay lease manager for the device-authenticated HLS master playlist URL
        /// (which includes 96/192 kHz Hi-Res ALAC variants).
        pub fn hls_url(self: &Arc<Self>, adam_id: &str) -> Option<String> {
            let id: c_ulong = adam_id.parse().ok()?;
            let get_m3u8 = self.api.hybris_get_m3u8?;
            let free_string = self.api.hybris_free_string?;
            let _in = self.ffi.enter()?;
            self.ffi_worker.run("sonora-fairplay-m3u8", move || {
                // SAFETY: `get_m3u8` returns NULL or a heap-allocated NUL-terminated string.
                let ptr = unsafe { get_m3u8(id) };
                if ptr.is_null() {
                    return None;
                }
                // SAFETY: non-NULL NUL-terminated string valid until `free_string`.
                let url = unsafe { CStr::from_ptr(ptr) }
                    .to_str()
                    .ok()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                // SAFETY: `ptr` was returned by `get_m3u8`.
                unsafe { free_string(ptr) };
                url
            })?
        }

        fn new_session(api: &'static ffi::Api, base_dir: PathBuf, lock_file: File) -> Arc<Self> {
            Arc::new(FairPlay {
                api,
                ffi: FfiLock::default(),
                keys: Mutex::default(),
                ffi_worker: FfiWorker::default(),
                warm_worker: WarmWorker::default(),
                base_dir,
                _lock: lock_file,
            })
        }

        fn has_cached_key(&self, adam: &str, uri: &str) -> bool {
            lock(&self.keys).contains(adam, uri)
        }

        fn open_key_str(
            &self,
            adam: &str,
            uri: &str,
            cancel: &Canceller,
        ) -> Result<KeyContext, KeyFailure> {
            if let Some(ctx) = lock(&self.keys).get(adam, uri) {
                return Ok(ctx);
            }
            let (Ok(adam_c), Ok(uri_c)) = (CString::new(adam), CString::new(uri)) else {
                return Err(KeyFailure::Failed);
            };
            let begun = Instant::now();
            for attempt in 0..=OPEN_KEY_RETRY_DELAYS.len() {
                if let Some(delay) = attempt.checked_sub(1).map(|i| OPEN_KEY_RETRY_DELAYS[i]) {
                    if begun.elapsed() + delay >= OPEN_KEY_BUDGET {
                        break;
                    }
                    log::warn!(
                        "FairPlay key request failed, retrying (attempt {})",
                        attempt + 1
                    );
                    if !cancel.sleep(delay) {
                        return Err(KeyFailure::Cancelled);
                    }
                }
                if cancel.is_cancelled() {
                    return Err(KeyFailure::Cancelled);
                }
                let Some(_in) = self.ffi.enter() else {
                    log::warn!("FairPlay key request refused: a sign-in is running");
                    return Err(KeyFailure::SigningIn);
                };
                if cancel.is_cancelled() {
                    return Err(KeyFailure::Cancelled);
                }
                if let Some(ctx) = lock(&self.keys).get(adam, uri) {
                    return Ok(ctx);
                }
                if begun.elapsed() >= OPEN_KEY_BUDGET {
                    break;
                }
                let mut epoch: c_uint = 0;
                // SAFETY: NUL-terminated strings outlive the call; epoch is a valid out pointer.
                let handle = unsafe {
                    (self.api.hybris_open_kd_ctx_from_uri)(
                        adam_c.as_ptr(),
                        uri_c.as_ptr(),
                        &mut epoch,
                    )
                };
                if let Some(handle) = NonNull::new(handle) {
                    let ctx = KeyContext { handle, epoch };
                    lock(&self.keys).insert(adam.to_owned(), uri.to_owned(), ctx);
                    return Ok(ctx);
                }
            }
            Err(KeyFailure::Failed)
        }

        fn evict_stale(&self, stale_epoch: c_uint) {
            lock(&self.keys).evict_stale(stale_epoch);
        }

        fn warm_prefetch_key(self: &Arc<Self>) {
            self.warm_worker
                .enqueue(self, "0", PREFETCH_KEY_STR, Canceller::default(), true);
        }

        fn re_sign_in(
            &self,
            paths: &Paths,
            device_info: &str,
            login: &signin::Login,
            ask: Ask,
        ) -> Result<(), Error> {
            let _owner = self.ffi.enter_sign_in();
            let _ask = AskGuard::install(ask);
            fairplay_init(self.api, paths, device_info, Some(login))
        }
    }

    fn start_session(
        paths: &Paths,
        login: Option<(&signin::Login, Ask)>,
    ) -> Result<Arc<FairPlay>, Error> {
        let mut started = lock(&STARTED);
        if let Some(fairplay) = started.fairplay.clone() {
            let Some((login, ask)) = login else {
                return Ok(fairplay);
            };
            session::mkdir_private(&paths.base_dir.join("mpl_db"))?;
            let device_info = session::ensure_device_info(&paths.base_dir)?;
            run_ffi("sonora-fairplay-signin", || {
                fairplay.re_sign_in(paths, &device_info, login, ask)
            })?;
            return Ok(fairplay);
        }

        let session_lock = session::lock(&paths.base_dir)?;
        let device_info = match login {
            None => {
                if !paths.base_dir.join(session::SESSION_READY).is_file() {
                    return Err(Error::NotSignedIn(
                        "no saved session; sign in to Apple Music Lossless".into(),
                    ));
                }
                session::device_info(&paths.base_dir)?
            }
            Some(_) => {
                session::mkdir_private(&paths.base_dir.join("mpl_db"))?;
                session::ensure_device_info(&paths.base_dir)?
            }
        };

        let q_so = paths.linker_dir.join("q.so");
        if !q_so.is_file() {
            return Err(Error::Setup(format!(
                "the Android linker shim is missing ({})",
                q_so.display()
            )));
        }
        if !paths.lib64_dir.is_dir() {
            return Err(Error::Setup(format!(
                "the FairPlay libraries are not installed ({})",
                paths.lib64_dir.display()
            )));
        }
        session::clear_key_store(&paths.base_dir)?;

        let api = *started
            .api
            .get_or_insert_with(|| Box::leak(Box::new(android::api())));

        let begun = Instant::now();
        let _ask = login
            .as_ref()
            .map(|(_, ask)| AskGuard::install(ask.clone()));
        let login_ref = login.map(|(l, _)| l);

        PROCESS_STARTED.store(true, Ordering::Release);
        run_ffi("sonora-fairplay-init", || {
            init(api, paths, &device_info, login_ref)
        })?;
        log::info!(
            "FairPlay ready via Android libraries ({}) in {:?}",
            paths.lib64_dir.display(),
            begun.elapsed()
        );

        let fairplay = FairPlay::new_session(api, paths.base_dir.clone(), session_lock);
        started.fairplay = Some(fairplay.clone());
        drop(started);
        fairplay.warm_prefetch_key();
        Ok(fairplay)
    }

    fn run_ffi<T: Send>(
        name: &str,
        f: impl FnOnce() -> Result<T, Error> + Send,
    ) -> Result<T, Error> {
        thread::scope(|s| {
            thread::Builder::new()
                .name(name.into())
                .stack_size(FFI_STACK_SIZE)
                .spawn_scoped(s, f)?
                .join()
                .unwrap_or_else(|_| Err(Error::Native("FairPlay worker panicked".into())))
        })
    }

    struct SecretCString(CString);

    impl SecretCString {
        fn new(s: &str, what: &'static str) -> Result<SecretCString, Error> {
            CString::new(s)
                .map(SecretCString)
                .map_err(|_| Error::Nul(what))
        }
    }

    impl Drop for SecretCString {
        fn drop(&mut self) {
            let mut bytes = std::mem::take(&mut self.0).into_bytes_with_nul();
            signin::zero(&mut bytes);
        }
    }

    fn fairplay_init(
        api: &ffi::Api,
        paths: &Paths,
        device_info: &str,
        login: Option<&signin::Login>,
    ) -> Result<(), Error> {
        let base = path_cstring(&paths.base_dir, "session directory")?;
        let lib64 = path_cstring(&paths.lib64_dir, "lib64 directory")?;
        let device = CString::new(device_info).map_err(|_| Error::Nul("device info"))?;
        let creds = login
            .map(|l| {
                Ok::<_, Error>((
                    SecretCString::new(l.email.expose(), "Apple ID")?,
                    SecretCString::new(l.password.expose(), "password")?,
                ))
            })
            .transpose()?;
        let (user, pass) = match &creds {
            Some((user, pass)) => (user.0.as_ptr(), pass.0.as_ptr()),
            None => (ptr::null(), ptr::null()),
        };
        // SAFETY: NUL-terminated strings outlive the call; callback finds answerer in ASK.
        let ret = unsafe {
            (api.hybris_fairplay_init)(
                base.as_ptr(),
                device.as_ptr(),
                lib64.as_ptr(),
                user,
                pass,
                Some(auth_callback),
                ptr::null_mut(),
            )
        };
        drop(creds);
        if ret == 0 {
            return Ok(());
        }
        // SAFETY: returns NULL or a NUL-terminated string valid until next sign-in.
        let why = unsafe { lossy((api.hybris_last_error)()) };
        Err(Error::Native(if !why.is_empty() {
            why
        } else if login.is_some() {
            format!("Apple's sign-in did not complete (code {ret})")
        } else {
            format!("FairPlay did not start (code {ret})")
        }))
    }

    fn init(
        api: &ffi::Api,
        paths: &Paths,
        device_info: &str,
        login: Option<&signin::Login>,
    ) -> Result<(), Error> {
        let base = path_cstring(&paths.base_dir, "session directory")?;
        let lib64 = path_cstring(&paths.lib64_dir, "lib64 directory")?;
        let linker = path_cstring(&paths.linker_dir, "linker directory")?;
        let device = CString::new(device_info).map_err(|_| Error::Nul("device info"))?;
        let config = ffi::DrmConfig {
            base_directory: base.as_ptr(),
            lib64_directory: ptr::null(),
            username: ptr::null(),
            password: ptr::null(),
            device_info: device.as_ptr(),
            offline_only: 0,
            auth_callback: Some(auth_callback),
            auth_user_data: ptr::null_mut(),
            state_callback: Some(state_callback),
            state_user_data: ptr::null_mut(),
        };
        // SAFETY: config and its strings outlive the call.
        let ret = unsafe { (api.drm_init)(&config) };
        if ret != 0 {
            return Err(Error::Native(format!("drm_init failed (code {ret})")));
        }
        let shutdown = || {
            // SAFETY: drm_init succeeded.
            unsafe { (api.drm_shutdown)() }
        };
        let core = path_cstring(&paths.library, "libhybris-core.so path")?;
        // SAFETY: NUL-terminated paths outlive the call.
        let ret =
            unsafe { (api.hybris_backend_init)(linker.as_ptr(), lib64.as_ptr(), core.as_ptr()) };
        if ret != 0 {
            shutdown();
            return Err(Error::Setup(format!(
                "the Android runtime could not start (code {ret})"
            )));
        }
        fairplay_init(api, paths, device_info, login).inspect_err(|_| shutdown())
    }

    fn path_cstring(path: &Path, what: &'static str) -> Result<CString, Error> {
        CString::new(path.as_os_str().as_bytes()).map_err(|_| Error::Nul(what))
    }

    unsafe fn lossy(s: *const c_char) -> String {
        if s.is_null() {
            return String::new();
        }
        // SAFETY: non-NULL NUL-terminated string per caller.
        unsafe { CStr::from_ptr(s) }.to_string_lossy().into_owned()
    }

    unsafe extern "C" fn auth_callback(
        kind: *const c_char,
        out: *mut c_char,
        size: c_int,
        _user_data: *mut c_void,
    ) {
        let Ok(size) = usize::try_from(size) else {
            return;
        };
        if out.is_null() || size == 0 {
            return;
        }
        // SAFETY: writable buffer of `size` bytes.
        let buf = unsafe { std::slice::from_raw_parts_mut(out.cast::<u8>(), size) };
        buf.fill(0);
        // SAFETY: NULL or NUL-terminated kind string.
        let kind = unsafe { lossy(kind) };
        let Some(ask) = lock(&ASK).clone() else {
            log::warn!("Apple asked for {kind:?} with no sign-in in progress; cancelling it");
            return;
        };
        let mut reply = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| ask(&kind)))
            .unwrap_or_default()
            .into_bytes();
        let n = reply.len().min(size - 1);
        buf[..n].copy_from_slice(&reply[..n]);
        signin::zero(&mut reply);
    }

    unsafe extern "C" fn state_callback(state: *const c_char, _user_data: *mut c_void) {
        // SAFETY: NULL or NUL-terminated state string.
        let state = unsafe { lossy(state) };
        log::info!("FairPlay state: {state}");
    }

    /// [`stream::SampleDecryptor`] over the FairPlay session.
    pub struct Decryptor {
        fairplay: Arc<FairPlay>,
        key: Option<KeyContext>,
        cancel: Canceller,
    }

    impl Decryptor {
        pub fn canceller(&self) -> Canceller {
            self.cancel.clone()
        }
    }

    impl stream::SampleDecryptor for Decryptor {
        fn open_key(&mut self, adam_id: &str, key_uri: &str) -> stream::Result<()> {
            for (val, what) in [(adam_id, "adam id"), (key_uri, "key URI")] {
                if val.as_bytes().contains(&0) {
                    return Err(stream::Error::Decrypt(format!(
                        "{what} contains a NUL byte"
                    )));
                }
            }
            self.key = None;
            self.key = Some(
                self.fairplay
                    .open_key_str(adam_id, key_uri, &self.cancel)
                    .map_err(|e| {
                        stream::Error::Decrypt(
                            match e {
                                KeyFailure::SigningIn => SIGNING_IN,
                                KeyFailure::Cancelled => "the track was stopped",
                                KeyFailure::Failed => "FairPlay could not open the playback key",
                            }
                            .into(),
                        )
                    })?,
            );
            Ok(())
        }

        fn warm_key(&self, adam_id: &str, key_uri: &str) {
            if adam_id.as_bytes().contains(&0) || key_uri.as_bytes().contains(&0) {
                return;
            }
            self.fairplay.warm_worker.enqueue(
                &self.fairplay,
                adam_id,
                key_uri,
                self.cancel.clone(),
                false,
            );
        }

        fn decrypt(&mut self, data: &mut [u8]) -> stream::Result<()> {
            let key = self
                .key
                .ok_or_else(|| stream::Error::Decrypt("no FairPlay key is open".into()))?;
            if data.is_empty() {
                return Ok(());
            }
            let len = u32::try_from(data.len())
                .map_err(|_| stream::Error::Decrypt("sample too large".into()))?;
            let ret = {
                let Some(_in) = self.fairplay.ffi.enter() else {
                    return Err(stream::Error::Decrypt(SIGNING_IN.into()));
                };
                // SAFETY: handle/epoch from hybris_open_kd_ctx_from_uri; data is live mutable buffer.
                unsafe {
                    (self.fairplay.api.hybris_backend_decrypt)(
                        key.handle.as_ptr(),
                        key.epoch,
                        data.as_mut_ptr(),
                        len,
                    )
                }
            };
            match ret {
                0 => Ok(()),
                ffi::HYBRIS_ERR_STALE_CONTEXT => {
                    self.fairplay.evict_stale(key.epoch);
                    self.key = None;
                    Err(stream::Error::StaleKey)
                }
                ret => Err(stream::Error::Decrypt(format!(
                    "FairPlay decrypt failed (code {ret}, {len} bytes)"
                ))),
            }
        }
    }
}

#[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
pub(crate) use linux_impl::{PREFETCH_KEY, SIGN_IN_CANCELLED, spawn_ffi};

#[cfg(not(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64"))))]
pub mod setup {
    use anyhow::{Result, bail};
    use std::path::PathBuf;

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct Paths {
        pub library: PathBuf,
        pub linker_dir: PathBuf,
        pub lib64_dir: PathBuf,
        pub base_dir: PathBuf,
    }

    pub fn paths() -> Paths {
        let root = dirs::data_local_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("sonora")
            .join("fairplay");
        Paths {
            library: root.join("runtime/libhybris-core.so"),
            linker_dir: root.join("runtime/hybris-linker"),
            lib64_dir: root.join("rootfs/system/lib64"),
            base_dir: root.join("files"),
        }
    }

    pub fn libraries_ready() -> bool {
        false
    }

    pub async fn ensure_runtime(
        _http: &reqwest::Client,
        _on_status: &(dyn Fn(String) + Send + Sync),
    ) -> Result<Paths> {
        bail!("Apple Music Lossless (FairPlay) is supported on Linux x86_64 and aarch64")
    }
}

#[cfg(not(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64"))))]
mod stub_impl {
    use super::*;
    use crate::setup::Paths;

    #[derive(Debug)]
    pub struct FairPlay;

    pub struct Decryptor;

    impl FairPlay {
        pub fn start_saved(_paths: &Paths) -> Result<Arc<Self>, Error> {
            Err(Error::Unsupported)
        }

        pub fn sign_in(
            _paths: &Paths,
            _email: &str,
            _password: &str,
            _ask_code: impl Fn(&str) -> String + Send + Sync + 'static,
        ) -> Result<Arc<Self>, Error> {
            Err(Error::Unsupported)
        }

        pub fn sign_out(_paths: &Paths) -> Result<(), Error> {
            Ok(())
        }

        pub fn has_saved_session(_paths: &Paths) -> bool {
            false
        }

        pub fn decryptor(self: &Arc<Self>) -> Decryptor {
            Decryptor
        }

        pub fn media_user_token(&self) -> Option<String> {
            None
        }

        pub fn storefront_id(&self) -> Option<String> {
            None
        }

        pub fn hls_url(self: &Arc<Self>, _adam_id: &str) -> Option<String> {
            None
        }
    }

    impl Decryptor {
        pub fn canceller(&self) -> Canceller {
            Canceller::default()
        }
    }

    impl stream::SampleDecryptor for Decryptor {
        fn open_key(&mut self, _adam_id: &str, _key_uri: &str) -> stream::Result<()> {
            Err(stream::Error::Unavailable("unsupported platform".into()))
        }

        fn decrypt(&mut self, _data: &mut [u8]) -> stream::Result<()> {
            Err(stream::Error::Unavailable("unsupported platform".into()))
        }
    }
}

#[cfg(not(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64"))))]
pub use stub_impl::{Decryptor, FairPlay};

#[cfg(test)]
pub(crate) mod tests {
    use std::path::PathBuf;

    pub(crate) struct TempDir(pub PathBuf);

    impl TempDir {
        pub(crate) fn new(name: &str) -> TempDir {
            let dir =
                std::env::temp_dir().join(format!("sonora-fairplay-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            TempDir(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}
