// SPDX-License-Identifier: GPL-2.0-or-later
//! media.wasm in the real sandbox (bwrap and NoBwrap, Landlock, seccomp), driven through the
//! host client hostd uses: every fixture gives exactly the native pipeline's bytes, bombs are
//! refused, fuzzed images never take the worker down, and the client survives timeouts,
//! crashes, malformed results and idle stops.

mod common;
mod sandbox;

use std::time::{Duration, Instant};

use bathys_media::client::{check_output, MediaError, MediaWorker};
use bathys_media::codec;
use bathys_media::frame::{Format, Request, ResultHeader, Status, MAX_INPUT_BYTES};
use common::*;
use sandbox::*;

/// The native pipeline's result for comparison.
fn native(request: Request, input: &[u8]) -> Result<(Format, u32, u32, Vec<u8>), String> {
    codec::process(request, input.to_vec()).map(|e| (e.format, e.width, e.height, e.bytes)).map_err(|f| f.to_string())
}

/// Does the fixture go through a colour transform?
fn converts_colour(name: &str) -> bool {
    matches!(codec::decode(fixture(name)).unwrap().1.color, bathys_media::codec::color::Applied::Converted(_))
}

#[test]
fn every_fixture_matches_the_native_pipeline_in_the_sandbox() {
    for mode in modes() {
        let (w, _dir) = worker(mode);
        let t = Instant::now();
        let mut n = 0;
        for x in VALID {
            for request in [Request::Auto, Request::Png] {
                let input = fixture(x.name);
                let got = w.request(&input, request).unwrap_or_else(|e| panic!("{mode:?} {}: {e}", x.name));
                let (format, width, height, bytes) = native(request, &input).unwrap();
                assert_eq!(
                    (got.format, u32::from(got.width), u32::from(got.height)),
                    (format, width, height),
                    "{}",
                    x.name
                );
                if converts_colour(x.name) {
                    // qcms uses SSE/AVX natively and scalar code in wasm: allow rounding.
                    let (a, b) = (redecode(&got.bytes), redecode(&bytes));
                    assert!(a.data.iter().zip(&b.data).all(|(p, q)| p.abs_diff(*q) <= 2), "{mode:?} {}", x.name);
                } else {
                    assert!(got.bytes == bytes, "{mode:?} {}: sandbox output differs from the native pipeline", x.name);
                }
                check_structure(got.format, &got.bytes);
                n += 1;
            }
        }
        for name in IMPOSTORS {
            assert_eq!(w.request(&fixture(name), Request::Auto), Err(MediaError::Refused), "{name}");
        }
        assert!(matches!(w.request(&fixture("impostor_png_jpeg.png"), Request::Auto), Err(MediaError::Failed(None))));
        let s = w.status();
        assert_eq!((s.starts, s.crashes, s.served), (1, 0, n), "{mode:?}: one worker served everything: {s:?}");
        let iso = s.isolation.unwrap();
        assert!(
            iso.seccomp && iso.landlock_abi.is_some() && iso.bwrap == (mode == bathys_sandbox::Isolation::Full),
            "{iso:?}"
        );
        assert_eq!(s.precompiled, Some(true));
        eprintln!("{mode:?}: {n} images in {:?} ({:?} each)", t.elapsed(), t.elapsed() / n as u32);
    }
}

#[test]
fn bombs_are_refused_in_the_sandbox() {
    for mode in modes() {
        let (w, _dir) = worker(mode);
        for (name, input) in [
            ("png 100000x100000", png_bomb_huge()),
            ("jpeg 60000x60000", jpeg_with_size(60000, 60000)),
            ("gif 65535x65535", gif_with_size(65535, 65535)),
            ("webp 10000x10000", webp_with_size(10000, 10000)),
            ("avif ispe 20000x20000", avif_with_ispe(20000, 20000)),
        ] {
            assert_eq!(w.request(&input, Request::Auto), Err(MediaError::Refused), "{mode:?} {name}");
        }
        // A 320 KiB PNG that inflates to 64 MiB is allowed (4096x4096) and fits the 192 MiB cap
        // and the 2 s budget.
        let t = Instant::now();
        let out = w.request(&png_bomb_4096(), Request::Auto).expect("4096x4096 zero PNG");
        assert_eq!((out.format, out.width, out.height), (Format::Png, 4096, 4096));
        eprintln!("{mode:?}: 4096x4096 inflate bomb re-encoded in {:?}", t.elapsed());
        match w.request(&png_iccp_bomb(), Request::Auto) {
            Ok(o) => assert_eq!((o.width, o.height), (1, 1)),
            Err(e) => assert_eq!(e, MediaError::Refused),
        }
        // Over 10 MiB never reaches the worker (a frame over 10 MiB would end it).
        let big = vec![0u8; MAX_INPUT_BYTES + 1];
        assert_eq!(w.request(&big, Request::Auto), Err(MediaError::InputTooLarge(MAX_INPUT_BYTES + 1)));
        // Exactly 10 MiB is a valid frame (of junk): refused, worker alive.
        let max = vec![0u8; MAX_INPUT_BYTES];
        assert_eq!(w.request(&max, Request::Auto), Err(MediaError::Refused));
        let s = w.status();
        assert_eq!((s.starts, s.crashes), (1, 0), "{s:?}");
    }
}

