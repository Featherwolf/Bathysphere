// SPDX-License-Identifier: GPL-2.0-or-later
//! Media worker mode (`--media`, SPEC §5.1 "Media framing").
//!
//! hostd writes frames to the worker's stdin: a u8 request (0 = PNG if alpha else WebP, 1 = PNG),
//! a u32 LE length, then that many bytes (one image, at most 10 MiB). For each frame this mode
//! creates a fresh Store and instance of the (precompiled) media.wasm, gives it the whole frame
//! as its stdin and collects its stdout, so no state survives between images. media.wasm writes
//! one result: u8 status (0 ok, 1 refused, 2 error), u8 format (0 PNG, 1 WebP), u16 LE width,
//! u16 LE height, u32 LE length, then the encoded bytes (at most 6 MiB; halving and re-encoding
//! oversized output is media.wasm's job). The result is checked and copied to the real stdout.
//!
//! Each image gets at most [`crate::RUNAWAY_LIMIT`] (2 s) of CPU time on the wasm thread, and at
//! most [`crate::RUNAWAY_WALL_LIMIT`] (10 s) of wall time, counted from the end of its frame on
//! the real stdin (the in-memory stdin of the instance does not reset it); a worker held back by
//! its scope's `CPUQuota` is not stopped for time it was not running. A trap,
//! a timeout, a non-zero exit, an output over 6 MiB or a malformed result is answered with status
//! 2 (the renderer draws the placeholder) and a `BATHYS-ERROR media …` stderr line; the worker then
//! takes the next frame. A frame over 10 MiB, an unknown request byte or input ending inside a
//! frame ends the worker (exit 73).

use std::sync::Arc;

use wasmtime::{Engine, Linker, Module};
use wasmtime_wasi::p2::pipe::{MemoryInputPipe, MemoryOutputPipe};
use wasmtime_wasi::{I32Exit, WasiCtxBuilder};

use super::args::RunConfig;
use super::wasm::{self, Activity, HostState, LoadError};
use crate::report::{EXIT_INTERNAL, EXIT_LOAD};

/// Largest image in a frame.
pub const MAX_FRAME_BYTES: usize = 10 << 20;
/// Largest encoded image in a result.
pub const MAX_OUTPUT_BYTES: usize = 6 << 20;
/// Frame header: u8 request + u32 length.
pub const FRAME_HEADER: usize = 5;
/// Result header: status, format, width, height, length.
pub const RESULT_HEADER: usize = 10;
/// Largest image side media.wasm may return.
pub const MAX_SIDE: u16 = 4096;

/// The error result (status 2).
pub const ERROR_RESULT: [u8; RESULT_HEADER] = [2, 0, 0, 0, 0, 0, 0, 0, 0, 0];

/// Parse a frame header: `(request, length)`.
pub fn parse_frame_header(h: &[u8; FRAME_HEADER]) -> Result<(u8, usize), String> {
    let request = h[0];
    if request > 1 {
        return Err(format!("unknown request byte {request}"));
    }
    let len = u32::from_le_bytes([h[1], h[2], h[3], h[4]]) as usize;
    if len > MAX_FRAME_BYTES {
        return Err(format!("frame of {len} bytes is over the 10 MiB limit"));
    }
    Ok((request, len))
}

/// Check a result media.wasm wrote.
pub fn check_result(out: &[u8]) -> Result<(), String> {
    if out.len() < RESULT_HEADER {
        return Err(format!("result of {} bytes is shorter than its header", out.len()));
    }
    let (status, format) = (out[0], out[1]);
    let w = u16::from_le_bytes([out[2], out[3]]);
    let h = u16::from_le_bytes([out[4], out[5]]);
    let n = u32::from_le_bytes([out[6], out[7], out[8], out[9]]) as usize;
    if status > 2 || format > 1 {
        return Err(format!("bad status {status} or format {format}"));
    }
    if n > MAX_OUTPUT_BYTES {
        return Err(format!("encoded image of {n} bytes is over the 6 MiB limit"));
    }
    if out.len() != RESULT_HEADER + n {
        return Err(format!("result length {} does not match its header ({n} + {RESULT_HEADER})", out.len()));
    }
    if status == 0 && (w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE || n == 0) {
        return Err(format!("ok result with size {w}x{h} and {n} bytes"));
    }
    Ok(())
}

