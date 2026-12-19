//! Loads Apple's Android libraries into this process with libhybris, the Android linker for
//! glibc systems.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

type DlOpen = unsafe extern "C" fn(*const c_char, c_int) -> *mut c_void;
type DlSym = unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void;
type DlError = unsafe extern "C" fn() -> *const c_char;
type Hook = unsafe extern "C" fn(*const c_char, *const c_char) -> *mut c_void;
type SetHook = unsafe extern "C" fn(Hook);

/// Apple's libraries, loaded, and the Android linker's lookup into them.
pub struct Android {
    dlsym: DlSym,
    /// libstoreservicescore.so, libandroidappmusic.so and libCoreFP.so, searched in order.
    handles: [*mut c_void; 3],
}

// SAFETY: library handles are process-wide tokens; android_dlsym may be called from any thread.
unsafe impl Send for Android {}
// SAFETY: as above; nothing in Android is mutated after load.
unsafe impl Sync for Android {}

impl Android {
    /// Loads libhybris-core.so from `core`, then Apple's libraries from `lib64`. Process-wide
    /// and permanent: libhybris cannot be unloaded. Call once.
    pub fn load(core: &Path, linker_dir: &Path, lib64: &Path) -> Result<Android, String> {
        set_environment(linker_dir, lib64);

        let core_c = CString::new(core.as_os_str().as_bytes())
            .map_err(|_| format!("{} contains a NUL byte", core.display()))?;
        // SAFETY: libhybris-core.so's initialisers only set up its own state; it stays loaded.
        let core_handle = unsafe { libc::dlopen(core_c.as_ptr(), libc::RTLD_NOW | libc::RTLD_GLOBAL) };
        if core_handle.is_null() {
            // SAFETY: dlerror returns NULL or a NUL-terminated error string.
            let msg = unsafe {
                let err = libc::dlerror();
                if err.is_null() {
                    "unknown dlopen error".to_owned()
                } else {
                    CStr::from_ptr(err).to_string_lossy().into_owned()
                }
            };
            return Err(format!("cannot load {}: {msg}", core.display()));
        }

        // SAFETY: the types match libhybris's exports (android_dlopen and friends).
        let (dlopen, dlsym, dlerror, set_hook) = unsafe {
            (
                export::<DlOpen>(core_handle, c"android_dlopen")?,
                export::<DlSym>(core_handle, c"android_dlsym")?,
                export::<DlError>(core_handle, c"android_dlerror")?,
                export::<SetHook>(core_handle, c"hybris_set_hook_callback")?,
            )
        };
        // SAFETY: `hook` is a valid callback for the life of the process.
        unsafe { set_hook(hook) };

        let open = |name: &CStr, flags: c_int| -> *mut c_void {
            // SAFETY: a NUL-terminated name; android_dlopen returns NULL on failure.
            unsafe { dlopen(name.as_ptr(), flags) }
        };
        let why = || {
            // SAFETY: android_dlerror returns NULL or a NUL-terminated message.
            let e = unsafe { dlerror() };
            if e.is_null() {
                "unknown error".to_owned()
            } else {
                // SAFETY: non-NULL and NUL-terminated.
                unsafe { CStr::from_ptr(e) }.to_string_lossy().into_owned()
            }
        };

        // libandroidappmusic.so needs libCoreFP.so and libstoreservicescore.so loaded first.
        let corefp = open(c"libCoreFP.so", libc::RTLD_NOW);
        if corefp.is_null() {
            log::warn!("libCoreFP.so did not load: {}", why());
        }
        open(c"libstoreservicescore.so", libc::RTLD_NOW | libc::RTLD_GLOBAL);
        if open(c"libandroidappmusic.so", libc::RTLD_NOW).is_null() {
            return Err(format!("cannot load libandroidappmusic.so: {}", why()));
        }
        // Then by path, global, with the C runtime ahead of them so the symbol version checks
        // pass. These return the handles symbols are looked up in.
        for name in ["libdl.so", "libc.so", "libm.so"] {
            open(&path_in(lib64, name)?, libc::RTLD_NOW | libc::RTLD_GLOBAL);
        }
        let ssc = open(
            &path_in(lib64, "libstoreservicescore.so")?,
            libc::RTLD_NOW | libc::RTLD_GLOBAL,
        );
        if ssc.is_null() {
            return Err(format!("cannot load libstoreservicescore.so: {}", why()));
        }
        let apm = open(
            &path_in(lib64, "libandroidappmusic.so")?,
            libc::RTLD_NOW | libc::RTLD_GLOBAL,
        );
        if apm.is_null() {
            return Err(format!("cannot load libandroidappmusic.so: {}", why()));
        }
        Ok(Android {
            dlsym,
            handles: [ssc, apm, corefp],
        })
    }

