// SPDX-License-Identifier: GPL-2.0-or-later
//! Command line of the `bathys-sandbox` binary.
//!
//! ```text
//! bathys-sandbox [--bwrap] [--require-landlock] [--memory-mb <n>] [--wasm <file>]
//!                [--cwasm <file> --cwasm-sha256 <hex>] [--plugin-dir <dir>]
//!                [--selftest escape|alloc=<n>|spin=<s> --token-fd <fd> | --media]
//! bathys-sandbox --native [--programs] [--fsize <bytes>] [--read <path>]… [--write <path>]…
//!                [--exec <path>]… [--selftest escape --token-fd <fd>] -- <program> [<arg>…]
//! bathys-sandbox --precompile --wasm <file> --cache <dir> [--force]
//! bathys-sandbox --version | --help
//! ```
//! `--cache` exists only for `--precompile`, which hostd runs outside any sandbox; a sandboxed
//! launch never writes a cache.

use std::ffi::OsString;
use std::os::fd::RawFd;
use std::path::{Path, PathBuf};

use crate::launch::{APP_WASM, MEMORY_LIMIT_RANGE, PLUGIN_MOUNT};

/// A token-gated selftest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelftestMode {
    /// Try to escape after the sandbox is applied; report each attempt.
    Escape,
    /// Grow linear memory towards this many MiB under the store limits.
    Alloc(u32),
    /// Spin in wasm for this many seconds under the runaway watchdog.
    Spin(u32),
}

impl SelftestMode {
    /// Parse `escape`, `alloc=<n>` or `spin=<s>`.
    pub fn parse(s: &str) -> Result<SelftestMode, String> {
        let num = |v: &str, max: u32| -> Result<u32, String> {
            match v.parse::<u32>() {
                Ok(n) if (1..=max).contains(&n) => Ok(n),
                _ => Err(format!("selftest value {v:?} must be 1..={max}")),
            }
        };
        if s == "escape" {
            Ok(SelftestMode::Escape)
        } else if let Some(v) = s.strip_prefix("alloc=") {
            Ok(SelftestMode::Alloc(num(v, 65_536)?))
        } else if let Some(v) = s.strip_prefix("spin=") {
            Ok(SelftestMode::Spin(num(v, 600)?))
        } else {
            Err(format!("unknown selftest {s:?} (escape, alloc=<n>, spin=<s>)"))
        }
    }

    /// The command-line form.
    pub fn arg(&self) -> String {
        match self {
            SelftestMode::Escape => "escape".into(),
            SelftestMode::Alloc(n) => format!("alloc={n}"),
            SelftestMode::Spin(s) => format!("spin={s}"),
        }
    }
}

/// A sandboxed run (a plugin, the media worker or a selftest).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunConfig {
    /// Started under bwrap by the launcher (verified: new user namespace).
    pub bwrap: bool,
    /// Abort when Landlock cannot be enforced.
    pub require_landlock: bool,
    /// Linear memory cap in MiB.
    pub memory_mb: u32,
    /// The module.
    pub wasm: PathBuf,
    /// The precompiled module and its expected SHA-256.
    pub cwasm: Option<(PathBuf, [u8; 32])>,
    /// Package dir, preopened read-only as `/plugin`.
    pub plugin_dir: PathBuf,
    /// Selftest and the fd its token arrives on.
    pub selftest: Option<(SelftestMode, RawFd)>,
    /// Media worker: run the module once per §5.1 media frame instead of once per process.
    pub media: bool,
}

impl RunConfig {
    /// The paths Landlock leaves readable: `/app` and `/plugin` under bwrap, else the module files
    /// and the package dir themselves.
    pub fn read_only_paths(&self) -> Vec<PathBuf> {
        if self.bwrap {
            vec![PathBuf::from("/app"), self.plugin_dir.clone()]
        } else {
            let mut v = vec![self.wasm.clone()];
            if let Some((c, _)) = &self.cwasm {
                v.push(c.clone());
            }
            v.push(self.plugin_dir.clone());
            v
        }
    }
}

