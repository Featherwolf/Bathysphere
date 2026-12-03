// SPDX-License-Identifier: GPL-2.0-or-later
//! A sandbox's total CPU use, measured from outside (SPEC §5.1, D-NO-CGROUP-CPU).
//!
//! A sandbox normally runs in its own scope with `CPUQuota=50%`. When the user manager refuses
//! the scope, nothing bounds the CPU time a plugin uses in total: the exec's watchdog only bounds
//! each turn (2 s of CPU time), and a plugin that is handed turn after turn (timers, events) can
//! keep a core busy. hostd then measures the plugin's sandbox itself: it samples the CPU time of
//! the sandbox's processes ([`tree_cpu_time`]) and ends a sandbox that used more than the quota's
//! share of one core over a sliding window ([`CpuShareGuard`]). (The media worker is not guarded
//! this way yet.)

use std::collections::VecDeque;
use std::fmt;
use std::io;
use std::time::{Duration, Instant};

/// At most this many processes are summed (bwrap, its init and the exec are three).
const MAX_TREE: usize = 16;

/// CPU time (user and system) used so far by the live process `pid` and its live descendants:
/// under Full isolation the launched process is bwrap, and the exec runs two levels below it.
/// Descendants are found through `/proc/<pid>/task/<tid>/children`, or, when the kernel lacks that
/// file, through one scan of `/proc` per call. Fails only when `pid` itself cannot be read (it
/// has exited).
pub fn tree_cpu_time(pid: u32) -> io::Result<Duration> {
    let mut ticks = process_ticks(pid)?;
    let mut lister = Children::default();
    let mut seen = vec![pid];
    let mut todo = lister.of(pid);
    while let Some(p) = todo.pop() {
        if seen.len() >= MAX_TREE || seen.contains(&p) {
            continue;
        }
        seen.push(p);
        if let Ok(t) = process_ticks(p) {
            ticks = ticks.saturating_add(t);
            todo.extend(lister.of(p));
        }
    }
    Ok(ticks_to_duration(ticks))
}

fn ticks_to_duration(ticks: u64) -> Duration {
    // SAFETY: sysconf has no preconditions.
    let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    let hz = if hz > 0 { hz as u64 } else { 100 };
    Duration::from_secs(ticks / hz) + Duration::from_nanos((ticks % hz) * 1_000_000_000 / hz)
}

/// `utime + stime` of `pid` in clock ticks, from `/proc/<pid>/stat`.
fn process_ticks(pid: u32) -> io::Result<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat"))?;
    parse_stat_ticks(&stat).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, format!("/proc/{pid}/stat")))
}

/// `utime + stime` (fields 14 and 15) of a `/proc/<pid>/stat` line. The command name (field 2)
/// may hold spaces and parentheses, so the fields are counted after its last `)`.
pub fn parse_stat_ticks(stat: &str) -> Option<u64> {
    let rest = &stat[stat.rfind(')')? + 1..];
    let mut f = rest.split_ascii_whitespace();
    // `rest` starts at field 3 (state): utime is the 12th field of it, stime the 13th.
    let utime: u64 = f.nth(11)?.parse().ok()?;
    let stime: u64 = f.next()?.parse().ok()?;
    Some(utime.saturating_add(stime))
}

/// The parent pid (field 4) of a `/proc/<pid>/stat` line.
fn parse_stat_ppid(stat: &str) -> Option<u32> {
    let rest = &stat[stat.rfind(')')? + 1..];
    rest.split_ascii_whitespace().nth(1)?.parse().ok()
}

/// Lists children for one [`tree_cpu_time`] walk.
#[derive(Default)]
struct Children {
    /// `(parent, child)` pairs from one scan of `/proc`, once a `children` file was missing.
    scanned: Option<Vec<(u32, u32)>>,
}

impl Children {
    /// The children of `pid` (all its threads'), or an empty list.
    fn of(&mut self, pid: u32) -> Vec<u32> {
        if self.scanned.is_none() {
            match children_files(pid) {
                Some(c) => return c,
                // No CONFIG_PROC_CHILDREN: find children by their parent pid instead, scanning
                // /proc once for the whole walk.
                None => self.scanned = Some(scan_parents()),
            }
        }
        let pairs = self.scanned.as_deref().unwrap_or_default();
        pairs.iter().filter(|&&(parent, _)| parent == pid).map(|&(_, child)| child).collect()
    }
}

