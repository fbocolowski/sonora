//! Signing out on disk: removes the Apple account database, tokens, session marker
//! and FairPlay per-account key files while optionally preserving device identity.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

/// Removes account files from `dir`. Keeps `device-id`, `adi.pb`, `IC-Info.sids` and
/// `fsi.pdat` when `forget_device` is false so re-signing in normally avoids extra device setup.
pub(crate) fn clear_session(dir: &Path, forget_device: bool) -> io::Result<()> {
    let mut paths: Vec<PathBuf> = [
        "mpl_db",
        "STOREFRONT_ID",
        "MUSIC_TOKEN",
        "drm-state",
        crate::session::SESSION_READY,
        "2fa.txt",
        crate::signin::PAUSE_FILE,
    ]
    .iter()
    .map(|name| dir.join(name))
    .collect();

    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let key_file = name.to_str().is_some_and(|n| {
                n.len() == 40 && n.bytes().all(|b| matches!(b, b'0'..=b'9' | b'A'..=b'F'))
            });
            if key_file && !entry.file_type().is_ok_and(|t| t.is_dir()) {
                paths.push(entry.path());
            }
        }
    }

    if forget_device {
        for name in ["device-id", "adi.pb", "IC-Info.sids", "fsi.pdat"] {
            paths.push(dir.join(name));
        }
    }

    let mut first = None;
    for path in paths {
        if let Err(e) = remove_all(&path) {
            first.get_or_insert(e);
        }
    }
    if let Ok(d) = File::open(dir) {
        let _ = d.sync_all();
    }
    first.map_or(Ok(()), Err)
}

fn remove_all(path: &Path) -> io::Result<()> {
    let result = match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(e) => Err(e),
    };
    match result {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}