#[test]
fn fuzzed_images_never_escape_the_sandbox_and_leave_no_state() {
    // Damaged variants of every fixture (AVIF included: rav1d panics on some corrupt streams,
    // which aborts the wasm instance). Every answer is a result; the worker never dies, and an
    // image decoded after the fuzzing is byte-identical to the native result.
    for mode in modes() {
        let (w, _dir) = worker(mode);
        let reference = fixture("jpeg_exif_gps.jpg");
        let want = native(Request::Auto, &reference).unwrap().3;
        let mut counts = [0usize; 3];
        let mut traps = 0;
        let mut kinds = std::collections::BTreeSet::new();
        let t = Instant::now();
        let mut slowest = Duration::ZERO;
        for x in VALID {
            let input = fixture(x.name);
            // The same variants tests/codec.rs runs natively, and more for AVIF (which that
            // test cannot run in-process).
            let flips = if x.name.ends_with(".avif") { 48 } else { 8 };
            for c in damaged(&input, flips) {
                let one = Instant::now();
                match w.request(&c, Request::Auto) {
                    Ok(o) => {
                        check_structure(o.format, &o.bytes);
                        counts[0] += 1;
                    }
                    Err(MediaError::Refused) => counts[1] += 1,
                    Err(MediaError::Failed(line)) => {
                        counts[2] += 1;
                        if let Some(l) = line {
                            traps += 1;
                            kinds.insert(l.chars().take(90).collect::<String>());
                        }
                    }
                    Err(e) => panic!("{mode:?} {}: {e}", x.name),
                }
                slowest = slowest.max(one.elapsed());
            }
        }
        let got = w.request(&reference, Request::Auto).unwrap();
        assert!(got.bytes == want, "state crossed images");
        let s = w.status();
        assert_eq!((s.starts, s.crashes, s.timeouts), (1, 0, 0), "{s:?}");
        eprintln!(
            "{mode:?}: ok {} refused {} failed {} (of which instance failures {traps}); {:?} total, slowest {:?}",
            counts[0],
            counts[1],
            counts[2],
            t.elapsed(),
            slowest
        );
        for k in &kinds {
            eprintln!("  instance failure: {k}");
        }
        assert!(slowest < Duration::from_secs(4), "the 2 s per-image bound holds ({slowest:?})");
    }
}

#[test]
fn worst_case_images_fit_the_memory_cap() {
    // The largest accepted images of each kind, in one worker: every one is answered (in time
    // or as a status-2 timeout), the worker survives, and its peak RSS stays under the scope's
    // MemoryMax of 256 MiB (192 MiB linear memory + 64M).
    let mode = modes()[0];
    let (w, _dir) = worker_with(mode, |c| c.request_timeout = Duration::from_secs(60));
    let p = photo(4096, 4096);
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("JPEG 4096x4096 4:4:4 progressive", jpeg_sampled(&p, 90, true, jpeg_encoder::SamplingFactor::R_4_4_4)),
        ("JPEG 4096x4096 4:4:4 baseline", jpeg_sampled(&p, 90, false, jpeg_encoder::SamplingFactor::R_4_4_4)),
        ("PNG 4096x4096 zero bomb", png_bomb_4096()),
        ("GIF 4096x4096", gif_bands(4096, 4096)),
        ("WebP 4096x4096 lossy", codec::encode::webp(&p, usize::MAX).unwrap()),
    ];
    drop(p);
    for (name, input) in cases {
        assert!(input.len() <= MAX_INPUT_BYTES, "{name}: {} bytes", input.len());
        let t = Instant::now();
        let r = w.request(&input, Request::Auto);
        let took = t.elapsed();
        match &r {
            Ok(o) => eprintln!("{name}: {:?} {}x{} in {took:?}", o.format, o.width, o.height),
            Err(MediaError::Failed(m)) => eprintln!("{name}: failed in {took:?}: {m:?}"),
            Err(e) => panic!("{name}: {e}"),
        }
    }
    let pid = w.status().pid.expect("worker still running");
    let (_, rss, hwm) = exec_memory(pid).expect("exec memory");
    eprintln!("peak RSS {} MiB (now {} MiB)", hwm / 1024, rss / 1024);
    assert!(hwm < 256 * 1024, "peak RSS {hwm} KiB is over MemoryMax");
    let s = w.status();
    assert_eq!((s.starts, s.crashes), (1, 0), "{s:?}");
}