/// The children of `pid` from `/proc/<pid>/task/*/children`; `None` when the kernel has no such
/// file. A process that cannot be read has no children.
fn children_files(pid: u32) -> Option<Vec<u32>> {
    let Ok(tasks) = std::fs::read_dir(format!("/proc/{pid}/task")) else {
        return Some(Vec::new());
    };
    let mut out = Vec::new();
    for t in tasks.flatten() {
        match std::fs::read_to_string(t.path().join("children")) {
            Ok(c) => out.extend(c.split_ascii_whitespace().filter_map(|x| x.parse::<u32>().ok())),
            Err(e) if e.kind() == io::ErrorKind::NotFound && t.path().exists() => return None,
            Err(_) => {}
        }
    }
    Some(out)
}

/// `(parent, process)` for every process in `/proc`.
fn scan_parents() -> Vec<(u32, u32)> {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
        .filter_map(|p| Some((parse_stat_ppid(&std::fs::read_to_string(format!("/proc/{p}/stat")).ok()?)?, p)))
        .collect()
}

/// How often hostd samples a sandbox without a scope.
pub const CPU_CHECK_INTERVAL: Duration = Duration::from_secs(1);
/// The window over which its CPU share is measured.
pub const CPU_WINDOW: Duration = Duration::from_secs(30);

/// A sandbox used more than its share of CPU time over a window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpuOveruse {
    /// CPU time used in the window.
    pub used: Duration,
    /// The window (from the oldest sample in it to the newest).
    pub window: Duration,
    /// The share of one core it may use, in percent.
    pub percent: u32,
}

impl fmt::Display for CpuOveruse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "used {:.1} s of CPU time in {:.1} s, more than the {}% of one core a cgroup scope (CPUQuota) would allow \
             (this device runs sandboxes without one)",
            self.used.as_secs_f64(),
            self.window.as_secs_f64(),
            self.percent
        )
    }
}

/// Sliding-window check of a sandbox's CPU share: feed it a sample every
/// [`CPU_CHECK_INTERVAL`]; it reports an overuse once the CPU time used over the last `window`
/// is more than `percent` of that window. Nothing is reported before a whole window has passed.
#[derive(Debug, Clone)]
pub struct CpuShareGuard {
    window: Duration,
    percent: u32,
    samples: VecDeque<(Instant, Duration)>,
}

impl CpuShareGuard {
    /// A guard allowing `percent` of one core over `window`.
    pub fn new(window: Duration, percent: u32) -> CpuShareGuard {
        CpuShareGuard { window, percent, samples: VecDeque::new() }
    }

