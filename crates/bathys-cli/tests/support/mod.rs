// SPDX-License-Identifier: GPL-2.0-or-later
//! Shared helpers: an isolated Bathysphere home, running the real `bathys` binary, a fake Steam
//! installation, and a fake proc tree in which a test "runs" Steam (`BATHYS_TEST_PROC_ROOT`), so
//! no test starts a process other programs on this machine could take for Steam.

#![allow(dead_code)]

pub mod fake_hostd;

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

/// An isolated environment: `BATHYS_HOME`, `HOME` and `BATHYS_PREFIX` under one temp dir.
pub struct Sandbox {
    /// Keeps the directory alive.
    pub dir: tempfile::TempDir,
}

/// One run's result.
#[derive(Debug)]
pub struct Run {
    /// Exit status.
    pub code: i32,
    /// stdout.
    pub out: String,
    /// stderr.
    pub err: String,
    /// stdout bytes.
    pub raw: Vec<u8>,
}

impl Run {
    /// stdout as JSON.
    pub fn json(&self) -> serde_json::Value {
        assert!(self.out.is_ascii(), "--json output must be ASCII: {}", self.out);
        serde_json::from_str(&self.out).unwrap_or_else(|e| panic!("not JSON ({e}): {}\nstderr: {}", self.out, self.err))
    }
}

impl Sandbox {
    /// A fresh sandbox.
    pub fn new() -> Sandbox {
        let dir = tempfile::Builder::new().prefix("bathys-cli-").tempdir().unwrap();
        for d in ["bh", "home", "bh/prefix/bin", "proc"] {
            std::fs::create_dir_all(dir.path().join(d)).unwrap();
        }
        Sandbox { dir }
    }

    /// `BATHYS_HOME`.
    pub fn bh(&self) -> PathBuf {
        self.dir.path().join("bh")
    }

    /// `HOME`.
    pub fn home(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    /// The fake proc tree the CLI looks for Steam in.
    pub fn proc_root(&self) -> PathBuf {
        self.dir.path().join("proc")
    }

    /// "Start" or "stop" Steam in the fake proc tree (a pid whose `comm` is `steam`).
    pub fn steam_running(&self, on: bool) {
        let d = self.proc_root().join("4242");
        if on {
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("stat"), "4242 (steam) S 1 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 100 0\n").unwrap();
        } else {
            let _ = std::fs::remove_dir_all(&d);
        }
    }

    /// The command with the sandbox environment (and `--allow-root` when running as root).
    pub fn cmd(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_bathys"));
        c.env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".into()))
            .env("HOME", self.home())
            .env("BATHYS_HOME", self.bh())
            .env("BATHYS_PREFIX", self.bh().join("prefix"))
            .env("BATHYS_TEST_PROC_ROOT", self.proc_root())
            .env("LANG", "C.UTF-8");
        // SAFETY: geteuid has no preconditions.
        if unsafe { libc::geteuid() } == 0 {
            c.arg("--allow-root");
        }
        c.args(args);
        c
    }

    /// Run with stdin closed.
    pub fn run(&self, args: &[&str]) -> Run {
        let o = self.cmd(args).stdin(Stdio::null()).output().unwrap();
        to_run(o)
    }
}

fn to_run(o: Output) -> Run {
    Run {
        code: o.status.code().unwrap_or(-1),
        out: String::from_utf8_lossy(&o.stdout).into_owned(),
        err: String::from_utf8_lossy(&o.stderr).into_owned(),
        raw: o.stdout,
    }
}

/// Write a minimal fake Steam install under `home` with one account; returns the Steam root.
pub fn fake_steam(home: &Path, account: u32) -> PathBuf {
    fake_steam_at(&home.join(".local/share/Steam"), account)
}

/// [`fake_steam`] at the Steam root `root` (e.g. Flatpak Steam's
/// `~/.var/app/com.valvesoftware.Steam/data/Steam`).
pub fn fake_steam_at(root: &Path, account: u32) -> PathBuf {
    let root = root.to_owned();
    for d in ["steamapps", "config", &format!("userdata/{account}/config")] {
        std::fs::create_dir_all(root.join(d)).unwrap();
    }
    let steamid = 0x0110_0001_0000_0000u64 + account as u64;
    std::fs::write(
        root.join("config/loginusers.vdf"),
        format!(
            "\"users\"\n{{\n\t\"{steamid}\"\n\t{{\n\t\t\"AccountName\"\t\t\"someone\"\n\t\t\"PersonaName\"\t\t\"Someone\"\n\t\t\"MostRecent\"\t\t\"1\"\n\t\t\"Timestamp\"\t\t\"1795860000\"\n\t}}\n}}\n"
        ),
    )
    .unwrap();
    root
}