    /// The address of `name` in Apple's libraries, or an error naming it.
    pub fn symbol(&self, name: &CStr) -> Result<*mut c_void, String> {
        self.handles
            .iter()
            .filter(|h| !h.is_null())
            // SAFETY: a loaded library handle and a NUL-terminated name.
            .map(|&h| unsafe { (self.dlsym)(h, name.as_ptr()) })
            .find(|p| !p.is_null())
            .ok_or_else(|| {
                format!(
                    "Apple's libraries have no {}; reinstall the FairPlay libraries",
                    name.to_string_lossy()
                )
            })
    }
}

/// What libhybris-core and Bionic read from the environment.
fn set_environment(linker_dir: &Path, lib64: &Path) {
    let set = |key: &str, value: &Path, overwrite: bool| {
        if overwrite || std::env::var_os(key).is_none() {
            // SAFETY: runs once, before Apple's libraries exist.
            unsafe { std::env::set_var(key, value) };
        }
    };
    set("HYBRIS_LINKER_DIR", linker_dir, true);
    set("HYBRIS_LD_LIBRARY_PATH", lib64, true);
    set("HYBRIS_ANDROID_LIB64", lib64, true);
    set("ANDROID_ROOT", &lib64.join(".."), false);
    set("ANDROID_DATA", &lib64.join("../../data"), false);
    set("ANDROID_DNS_MODE", Path::new("local"), true);
}

fn path_in(dir: &Path, name: &str) -> Result<CString, String> {
    CString::new(dir.join(name).as_os_str().as_bytes())
        .map_err(|_| format!("{} contains a NUL byte", dir.display()))
}

/// # Safety
/// `T` is a function pointer whose ABI matches the exported symbol.
unsafe fn export<T: Copy>(handle: *mut c_void, name: &CStr) -> Result<T, String> {
    // SAFETY: `handle` is a valid dlopen handle and `name` is NUL-terminated.
    let ptr = unsafe { libc::dlsym(handle, name.as_ptr()) };
    if ptr.is_null() {
        return Err(format!(
            "libhybris-core.so is missing {}",
            name.to_string_lossy()
        ));
    }
    // SAFETY: caller guarantees `T` is a matching function pointer type (same size as `*mut c_void`).
    Ok(unsafe { std::mem::transmute_copy::<*mut c_void, T>(&ptr) })
}

unsafe extern "C" fn hook(symbol: *const c_char, _requester: *const c_char) -> *mut c_void {
    if symbol.is_null() {
        return std::ptr::null_mut();
    }
    // SAFETY: libhybris passes a NUL-terminated symbol name.
    match unsafe { CStr::from_ptr(symbol) }.to_bytes() {
        b"__register_atfork" => register_atfork as *mut c_void,
        b"__memchr_chk" => memchr_chk as *mut c_void,
        b"getaddrinfo" => super::dns::getaddrinfo as *mut c_void,
        b"freeaddrinfo" => super::dns::freeaddrinfo as *mut c_void,
        _ => std::ptr::null_mut(),
    }
}

unsafe extern "C" fn register_atfork(
    _prepare: *const c_void,
    _parent: *const c_void,
    _child: *const c_void,
    _dso: *const c_void,
) -> c_int {
    0
}

unsafe extern "C" fn memchr_chk(s: *const c_void, c: c_int, n: usize, _size: usize) -> *mut c_void {
    // SAFETY: the caller passes a buffer of at least `n` bytes, as for memchr.
    unsafe { libc::memchr(s, c, n) }
}
