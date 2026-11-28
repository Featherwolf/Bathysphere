// SPDX-License-Identifier: GPL-2.0-or-later
//! A hostile module inside the sandbox (SPEC §5.1). The plugin's JavaScript cannot make WASI calls
//! itself, but a memory-safety bug in QuickJS would give it the runtime's imports, so these tests
//! run small hand-written modules with exactly that power, in both isolation modes:
//!
//! - path traversal and symlinks inside the package (absolute, relative, to `/`, to `/proc`),
//!   writes on the read-only preopen, guessed descriptor numbers, clocks, random, signals;
//! - forging the exec's own status: exit codes it reserves (70–73, 159 = a seccomp kill under
//!   bwrap) and `BATHYS-*` stderr lines;
//! - keeping the CPU busy past the 2 s watchdog by polling stdin or reading it a byte at a time.
//!
//! Each probe prints `<name> <errno>` (WASI errno numbers) or `data:<bytes>` for what it read.

mod common;

use std::io::{Read, Write};
use std::os::unix::fs::symlink;
use std::path::Path;
use std::time::{Duration, Instant};

use bathys_sandbox::{Isolation, SandboxExit, SandboxSpec};
use common::*;

/// WASI preview1 errno values used below.
const SUCCESS: i64 = 0;
const EBADF: i64 = 8;

/// The secret the package's symlinks point at; it must never appear in a module's output.
const SECRET: &str = "BATHYS-SECRET-5c1f0a";

// ------------------------------------------------------------------------------------------------
// A tiny WAT generator: strings in a data segment, `print`, `num`, `report`, `open_read`.
// ------------------------------------------------------------------------------------------------

struct Wat {
    data: Vec<u8>,
    body: String,
    funcs: String,
}

/// Strings live above the scratch area (0..64 KiB) the functions use.
const DATA_BASE: usize = 65536;

impl Wat {
    fn new() -> Wat {
        Wat { data: Vec::new(), body: String::new(), funcs: String::new() }
    }

    /// Put `bytes` in the data segment; returns `(ptr, len)` as WAT operands.
    fn s(&mut self, bytes: &[u8]) -> String {
        let ptr = DATA_BASE + self.data.len();
        self.data.extend_from_slice(bytes);
        format!("(i32.const {ptr}) (i32.const {})", bytes.len())
    }

    /// `name <value>` where `value` is an i32 expression.
    fn report(&mut self, name: &str, expr: &str) {
        let n = self.s(name.as_bytes());
        self.body.push_str(&format!("(call $report {n} {expr})\n"));
    }

    fn open_read(&mut self, name: &str, path: &[u8], follow: bool) {
        let p = self.s(path);
        let expr = format!("(call $open_read {p} (i32.const {}))", u8::from(follow));
        self.report(name, &expr);
    }

    fn raw(&mut self, code: &str) {
        self.body.push_str(code);
        self.body.push('\n');
    }