/// Read exactly `buf.len()` bytes from fd 0. `Ok(false)` = end of input before the first byte.
fn read_exact(buf: &mut [u8]) -> Result<bool, String> {
    let mut off = 0;
    while off < buf.len() {
        match crate::sys::read_once(0, &mut buf[off..]) {
            Ok(0) if off == 0 => return Ok(false),
            Ok(0) => return Err(format!("input ended inside a frame ({off} of {} bytes)", buf.len())),
            Ok(n) => off += n,
            Err(e) => return Err(format!("stdin: {e}")),
        }
    }
    Ok(true)
}

/// Run media mode. Returns the process exit code.
pub fn run(cfg: &RunConfig) -> i32 {
    let engine = match Engine::new(&wasm::engine_config()) {
        Ok(e) => e,
        Err(e) => return wasm::report_error("internal", &format!("engine: {e:#}"), EXIT_INTERNAL),
    };
    let module = match &cfg.cwasm {
        Some((p, h)) => wasm::load_cwasm(&engine, p, h),
        None => wasm::load_wasm(&engine, &cfg.wasm),
    };
    let module = match module {
        Ok(m) => m,
        Err(LoadError(m)) => return wasm::report_error("load", &m, EXIT_LOAD),
    };
    let memory_mb = cfg.memory_mb;
    wasm::on_wasm_thread(move || frames(engine, module, memory_mb))
}

fn frames(engine: Engine, module: Module, memory_mb: u32) -> i32 {
    let rt = match tokio::runtime::Builder::new_current_thread().build() {
        Ok(rt) => rt,
        Err(e) => return wasm::report_error("internal", &format!("tokio: {e}"), EXIT_INTERNAL),
    };
    let _guard = rt.enter();
    let mut linker: Linker<HostState> = Linker::new(&engine);
    if let Err(e) =
        wasmtime_wasi::p1::add_to_linker_sync(&mut linker, |s: &mut HostState| s.wasi.as_mut().expect("wasi context"))
    {
        return wasm::report_error("internal", &format!("linker: {e:#}"), EXIT_INTERNAL);
    }
    let activity = Activity::new();
    let watchdog = activity.watchdog(engine.clone());
    let code = loop {
        activity.enter_wait();
        let mut header = [0u8; FRAME_HEADER];
        match read_exact(&mut header) {
            Ok(true) => {}
            Ok(false) => break 0,
            Err(e) => break wasm::report_error("media", &e, EXIT_INTERNAL),
        }
        let (_, len) = match parse_frame_header(&header) {
            Ok(v) => v,
            Err(e) => break wasm::report_error("media", &e, EXIT_INTERNAL),
        };
        let mut frame = vec![0u8; FRAME_HEADER + len];
        frame[..FRAME_HEADER].copy_from_slice(&header);
        match read_exact(&mut frame[FRAME_HEADER..]) {
            Ok(true) => {}
            Ok(false) if len == 0 => {}
            Ok(false) => break wasm::report_error("media", "input ended inside a frame", EXIT_INTERNAL),
            Err(e) => break wasm::report_error("media", &e, EXIT_INTERNAL),
        }
        // The image's 2 s of CPU time (10 s wall) start now.
        activity.leave_wait();
        let out = match one_image(&engine, &linker, &module, memory_mb, &activity, frame) {
            Ok(out) => out,
            Err(e) => {
                let _ = crate::sys::write_all(
                    2,
                    format!("{}media {}\n", crate::report::ERROR_PREFIX, wasm::one_line(&e)).as_bytes(),
                );
                ERROR_RESULT.to_vec()
            }
        };
        if let Err(e) = crate::sys::write_all(1, &out) {
            break if e.kind() == std::io::ErrorKind::BrokenPipe {
                0
            } else {
                wasm::report_error("media", &format!("stdout: {e}"), EXIT_INTERNAL)
            };
        }
    };
    activity.finish();
    let _ = watchdog.join();
    code
}

