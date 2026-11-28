// SPDX-License-Identifier: GPL-2.0-or-later
//! Throughput and memory of the media worker in the real sandbox. Prints a table (run with
//! `--nocapture`); asserts only what the spec requires: every image is answered, the worker's
//! peak RSS stays under its `MemoryMax` (192 MiB + 64M = 256 MiB), and typical images finish well
//! inside the 2 s budget.
//!
//! Numbers depend on the exec build: the default debug exec has an unoptimised wasmtime runtime;
//! set `BATHYS_SANDBOX_EXEC` to the release (musl) build for shipping numbers.

mod common;
mod sandbox;

use std::time::{Duration, Instant};

use bathys_media::client::MediaWorker;
use bathys_media::codec::{encode, Layout, Pixels};
use bathys_media::frame::Request;
use common::*;
use sandbox::*;

/// `MemoryMax` of the media worker's scope (§5.1).
const MEMORY_MAX_KIB: u64 = 256 * 1024;

fn rgba(p: &Pixels) -> Pixels {
    let mut data = Vec::with_capacity(p.data.len() / 3 * 4);
    for (i, px) in p.data.chunks_exact(3).enumerate() {
        data.extend_from_slice(px);
        data.push(if i % 7 == 0 { 128 } else { 255 });
    }
    Pixels::from_vec(p.width, p.height, Layout::Rgba, data).unwrap()
}

/// Screenshot-like RGBA: flat panels, gradients and a translucent overlay (compresses well).
fn ui(w: u32, h: u32) -> Pixels {
    let mut data = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let panel = ((x / 256) + (y / 192)) % 3;
            let (r, g, b) = match panel {
                0 => (30, 34, 40),
                1 => ((x / 16) as u8, (y / 16) as u8, 120),
                _ => (200, 200, 210),
            };
            let a = if (x / 64 + y / 64) % 5 == 0 { 160 } else { 255 };
            data.extend_from_slice(&[r, g, b, a]);
        }
    }
    Pixels::from_vec(w, h, Layout::Rgba, data).unwrap()
}

struct Case {
    name: &'static str,
    input: Vec<u8>,
    iterations: usize,
}

fn cases() -> Vec<Case> {
    let p360 = photo(640, 360);
    let p1080 = photo(1920, 1080);
    let p2160 = photo(3840, 2160);
    let p4096 = photo(4096, 4096);
    vec![
        Case { name: "JPEG 640x360", input: jpeg(&p360, 85, false), iterations: 20 },
        Case { name: "JPEG 1920x1080", input: jpeg(&p1080, 85, false), iterations: 8 },
        Case { name: "JPEG 1920x1080 progressive", input: jpeg(&p1080, 85, true), iterations: 8 },
        Case { name: "WebP 1920x1080 lossy", input: encode::webp(&p1080, usize::MAX).unwrap(), iterations: 8 },
        Case { name: "PNG 1920x1080 RGBA", input: encode::png(&rgba(&p1080), usize::MAX).unwrap(), iterations: 5 },
        Case { name: "AVIF 1920x1080", input: fixture("avif_1080p.avif"), iterations: 5 },
        Case { name: "JPEG 3840x2160", input: jpeg(&p2160, 85, false), iterations: 3 },
        Case { name: "JPEG 4096x4096 progressive", input: jpeg(&p4096, 85, true), iterations: 2 },
        Case {
            name: "PNG 4096x4096 RGBA (UI-like)",
            input: encode::png(&ui(4096, 4096), 10 << 20).unwrap(),
            iterations: 2,
        },
    ]
}