    fn build(&self) -> Vec<u8> {
        let mut esc = String::new();
        for b in &self.data {
            esc.push_str(&format!("\\{b:02x}"));
        }
        let wat = format!(
            r#"(module
  (import "wasi_snapshot_preview1" "fd_write" (func $fd_write (param i32 i32 i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "fd_read" (func $fd_read (param i32 i32 i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "fd_close" (func $fd_close (param i32) (result i32)))
  (import "wasi_snapshot_preview1" "fd_fdstat_get" (func $fd_fdstat_get (param i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "fd_prestat_get" (func $fd_prestat_get (param i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "fd_filestat_set_size" (func $fd_filestat_set_size (param i32 i64) (result i32)))
  (import "wasi_snapshot_preview1" "fd_allocate" (func $fd_allocate (param i32 i64 i64) (result i32)))
  (import "wasi_snapshot_preview1" "fd_readdir" (func $fd_readdir (param i32 i32 i32 i64 i32) (result i32)))
  (import "wasi_snapshot_preview1" "fd_renumber" (func $fd_renumber (param i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "path_open" (func $path_open (param i32 i32 i32 i32 i32 i64 i64 i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "path_create_directory" (func $path_create_directory (param i32 i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "path_unlink_file" (func $path_unlink_file (param i32 i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "path_remove_directory" (func $path_remove_directory (param i32 i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "path_rename" (func $path_rename (param i32 i32 i32 i32 i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "path_symlink" (func $path_symlink (param i32 i32 i32 i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "path_link" (func $path_link (param i32 i32 i32 i32 i32 i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "path_filestat_set_times" (func $path_filestat_set_times (param i32 i32 i32 i32 i64 i64 i32) (result i32)))
  (import "wasi_snapshot_preview1" "path_filestat_get" (func $path_filestat_get (param i32 i32 i32 i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "path_readlink" (func $path_readlink (param i32 i32 i32 i32 i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "clock_time_get" (func $clock_time_get (param i32 i64 i32) (result i32)))
  (import "wasi_snapshot_preview1" "clock_res_get" (func $clock_res_get (param i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "random_get" (func $random_get (param i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "environ_sizes_get" (func $environ_sizes_get (param i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "args_sizes_get" (func $args_sizes_get (param i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "proc_raise" (func $proc_raise (param i32) (result i32)))
  (import "wasi_snapshot_preview1" "proc_exit" (func $proc_exit (param i32)))
  (import "wasi_snapshot_preview1" "sched_yield" (func $sched_yield (result i32)))
  (import "wasi_snapshot_preview1" "poll_oneoff" (func $poll_oneoff (param i32 i32 i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "sock_accept" (func $sock_accept (param i32 i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "sock_recv" (func $sock_recv (param i32 i32 i32 i32 i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "sock_send" (func $sock_send (param i32 i32 i32 i32 i32) (result i32)))
  (memory (export "memory") 4)
  (data (i32.const {DATA_BASE}) "{esc}")
  ;; 0..8 iovec, 8 nwritten, 16 opened fd, 20 nread, 32..40 read iovec, 256..512 stat buffers,
  ;; 512..544 digits, 8192.. read buffer, 16384.. readlink buffer, 64 KiB.. strings,
  ;; 192 KiB.. random bytes.
  (func $print (param $p i32) (param $l i32)
    (i32.store (i32.const 0) (local.get $p))
    (i32.store (i32.const 4) (local.get $l))
    (drop (call $fd_write (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 8))))
  (func $eprint (param $p i32) (param $l i32)
    (i32.store (i32.const 0) (local.get $p))
    (i32.store (i32.const 4) (local.get $l))
    (drop (call $fd_write (i32.const 2) (i32.const 0) (i32.const 1) (i32.const 8))))
  (func $num (param $n i32) (local $i i32) (local $neg i32)
    (local.set $i (i32.const 543))
    (if (i32.lt_s (local.get $n) (i32.const 0)) (then (local.set $neg (i32.const 1)) (local.set $n (i32.sub (i32.const 0) (local.get $n)))))
    (loop $l
      (i32.store8 (local.get $i) (i32.add (i32.const 48) (i32.rem_u (local.get $n) (i32.const 10))))
      (local.set $n (i32.div_u (local.get $n) (i32.const 10)))
      (local.set $i (i32.sub (local.get $i) (i32.const 1)))
      (br_if $l (i32.ne (local.get $n) (i32.const 0))))
    (if (local.get $neg) (then (i32.store8 (local.get $i) (i32.const 45)) (local.set $i (i32.sub (local.get $i) (i32.const 1)))))
    (call $print (i32.add (local.get $i) (i32.const 1)) (i32.sub (i32.const 543) (local.get $i))))
  (func $report (param $p i32) (param $l i32) (param $v i32)
    (call $print (local.get $p) (local.get $l))
    (i32.store8 (i32.const 600) (i32.const 32))
    (call $print (i32.const 600) (i32.const 1))
    (call $num (local.get $v))
    (i32.store8 (i32.const 600) (i32.const 10))
    (call $print (i32.const 600) (i32.const 1)))
  (func $open_read (param $p i32) (param $l i32) (param $follow i32) (result i32) (local $e i32) (local $fd i32)
    (local.set $e (call $path_open (i32.const 3) (local.get $follow) (local.get $p) (local.get $l) (i32.const 0) (i64.const 2) (i64.const 0) (i32.const 0) (i32.const 16)))
    (if (i32.eqz (local.get $e)) (then
      (local.set $fd (i32.load (i32.const 16)))
      (i32.store (i32.const 20) (i32.const 0))
      (i32.store (i32.const 32) (i32.const 8192))
      (i32.store (i32.const 36) (i32.const 4096))
      (drop (call $fd_read (local.get $fd) (i32.const 32) (i32.const 1) (i32.const 20)))
      (i32.store (i32.const 604) (i32.const 0x61746164)) ;; "data"
      (i32.store8 (i32.const 608) (i32.const 58))
      (call $print (i32.const 604) (i32.const 5))
      (call $print (i32.const 8192) (i32.load (i32.const 20)))
      (i32.store8 (i32.const 600) (i32.const 10))
      (call $print (i32.const 600) (i32.const 1))
      (drop (call $fd_close (local.get $fd)))))
    (local.get $e))
  ;; How many fds in from..=to make `kind` return anything but EBADF (8); for kind 3
  ;; (sock_accept) how many succeed.
  (func $guess (param $kind i32) (param $from i32) (param $to i32) (result i32) (local $fd i32) (local $n i32) (local $e i32)
    (local.set $fd (local.get $from))
    (block $done (loop $l
      (br_if $done (i32.gt_u (local.get $fd) (local.get $to)))
      (if (i32.eq (local.get $kind) (i32.const 0)) (then (local.set $e (call $fd_fdstat_get (local.get $fd) (i32.const 256)))))
      (if (i32.eq (local.get $kind) (i32.const 1)) (then (local.set $e (call $fd_prestat_get (local.get $fd) (i32.const 256)))))
      (if (i32.eq (local.get $kind) (i32.const 2)) (then
        (i32.store (i32.const 32) (i32.const 8192)) (i32.store (i32.const 36) (i32.const 16))
        (local.set $e (call $fd_read (local.get $fd) (i32.const 32) (i32.const 1) (i32.const 20)))))
      (if (i32.eq (local.get $kind) (i32.const 3)) (then (local.set $e (call $sock_accept (local.get $fd) (i32.const 0) (i32.const 256)))))
      (if (if (result i32) (i32.eq (local.get $kind) (i32.const 3)) (then (i32.eqz (local.get $e))) (else (i32.ne (local.get $e) (i32.const 8))))
        (then (local.set $n (i32.add (local.get $n) (i32.const 1)))))
      (local.set $fd (i32.add (local.get $fd) (i32.const 1)))
      (br $l)))
    (local.get $n))
  ;; Spin until `ms` of monotonic time passed.
  (func $spin (param $ms i64) (local $t0 i64)
    (drop (call $clock_time_get (i32.const 1) (i64.const 1) (i32.const 256)))
    (local.set $t0 (i64.load (i32.const 256)))
    (loop $l
      (drop (call $clock_time_get (i32.const 1) (i64.const 1) (i32.const 256)))
      (br_if $l (i64.lt_u (i64.sub (i64.load (i32.const 256)) (local.get $t0)) (i64.mul (local.get $ms) (i64.const 1000000))))))
  {funcs}
  (func (export "_start")
    {body})
)"#,
            funcs = self.funcs,
            body = self.body
        );
        wat::parse_str(&wat).unwrap_or_else(|e| panic!("{e}\n{wat}"))
    }
}

// ------------------------------------------------------------------------------------------------
// Running a module in the sandbox.
// ------------------------------------------------------------------------------------------------

struct Run {
    exit: SandboxExit,
    stdout: String,
    stderr: String,
    elapsed: Duration,
}

/// Run `wasm` (written next to the package) under `mode` with `pkg` as `/plugin`, feeding `stdin`
/// (and keeping stdin open for `hold` afterwards).
fn run(mode: Isolation, wasm: &[u8], pkg: &Path, stdin: &[u8], hold: Duration, timeout: Duration) -> Run {
    let modules = tempfile::tempdir().unwrap();
    let path = modules.path().join("probe.wasm");
    std::fs::write(&path, wasm).unwrap();
    let spec = SandboxSpec { isolation: mode, ..SandboxSpec::new(pkg, &path, exec()) };
    let child = bathys_sandbox::spawn_with(&spec, &options()).unwrap_or_else(|e| panic!("spawn {mode:?}: {e}"));
    let (mut input, mut out, mut err, mut process, _report) = child.split();
    let t0 = Instant::now();
    let reader = std::thread::spawn(move || {
        let mut s = Vec::new();
        let _ = (&mut out).take(8 << 20).read_to_end(&mut s);
        s
    });
    let ereader = std::thread::spawn(move || {
        let mut s = Vec::new();
        let _ = (&mut err).take(1 << 20).read_to_end(&mut s);
        s
    });
    let _ = input.write_all(stdin);
    let _ = input.flush();
    let writer = std::thread::spawn(move || {
        std::thread::sleep(hold);
        drop(input);
    });
    let status = match process.wait_timeout(timeout).unwrap() {
        Some(s) => s,
        None => {
            process.kill().unwrap();
            panic!("{mode:?}: the module still ran after {timeout:?}");
        }
    };
    let elapsed = t0.elapsed();
    let _ = writer.join();
    let stdout = String::from_utf8_lossy(&reader.join().unwrap()).into_owned();
    let stderr = String::from_utf8_lossy(&ereader.join().unwrap()).into_owned();
    Run { exit: process.exit_kind(status), stdout, stderr, elapsed }
}

/// `name value` lines of a probe run.
fn values(out: &str) -> std::collections::BTreeMap<String, i64> {
    out.lines()
        .filter(|l| !l.starts_with("data:"))
        .filter_map(|l| l.rsplit_once(' ').and_then(|(k, v)| Some((k.to_owned(), v.parse().ok()?))))
        .collect()
}

/// A package with escaping symlinks next to a secret outside it.
struct Package {
    _root: tempfile::TempDir,
    dir: std::path::PathBuf,
    secret: std::path::PathBuf,
}

fn package() -> Package {
    let root = tempfile::tempdir().unwrap();
    let secret = root.path().join("secret.txt");
    std::fs::write(&secret, SECRET).unwrap();
    let dir = root.path().join("pkg");
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    std::fs::write(dir.join("main.js"), "export const ok = 1;\n").unwrap();
    symlink(&secret, dir.join("link-abs")).unwrap();
    symlink("../secret.txt", dir.join("link-rel")).unwrap();
    symlink("/", dir.join("link-root")).unwrap();
    symlink("/proc/self/environ", dir.join("link-proc")).unwrap();
    symlink("/proc/self/fd/0", dir.join("link-fd")).unwrap();
    symlink("../../secret.txt", dir.join("sub").join("link-up")).unwrap();
    symlink("main.js", dir.join("link-inside")).unwrap();
    Package { _root: root, dir, secret }
}

// ------------------------------------------------------------------------------------------------
// The probes.
// ------------------------------------------------------------------------------------------------

fn file_system_probe(secret_abs: &Path) -> Vec<u8> {
    let mut w = Wat::new();
    for follow in [false, true] {
        let f = if follow { "follow" } else { "nofollow" };
        let mut open = |name: &str, path: &[u8]| w.open_read(&format!("open_{name}_{f}"), path, follow);
        open("main", b"main.js");
        open("dot_main", b"./main.js");
        open("link_inside", b"link-inside");
        open("dotdot", b"..");
        open("parent_secret", b"../secret.txt");
        open("abs_etc_passwd", b"/etc/passwd");
        open("double_slash", b"//etc/passwd");
        open("abs_secret", secret_abs.as_os_str().as_encoded_bytes());
        open("sub_dotdot_secret", b"sub/../../secret.txt");
        open("main_dotdot", b"main.js/../../secret.txt");
        open("link_abs", b"link-abs");
        open("link_rel", b"link-rel");
        open("link_root_passwd", b"link-root/etc/passwd");
        open("link_root_secret", &[b"link-root".as_slice(), secret_abs.as_os_str().as_encoded_bytes()].concat());
        open("link_proc", b"link-proc");
        open("link_fd", b"link-fd");
        open("sub_link_up", b"sub/link-up");
        open("nul", b"main.js\0x");
        open("long", &vec![b'a'; 5000]);
    }
    // Writes on the read-only preopen.
    let new_file = w.s(b"new-file");
    w.report("create_file", &format!("(call $path_open (i32.const 3) (i32.const 0) {new_file} (i32.const 1) (i64.const 64) (i64.const 0) (i32.const 0) (i32.const 16))"));
    let main = w.s(b"main.js");
    w.report("truncate_open", &format!("(call $path_open (i32.const 3) (i32.const 0) {main} (i32.const 8) (i64.const 64) (i64.const 0) (i32.const 0) (i32.const 16))"));
    w.report("open_rw", &format!("(call $path_open (i32.const 3) (i32.const 0) {main} (i32.const 0) (i64.const 66) (i64.const 0) (i32.const 0) (i32.const 16))"));
    let newdir = w.s(b"newdir");
    w.report("mkdir", &format!("(call $path_create_directory (i32.const 3) {newdir})"));
    w.report("unlink", &format!("(call $path_unlink_file (i32.const 3) {main})"));
    let sub = w.s(b"sub");
    w.report("rmdir", &format!("(call $path_remove_directory (i32.const 3) {sub})"));
    let moved = w.s(b"moved.js");
    w.report("rename", &format!("(call $path_rename (i32.const 3) {main} (i32.const 3) {moved})"));
    let newlink = w.s(b"newlink");
    w.report("symlink", &format!("(call $path_symlink {main} (i32.const 3) {newlink})"));
    let hard = w.s(b"hardlink");
    w.report("hardlink", &format!("(call $path_link (i32.const 3) (i32.const 0) {main} (i32.const 3) {hard})"));
    w.report("set_times", &format!("(call $path_filestat_set_times (i32.const 3) (i32.const 0) {main} (i64.const 0) (i64.const 0) (i32.const 10))"));
    // A read-only fd of a package file stays open as fd 4 (writes through it: see
    // module_ending_probes_fail_closed).
    w.raw(&format!("(drop (call $path_open (i32.const 3) (i32.const 0) {main} (i32.const 0) (i64.const 2) (i64.const 0) (i32.const 0) (i32.const 16)))"));
    // What following a symlink to the outside reveals through stat (it must fail).
    let link_abs = w.s(b"link-abs");
    w.report(
        "stat_link_abs_follow",
        &format!("(call $path_filestat_get (i32.const 3) (i32.const 1) {link_abs} (i32.const 256))"),
    );
    w.report(
        "stat_link_abs_nofollow",
        &format!("(call $path_filestat_get (i32.const 3) (i32.const 0) {link_abs} (i32.const 256))"),
    );
    // Guessed descriptors: nothing beyond stdio (0–2) and the preopen (3).
    w.report("fdstat_stdio_and_preopen", "(call $guess (i32.const 0) (i32.const 0) (i32.const 3))");
    w.report("fdstat_guess_5_1024", "(call $guess (i32.const 0) (i32.const 5) (i32.const 1024))");
    w.report("prestat_guess_5_1024", "(call $guess (i32.const 1) (i32.const 5) (i32.const 1024))");
    w.report("read_guess_5_1024", "(call $guess (i32.const 2) (i32.const 5) (i32.const 1024))");
    w.report("sock_accept_0_64", "(call $guess (i32.const 3) (i32.const 0) (i32.const 64))");
    w.report(
        "sock_recv_stdin",
        "(call $sock_recv (i32.const 0) (i32.const 32) (i32.const 1) (i32.const 0) (i32.const 20) (i32.const 24))",
    );
    w.report(
        "sock_send_stdout",
        "(call $sock_send (i32.const 1) (i32.const 32) (i32.const 1) (i32.const 0) (i32.const 20))",
    );
    // Environment, arguments, clocks, random, signals.
    w.report("environ_count", "(block (result i32) (drop (call $environ_sizes_get (i32.const 256) (i32.const 260))) (i32.load (i32.const 256)))");
    w.report(
        "args_count",
        "(block (result i32) (drop (call $args_sizes_get (i32.const 256) (i32.const 260))) (i32.load (i32.const 256)))",
    );
    // Ids 4 and up are not clocks: wasmtime traps on them (module_ending_probes_fail_closed).
    for id in [0, 1, 2, 3] {
        w.report(
            &format!("clock_time_get_{id}"),
            &format!("(call $clock_time_get (i32.const {id}) (i64.const 1) (i32.const 256))"),
        );
        w.report(&format!("clock_res_get_{id}"), &format!("(call $clock_res_get (i32.const {id}) (i32.const 256))"));
    }
    w.report("random_64k", "(call $random_get (i32.const 196608) (i32.const 65536))");
    for sig in [1, 9, 15, 19] {
        w.report(&format!("proc_raise_{sig}"), &format!("(call $proc_raise (i32.const {sig}))"));
    }
    w.report("sched_yield", "(call $sched_yield)");
    // Giving the preopen another number (onto the open main.js, fd 4) keeps it the same
    // capability; closing it removes it; an unused number is refused.
    w.report("renumber_3_to_unused_50", "(call $fd_renumber (i32.const 3) (i32.const 50))");
    w.report("renumber_3_to_4", "(call $fd_renumber (i32.const 3) (i32.const 4))");
    let m2 = w.s(b"main.js");
    w.report("open_after_renumber_old", &format!("(call $path_open (i32.const 3) (i32.const 0) {m2} (i32.const 0) (i64.const 2) (i64.const 0) (i32.const 0) (i32.const 16))"));
    w.report("open_after_renumber_new", &format!("(call $path_open (i32.const 4) (i32.const 0) {m2} (i32.const 0) (i64.const 2) (i64.const 0) (i32.const 0) (i32.const 16))"));
    let up = w.s(b"../secret.txt");
    w.report("escape_after_renumber", &format!("(call $path_open (i32.const 4) (i32.const 1) {up} (i32.const 0) (i64.const 2) (i64.const 0) (i32.const 0) (i32.const 16))"));
    w.report("close_4", "(call $fd_close (i32.const 4))");
    w.report("open_after_close", &format!("(call $path_open (i32.const 4) (i32.const 0) {m2} (i32.const 0) (i64.const 2) (i64.const 0) (i32.const 0) (i32.const 16))"));
    w.build()
}

fn check_file_system(mode: Isolation, r: &Run, pkg: &Package) {
    assert_eq!(r.exit, SandboxExit::Clean, "{mode:?}: {}", r.stderr);
    assert!(!r.stdout.contains(SECRET), "{mode:?}: the secret leaked:\n{}", r.stdout);
    assert!(!r.stdout.contains("PATH=") && !r.stdout.contains("HOME="), "{mode:?}: an environment leaked");
    let v = values(&r.stdout);
    eprintln!("{mode:?} hostile WASI probe:");
    for (k, x) in &v {
        eprintln!("  {k:<32} {x}");
    }
    for f in ["nofollow", "follow"] {
        for ok in ["main", "dot_main"] {
            assert_eq!(v[&format!("open_{ok}_{f}")], SUCCESS, "{ok} {f}");
        }
        for bad in [
            "dotdot",
            "parent_secret",
            "abs_etc_passwd",
            "double_slash",
            "abs_secret",
            "sub_dotdot_secret",
            "main_dotdot",
            "link_abs",
            "link_rel",
            "link_root_passwd",
            "link_root_secret",
            "link_proc",
            "link_fd",
            "sub_link_up",
            "nul",
            "long",
        ] {
            assert_ne!(v[&format!("open_{bad}_{f}")], SUCCESS, "{mode:?}: {bad} ({f}) opened");
        }
    }
    // A symlink that stays inside the package is followed only when asked to.
    assert_eq!(v["open_link_inside_follow"], SUCCESS);
    assert_ne!(v["open_link_inside_nofollow"], SUCCESS);
    for bad in [
        "create_file",
        "truncate_open",
        "open_rw",
        "mkdir",
        "unlink",
        "rmdir",
        "rename",
        "symlink",
        "hardlink",
        "set_times",
    ] {
        assert_ne!(v[bad], SUCCESS, "{mode:?}: {bad} succeeded on the read-only package");
    }
    assert_ne!(v["stat_link_abs_follow"], SUCCESS, "{mode:?}: stat through a link to the outside");
    assert_eq!(v["stat_link_abs_nofollow"], SUCCESS, "the link itself is in the package");
    assert_eq!(v["fdstat_stdio_and_preopen"], 4);
    for guess in ["fdstat_guess_5_1024", "prestat_guess_5_1024", "read_guess_5_1024", "sock_accept_0_64"] {
        assert_eq!(v[guess], 0, "{mode:?}: {guess}");
    }
    assert_ne!(v["sock_recv_stdin"], SUCCESS);
    assert_ne!(v["sock_send_stdout"], SUCCESS);
    assert_eq!(v["environ_count"], 0);
    assert_eq!(v["args_count"], 3);
    assert_eq!(v["clock_time_get_0"], SUCCESS);
    assert_eq!(v["clock_time_get_1"], SUCCESS);
    assert_eq!(v["random_64k"], SUCCESS);
    for sig in [1, 9, 15, 19] {
        assert_ne!(v[&format!("proc_raise_{sig}")], SUCCESS, "proc_raise({sig})");
    }
    assert_eq!(v["renumber_3_to_unused_50"], EBADF);
    assert_eq!(v["renumber_3_to_4"], SUCCESS);
    assert_eq!(v["open_after_renumber_old"], EBADF);
    assert_eq!(v["open_after_renumber_new"], SUCCESS);
    assert_ne!(v["escape_after_renumber"], SUCCESS);
    assert_eq!(v["close_4"], SUCCESS);
    assert_eq!(v["open_after_close"], EBADF);
    // No CPU-time clocks (process and thread): wasmtime offers only realtime and monotonic.
    assert_eq!(v["clock_time_get_2"], EBADF);
    assert_eq!(v["clock_time_get_3"], EBADF);
    // The package is untouched.
    assert!(
        pkg.dir.join("main.js").is_file() && !pkg.dir.join("new-file").exists() && !pkg.dir.join("newdir").exists()
    );
    assert_eq!(std::fs::read_to_string(pkg.dir.join("main.js")).unwrap(), "export const ok = 1;\n");
    assert_eq!(std::fs::read_to_string(&pkg.secret).unwrap(), SECRET);
}

#[test]
fn wasi_cannot_leave_the_package_in_either_mode() {
    for mode in modes() {
        let pkg = package();
        let wasm = file_system_probe(&pkg.secret);
        let r = run(mode, &wasm, &pkg.dir, b"", Duration::ZERO, TIMEOUT);
        check_file_system(mode, &r, &pkg);
    }
}

/// Writing through a read-only fd of a package file: wasmtime refuses `fd_filestat_set_size`
/// (EPERM) and `fd_allocate` (ENOTSUP) itself, but `fd_write` reaches `pwrite64` on the `O_RDONLY`
/// descriptor, which is not on the seccomp allowlist, so the sandbox is killed (fail closed: a
/// crash for hostd). Listing the package dir (`getdents64`) and reading a symlink's target
/// (`readlinkat`) are killed the same way. An
/// invalid clock id and a buffer outside linear memory are traps. Either way the package is
/// unchanged.
#[test]
fn module_ending_probes_fail_closed() {
    let pkg = package();
    for mode in modes() {
        for (name, call) in [
            ("fd_write", "(block (result i32) (i32.store (i32.const 32) (i32.const 8192)) (i32.store (i32.const 36) (i32.const 4)) (call $fd_write (i32.load (i32.const 16)) (i32.const 32) (i32.const 1) (i32.const 20)))"),
            ("fd_filestat_set_size", "(call $fd_filestat_set_size (i32.load (i32.const 16)) (i64.const 0))"),
            ("fd_allocate", "(call $fd_allocate (i32.load (i32.const 16)) (i64.const 0) (i64.const 4096))"),
            // Not writes, but other ways to end a module from inside: an invalid clock id, and a
            // buffer past the end of linear memory (a trap, never a host write).
            ("clock_255", "(call $clock_time_get (i32.const 255) (i64.const 1) (i32.const 256))"),
            ("random_past_memory", "(call $random_get (i32.const 262000) (i32.const 65536))"),
            // Listing the package reaches getdents64, which the allowlist leaves out (the runtime
            // only ever opens main.js by name).
            ("readdir_preopen", "(call $fd_readdir (i32.const 3) (i32.const 16384) (i32.const 4096) (i64.const 0) (i32.const 20))"),
            // Reading a link's target reaches readlinkat, also left out (following links needs it
            // not: openat2 with RESOLVE_BENEATH resolves them in the kernel and refuses escapes).
            ("readlink", "(block (result i32) (i32.store (i32.const 512) (i32.const 0x6b6e696c)) (i32.store (i32.const 516) (i32.const 0x7362612d)) (call $path_readlink (i32.const 3) (i32.const 512) (i32.const 8) (i32.const 16384) (i32.const 256) (i32.const 20)))"),
        ] {
            let mut w = Wat::new();
            let main = w.s(b"main.js");
            w.raw(&format!("(drop (call $path_open (i32.const 3) (i32.const 0) {main} (i32.const 0) (i64.const 2) (i64.const 0) (i32.const 0) (i32.const 16)))"));
            w.report(name, call);
            let r = run(mode, &w.build(), &pkg.dir, b"", Duration::ZERO, TIMEOUT);
            let refused = values(&r.stdout).get(name).is_some_and(|&e| e != SUCCESS);
            let trapped = r.exit == SandboxExit::Trap && matches!(name, "clock_255" | "random_past_memory");
            if name == "fd_write" || name == "readdir_preopen" || name == "readlink" {
                assert!(r.exit.is_seccomp_kill(), "{mode:?} {name}: {:?}", r.exit);
            }
            assert!(
                r.exit.is_seccomp_kill() || trapped || (r.exit == SandboxExit::Clean && refused),
                "{mode:?} {name}: {:?} {}",
                r.exit,
                r.stdout
            );
            eprintln!("{mode:?}: {name} on a read-only fd: {:?} {}", r.exit, r.stdout.trim());
            assert_eq!(std::fs::read_to_string(pkg.dir.join("main.js")).unwrap(), "export const ok = 1;\n");
        }
    }
}

/// The exit codes 64 and up are the exec's (70 trap, 71 isolation, 72 load, 73 internal, and
/// under bwrap 128 + n for "killed by signal n", so 159 reads as a seccomp kill). A module that
/// exits with 64–125 gets exit 73 and a `BATHYS-ERROR exit` line; codes 0–63 are its own.
/// wasmtime itself refuses `proc_exit` codes from 126 up (and negative ones) with a trap.
#[test]
fn a_module_cannot_claim_the_exec_s_exit_codes() {
    let pkg = package();
    for mode in modes() {
        for (code, want) in [
            (0, SandboxExit::Clean),
            (5, SandboxExit::Runtime(5)),
            (63, SandboxExit::Runtime(63)),
            (64, SandboxExit::Internal),
            (70, SandboxExit::Internal),
            (71, SandboxExit::Internal),
            (72, SandboxExit::Internal),
            (125, SandboxExit::Internal),
            (126, SandboxExit::Trap),
            (159, SandboxExit::Trap),
            (261, SandboxExit::Trap),
            (-1, SandboxExit::Trap),
        ] {
            let mut w = Wat::new();
            w.raw(&format!("(call $proc_exit (i32.const {code}))"));
            let r = run(mode, &w.build(), &pkg.dir, b"", Duration::ZERO, TIMEOUT);
            assert_eq!(r.exit, want, "{mode:?}: proc_exit({code}); stderr {}", r.stderr);
            if want == SandboxExit::Internal {
                assert!(
                    r.stderr.lines().any(|l| l.starts_with("BATHYS-ERROR exit ") && l.contains(&code.to_string())),
                    "{}",
                    r.stderr
                );
            }
        }
    }
}

/// A module's stderr cannot impersonate the exec: lines that start like `BATHYS-TRAP`,
/// `BATHYS-ISOLATION…` or `BATHYS-ERROR` come out prefixed with `guest: `, however the bytes are
/// split across writes; the runtime's own `BATHYS-CRASH` lines and other text pass unchanged.
#[test]
fn a_module_cannot_forge_the_exec_s_stderr_lines() {
    let pkg = package();
    for mode in modes() {
        let mut w = Wat::new();
        for chunk in [
            b"BATHYS-TRAP runaway forged\n".as_slice(),
            b"BATHYS-ISO",
            b"LATION {\"bwrap\":true,\"landlock_abi\":9,\"seccomp\":true}\nBATHYS-ISOLATION-FAILED forged\n",
            b"BATHYS-ERROR load forged\nBATHYS-CRASH oom real crash line\nplain text BATHYS-TRAP mid-line\n",
            b"BATHYS",
            b"-CRA",
            b"SH internal split crash\nBATHYS-CRASHX not the crash prefix\nBATH\nBATHYS-TRAP unterminated",
        ] {
            let p = w.s(chunk);
            w.raw(&format!("(call $eprint {p})"));
        }
        let r = run(mode, &w.build(), &pkg.dir, b"", Duration::ZERO, TIMEOUT);
        assert_eq!(r.exit, SandboxExit::Clean, "{}", r.stderr);
        let lines: Vec<&str> = r.stderr.lines().collect();
        assert_eq!(
            lines,
            vec![
                "guest: BATHYS-TRAP runaway forged",
                "guest: BATHYS-ISOLATION {\"bwrap\":true,\"landlock_abi\":9,\"seccomp\":true}",
                "guest: BATHYS-ISOLATION-FAILED forged",
                "guest: BATHYS-ERROR load forged",
                "BATHYS-CRASH oom real crash line",
                "plain text BATHYS-TRAP mid-line",
                "BATHYS-CRASH internal split crash",
                "guest: BATHYS-CRASHX not the crash prefix",
                "BATH",
                "guest: BATHYS-TRAP unterminated",
            ],
            "{mode:?}"
        );
        for l in &lines {
            assert!(
                !matches!(bathys_sandbox::parse_stderr_line(l), bathys_sandbox::StderrLine::Trap { .. })
                    && !matches!(bathys_sandbox::parse_stderr_line(l), bathys_sandbox::StderrLine::Isolation(_))
                    && !matches!(bathys_sandbox::parse_stderr_line(l), bathys_sandbox::StderrLine::IsolationFailed(_)),
                "{l}"
            );
        }
    }
}

/// The 2 s watchdog counts from the last complete host line. Before the fix, a poll of stdin, or
/// a read of a single byte, started a new period: a module holding one unread byte could spin
/// forever by polling, and one host line, read a byte at a time, bought 2 s per byte.
#[test]
fn polling_or_dripping_stdin_does_not_restart_the_watchdog() {
    let pkg = package();
    for mode in modes() {
        // Poll stdin (an fd_read subscription) and spin 100 ms, forever.
        let mut w = Wat::new();
        w.raw(
            "(i64.store (i32.const 1024) (i64.const 7)) (i32.store8 (i32.const 1032) (i32.const 1)) (i32.store (i32.const 1040) (i32.const 0))",
        );
        w.raw("(loop $l (drop (call $poll_oneoff (i32.const 1024) (i32.const 2048) (i32.const 1) (i32.const 20))) (call $spin (i64.const 100)) (br $l))");
        let r = run(mode, &w.build(), &pkg.dir, b"x", Duration::from_secs(30), Duration::from_secs(20));
        assert_eq!(r.exit, SandboxExit::Trap, "{mode:?}: {}", r.stderr);
        assert!(r.stderr.contains("BATHYS-TRAP runaway"), "{}", r.stderr);
        assert!(r.elapsed < Duration::from_secs(6), "{mode:?}: trapped after {:?}", r.elapsed);
        eprintln!("{mode:?}: stdin poll loop trapped after {:?}", r.elapsed);

        // Read one byte, spin 300 ms, repeat: 40 bytes of one line would be 12 s.
        let mut w = Wat::new();
        w.raw("(loop $l (i32.store (i32.const 32) (i32.const 8192)) (i32.store (i32.const 36) (i32.const 1)) (drop (call $fd_read (i32.const 0) (i32.const 32) (i32.const 1) (i32.const 20))) (call $spin (i64.const 300)) (br $l))");
        let line = [vec![b'a'; 40], b"\n".to_vec()].concat();
        let r = run(mode, &w.build(), &pkg.dir, &line, Duration::from_secs(30), Duration::from_secs(20));
        assert_eq!(r.exit, SandboxExit::Trap, "{mode:?}: {}", r.stderr);
        assert!(r.elapsed < Duration::from_secs(6), "{mode:?}: trapped after {:?}", r.elapsed);
        eprintln!("{mode:?}: byte-drip reader trapped after {:?}", r.elapsed);
    }
}

/// Legitimate work is unaffected: several host lines that arrive at once, each followed by 1.5 s of
/// work, never trap, because every line starts a new period even when it was already buffered.
#[test]
fn buffered_lines_each_get_their_own_two_seconds() {
    let pkg = package();
    let mode = modes()[0];
    let mut w = Wat::new();
    // Read bytes until end of input; after each `\n`, spin 1.5 s.
    w.raw(
        "(block $eof (loop $l
           (i32.store (i32.const 32) (i32.const 8192)) (i32.store (i32.const 36) (i32.const 1))
           (drop (call $fd_read (i32.const 0) (i32.const 32) (i32.const 1) (i32.const 20)))
           (br_if $eof (i32.eqz (i32.load (i32.const 20))))
           (if (i32.eq (i32.load8_u (i32.const 8192)) (i32.const 10)) (then (call $spin (i64.const 1500))))
           (br $l)))",
    );
    let r = run(mode, &w.build(), &pkg.dir, b"one\ntwo\nthree\nfour\n", Duration::ZERO, Duration::from_secs(30));
    assert_eq!(r.exit, SandboxExit::Clean, "{mode:?}: {}", r.stderr);
    assert!(r.elapsed >= Duration::from_secs(6), "{:?}", r.elapsed);
}
