// SPDX-License-Identifier: GPL-2.0-or-later
//! Shared helpers: copy the synthetic Steam tree into a temp dir and build fake /proc entries.
#![allow(dead_code)]

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use bathys_steam::launch::RecordingRunner;
use bathys_steam::{Steam, SteamConfig};

/// Account id of the fixture's main user (SteamID64 76561198000000001).
pub const MAIN_ACCOUNT: u32 = 39_734_273;
/// Account id of the second fixture user (SteamID64 76561197960277073).
pub const SECOND_ACCOUNT: u32 = 11_345;
/// App ids of the fixture shortcuts, computed independently with Python's `zlib.crc32`.
pub const RETROARCH_APPID: u32 = 0xed86_a348;
pub const OLD_GAME_APPID: u32 = 0xc9a1_5425;
pub const LOOKALIKE_APPID: u32 = 0x84bf_8415;

pub struct Env {
    pub dir: tempfile::TempDir,
    pub home: PathBuf,
    pub lib2: PathBuf,
    pub state: PathBuf,
    pub proc: PathBuf,
    pub sys: PathBuf,
    pub runner: Arc<RecordingRunner>,
}

impl Env {
    pub fn root(&self) -> PathBuf {
        self.home.join(".local/share/Steam")
    }

    pub fn user_config(&self, account: u32) -> PathBuf {
        self.root().join("userdata").join(account.to_string()).join("config")
    }

    pub fn steam(&self) -> Steam {
        Steam::new(SteamConfig {
            home: self.home.clone(),
            state_dir: self.state.clone(),
            root: None,
            proc_root: self.proc.clone(),
            proc_uid: None,
            system_root: self.sys.clone(),
            runner: self.runner.clone(),
        })
    }
}

pub fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn copy_tree(from: &Path, to: &Path, subst: &[(&str, String)]) {
    fs::create_dir_all(to).unwrap();
    for ent in fs::read_dir(from).unwrap() {
        let ent = ent.unwrap();
        let dest = to.join(ent.file_name());
        let ty = ent.file_type().unwrap();
        if ty.is_dir() {
            copy_tree(&ent.path(), &dest, subst);
        } else {
            let name = ent.file_name().to_string_lossy().into_owned();
            if name.ends_with(".vdf") && name != "shortcuts.vdf" || name.ends_with(".acf") {
                let mut text = fs::read_to_string(ent.path()).unwrap();
                for (k, v) in subst {
                    text = text.replace(k, v);
                }
                fs::write(&dest, text).unwrap();
            } else {
                fs::copy(ent.path(), &dest).unwrap();
            }
        }
    }
}

/// A temp dir with `home/` (native Steam at `.local/share/Steam`, symlinked from `.steam/steam`
/// and `.steam/root`), `lib2/` (second library), empty `state/`, `proc/` and `sys/`.
pub fn fixture_env() -> Env {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let lib2 = dir.path().join("lib2");
    let subst = vec![
        ("@HOME@", home.display().to_string()),
        ("@LIB2@", lib2.display().to_string()),
        ("@MISSING@", dir.path().join("sdcard-not-inserted").display().to_string()),
    ];
    copy_tree(&fixtures().join("home"), &home, &subst);
    copy_tree(&fixtures().join("lib2"), &lib2, &subst);
    let root = home.join(".local/share/Steam");
    fs::create_dir_all(root.join("steamapps/common")).unwrap();
    symlink(&root, home.join(".steam/steam")).unwrap();
    symlink(&root, home.join(".steam/root")).unwrap();
    let state = dir.path().join("state");
    let proc = dir.path().join("proc");
    let sys = dir.path().join("sys");
    for d in [&state, &proc, &sys] {
        fs::create_dir_all(d).unwrap();
    }
    Env {
        dir,
        home,
        lib2,
        state,
        proc,
        sys,
        runner: Arc::new(RecordingRunner::new(&[("steam", "/usr/bin/steam"), ("xdg-open", "/usr/bin/xdg-open")])),
    }
}

/// Create `/proc/<pid>` with `stat`, `cmdline`, optional `environ` and optional `cgroup`.
pub fn fake_process(proc: &Path, pid: u32, comm: &str, argv: &[&str], environ: Option<&[&str]>, start_time: u64) {
    let d = proc.join(pid.to_string());
    fs::create_dir_all(&d).unwrap();
    fs::write(
        d.join("stat"),
        format!("{pid} ({comm}) S 1 {pid} {pid} 0 -1 4194560 0 0 0 0 0 0 0 0 20 0 1 0 {start_time} 0 0\n"),
    )
    .unwrap();
    let mut cmd = argv.join("\0");
    cmd.push('\0');
    fs::write(d.join("cmdline"), cmd).unwrap();
    if let Some(env) = environ {
        let mut e = env.join("\0");
        e.push('\0');
        fs::write(d.join("environ"), e).unwrap();
    }
}

pub fn fake_cgroup(proc: &Path, pid: u32, contents: &str) {
    fs::write(proc.join(pid.to_string()).join("cgroup"), contents).unwrap();
}

/// A tiny valid-looking PNG / JPEG (magic bytes plus a marker so contents differ).
pub fn png(tag: &str) -> Vec<u8> {
    let mut v = b"\x89PNG\r\n\x1a\n".to_vec();
    v.extend_from_slice(tag.as_bytes());
    v
}

pub fn jpeg(tag: &str) -> Vec<u8> {
    let mut v = vec![0xFF, 0xD8, 0xFF, 0xE0];
    v.extend_from_slice(tag.as_bytes());
    v
}