#[test]
fn a_wedged_worker_times_out_and_is_replaced() {
    let mode = modes()[0];
    // 4096x4096 progressive JPEG: far more than 50 ms of work.
    let heavy = jpeg(&photo(4096, 4096), 85, true);
    let small = fixture("png_rgb.png");
    let (w, _dir) = worker_with(mode, |c| c.request_timeout = Duration::from_millis(50));
    assert_eq!(w.request(&heavy, Request::Auto), Err(MediaError::Timeout(Duration::from_millis(50))));
    let s = w.status();
    assert_eq!((s.running, s.timeouts, s.crashes), (false, 1, 1), "{s:?}");
    // The next request starts a fresh worker.
    let out = w.request_with_timeout(&small, Request::Png, Duration::from_secs(30)).unwrap();
    assert_eq!((out.width, out.height), (64, 48));
    assert_eq!(w.status().starts, 2);
}

#[test]
fn a_killed_worker_is_restarted() {
    for mode in modes() {
        let (w, _dir) = worker(mode);
        let small = fixture("webp_lossy.webp");
        w.request(&small, Request::Auto).unwrap();
        let pid = w.status().pid.unwrap();
        // SIGKILL the sandbox as the cgroup OOM killer would.
        unsafe { libc::kill(pid as i32, libc::SIGKILL) };
        assert!(eventually(Duration::from_secs(5), || !w.status().running), "worker still running");
        let out = w.request(&small, Request::Auto).unwrap();
        assert_eq!(out.format, Format::Webp);
        let s = w.status();
        assert_eq!((s.starts, s.crashes), (2, 1), "{mode:?}: {s:?}");
        assert!(s.last_problem.as_deref().unwrap_or("").contains("exited"), "{s:?}");
    }
}

#[test]
fn idle_workers_stop_and_restart_on_demand() {
    let mode = modes()[0];
    let (w, _dir) = worker_with(mode, |c| c.idle_timeout = Duration::from_millis(300));
    let small = fixture("gif_static.gif");
    w.request(&small, Request::Auto).unwrap();
    let pid = w.status().pid.unwrap();
    assert!(eventually(Duration::from_secs(5), || !w.status().running), "idle worker not stopped");
    assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists(), "the idle worker was reaped");
    let s = w.status();
    assert_eq!((s.idle_stops, s.crashes), (1, 0), "{s:?}");
    w.request(&small, Request::Auto).unwrap();
    assert_eq!(w.status().starts, 2);
    // Dropping the client stops the worker.
    let pid = w.status().pid.unwrap();
    drop(w);
    assert!(eventually(Duration::from_secs(5), || !std::path::Path::new(&format!("/proc/{pid}")).exists()));
}