#[test]
fn throughput_and_memory_per_image_class() {
    let exec_kind =
        if std::env::var_os("BATHYS_SANDBOX_EXEC").is_some() { "BATHYS_SANDBOX_EXEC" } else { "debug exec" };
    for mode in modes() {
        eprintln!("\n{mode:?} isolation, {exec_kind}: {}", exec().display());
        eprintln!(
            "{:<28} {:>9} {:>8} {:>10} {:>10} {:>8} {:>10} {:>9}",
            "input", "in KiB", "out", "first ms", "median ms", "img/s", "peak RSS", "MiB/s in"
        );
        for c in cases() {
            // A fresh worker per class, so VmHWM is this class's peak.
            let (w, _dir) = worker_with(mode, |cfg| cfg.request_timeout = Duration::from_secs(60));
            let t = Instant::now();
            let first = w.request(&c.input, Request::Auto);
            let first_ms = t.elapsed().as_secs_f64() * 1000.0;
            let out = match first {
                Ok(o) => o,
                // Only the largest classes may miss the 2 s budget (the placeholder is drawn).
                Err(e) if c.name.contains("4096") => {
                    eprintln!(
                        "{:<28} {:>9} {:>8} {:>10.0}  over the 2 s budget: {e}",
                        c.name,
                        c.input.len() / 1024,
                        "-",
                        first_ms
                    );
                    continue;
                }
                Err(e) => panic!("{mode:?} {}: {e}", c.name),
            };
            let mut times = Vec::new();
            for _ in 0..c.iterations {
                let t = Instant::now();
                let o = w.request(&c.input, Request::Auto).unwrap();
                times.push(t.elapsed());
                assert_eq!(o.bytes, out.bytes, "deterministic");
            }
            times.sort();
            let median = times[times.len() / 2];
            let (_, _, hwm) = exec_memory(w.status().pid.unwrap()).expect("exec memory");
            eprintln!(
                "{:<28} {:>9} {:>8} {:>10.0} {:>10.1} {:>8.1} {:>7} MiB {:>9.1}",
                c.name,
                c.input.len() / 1024,
                format!("{:?}{}", out.format, if out.width < 4096 && c.name.contains("4096") { "/2" } else { "" }),
                first_ms,
                median.as_secs_f64() * 1000.0,
                1.0 / median.as_secs_f64(),
                hwm / 1024,
                c.input.len() as f64 / (1 << 20) as f64 / median.as_secs_f64(),
            );
            assert!(hwm < MEMORY_MAX_KIB, "{mode:?} {}: peak RSS {hwm} KiB is over MemoryMax", c.name);
            if c.name.contains("1080") || c.name.contains("360") {
                assert!(median < Duration::from_millis(1500), "{}: {median:?} is too close to the 2 s budget", c.name);
            }
            drop(w);
        }
    }
}

#[test]
fn cold_start_with_and_without_the_precompile_cache() {
    let mode = modes()[0];
    let input = fixture("jpeg_baseline.jpg");
    let time = |w: &MediaWorker| {
        let t = Instant::now();
        w.request(&input, Request::Auto).unwrap();
        t.elapsed()
    };
    // Fill the cache first (hostd precompiles once at its start, outside the sandbox).
    let t = Instant::now();
    bathys_sandbox::precompile(&exec(), &media_wasm(), &cache_dir()).expect("precompile");
    let precompile = t.elapsed();
    let (cached, _d1) = worker(mode);
    let cold_cached = time(&cached);
    let warm = time(&cached);
    let (uncached, _d2) = worker_with(mode, |c| c.cache_dir = None);
    let cold_uncached = time(&uncached);
    assert_eq!(uncached.status().precompiled, Some(false));
    eprintln!(
        "{mode:?}: precompile (cached after the first run) {precompile:?}; first image with the precompiled module \
         {cold_cached:?}, without (compiled in the sandbox) {cold_uncached:?}; warm {warm:?}"
    );
    assert!(cold_cached < cold_uncached, "the cache helps");
}

#[test]
fn fixed_cost_per_image() {
    // A fresh wasm instance per image (§5.1) must stay cheap: time a 1x1 PNG and a refused
    // junk frame, which do almost no decoding work.
    let mode = modes()[0];
    let (w, _dir) = worker(mode);
    let tiny = png_file(1, 1, 8, 0, &[], &zlib_stored(&[0, 7]));
    w.request(&tiny, Request::Png).unwrap();
    let n = 50;
    let t = Instant::now();
    for _ in 0..n {
        w.request(&tiny, Request::Png).unwrap();
    }
    let per_image = t.elapsed() / n;
    let t = Instant::now();
    for _ in 0..n {
        assert_eq!(w.request(b"not an image", Request::Png), Err(bathys_media::client::MediaError::Refused));
    }
    let per_refusal = t.elapsed() / n;
    eprintln!("{mode:?}: fresh instance + 1x1 PNG {per_image:?}; refused junk {per_refusal:?}");
}
