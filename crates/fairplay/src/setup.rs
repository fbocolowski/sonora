//! Self-provisioning of the FairPlay runtime directly from the Sonora executable.
//!
//! - `libhybris-core.so`, `hybris-linker/q.so`, and the three empty Android stubs
//!   (`libandroid.so`, `libOpenSLES.so`, `libdl.so`) are Apache-2.0/MIT and embedded into the
//!   binary, extracted automatically on demand into Sonora's data directory.
//! - Apple's 22 Android libraries are never bundled in the repository or binary; they are
//!   downloaded on demand from the SHA-256 pinned manifest (or reused locally if already present
//!   with matching hashes) when the user signs in to Apple Music Lossless.

use std::fs::{self, File};
use std::io::{Read as _, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use sha2::{Digest as _, Sha256};

#[cfg(target_arch = "aarch64")]
const LIBHYBRIS_CORE: &[u8] = include_bytes!("../runtime/aarch64/libhybris-core.so");
#[cfg(target_arch = "aarch64")]
const LINKER_Q: &[u8] = include_bytes!("../runtime/aarch64/hybris-linker/q.so");
#[cfg(target_arch = "aarch64")]
const MANIFEST: &str = include_str!("../runtime/fairplay-libs-aarch64.lock");

#[cfg(target_arch = "x86_64")]
const LIBHYBRIS_CORE: &[u8] = include_bytes!("../runtime/x86_64/libhybris-core.so");
#[cfg(target_arch = "x86_64")]
const LINKER_Q: &[u8] = include_bytes!("../runtime/x86_64/hybris-linker/q.so");
#[cfg(target_arch = "x86_64")]
const MANIFEST: &str = include_str!("../runtime/fairplay-libs-x86_64.lock");

const STUB_ANDROID: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/stubs/libandroid.so"));
const STUB_OPENSLES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/stubs/libOpenSLES.so"));
const STUB_DL: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/stubs/libdl.so"));

const MAX_LIB_BYTES: usize = 64 << 20;

/// Resolved filesystem paths for the FairPlay runtime and session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Paths {
    pub library: PathBuf,
    pub linker_dir: PathBuf,
    pub lib64_dir: PathBuf,
    pub base_dir: PathBuf,
}

/// Root directory under `$XDG_DATA_HOME/sonora/fairplay`.
pub fn root_dir() -> PathBuf {
    dirs::data_local_dir()
        .or_else(dirs::config_dir)
        .unwrap_or_else(std::env::temp_dir)
        .join("sonora")
        .join("fairplay")
}

pub fn paths() -> Paths {
    let root = root_dir();
    let runtime = root.join("runtime");
    Paths {
        library: runtime.join("libhybris-core.so"),
        linker_dir: runtime.join("hybris-linker"),
        lib64_dir: root.join("rootfs/system/lib64"),
        base_dir: root.join("files"),
    }
}

/// True when all 22 pinned Apple Android libraries and 3 stubs are on disk.
pub fn libraries_ready() -> bool {
    let p = paths();
    let stubs = ["libandroid.so", "libOpenSLES.so", "libdl.so"];
    manifest_entries()
        .map(|(_, name)| name)
        .chain(stubs)
        .all(|name| {
            p.lib64_dir
                .join(name)
                .metadata()
                .is_ok_and(|m| m.is_file() && m.len() > 0)
        })
}