#[test]
fn misbehaving_workers_are_not_trusted() {
    // bathys-sandbox's stand-in media.wasm: "spin" never returns, "trap" aborts, "bad" writes a
    // malformed result, anything else is echoed back reversed as an "ok" image (garbage).
    let mode = modes()[0];
    let (w, _dir) = worker_with(mode, |c| {
        c.media_wasm = fake_media_wasm();
        c.cache_dir = None;
    });
    let t = Instant::now();
    match w.request(b"spin", Request::Auto) {
        Err(MediaError::Failed(Some(line))) => assert!(line.contains("runaway"), "{line}"),
        other => panic!("{other:?}"),
    }
    let took = t.elapsed();
    assert!(took >= Duration::from_millis(1900) && took < Duration::from_secs(8), "2 s budget: {took:?}");
    match w.request(b"trap", Request::Auto) {
        Err(MediaError::Failed(Some(line))) => assert!(line.contains("unreachable"), "{line}"),
        other => panic!("{other:?}"),
    }
    assert!(matches!(w.request(b"bad", Request::Auto), Err(MediaError::Failed(Some(_)))));
    assert_eq!(w.status().starts, 1, "status-2 answers keep the worker");
    // An "ok" result that is not a real image: the client refuses it and replaces the worker.
    match w.request(b"not an image", Request::Auto) {
        Err(MediaError::Protocol(m)) => assert!(m.contains("WebP") || m.contains("PNG"), "{m}"),
        other => panic!("{other:?}"),
    }
    let s = w.status();
    assert_eq!((s.running, s.crashes), (false, 1), "{s:?}");
    // Fresh instance per image: "count" always reports its first run.
    match w.request(b"count", Request::Auto) {
        Err(MediaError::Protocol(_)) => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(w.status().starts, 2);
}

#[test]
fn crash_loops_pause_the_worker() {
    let mode = modes()[0];
    let heavy = jpeg(&photo(4096, 4096), 85, true);
    let (w, _dir) = worker_with(mode, |c| {
        c.request_timeout = Duration::from_millis(30);
        c.max_crashes = 2;
        c.cooldown = Duration::from_millis(800);
    });
    for _ in 0..2 {
        assert!(matches!(w.request(&heavy, Request::Auto), Err(MediaError::Timeout(_))));
    }
    let small = fixture("png_rgb.png");
    assert!(matches!(w.request(&small, Request::Auto), Err(MediaError::Unavailable(_))));
    assert!(w.status().paused_for.is_some());
    std::thread::sleep(Duration::from_millis(900));
    w.request_with_timeout(&small, Request::Auto, Duration::from_secs(30)).unwrap();
    assert_eq!(w.status().starts, 3);
}

#[test]
fn the_client_checks_results() {
    // Unit-level: a result claiming a size the bytes do not have is rejected.
    let out = codec::process(Request::Auto, fixture("webp_lossy.webp")).unwrap();
    let h = ResultHeader { status: Status::Ok, format: out.format, width: 64, height: 48, len: out.bytes.len() };
    check_output(Request::Auto, &h, &out.bytes).unwrap();
    let lie = ResultHeader { width: 65, ..h };
    assert!(check_output(Request::Auto, &lie, &out.bytes).is_err());
    let _ = MediaWorker::new; // the client type is what hostd uses
}

/// A hostile image server cannot slow-drip its way into the worker's time budget: hostd hands the
/// worker whole frames, and even a frame that arrives a few bytes at a time over seconds is
/// decoded with its full 2 s, because time spent waiting on stdin is not wasm time. A frame that
/// stops arriving holds the worker (hostd's request deadline ends it, `a_wedged_worker_…`).
#[test]
fn a_slowly_dripped_frame_still_gets_its_full_budget() {
    use std::io::{Read, Write};
    for mode in modes() {
        let empty = tempfile::tempdir().unwrap();
        let pre = bathys_sandbox::precompile(&exec(), &media_wasm(), &cache_dir()).unwrap();
        let spec = bathys_sandbox::SandboxSpec {
            isolation: mode,
            precompiled: Some(pre),
            ..bathys_sandbox::SandboxSpec::media_worker(empty.path(), media_wasm(), exec())
        };
        let child = bathys_sandbox::spawn_with(&spec, &options()).unwrap();
        let (mut stdin, mut stdout, _stderr, mut process, _report) = child.split();
        let image = fixture("png_rgb.png");
        let mut frame = vec![Request::Png.byte()];
        frame.extend_from_slice(&(image.len() as u32).to_le_bytes());
        frame.extend_from_slice(&image);
        // About 3 s for the whole frame, in pieces of 64 bytes.
        let pieces = frame.chunks(64).count() as u32;
        let pause = Duration::from_millis(3000) / pieces.max(1);
        let t = Instant::now();
        for piece in frame.chunks(64) {
            stdin.write_all(piece).unwrap();
            stdin.flush().unwrap();
            std::thread::sleep(pause);
        }
        let mut header = [0u8; bathys_media::frame::RESULT_HEADER_LEN];
        stdout.read_exact(&mut header).unwrap();
        let h = ResultHeader::parse(&header).unwrap();
        let mut body = vec![0; h.len];
        stdout.read_exact(&mut body).unwrap();
        assert_eq!(h.status, Status::Ok, "{mode:?}: the drip counted against the 2 s budget");
        check_output(Request::Png, &h, &body).unwrap();
        assert!(t.elapsed() >= Duration::from_millis(2900), "{:?}", t.elapsed());
        // A frame that announces 10 MiB and then stops leaves the worker waiting, not spinning.
        let mut stall = vec![Request::Auto.byte()];
        stall.extend_from_slice(&(10u32 << 20).to_le_bytes());
        stall.extend_from_slice(&image);
        stdin.write_all(&stall).unwrap();
        std::thread::sleep(Duration::from_millis(2500));
        assert!(process.try_wait().unwrap().is_none(), "{mode:?}: the worker trapped while waiting");
        let pid = process.id();
        let cpu = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
        eprintln!(
            "{mode:?}: dripped frame decoded after {:?}; stalled worker stat: {}",
            t.elapsed(),
            cpu.split_whitespace().nth(2).unwrap_or("?")
        );
        drop(stdin);
        process.kill().unwrap();
        process.wait().unwrap();
    }
}
