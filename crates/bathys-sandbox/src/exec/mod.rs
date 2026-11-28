// SPDX-License-Identifier: GPL-2.0-or-later
//! The `bathys-sandbox` binary (feature `exec`). See SPEC §5.1 and the crate README.
//!
//! Order of a sandboxed run: parse arguments → close inherited fds, clear the environment, die
//! with the parent → read the selftest token if any → check the bwrap user namespace →
//! no_new_privs, Landlock, seccomp → `BATHYS-ISOLATION` line → load the module (verified `.cwasm`
//! or compile) → run `_start` under the store limits and the watchdog → exit with the module's
//! code, or 70 with `BATHYS-TRAP` after a trap.

pub mod args;
pub mod isolate;
pub mod media;
pub mod precompile;
pub mod seccomp;
pub mod selftest;
pub mod wasm;

use std::ffi::OsString;

use crate::report::{EXIT_ISOLATION, EXIT_USAGE, ISOLATION_FAILED_PREFIX};
use args::{Mode, RunConfig, SelftestMode};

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
    }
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
        Ok(line) => {
            let _ = crate::sys::write_all(2, format!("{}\n", line.to_line()).as_bytes());
            if seccomp::AUDIT {
                let _ = crate::sys::write_all(
                    2,
                    b"BATHYS-ERROR audit seccomp audit build: violations are logged, not killed\n",
                );
            }
        }
        Err(e) => return isolation_failed(&e),
    }
    match (cfg.selftest, &payload) {
        (Some((SelftestMode::Alloc(mb), _)), Some(p)) => selftest::alloc(cfg, p, mb),
        (Some((SelftestMode::Spin(s), _)), Some(p)) => selftest::spin(cfg, p, s),
        _ if cfg.media => media::run(cfg),
        _ => wasm::run_runtime(cfg),
    }
}
