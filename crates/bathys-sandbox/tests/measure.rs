// SPDX-License-Identifier: GPL-2.0-or-later
//! Measurements (printed; run with `--nocapture` to see them): cold start from spawn to `ready`
//! with and without the precompiled module, and the memory of 1 and 10 running sandboxes.
//! Assertions are sanity bounds only, so slow CI machines do not fail them.

mod common;

use std::time::{Duration, Instant};

use bathys_sandbox::{CgroupLimits, Isolation};
use common::*;

fn start_to_ready(mode: Isolation, cached: bool) -> (Duration, Duration) {
    let dir = plugin_dir();
    let mut s = spec(mode, dir.path());
    if !cached {
        s.precompiled = None;
    }
    let t = Instant::now();
    let mut sb = Sandbox::launch(&s, &options(), Some(dir));
    let spawned = t.elapsed();
    sb.init(64);
    let ready = t.elapsed();
    sb.shutdown();
    (spawned, ready)
}

#[test]
fn cold_start() {
    let _ = precompiled();
    for mode in modes() {
        let mut spawn = Vec::new();
        let mut ready = Vec::new();
        for _ in 0..5 {
            let (s, r) = start_to_ready(mode, true);
            spawn.push(s);
            ready.push(r);
        }
        let (sp, rd) = (median(&mut spawn), median(&mut ready));
        let (sp_nc, rd_nc) = start_to_ready(mode, false);
        eprintln!(
            "MEASURE cold start {mode:?} ({}): precompiled spawn {:.1} ms, ready {:.1} ms (median of 5); \
             compiled in the sandbox: spawn {:.1} ms, ready {:.1} ms",
            exec().display(),
            sp.as_secs_f64() * 1e3,
            rd.as_secs_f64() * 1e3,
            sp_nc.as_secs_f64() * 1e3,
            rd_nc.as_secs_f64() * 1e3,
        );
        assert!(rd < rd_nc, "the precompiled module must start faster ({rd:?} vs {rd_nc:?})");
        assert!(rd < Duration::from_secs(5));
    }
}

#[test]
fn memory_of_one_and_ten_sandboxes() {
    for mode in modes() {
        for n in [1usize, 10] {
            let mut v: Vec<Sandbox> = (0..n).map(|_| Sandbox::start(mode)).collect();
            for sb in &mut v {
                sb.init(64);
                let _ = sb
                    .invoke("render", serde_json::json!({ "surface": "panel", "id": "main", "inst": 1, "ctx": {} }))
                    .unwrap();
            }
            std::thread::sleep(Duration::from_millis(300));
            let mut rss = 0u64;
            let mut pss = 0u64;
            let mut extra = 0u64;
            for sb in &v {
                let pid = sandbox_pid(sb.process.id());
                let (r, p) = memory_kib(pid);
                rss += r;
                pss += p;
                if mode == Isolation::Full {
                    // bwrap's own monitor process(es) for this sandbox.
                    let mut q = vec![sb.process.id()];
                    while let Some(x) = q.pop() {
                        if x != pid {
                            extra += memory_kib(x).0;
                        }
                        if let Ok(c) = std::fs::read_to_string(format!("/proc/{x}/task/{x}/children")) {
                            q.extend(c.split_whitespace().filter_map(|s| s.parse::<u32>().ok()));
                        }
                    }
                }
            }
            eprintln!(
                "MEASURE memory {mode:?} x{n}: sandbox processes RSS {} KiB total ({} KiB each), PSS {} KiB total ({} KiB each){}",
                rss,
                rss / n as u64,
                pss,
                pss / n as u64,
                if mode == Isolation::Full { format!("; bwrap processes RSS {extra} KiB total") } else { String::new() }
            );
            let max = CgroupLimits::for_memory_limit(64).memory_max_mb as u64 * 1024;
            assert!(rss / (n as u64) < max, "each sandbox stays below the cgroup MemoryMax");
            for sb in v {
                sb.shutdown();
            }
        }
    }
}

#[test]
fn idle_and_busy_plugin_against_memory_max() {
    let max_kib = CgroupLimits::for_memory_limit(64).memory_max_mb as u64 * 1024;
    for mode in modes() {
        let mut sb = Sandbox::start(mode);
        sb.init(64);
        let pid = sandbox_pid(sb.process.id());
        std::thread::sleep(Duration::from_millis(200));
        let (idle, _) = memory_kib(pid);
        // Busy: hold 48 MiB of the 56 MiB QuickJS heap and run for a second.
        assert_eq!(sb.command("hold:48").unwrap()["held"], 48);
        sb.command("busy:1000").unwrap();
        let (busy, _) = memory_kib(pid);
        let peak = std::fs::read_to_string(format!("/proc/{pid}/status"))
            .unwrap()
            .lines()
            .find(|l| l.starts_with("VmHWM:"))
            .and_then(|l| l.split_whitespace().nth(1)?.parse::<u64>().ok())
            .unwrap();
        eprintln!(
            "MEASURE {mode:?}: idle RSS {idle} KiB, busy (48 MiB held) RSS {busy} KiB, peak {peak} KiB; MemoryMax {max_kib} KiB"
        );
        assert!(busy > idle + 40 * 1024, "the held memory is resident");
        assert!(peak < max_kib, "a plugin at its heap limit stays under MemoryMax");
        sb.shutdown();
    }
}
