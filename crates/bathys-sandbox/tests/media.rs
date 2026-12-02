// SPDX-License-Identifier: GPL-2.0-or-later
//! Media mode (§5.1 media framing) in real sandboxes, with a stand-in media.wasm
//! (tests/fixtures/fake_media.rs built with `rustc --target wasm32-wasip1`): framing, a fresh
//! instance per image, the 2 s budget per image, error results, and frames that end the worker.

mod common;

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{ChildStdin, ChildStdout, Command};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use bathys_sandbox::{Isolation, SandboxExit, SandboxProcess, SandboxSpec, SpawnOptions};
use common::*;

/// The stand-in media.wasm, built once per test binary.
fn fake_media_wasm() -> PathBuf {
    static P: OnceLock<PathBuf> = OnceLock::new();
    P.get_or_init(|| {
        let src = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake_media.rs");
        let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("fake-media-{}.wasm", std::process::id()));
        let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
        let st = Command::new(rustc)
            .args(["--edition", "2021", "-O", "--target", "wasm32-wasip1", "--crate-name", "fake_media", "-o"])
            .arg(&out)
            .arg(&src)
            .status()
            .expect("run rustc");
        assert!(st.success(), "building the fake media.wasm needs the wasm32-wasip1 target");
        out
    })
    .clone()
}

struct Worker {
    process: SandboxProcess,
    stdin: Option<ChildStdin>,
    stdout: ChildStdout,
    stderr: Arc<std::sync::Mutex<Vec<u8>>>,
    _dir: tempfile::TempDir,
}

impl Worker {
    fn start(mode: Isolation, opts: &SpawnOptions) -> Worker {
        let dir = tempfile::tempdir().unwrap();
        let wasm = fake_media_wasm();
        let mut s = SandboxSpec::media_worker(dir.path(), &wasm, exec());
        s.isolation = mode;
        s.precompiled = Some(bathys_sandbox::precompile(&exec(), &wasm, &cache_dir()).expect("precompile"));
        let child = bathys_sandbox::spawn_with(&s, opts).expect("spawn media worker");
        let (stdin, stdout, mut stderr, process, report) = child.split();
        assert!(report.seccomp && report.landlock_abi.is_some(), "{report:?}");
        let err = Arc::new(std::sync::Mutex::new(Vec::new()));
        let e2 = Arc::clone(&err);
        std::thread::spawn(move || {
            let mut b = Vec::new();
            let _ = stderr.read_to_end(&mut b);
            e2.lock().unwrap().extend_from_slice(&b);
        });
        Worker { process, stdin: Some(stdin), stdout, stderr: err, _dir: dir }
    }

    fn send(&mut self, request: u8, body: &[u8]) {
        let mut f = vec![request];
        f.extend_from_slice(&(body.len() as u32).to_le_bytes());
        f.extend_from_slice(body);
        self.stdin.as_mut().unwrap().write_all(&f).unwrap();
    }

    fn result(&mut self) -> (u8, u8, u16, u16, Vec<u8>) {
        let mut h = [0u8; 10];
        self.stdout.read_exact(&mut h).unwrap_or_else(|e| panic!("no result ({e}): {}", self.stderr()));
        let n = u32::from_le_bytes([h[6], h[7], h[8], h[9]]) as usize;
        let mut body = vec![0u8; n];
        self.stdout.read_exact(&mut body).unwrap();
        (h[0], h[1], u16::from_le_bytes([h[2], h[3]]), u16::from_le_bytes([h[4], h[5]]), body)
    }

    fn stderr(&self) -> String {
        String::from_utf8_lossy(&self.stderr.lock().unwrap()).into_owned()
    }

    fn finish(mut self) -> (SandboxExit, String) {
        self.stdin = None;
        let st = self.process.wait_timeout(TIMEOUT).unwrap().expect("worker exits");
        std::thread::sleep(Duration::from_millis(50));
        (self.process.exit_kind(st), self.stderr())
    }
}

#[test]
fn media_frames_round_trip_in_fresh_instances() {
    for mode in modes() {
        let mut w = Worker::start(mode, &options());
        w.send(0, b"abc");
        assert_eq!(w.result(), (0, 1, 1, 3, b"cba".to_vec()));
        w.send(1, b"hello");
        assert_eq!(w.result(), (0, 0, 1, 5, b"olleh".to_vec()));
        for _ in 0..3 {
            w.send(0, b"count");
            assert_eq!(w.result().4, 1u32.to_le_bytes(), "{mode:?}: state survived between images");
        }
        // Up to the 192 MiB cap, in a fresh instance each time.
        for _ in 0..2 {
            w.send(0, b"grow:150");
            assert_eq!(w.result().0, 0, "{}", w.stderr());
        }
        let (exit, err) = w.finish();
        assert_eq!(exit, SandboxExit::Clean, "{err}");
    }
}