/// Native mode (§5.1): isolate, then `execve` `argv` with an empty environment. Always under bwrap
/// and Landlock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeConfig {
    /// Declared programs: process creation is allowed.
    pub programs: bool,
    /// `RLIMIT_FSIZE`.
    pub fsize: Option<u64>,
    /// Landlock: readable paths.
    pub read: Vec<PathBuf>,
    /// Landlock: writable paths.
    pub write: Vec<PathBuf>,
    /// Landlock: executable files.
    pub exec: Vec<PathBuf>,
    /// `--selftest escape`: the fd its token arrives on.
    pub selftest: Option<RawFd>,
    /// What to run, an absolute path first.
    pub argv: Vec<OsString>,
}

/// What to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    /// Run a module in the sandbox.
    Run(RunConfig),
    /// `--native`.
    Native(NativeConfig),
    /// Precompile `wasm` into `cache` (outside any sandbox).
    Precompile {
        /// Module.
        wasm: PathBuf,
        /// Cache directory.
        cache: PathBuf,
        /// Recompile even when a verified entry exists.
        force: bool,
    },
    /// `--version`.
    Version,
    /// `--help`.
    Help,
}

/// Usage text.
pub const USAGE: &str = "usage:
  bathys-sandbox [--bwrap] [--require-landlock] [--memory-mb <n>] [--wasm <file>]
                 [--cwasm <file> --cwasm-sha256 <hex>] [--plugin-dir <dir>]
                 [--selftest escape|alloc=<n>|spin=<s> --token-fd <fd> | --media]
  bathys-sandbox --native [--programs] [--fsize <bytes>] [--read <path>]... [--write <path>]...
                 [--exec <path>]... [--selftest escape --token-fd <fd>] -- <program> [<arg>...]
  bathys-sandbox --precompile --wasm <file> --cache <dir> [--force]
  bathys-sandbox --version | --help

Runs a WebAssembly module (default /app/runtime.wasm) under wasmtime with WASI preview1,
the package dir preopened read-only as /plugin, after applying no_new_privs, Landlock and a
seccomp allowlist. --media runs the module (media.wasm) once per image frame read from stdin.
--native (under bwrap only) applies the same layers with Landlock's rules from --read, --write
and --exec and the native allowlist, then executes <program> with an empty environment.
Started by bathys-hostd (bathys_sandbox::spawn, spawn_backend); not meant to be run by hand.";

fn abs(flag: &str, v: OsString) -> Result<PathBuf, String> {
    let p = PathBuf::from(v);
    if p.is_absolute() {
        Ok(p)
    } else {
        Err(format!("{flag} needs an absolute path, got {}", p.display()))
    }
}

