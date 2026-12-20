// SPDX-License-Identifier: GPL-2.0-or-later
//! `steam.storage.*` (SPEC §5.3): the shader cache and compatibility data Steam keeps per app, in every library's
//! `steamapps/shadercache` and `steamapps/compatdata`. Sizes count regular files without following links; a clear
//! removes an app's folder, a link as a link.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use bathys_proto::rpc::broker::{AppStorage, StorageKind};
use bathys_proto::ErrorCode;

use crate::types::{internal, rpc_err, AppId, RpcResult};

/// The most entries a usage walk visits.
pub const MAX_ENTRIES: u64 = 1_000_000;

/// The `kind` folders of the libraries.
pub fn dirs(libraries: &[PathBuf], kind: StorageKind) -> Vec<PathBuf> {
    libraries.iter().map(|l| l.join("steamapps").join(kind.dir())).collect()
}

/// Each app's bytes in `dirs`, most first; `skip` leaves apps out (Home).
pub fn usage(dirs: &[PathBuf], skip: impl Fn(u32) -> bool) -> RpcResult<Vec<AppStorage>> {
    let mut left = MAX_ENTRIES;
    let mut by_app = BTreeMap::<u32, u64>::new();
    for dir in dirs {
        for (appid, path) in apps_in(dir).into_iter().filter(|(a, _)| !skip(*a)) {
            *by_app.entry(appid).or_default() += size(&path, &mut left)?;
        }
    }
    let mut apps: Vec<AppStorage> =
        by_app.into_iter().map(|(a, bytes)| AppStorage { appid: AppId(a), bytes }).collect();
    apps.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(a.appid.0.cmp(&b.appid.0)));
    Ok(apps)
}

/// The app folders in `dir`: entries named by a nonzero app id.
fn apps_in(dir: &Path) -> Vec<(u32, PathBuf)> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    rd.filter_map(Result::ok)
        .filter_map(|e| Some((e.file_name().to_str()?.parse::<u32>().ok().filter(|a| *a != 0)?, e.path())))
        .collect()
}

/// Bytes of the regular files under `path`, not following links.
fn size(path: &Path, left: &mut u64) -> RpcResult<u64> {
    *left = left.checked_sub(1).ok_or_else(|| rpc_err(ErrorCode::Equota, "over 1,000,000 files to count"))?;
    let Ok(m) = std::fs::symlink_metadata(path) else { return Ok(0) };
    if m.is_file() {
        return Ok(m.len());
    }
    if !m.is_dir() {
        return Ok(0);
    }
    let mut total = 0;
    for e in std::fs::read_dir(path).map(|rd| rd.filter_map(Result::ok).collect::<Vec<_>>()).unwrap_or_default() {
        total += size(&e.path(), left)?;
    }
    Ok(total)
}

/// Remove each app's folders in `dirs`; a link is removed, not followed.
pub fn clear(dirs: &[PathBuf], appids: &[u32]) -> RpcResult<()> {
    for dir in dirs {
        for appid in appids {
            let p = dir.join(appid.to_string());
            let r = match std::fs::symlink_metadata(&p) {
                Err(_) => continue,
                Ok(m) if m.is_dir() => std::fs::remove_dir_all(&p),
                Ok(_) => std::fs::remove_file(&p),
            };
            r.map_err(|e| internal(format!("{}: {e}", p.display())))?;
        }
    }
    Ok(())
}

/// "1.2 GB", as Steam shows sizes.
pub fn human(bytes: u64) -> String {
    let units = ["bytes", "KB", "MB", "GB", "TB"];
    let (mut v, mut i) = (bytes as f64, 0);
    while v >= 1000.0 && i < units.len() - 1 {
        v /= 1000.0;
        i += 1;
    }
    if i == 0 {
        format!("{bytes} bytes")
    } else {
        format!("{v:.1} {}", units[i])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn sizes_per_app_across_libraries_and_clear_never_follows_a_link() {
        let (a, b, outside) =
            (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let libs = [a.path().to_owned(), b.path().to_owned()];
        let d = dirs(&libs, StorageKind::CompatData);
        for (dir, app, bytes) in [(&d[0], "620", 5), (&d[1], "620", 7), (&d[0], "570", 100)] {
            std::fs::create_dir_all(dir.join(app).join("pfx")).unwrap();
            std::fs::write(dir.join(app).join("pfx").join(format!("f{bytes}")), vec![0; bytes]).unwrap();
        }
        std::fs::write(outside.path().join("save"), vec![0; 1000]).unwrap();
        symlink(outside.path(), d[0].join("620").join("link")).unwrap();
        symlink(outside.path(), d[1].join("440")).unwrap();
        std::fs::create_dir_all(d[0].join("not-an-app")).unwrap();
        let got = usage(&d, |a| a == 570).unwrap();
        assert_eq!(got, [AppStorage { appid: AppId(620), bytes: 12 }, AppStorage { appid: AppId(440), bytes: 0 }]);
        clear(&d, &[620, 440]).unwrap();
        assert!(!d[0].join("620").exists() && !d[1].join("620").exists() && !d[1].join("440").exists());
        assert!(outside.path().join("save").exists(), "links are removed, never followed");
        assert!(d[0].join("570").exists());
        assert_eq!((human(999), human(1_234_000_000)), ("999 bytes".into(), "1.2 GB".into()));
    }
}