/// Extracts the embedded libhybris runtime and stubs, and downloads any missing
/// SHA-256 pinned Android libraries.
pub async fn ensure_runtime(
    http: &reqwest::Client,
    on_status: &(dyn Fn(String) + Send + Sync),
) -> Result<Paths> {
    let p = paths();
    fs::create_dir_all(&p.linker_dir).context("create FairPlay runtime directory")?;
    fs::create_dir_all(&p.lib64_dir).context("create FairPlay lib64 directory")?;
    fs::create_dir_all(&p.base_dir).context("create FairPlay session directory")?;

    write_if_changed(&p.library, LIBHYBRIS_CORE, 0o755)?;
    write_if_changed(&p.linker_dir.join("q.so"), LINKER_Q, 0o644)?;
    write_if_changed(&p.lib64_dir.join("libandroid.so"), STUB_ANDROID, 0o644)?;
    write_if_changed(&p.lib64_dir.join("libOpenSLES.so"), STUB_OPENSLES, 0o644)?;
    write_if_changed(&p.lib64_dir.join("libdl.so"), STUB_DL, 0o644)?;

    let entries: Vec<(&str, &str)> = manifest_entries().collect();
    let sources: Vec<&str> = manifest_sources().collect();
    if entries.is_empty() || sources.is_empty() {
        bail!("FairPlay library manifest is empty");
    }

    // Optional local reuse if the user already has SHA-256-matching libs from Lyra.
    let lyra_lib64 = dirs::config_dir().map(|d| d.join("lyra/fairplay/rootfs/system/lib64"));

    let total = entries.len();
    let mut missing = Vec::new();
    for (want_hash, name) in &entries {
        let dest = p.lib64_dir.join(name);
        if file_sha256(&dest).as_deref() == Some(*want_hash) {
            continue;
        }
        if let Some(ref alt_dir) = lyra_lib64 {
            let alt = alt_dir.join(name);
            if file_sha256(&alt).as_deref() == Some(*want_hash)
                && fs::copy(&alt, &dest).is_ok()
            {
                let _ = fs::set_permissions(&dest, fs::Permissions::from_mode(0o644));
                continue;
            }
        }
        missing.push((*want_hash, *name));
    }

    if !missing.is_empty() {
        let already = total - missing.len();
        for (i, (want_hash, name)) in missing.into_iter().enumerate() {
            on_status(format!(
                "Downloading Apple Music lossless libraries ({}/{total}): {name}",
                already + i + 1
            ));
            let dest = p.lib64_dir.join(name);
            let mut downloaded = false;
            for base in &sources {
                let url = format!("{base}/{name}");
                let Ok(resp) = http.get(&url).send().await else {
                    continue;
                };
                if !resp.status().is_success() {
                    continue;
                }
                let Ok(bytes) = resp.bytes().await else {
                    continue;
                };
                if bytes.len() > MAX_LIB_BYTES {
                    continue;
                }
                let got_hash = bytes_sha256(&bytes);
                if got_hash != want_hash {
                    log::warn!(
                        "fairplay: hash mismatch for {name} from {base} (got {got_hash}, want {want_hash})"
                    );
                    continue;
                }
                write_atomic(&dest, &bytes, 0o644)?;
                downloaded = true;
                break;
            }
            if !downloaded {
                bail!("failed to download verified FairPlay library {name}");
            }
        }
    }

    Ok(p)
}

fn manifest_entries() -> impl Iterator<Item = (&'static str, &'static str)> {
    MANIFEST.lines().filter_map(|line| {
        let mut fields = line.split_whitespace();
        let hash = fields.next()?;
        let name = fields.next()?;
        (hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())).then_some((hash, name))
    })
}

fn manifest_sources() -> impl Iterator<Item = &'static str> {
    MANIFEST
        .lines()
        .filter_map(|line| line.strip_prefix("source"))
        .map(str::trim)
        .filter(|url| url.starts_with("https://"))
}

fn write_if_changed(path: &Path, data: &[u8], mode: u32) -> Result<()> {
    let want = bytes_sha256(data);
    if file_sha256(path).as_deref() == Some(want.as_str()) {
        return Ok(());
    }
    write_atomic(path, data, mode)
}

fn write_atomic(path: &Path, data: &[u8], mode: u32) -> Result<()> {
    let parent = path.parent().context("missing parent dir")?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    tmp.write_all(data)?;
    tmp.flush()?;
    fs::set_permissions(tmp.path(), fs::Permissions::from_mode(mode))?;
    tmp.persist(path)
        .map_err(|e| anyhow::anyhow!("persist {}: {}", path.display(), e.error))?;
    Ok(())
}

fn bytes_sha256(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    hex(&digest)
}

fn file_sha256(path: &Path) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Some(hex(&hasher.finalize()))
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(DIGITS[(b >> 4) as usize] as char);
        out.push(DIGITS[(b & 0xf) as usize] as char);
    }
    out
}
