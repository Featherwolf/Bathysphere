// SPDX-License-Identifier: GPL-2.0-or-later
//! A stand-in for media.wasm in the bathys-sandbox media-mode tests (built with
//! `rustc --target wasm32-wasip1`). It reads one §5.1 frame from stdin and writes one result.
//! The image bytes select a behaviour:
//!   "spin"      loop forever               "trap"   abort (wasm `unreachable`)
//!   "big"       write a 7 MiB result       "bad"    write a malformed result
//!   "exit3"     exit with status 3         "count"  report how often main ran in this instance
//!   "grow:<n>"  allocate <n> MiB, then succeed
//!   "busy:<ms>" busy-wait <ms> milliseconds of wall time, then succeed ("busy", 1 x 1)
//!   anything else: echo (status 0, format from the request, 1 x len, the bytes reversed)
use std::io::{Read, Write};
use std::sync::atomic::{AtomicU32, Ordering};

static RUNS: AtomicU32 = AtomicU32::new(0);

fn result(status: u8, format: u8, w: u16, h: u16, body: &[u8]) -> Vec<u8> {
    let mut v = vec![status, format];
    v.extend_from_slice(&w.to_le_bytes());
    v.extend_from_slice(&h.to_le_bytes());
    v.extend_from_slice(&(body.len() as u32).to_le_bytes());
    v.extend_from_slice(body);
    v
}

fn main() {
    let runs = RUNS.fetch_add(1, Ordering::SeqCst) + 1;
    let mut frame = Vec::new();
    std::io::stdin().read_to_end(&mut frame).expect("stdin");
    let request = frame[0];
    let len = u32::from_le_bytes([frame[1], frame[2], frame[3], frame[4]]) as usize;
    let body = &frame[5..];
    assert_eq!(len, body.len(), "frame length");
    let out = match body {
        b"spin" => loop {
            std::hint::spin_loop();
        },
        b"trap" => std::process::abort(),
        b"big" => result(0, 1, 1, 1, &vec![7u8; 7 << 20]),
        b"bad" => vec![0, 1, 1, 0, 1, 0, 99, 0, 0, 0, 1, 2, 3],
        b"exit3" => std::process::exit(3),
        b"count" => result(0, 1, 1, 1, &runs.to_le_bytes()),
        _ if body.starts_with(b"busy:") => {
            let ms: u64 = std::str::from_utf8(&body[5..]).unwrap().parse().unwrap();
            let end = std::time::Instant::now() + std::time::Duration::from_millis(ms);
            while std::time::Instant::now() < end {
                std::hint::spin_loop();
            }
            result(0, 1, 1, 1, b"busy")
        }
        _ if body.starts_with(b"grow:") => {
            let mb: usize = std::str::from_utf8(&body[5..]).unwrap().parse().unwrap();
            let hog: Vec<Vec<u8>> = (0..mb).map(|i| vec![i as u8; 1 << 20]).collect();
            result(0, 1, 1, 1, &[hog.len() as u8])
        }
        _ => {
            let mut rev = body.to_vec();
            rev.reverse();
            result(0, if request == 1 { 0 } else { 1 }, 1, len.max(1) as u16, &rev)
        }
    };
    std::io::stdout().write_all(&out).expect("stdout");
}
