// SPDX-License-Identifier: GPL-2.0-or-later
//! The `bathys-sandbox` binary (feature `exec`). See SPEC §5.1 and the crate README.
//!
//! Order of a sandboxed run: parse arguments → close inherited fds, clear the environment, die
//! with the parent → read the selftest token if any → check the bwrap user namespace →
//! no_new_privs, Landlock, seccomp → `BATHYS-ISOLATION` line → load the module (verified `.cwasm`
//! or compile) → run `_start` under the store limits and the watchdog → exit with the module's
//! code, or 70 with `BATHYS-TRAP` after a trap. `--native` (a Python backend, §5.1): the same up to
//! the isolation line, with native mode's Landlock rules and allowlist, then `execve` the program
//! with an empty environment (72 with `BATHYS-ERROR load` if that fails).

pub mod args;
pub mod isolate;
pub mod media;
pub mod precompile;
pub mod seccomp;
pub mod selftest;
pub mod wasm;

use std::ffi::{CString, OsString};
use std::os::unix::ffi::OsStrExt;

use crate::report::{IsolationLine, EXIT_ISOLATION, EXIT_LOAD, EXIT_USAGE, ISOLATION_FAILED_PREFIX};
use args::{Mode, NativeConfig, RunConfig, SelftestMode};

/// The wasmtime version this binary was built with.
pub const WASMTIME_VERSION: &str = env!("BATHYS_WASMTIME_VERSION");

/// Entry point of the binary.
pub fn main() -> ! {
    let code = run(std::env::args_os().skip(1));
    std::process::exit(code)
}

/// Run with `args` (without the program name); returns the exit code.
pub fn run(args: impl IntoIterator<Item = OsString>) -> i32 {
    match args::parse(args) {
        Err(e) => wasm::report_error("usage", &format!("{e} (see --help)"), EXIT_USAGE),
        Ok(Mode::Version) => {
            let audit = if seccomp::AUDIT { ", seccomp audit build: violations are logged, not killed" } else { "" };
            println!("bathys-sandbox {} (wasmtime {WASMTIME_VERSION}{audit})", env!("CARGO_PKG_VERSION"));
            0
        }
        Ok(Mode::Help) => {
            println!("{}", args::USAGE);
            0
        }
        Ok(Mode::Precompile { wasm, cache, force }) => precompile::run(&wasm, &cache, force),
        Ok(Mode::Run(cfg)) => run_sandboxed(&cfg),
        Ok(Mode::Native(cfg)) => run_native(&cfg),
    }
}

/// The first stderr line of an isolated exec (and the audit build's warning).
fn announce(line: &IsolationLine) {
    let _ = crate::sys::write_all(2, format!("{}\n", line.to_line()).as_bytes());
    if seccomp::AUDIT {
        let _ =
            crate::sys::write_all(2, b"BATHYS-ERROR audit seccomp audit build: violations are logged, not killed\n");
    }
}

fn run_native(cfg: &NativeConfig) -> i32 {
    let payload = match cfg.selftest {
        Some(fd) => match selftest::read_token(fd) {
            Ok(p) => Some(p),
            Err(e) => return selftest::token_error(&e),
        },
        None => None,
    };
    let inherited = if payload.is_some() { isolate::open_fds_above_2() } else { Vec::new() };
    isolate::hygiene();
    if !isolate::in_new_userns() {
        return isolation_failed("--native runs only under bwrap, and this process is not in a new user namespace");
    }
    if let Some(p) = &payload {
        return selftest::escape_native(cfg, p, &inherited);
    }
    match isolate::apply_native(cfg) {
        Ok(line) => announce(&line),
        Err(e) => return isolation_failed(&e),
    }
    let argv: Vec<CString> = cfg.argv.iter().map(|a| CString::new(a.as_bytes()).expect("argv has no NUL")).collect();
    let mut ptrs: Vec<*const libc::c_char> = argv.iter().map(|a| a.as_ptr()).collect();
    ptrs.push(std::ptr::null());
    let env: [*const libc::c_char; 1] = [std::ptr::null()];
    // SAFETY: NUL-terminated argv and an empty environment; execve returns only on failure.
    unsafe { libc::execve(ptrs[0], ptrs.as_ptr(), env.as_ptr()) };
    let e = std::io::Error::last_os_error();
    wasm::report_error("load", &format!("execve {}: {e}", cfg.argv[0].to_string_lossy()), EXIT_LOAD)
}

/// Report that isolation could not be applied (first stderr line) and return exit 71.
pub fn isolation_failed(why: &str) -> i32 {
    let line = format!("{ISOLATION_FAILED_PREFIX}{}\n", wasm::one_line(why));
    let _ = crate::sys::write_all(2, line.as_bytes());
    EXIT_ISOLATION
}

fn run_sandboxed(cfg: &RunConfig) -> i32 {
    // §5.1 order: read the selftest token, then close_range(3, ~0U, 0), then isolation.
    let payload = match cfg.selftest {
        Some((_, fd)) => match selftest::read_token(fd) {
            Ok(p) => Some(p),
            Err(e) => return selftest::token_error(&e),
        },
        None => None,
    };
    let inherited = if payload.is_some() { isolate::open_fds_above_2() } else { Vec::new() };
    isolate::hygiene();
    if cfg.bwrap && !isolate::in_new_userns() {
        return isolation_failed("--bwrap given but the process is not in a new user namespace");
    }
    if let (Some((SelftestMode::Escape, _)), Some(p)) = (cfg.selftest, &payload) {
        return selftest::escape(cfg, p, &inherited);
    }
    match isolate::apply(&cfg.read_only_paths(), cfg.require_landlock, cfg.bwrap) {
        Ok(line) => announce(&line),
        Err(e) => return isolation_failed(&e),
    }
    match (cfg.selftest, &payload) {
        (Some((SelftestMode::Alloc(mb), _)), Some(p)) => selftest::alloc(cfg, p, mb),
        (Some((SelftestMode::Spin(s), _)), Some(p)) => selftest::spin(cfg, p, s),
        _ if cfg.media => media::run(cfg),
        _ => wasm::run_runtime(cfg),
    }
}