    /// Record that the sandbox had used `cpu` in total at `at`; `Some` when it is over its share.
    pub fn sample(&mut self, at: Instant, cpu: Duration) -> Option<CpuOveruse> {
        self.samples.push_back((at, cpu));
        // Keep exactly one sample at or before the start of the window.
        while self.samples.len() > 2 && self.samples[1].0 + self.window <= at {
            self.samples.pop_front();
        }
        let &(t0, cpu0) = self.samples.front()?;
        let window = at.saturating_duration_since(t0);
        if window < self.window {
            return None;
        }
        let used = cpu.saturating_sub(cpu0);
        let allowed = window.mul_f64(f64::from(self.percent) / 100.0);
        (used > allowed).then_some(CpuOveruse { used, window, percent: self.percent })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stat_lines_are_parsed_after_the_command_name() {
        let line = "1234 (bathys (x) y) R 1 1234 1234 0 -1 4194304 100 0 0 0 250 75 3 4 20 0 3 0 99 0 0";
        assert_eq!(parse_stat_ticks(line), Some(325));
        assert_eq!(parse_stat_ppid(line), Some(1));
        assert_eq!(parse_stat_ticks("1 (x) R 1"), None);
        assert_eq!(parse_stat_ticks("no parenthesis"), None);
    }

    #[test]
    fn this_process_uses_cpu_time() {
        let before = tree_cpu_time(std::process::id()).unwrap();
        let end = Instant::now() + Duration::from_millis(200);
        while Instant::now() < end {
            std::hint::spin_loop();
        }
        let after = tree_cpu_time(std::process::id()).unwrap();
        assert!(after > before, "{before:?} -> {after:?}");
        assert!(tree_cpu_time(u32::MAX).is_err(), "no such process");
    }

    #[test]
    fn a_child_process_is_counted() {
        let mut child = std::process::Command::new("sh")
            .args(["-c", "i=0; while [ $i -lt 300000 ]; do i=$((i+1)); done; sleep 30"])
            .spawn()
            .unwrap();
        let me = std::process::id();
        let deadline = Instant::now() + Duration::from_secs(20);
        // The child's busy loop shows up in our tree's total, not only our own ticks. (Each count
        // only grows, so a total read after both is at least their sum.)
        let mut counted = None;
        while Instant::now() < deadline && counted.is_none() {
            std::thread::sleep(Duration::from_millis(100));
            let own = process_ticks(me).unwrap();
            let child_ticks = process_ticks(child.id()).unwrap_or(0);
            if child_ticks >= 5 {
                counted = Some(tree_cpu_time(me).unwrap() >= ticks_to_duration(own + child_ticks));
            }
        }
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(counted, Some(true), "the child's CPU time is part of the tree");
    }

    #[test]
    fn children_are_found_with_and_without_the_children_files() {
        let mut child = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let me = std::process::id();
        // The scan (kernels without CONFIG_PROC_CHILDREN) finds it by its parent pid.
        let mut scanned = Children { scanned: Some(scan_parents()) };
        let by_scan = scanned.of(me);
        // The children files, where the kernel has them, list it too.
        let by_files = children_files(me);
        let _ = child.kill();
        let _ = child.wait();
        assert!(by_scan.contains(&child.id()), "{by_scan:?}");
        if let Some(by_files) = by_files {
            assert!(by_files.contains(&child.id()), "{by_files:?}");
        }
        assert_eq!(children_files(u32::MAX), Some(Vec::new()), "no such process: no children");
    }

    #[test]
    fn the_guard_measures_a_whole_window() {
        let t0 = Instant::now();
        let s = Duration::from_secs;
        let at = |secs: u64| t0 + s(secs);
        let mut g = CpuShareGuard::new(s(10), 50);
        // 100% for the first 9 s: not a whole window yet.
        for i in 0..10 {
            assert_eq!(g.sample(at(i), s(i)), None, "{i}");
        }
        // At 10 s the window is whole: 10 s of CPU in 10 s is over 50%.
        let over = g.sample(at(10), s(10)).unwrap();
        assert_eq!((over.used, over.window, over.percent), (s(10), s(10), 50));
        assert!(over.to_string().starts_with("used 10.0 s of CPU time in 10.0 s, more than the 50% of one core"));

        // Exactly the share, then just over it.
        let mut g = CpuShareGuard::new(s(10), 50);
        for i in 0..=20 {
            assert_eq!(g.sample(at(i), Duration::from_millis(500 * i)), None, "{i}: 50% is allowed");
        }
        assert!(g.sample(at(21), Duration::from_millis(10_600)).is_some());

        // A burst well over the share for a few seconds, inside a quiet window, is fine.
        let mut g = CpuShareGuard::new(s(10), 50);
        let cpu = [0, 0, 0, 1, 2, 3, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4];
        for (i, &c) in cpu.iter().enumerate() {
            assert_eq!(g.sample(at(i as u64), s(c)), None, "{i}");
        }
        // Old samples are dropped: one at or before the window's start is kept.
        assert!(g.samples.len() <= 12, "{}", g.samples.len());
        // A sandbox whose CPU time goes down (a descendant exited) is not an overuse.
        assert_eq!(g.sample(at(16), s(1)), None);
    }

    #[test]
    fn irregular_samples_use_the_sample_at_the_window_start() {
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        let mut g = CpuShareGuard::new(ms(1000), 50);
        assert_eq!(g.sample(t0, ms(0)), None);
        assert_eq!(g.sample(t0 + ms(400), ms(400)), None);
        // The window starts at the 400 ms sample (the first one is dropped): 1 s, 0.2 s of CPU.
        assert_eq!(g.sample(t0 + ms(1400), ms(600)), None);
        // The window now starts at the 400 ms sample: 1.2 s, 0.7 s of CPU = 58%.
        let over = g.sample(t0 + ms(1600), ms(1100)).unwrap();
        assert_eq!((over.used, over.window), (ms(700), ms(1200)));
    }
}