/// Parse the arguments after the program name.
pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Mode, String> {
    let mut it = args.into_iter();
    let mut bwrap = false;
    let mut require_landlock = false;
    let mut memory_mb = crate::launch::DEFAULT_MEMORY_LIMIT_MB;
    let mut wasm: Option<PathBuf> = None;
    let mut cwasm: Option<PathBuf> = None;
    let mut cwasm_sha: Option<[u8; 32]> = None;
    let mut plugin_dir: Option<PathBuf> = None;
    let mut selftest: Option<SelftestMode> = None;
    let mut token_fd: Option<RawFd> = None;
    let mut precompile = false;
    let mut cache: Option<PathBuf> = None;
    let mut force = false;
    let mut media = false;
    let mut native = false;
    let mut programs = false;
    let mut fsize: Option<u64> = None;
    let (mut read, mut write, mut exec) = (Vec::new(), Vec::new(), Vec::new());
    let mut argv: Vec<OsString> = Vec::new();
    let mut seen: Vec<String> = Vec::new();

    while let Some(a) = it.next() {
        let a = a.into_string().map_err(|a| format!("unknown argument {a:?}"))?;
        if a == "--" {
            argv = it.by_ref().collect();
            break;
        }
        if a.starts_with("--") && !matches!(a.as_str(), "--read" | "--write" | "--exec") && seen.contains(&a) {
            return Err(format!("{a} given twice"));
        }
        seen.push(a.clone());
        let mut val = |flag: &str| it.next().ok_or_else(|| format!("{flag} needs a value"));
        match a.as_str() {
            "--version" => return Ok(Mode::Version),
            "--help" | "-h" => return Ok(Mode::Help),
            "--bwrap" => bwrap = true,
            "--require-landlock" => require_landlock = true,
            "--precompile" => precompile = true,
            "--media" => media = true,
            "--force" => force = true,
            "--native" => native = true,
            "--programs" => programs = true,
            "--fsize" => {
                let v = val("--fsize")?;
                fsize = Some(v.to_str().and_then(|s| s.parse().ok()).ok_or("--fsize needs a byte count")?);
            }
            "--read" => read.push(abs("--read", val("--read")?)?),
            "--write" => write.push(abs("--write", val("--write")?)?),
            "--exec" => exec.push(abs("--exec", val("--exec")?)?),
            "--memory-mb" => {
                let v = val("--memory-mb")?;
                memory_mb = v
                    .to_str()
                    .and_then(|s| s.parse::<u32>().ok())
                    .filter(|n| MEMORY_LIMIT_RANGE.contains(n))
                    .ok_or_else(|| format!("--memory-mb must be in {MEMORY_LIMIT_RANGE:?}"))?;
            }
            "--wasm" => wasm = Some(abs("--wasm", val("--wasm")?)?),
            "--cwasm" => cwasm = Some(abs("--cwasm", val("--cwasm")?)?),
            "--cwasm-sha256" => {
                let v = val("--cwasm-sha256")?;
                let s = v.to_str().unwrap_or("");
                let ok = s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
                let mut h = [0u8; 32];
                if !ok || hex::decode_to_slice(s, &mut h).is_err() {
                    return Err("--cwasm-sha256 needs 64 lowercase hex digits".into());
                }
                cwasm_sha = Some(h);
            }
            "--plugin-dir" => plugin_dir = Some(abs("--plugin-dir", val("--plugin-dir")?)?),
            "--selftest" => {
                let v = val("--selftest")?;
                selftest = Some(SelftestMode::parse(v.to_str().unwrap_or(""))?);
            }
            "--token-fd" => {
                let v = val("--token-fd")?;
                token_fd = Some(
                    v.to_str()
                        .and_then(|s| s.parse::<RawFd>().ok())
                        .filter(|&fd| (3..=1024).contains(&fd))
                        .ok_or("--token-fd must be an fd number 3..=1024")?,
                );
            }
            "--cache" => cache = Some(abs("--cache", val("--cache")?)?),
            other => return Err(format!("unknown argument {other:?}")),
        }
    }

    if native {
        let only = ["--native", "--programs", "--fsize", "--read", "--write", "--exec", "--selftest", "--token-fd"];
        if let Some(bad) = seen.iter().find(|a| a.starts_with("--") && !only.contains(&a.as_str())) {
            return Err(format!("{bad} cannot be used with --native"));
        }
        if !argv.first().is_some_and(|p| Path::new(p).is_absolute()) {
            return Err("--native needs `-- <program>` with an absolute path".into());
        }
        let selftest = match (selftest, token_fd) {
            (Some(SelftestMode::Escape), Some(fd)) => Some(fd),
            (None, None) => None,
            (Some(SelftestMode::Escape), None) => {
                return Err("--selftest is accepted only with a token (--token-fd)".into())
            }
            (None, Some(_)) => return Err("--token-fd is only valid with --selftest".into()),
            (Some(_), _) => return Err("--native runs only the escape selftest".into()),
        };
        return Ok(Mode::Native(NativeConfig { programs, fsize, read, write, exec, selftest, argv }));
    }
    if programs || fsize.is_some() || !(read.is_empty() && write.is_empty() && exec.is_empty() && argv.is_empty()) {
        return Err("--programs, --fsize, --read, --write, --exec and -- are only valid with --native".into());
    }
    if precompile {
        let only = ["--precompile", "--wasm", "--cache", "--force"];
        if let Some(bad) = seen.iter().find(|a| a.starts_with("--") && !only.contains(&a.as_str())) {
            return Err(format!("{bad} cannot be used with --precompile"));
        }
        return Ok(Mode::Precompile {
            wasm: wasm.ok_or("--precompile needs --wasm")?,
            cache: cache.ok_or("--precompile needs --cache")?,
            force,
        });
    }
    if cache.is_some() || force {
        return Err("--cache and --force are only valid with --precompile".into());
    }
    let cwasm = match (cwasm, cwasm_sha) {
        (Some(p), Some(h)) => Some((p, h)),
        (None, None) => None,
        _ => return Err("--cwasm and --cwasm-sha256 go together".into()),
    };
    let selftest = match (selftest, token_fd) {
        (Some(m), Some(fd)) => Some((m, fd)),
        (None, None) => None,
        (Some(_), None) => return Err("--selftest is accepted only with a token (--token-fd)".into()),
        (None, Some(_)) => return Err("--token-fd is only valid with --selftest".into()),
    };
    if media && selftest.is_some() {
        return Err("--media and --selftest are exclusive".into());
    }
    Ok(Mode::Run(RunConfig {
        bwrap,
        require_landlock,
        memory_mb,
        wasm: wasm.unwrap_or_else(|| PathBuf::from(APP_WASM)),
        cwasm,
        plugin_dir: plugin_dir.unwrap_or_else(|| PathBuf::from(PLUGIN_MOUNT)),
        selftest,
        media,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(a: &[&str]) -> Result<Mode, String> {
        parse(a.iter().map(OsString::from))
    }

    #[test]
    fn defaults() {
        let Mode::Run(c) = p(&[]).unwrap() else { panic!() };
        assert_eq!(c.wasm, PathBuf::from("/app/runtime.wasm"));
        assert_eq!(c.plugin_dir, PathBuf::from("/plugin"));
        assert_eq!(c.memory_mb, 64);
        assert!(!c.bwrap && !c.require_landlock && c.cwasm.is_none() && c.selftest.is_none());
    }

    #[test]
    fn full_launch() {
        let h = "0f".repeat(32);
        let Mode::Run(c) = p(&[
            "--bwrap",
            "--require-landlock",
            "--memory-mb",
            "192",
            "--wasm",
            "/app/runtime.wasm",
            "--cwasm",
            "/app/runtime.cwasm",
            "--cwasm-sha256",
            &h,
            "--plugin-dir",
            "/plugin",
        ])
        .unwrap() else {
            panic!()
        };
        assert!(c.bwrap && c.require_landlock);
        assert_eq!(c.memory_mb, 192);
        assert_eq!(c.cwasm.as_ref().unwrap().1, [0x0f; 32]);
        assert_eq!(c.read_only_paths(), [PathBuf::from("/app"), PathBuf::from("/plugin")]);
    }

    #[test]
    fn nobwrap_read_only_paths_are_the_files() {
        let Mode::Run(c) = p(&["--wasm", "/x/r.wasm", "--plugin-dir", "/pkg"]).unwrap() else { panic!() };
        assert_eq!(c.read_only_paths(), [PathBuf::from("/x/r.wasm"), PathBuf::from("/pkg")]);
    }

    #[test]
    fn selftest_needs_a_token_fd() {
        assert!(p(&["--selftest", "escape"]).unwrap_err().contains("only with a token"));
        assert!(p(&["--token-fd", "3"]).unwrap_err().contains("only valid with --selftest"));
        assert!(p(&["--selftest", "escape", "--token-fd", "2"]).is_err());
        let Mode::Run(c) = p(&["--selftest", "alloc=128", "--token-fd", "3"]).unwrap() else { panic!() };
        assert_eq!(c.selftest, Some((SelftestMode::Alloc(128), 3)));
        assert!(p(&["--selftest", "spin=0", "--token-fd", "3"]).is_err());
        assert!(p(&["--selftest", "rm -rf", "--token-fd", "3"]).is_err());
        assert_eq!(SelftestMode::parse("spin=5").unwrap().arg(), "spin=5");
    }

    #[test]
    fn rejects_bad_input() {
        assert!(p(&["--memory-mb", "8"]).is_err());
        assert!(p(&["--memory-mb", "x"]).is_err());
        assert!(p(&["--wasm", "rel.wasm"]).is_err());
        assert!(p(&["--cwasm", "/a.cwasm"]).unwrap_err().contains("go together"));
        assert!(p(&["--cwasm-sha256", &"AB".repeat(32)]).is_err());
        assert!(p(&["--frobnicate"]).is_err());
        assert!(p(&["--bwrap", "--bwrap"]).unwrap_err().contains("twice"));
        assert!(p(&["--media", "--selftest", "escape", "--token-fd", "3"]).unwrap_err().contains("exclusive"));
        let Mode::Run(c) = p(&["--media"]).unwrap() else { panic!() };
        assert!(c.media);
        assert!(p(&["--cache", "/c"]).is_err());
        assert!(p(&["--wasm"]).unwrap_err().contains("needs a value"));
    }

    #[test]
    fn native_mode() {
        let Mode::Native(c) = p(&[
            "--native",
            "--programs",
            "--fsize",
            "52428800",
            "--read",
            "/app",
            "--read",
            "/dev",
            "--write",
            "/tmp",
            "--exec",
            "/usr/bin/python3.12",
            "--",
            "/usr/bin/python3.12",
            "-I",
            "--read",
        ])
        .unwrap() else {
            panic!()
        };
        assert!(c.programs && c.selftest.is_none());
        assert_eq!(c.fsize, Some(50 << 20));
        assert_eq!(c.read, [PathBuf::from("/app"), PathBuf::from("/dev")]);
        assert_eq!((c.write.len(), c.exec.len()), (1, 1));
        assert_eq!(
            c.argv,
            ["/usr/bin/python3.12", "-I", "--read"].map(OsString::from),
            "everything after -- is the program's"
        );
        let Mode::Native(c) =
            p(&["--native", "--selftest", "escape", "--token-fd", "5", "--", "/usr/bin/python3"]).unwrap()
        else {
            panic!()
        };
        assert_eq!(c.selftest, Some(5));
        assert!(p(&["--native"]).unwrap_err().contains("absolute path"));
        assert!(p(&["--native", "--", "python3"]).unwrap_err().contains("absolute path"));
        assert!(p(&["--native", "--wasm", "/r.wasm", "--", "/p"]).unwrap_err().contains("--wasm cannot"));
        assert!(p(&["--native", "--bwrap", "--", "/p"]).unwrap_err().contains("--bwrap cannot"));
        assert!(p(&["--native", "--selftest", "alloc=1", "--token-fd", "3", "--", "/p"])
            .unwrap_err()
            .contains("escape"));
        assert!(p(&["--native", "--selftest", "escape", "--", "/p"]).unwrap_err().contains("token"));
        assert!(p(&["--native", "--fsize", "-1", "--", "/p"]).is_err());
        assert!(p(&["--native", "--read", "rel", "--", "/p"]).is_err());
        assert!(p(&["--read", "/app"]).unwrap_err().contains("only valid with --native"));
        assert!(p(&["--", "/p"]).unwrap_err().contains("only valid with --native"));
        assert!(p(&["--native", "--programs", "--programs", "--", "/p"]).unwrap_err().contains("twice"));
    }

    #[test]
    fn precompile_mode() {
        assert_eq!(
            p(&["--precompile", "--wasm", "/r.wasm", "--cache", "/c", "--force"]).unwrap(),
            Mode::Precompile { wasm: "/r.wasm".into(), cache: "/c".into(), force: true }
        );
        assert!(p(&["--precompile", "--wasm", "/r.wasm"]).is_err());
        assert!(p(&["--precompile", "--wasm", "/r.wasm", "--cache", "/c", "--bwrap"]).is_err());
        assert_eq!(p(&["--version"]).unwrap(), Mode::Version);
    }
}