#[test]
fn media_failures_become_error_results_and_the_worker_goes_on() {
    for mode in modes() {
        let mut w = Worker::start(mode, &options());
        let t = Instant::now();
        w.send(0, b"spin");
        assert_eq!(w.result().0, 2);
        let took = t.elapsed();
        assert!(took >= Duration::from_millis(1900) && took < Duration::from_secs(6), "{took:?}");
        for bad in [&b"trap"[..], b"big", b"bad", b"exit3", b"grow:300"] {
            w.send(0, bad);
            assert_eq!(w.result(), (2, 0, 0, 0, vec![]), "{}", String::from_utf8_lossy(bad));
            w.send(0, b"ok");
            assert_eq!(w.result().0, 0, "the worker continues after {}", String::from_utf8_lossy(bad));
        }
        let (exit, err) = w.finish();
        assert_eq!(exit, SandboxExit::Clean, "{err}");
        let lines: Vec<&str> = err.lines().filter(|l| l.starts_with("BATHYS-ERROR media ")).collect();
        assert_eq!(lines.len(), 6, "{err}");
        assert!(lines[0].contains("runaway"), "{}", lines[0]);
        assert!(lines[1].contains("unreachable"), "{}", lines[1]);
        assert!(lines[4].contains("exited with 3"), "{}", lines[4]);
        eprintln!("{mode:?}: spin answered after {took:?}; error lines:\n{}", lines.join("\n"));
    }
}

/// D-MEDIA-BUDGET: an image gets 2 s of CPU time on the wasm thread, not 2 s of wall time. A
/// worker its scope's CPU quota keeps off the CPU most of the time (a SIGSTOP/SIGCONT duty cycle,
/// 40 ms running out of every 200 ms) finishes a decode that takes 3 s of wall time but well
/// under 1 s of CPU time, instead of answering with the placeholder.
#[test]
fn a_throttled_media_worker_gets_two_seconds_of_cpu_time_per_image() {
    let mode = modes()[0];
    let mut w = Worker::start(mode, &options());
    w.send(0, b"ok");
    assert_eq!(w.result().0, 0);
    let pid = sandbox_pid(w.process.id());
    let t = Instant::now();
    let throttle = Throttle::start(pid, Duration::from_millis(40), Duration::from_millis(160));
    w.send(0, b"busy:3000");
    let r = w.result();
    drop(throttle);
    let took = t.elapsed();
    assert_eq!(r, (0, 1, 1, 1, b"busy".to_vec()), "{}", w.stderr());
    assert!(took >= Duration::from_secs(3), "{took:?}");
    let (exit, err) = w.finish();
    assert_eq!(exit, SandboxExit::Clean, "{err}");
    assert!(!err.contains("BATHYS-ERROR media"), "{err}");
    eprintln!("{mode:?}: a 3 s decode at 20% CPU was answered after {took:?}");
}

#[test]
fn malformed_frames_end_the_worker() {
    let mode = modes()[0];
    // Unknown request byte.
    let mut w = Worker::start(mode, &options());
    w.stdin.as_mut().unwrap().write_all(&[7, 0, 0, 0, 0]).unwrap();
    let (exit, err) = w.finish();
    assert_eq!(exit, SandboxExit::Internal, "{err}");
    assert!(err.contains("BATHYS-ERROR media unknown request byte 7"), "{err}");
    // Over 10 MiB.
    let mut w = Worker::start(mode, &options());
    w.stdin.as_mut().unwrap().write_all(&[0, 1, 0, 0xa0, 0]).unwrap();
    let (exit, err) = w.finish();
    assert_eq!(exit, SandboxExit::Internal, "{err}");
    assert!(err.contains("over the 10 MiB limit"), "{err}");
    // Input ends inside a frame.
    let mut w = Worker::start(mode, &options());
    w.stdin.as_mut().unwrap().write_all(&[0, 10, 0, 0, 0, 1, 2]).unwrap();
    let (exit, err) = w.finish();
    assert_eq!(exit, SandboxExit::Internal, "{err}");
    assert!(err.contains("input ended inside a frame"), "{err}");
}

#[test]
fn media_worker_scope_limits() {
    let mode = modes()[0];
    let fake = Arc::new(FakeScope::new(false));
    let opts = SpawnOptions { scope: fake.clone(), ..SpawnOptions::default() };
    let mut w = Worker::start(mode, &opts);
    for want in ["MemoryMax=256M", "MemorySwapMax=0", "CPUQuota=50%", "CPUWeight=20", "IOWeight=20"] {
        assert!(fake.calls().lines().any(|l| l == want), "{want}: {}", fake.calls());
    }
    w.send(0, b"x");
    assert_eq!(w.result().0, 0);
    assert_eq!(w.finish().0, SandboxExit::Clean);
}