/// Decode and re-encode one image in a fresh instance. Returns the checked result bytes.
fn one_image(
    engine: &Engine,
    linker: &Linker<HostState>,
    module: &Module,
    memory_mb: u32,
    activity: &Arc<Activity>,
    frame: Vec<u8>,
) -> Result<Vec<u8>, String> {
    let stdout = MemoryOutputPipe::new(RESULT_HEADER + MAX_OUTPUT_BYTES);
    let stderr = MemoryOutputPipe::new(4096);
    let mut b = WasiCtxBuilder::new();
    b.allow_blocking_current_thread(true)
        .stdin(MemoryInputPipe::new(frame))
        .stdout(stdout.clone())
        .stderr(stderr.clone())
        .args(&["bathys-media"])
        .allow_tcp(false)
        .allow_udp(false)
        .allow_ip_name_lookup(false);
    let mut store = wasm::new_store(engine, memory_mb, Some(b.build_p1()), activity);
    let diag = |s: &MemoryOutputPipe| {
        let c = s.contents();
        let first = String::from_utf8_lossy(&c).lines().next().unwrap_or("").to_owned();
        if first.is_empty() {
            String::new()
        } else {
            format!(" (stderr: {first})")
        }
    };
    let result = linker
        .instantiate(&mut store, module)
        .and_then(|i| i.get_typed_func::<(), ()>(&mut store, "_start"))
        .and_then(|start| start.call(&mut store, ()));
    match result {
        Ok(()) => {}
        Err(e) => match e.downcast_ref::<I32Exit>() {
            Some(I32Exit(0)) => {}
            Some(I32Exit(n)) => return Err(format!("media.wasm exited with {n}{}", diag(&stderr))),
            None => {
                let (kind, msg) = wasm::classify(&e);
                return Err(format!("{kind}: {msg}{}", diag(&stderr)));
            }
        },
    }
    drop(store);
    let out = stdout.contents().to_vec();
    check_result(&out).map_err(|e| format!("{e}{}", diag(&stderr)))?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_headers() {
        assert_eq!(parse_frame_header(&[0, 3, 0, 0, 0]).unwrap(), (0, 3));
        assert_eq!(parse_frame_header(&[1, 0, 0, 0xa0, 0]).unwrap(), (1, 10 << 20));
        assert!(parse_frame_header(&[1, 1, 0, 0xa0, 0]).unwrap_err().contains("10 MiB"));
        assert!(parse_frame_header(&[2, 0, 0, 0, 0]).unwrap_err().contains("request"));
    }

    #[test]
    fn results() {
        let ok = |w: u16, h: u16, body: &[u8]| {
            let mut v = vec![0, 1];
            v.extend_from_slice(&w.to_le_bytes());
            v.extend_from_slice(&h.to_le_bytes());
            v.extend_from_slice(&(body.len() as u32).to_le_bytes());
            v.extend_from_slice(body);
            v
        };
        check_result(&ok(2, 3, b"abc")).unwrap();
        check_result(&ERROR_RESULT).unwrap();
        check_result(&[1, 0, 0, 0, 0, 0, 0, 0, 0, 0]).unwrap();
        assert!(check_result(&ok(0, 3, b"abc")).is_err(), "ok needs a size");
        assert!(check_result(&ok(5000, 3, b"abc")).is_err());
        assert!(check_result(&ok(2, 3, b"")).is_err());
        let mut short = ok(2, 3, b"abc");
        short.pop();
        assert!(check_result(&short).unwrap_err().contains("does not match"));
        assert!(check_result(&[3, 0, 0, 0, 0, 0, 0, 0, 0, 0]).is_err());
        assert!(check_result(&[0, 0]).is_err());
        let mut big = vec![0, 0, 1, 0, 1, 0];
        big.extend_from_slice(&((MAX_OUTPUT_BYTES + 1) as u32).to_le_bytes());
        assert!(check_result(&big).unwrap_err().contains("6 MiB"));
    }
}
