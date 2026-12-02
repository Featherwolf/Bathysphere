// SPDX-License-Identifier: MIT
//! The Bathysphere plugin runtime (SPEC §5.2): one QuickJS instance that runs a plugin's bundled
//! `main.js` and talks to hostd over stdio, one JSON object per line.
//!
//! Shipping build: `cargo build -p bathys-runtime --target wasm32-wasip1 --profile release-wasm`
//! produces `bathys-runtime.wasm`, installed as `$prefix/share/bathysphere/runtime.wasm` and run
//! by `bathys-sandbox` in wasmtime with `/plugin` preopened. Native builds of the same binary are
//! used by the tests and by fake hosts (`--plugin-dir <dir>` points at the package directory).
//!
//! ## Lifecycle
//!
//! 1. Read the first line: it must be `init` (`manifest`, `api`, `locale`, `layers`, `settings`,
//!    optionally v1.1 `steamLanguage` and the runtime's `memoryLimitMb`).
//! 2. Compile `prelude.js` and `/plugin/<manifest.main>` (module), install `__bathys` and the web
//!    globals, evaluate `main.js`. Until its evaluation settles (top-level `await` is allowed),
//!    `result` and `timer` messages are processed and `invoke`s are queued.
//! 3. Write `{"t":"ready"}` (and a `debug` log line with start-up figures), then loop:
//!    run pending jobs → flush output → block reading the next line.
//! 4. `shutdown` or end of input: flush and exit 0.
//!
//! Calls made while `main.js` evaluates (for example `events.subscribe` at top level) are written
//! before `ready`, so hosts must answer calls from the first line on.
//!
//! ## Exit codes and crash lines
//!
//! | code | meaning |
//! |---|---|
//! | 0 | `shutdown` received or stdin closed |
//! | [`EXIT_USAGE`] (2) | bad command line |
//! | [`EXIT_PROTOCOL`] (3) | the first line is not a usable `init` |
//! | [`EXIT_LOAD`] (4) | `main.js` missing, failed to compile (syntax error, `import`), or threw while evaluating |
//! | [`EXIT_OOM`] (5) | the QuickJS heap limit was hit |
//! | [`EXIT_INTERNAL`] (6) | runtime bug |
//!
//! Every non-zero exit after the command line was accepted first writes a final
//! `{"t":"log","level":"error","msg":"runtime: <kind>: <message>"}` line to stdout and the line
//! `BATHYS-CRASH <kind> <message on one line>` to stderr (`kind` is `protocol`, `load`, `oom` or
//! `internal`), the runtime's counterpart of the sandbox's `BATHYS-TRAP`.

#![warn(missing_docs)]

pub mod alloc;
pub mod engine;
pub mod natives;
pub mod stack;
pub mod text;
pub mod urls;
pub mod wire;

use std::cell::RefCell;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Instant;

use bathys_proto::rpc::LineReader;

use engine::{BootInfo, Engine, Flow, Output};

/// Exit code: bad command line.
pub const EXIT_USAGE: i32 = 2;
/// Exit code: no usable `init`.
pub const EXIT_PROTOCOL: i32 = 3;
/// Exit code: `main.js` could not be loaded or threw while evaluating.
pub const EXIT_LOAD: i32 = 4;
/// Exit code: out of memory.
pub const EXIT_OOM: i32 = 5;
/// Exit code: internal error.
pub const EXIT_INTERNAL: i32 = 6;

/// Sandbox memory cap assumed when `init` has no `memoryLimitMb` (§5.2, from bathys-proto).
pub use bathys_proto::rpc::DEFAULT_MEMORY_LIMIT_MB;
/// Accepted `memoryLimitMb` range (§5.2, from bathys-proto).
pub use bathys_proto::rpc::MEMORY_LIMIT_MB_RANGE;
/// Part of the sandbox memory kept outside the QuickJS heap (§5.2: limit minus 8 MiB, from
/// bathys-proto) for the runtime's own buffers (1 MiB lines in and out), the wasm stack and data.
pub use bathys_proto::rpc::RUNTIME_RESERVED_MB;
/// Largest `main.js` the runtime loads.
pub const MAX_MAIN_BYTES: u64 = 8 * 1024 * 1024;
/// Default plugin directory (the sandbox's read-only preopen, §5.1).
pub const DEFAULT_PLUGIN_DIR: &str = "/plugin";

/// A fatal condition: the runtime writes a crash line and exits with [`Fatal::exit_code`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fatal {
    /// `protocol`, `load`, `oom` or `internal`.
    pub kind: &'static str,
    /// Human-readable reason.
    pub message: String,
}

impl Fatal {
    /// No usable `init`.
    pub fn protocol(message: String) -> Fatal {
        Fatal { kind: "protocol", message }
    }
    /// `main.js` could not be loaded or threw.
    pub fn load(message: String) -> Fatal {
        Fatal { kind: "load", message }
    }
    /// Heap limit reached.
    pub fn oom() -> Fatal {
        let message = if alloc::oom_native() {
            format!(
                "out of memory: a buffer of {} bytes outside the QuickJS heap could not be allocated in the sandbox's \
                 linear memory (heap limit {} KiB, peak use {} KiB)",
                alloc::oom_request(),
                alloc::limit() / 1024,
                alloc::peak() / 1024
            )
        } else {
            format!(
                "out of memory: the plugin's QuickJS heap reached its limit of {} KiB (a request for {} bytes was refused; peak use {} KiB)",
                alloc::limit() / 1024,
                alloc::oom_request(),
                alloc::peak() / 1024
            )
        };
        Fatal { kind: "oom", message }
    }
    /// Runtime bug.
    pub fn internal(message: String) -> Fatal {
        Fatal { kind: "internal", message }
    }
    /// The process exit code.
    pub fn exit_code(&self) -> i32 {
        match self.kind {
            "protocol" => EXIT_PROTOCOL,
            "load" => EXIT_LOAD,
            "oom" => EXIT_OOM,
            _ => EXIT_INTERNAL,
        }
    }
}

/// Command-line options.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    /// Directory holding the extracted package (`manifest.main` is relative to it).
    pub plugin_dir: PathBuf,
}

/// Parse the command line (without the program name). `Err` holds the text for stderr and the
/// exit code (0 for `--help`/`--version`).
pub fn parse_args<I: IntoIterator<Item = String>>(args: I) -> Result<Options, (String, i32)> {
    let usage = format!(
        "usage: bathys-runtime [--plugin-dir <dir>]\n\n\
         Bathysphere plugin runtime {}: speaks the SPEC §5.2 protocol on stdin/stdout.\n\
         --plugin-dir <dir>  package directory (default {DEFAULT_PLUGIN_DIR})",
        env!("CARGO_PKG_VERSION")
    );
    let mut plugin_dir = PathBuf::from(DEFAULT_PLUGIN_DIR);
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--plugin-dir" => match it.next() {
                Some(d) if !d.is_empty() => plugin_dir = PathBuf::from(d),
                _ => return Err((format!("--plugin-dir needs a directory\n{usage}"), EXIT_USAGE)),
            },
            s if s.starts_with("--plugin-dir=") => plugin_dir = PathBuf::from(&s["--plugin-dir=".len()..]),
            "-h" | "--help" => return Err((usage, 0)),
            "-V" | "--version" => return Err((format!("bathys-runtime {}", env!("CARGO_PKG_VERSION")), 0)),
            other => return Err((format!("unknown argument {other:?}\n{usage}"), EXIT_USAGE)),
        }
    }
    Ok(Options { plugin_dir })
}

/// Run the runtime over the given stdio; returns the exit code. Writes the crash lines.
pub fn run<R: BufRead>(opts: &Options, stdin: R, stdout: Box<dyn Write>, stderr: &mut dyn Write) -> i32 {
    let out = Rc::new(RefCell::new(Output::new(stdout)));
    let mut reader = LineReader::new(stdin);
    match run_inner(opts, &mut reader, &out) {
        Ok(()) => {
            out.borrow_mut().flush();
            0
        }
        Err(f) => {
            let msg = format!("runtime: {}: {}", f.kind, f.message);
            {
                let mut o = out.borrow_mut();
                let mut line = wire::log_line("error", &msg);
                line.push(b'\n');
                o.push_encoded(&line);
                o.flush();
            }
            let _ = writeln!(stderr, "BATHYS-CRASH {} {}", f.kind, crash_text(&f.message));
            f.exit_code()
        }
    }
}

/// Longest crash message on stderr (the stdout log line carries the full text, capped at 1 MiB).
pub const MAX_CRASH_TEXT_BYTES: usize = 4096;

/// The crash message as one stderr line: line breaks become ` | `, other control characters
/// spaces, cut at a character boundary to [`MAX_CRASH_TEXT_BYTES`]. Plugin text (a thrown message)
/// ends up here, so it must not be able to start a line of its own or flood the host's stderr.
pub fn crash_text(message: &str) -> String {
    let mut out = String::with_capacity(message.len().min(MAX_CRASH_TEXT_BYTES));
    for c in message.chars() {
        let piece = match c {
            '\n' => " | ",
            c if c.is_control() || c == '\u{2028}' || c == '\u{2029}' => " ",
            _ => "",
        };
        let add = if piece.is_empty() { c.len_utf8() } else { piece.len() };
        if out.len() + add > MAX_CRASH_TEXT_BYTES - 3 {
            out.push('…');
            break;
        }
        if piece.is_empty() {
            out.push(c);
        } else {
            out.push_str(piece);
        }
    }
    out
}

fn read_main(dir: &Path, main: &str) -> Result<Vec<u8>, Fatal> {
    let path = dir.join(main.strip_prefix("./").unwrap_or(main));
    let meta = std::fs::metadata(&path).map_err(|e| Fatal::load(format!("cannot open {}: {e}", path.display())))?;
    if !meta.is_file() {
        return Err(Fatal::load(format!("{} is not a regular file", path.display())));
    }
    if meta.len() > MAX_MAIN_BYTES {
        return Err(Fatal::load(format!(
            "{} is {} bytes; the runtime loads at most {MAX_MAIN_BYTES}",
            path.display(),
            meta.len()
        )));
    }
    std::fs::read(&path).map_err(|e| Fatal::load(format!("cannot read {}: {e}", path.display())))
}

/// Owns the engine until exit. Release builds skip QuickJS teardown (the process is exiting and
/// freeing a large heap object by object only costs time); debug builds free everything, so
/// QuickJS's leak assertions run in the tests.
struct Finish(Option<Engine>);

impl Drop for Finish {
    fn drop(&mut self) {
        if let Some(engine) = self.0.take() {
            if cfg!(debug_assertions) {
                drop(engine);
            } else {
                std::mem::forget(engine);
            }
        }
    }
}

fn run_inner<R: BufRead>(opts: &Options, reader: &mut LineReader<R>, out: &Rc<RefCell<Output>>) -> Result<(), Fatal> {
    let started = Instant::now();

    // 1. init
    let line = loop {
        match reader.read_line() {
            Ok(Some(l)) if l.iter().all(u8::is_ascii_whitespace) => continue,
            Ok(Some(l)) => break l,
            Ok(None) => return Err(Fatal::protocol("stdin closed before init".into())),
            Err(e) => return Err(Fatal::protocol(format!("reading init: {e}"))),
        }
    };
    let depth = bathys_proto::rpc::json_nesting_depth(&line);
    if depth > bathys_proto::rpc::MAX_JSON_DEPTH {
        return Err(Fatal::protocol(format!(
            "the init line nests {depth} arrays and objects; at most {} are allowed",
            bathys_proto::rpc::MAX_JSON_DEPTH
        )));
    }
    let init = wire::decode(&line).map_err(Fatal::protocol)?;
    if init.t != "init" {
        return Err(Fatal::protocol(format!("the first message must be init, got {:?}", &*init.t)));
    }
    let manifest_raw = init.manifest.ok_or_else(|| Fatal::protocol("init has no manifest".into()))?;
    let manifest: wire::ManifestView =
        serde_json::from_str(manifest_raw.get()).map_err(|e| Fatal::protocol(format!("init.manifest: {e}")))?;
    let main = manifest.main.unwrap_or_else(|| "main.js".into());
    wire::check_main_path(&main).map_err(Fatal::protocol)?;
    let mb = init.memory_limit_mb.unwrap_or(DEFAULT_MEMORY_LIMIT_MB);
    if !MEMORY_LIMIT_MB_RANGE.contains(&mb) {
        return Err(Fatal::protocol(format!(
            "init.memoryLimitMb {mb} is outside {}..={}",
            MEMORY_LIMIT_MB_RANGE.start(),
            MEMORY_LIMIT_MB_RANGE.end()
        )));
    }
    let heap_limit = (mb - RUNTIME_RESERVED_MB) as usize * 1024 * 1024;
    let layers = init.layers.map(|r| r.get()).unwrap_or("{}");
    let api = init.api.as_deref().unwrap_or(bathys_proto::HOST_API_VERSION_STR);
    let locale = init.locale.as_deref().unwrap_or("en");
    let info =
        BootInfo { manifest: manifest_raw.get(), layers, locale, api, steam_language: init.steam_language.as_deref() };

    // 2. compile, install, evaluate
    let source = read_main(&opts.plugin_dir, &main)?;
    let (engine, compiled) = Engine::new(heap_limit, out.clone(), source, &main)?;
    let mut engine = Finish(Some(engine));
    let engine = engine.0.as_mut().expect("engine just created");
    let compiled_at = started.elapsed();
    let promise = engine.boot(compiled, &info)?;
    if api.split('.').next() != bathys_proto::HOST_API_VERSION_STR.split('.').next() {
        engine.log(
            "warn",
            &format!(
                "runtime: init.api {api:?} differs in major version from this runtime's {}",
                bathys_proto::HOST_API_VERSION_STR
            ),
        );
    }
    loop {
        // Check main.js's outcome before reporting rejections: when it threw, the rejections of
        // the module's evaluation promises are the crash, not "unhandled".
        engine.drain_jobs()?;
        let done = engine.main_state(&promise)?;
        engine.report_rejections()?;
        if done {
            break;
        }
        if !engine.flush() {
            return Ok(());
        }
        match reader.read_line() {
            Ok(None) => return Ok(()),
            Ok(Some(l)) if l.iter().all(u8::is_ascii_whitespace) => {}
            Ok(Some(l)) => {
                if let Flow::Shutdown = engine.dispatch(&l, false)? {
                    return Ok(());
                }
            }
            Err(e) => engine.log("error", &format!("runtime: ignoring an unreadable host line: {e}")),
        }
    }
    drop(promise);

    // 3. ready
    if !engine.has_invoke_handler() {
        engine.log(
            "warn",
            "runtime: main.js registered no invoke handler (__bathys.onInvoke); invokes will fail with EPLUGIN",
        );
    }
    engine.send_ready();
    if let Err(why) = &engine.stack_budget {
        engine.log("warn", &format!("runtime: deep recursion will trap instead of throwing a RangeError: {why}"));
    }
    engine.gc();
    engine.log(
        "debug",
        &format!(
            "runtime: ready in {:.1} ms (compile {:.1} ms), QuickJS heap {} KiB of {} KiB",
            started.elapsed().as_secs_f64() * 1000.0,
            compiled_at.as_secs_f64() * 1000.0,
            alloc::used() / 1024,
            alloc::limit() / 1024
        ),
    );
    for l in engine.take_early_invokes() {
        engine.run_jobs()?;
        if let Flow::Shutdown = engine.dispatch(&l, true)? {
            return Ok(());
        }
    }

    // 4. loop
    loop {
        engine.run_jobs()?;
        if !engine.flush() {
            return Ok(());
        }
        match reader.read_line() {
            Ok(None) => return Ok(()),
            Ok(Some(l)) if l.iter().all(u8::is_ascii_whitespace) => {}
            Ok(Some(l)) => {
                if let Flow::Shutdown = engine.dispatch(&l, true)? {
                    engine.run_jobs()?;
                    return Ok(());
                }
            }
            Err(e) => engine.log("error", &format!("runtime: ignoring an unreadable host line: {e}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Result<Options, (String, i32)> {
        parse_args(a.iter().map(|s| s.to_string()))
    }

    #[test]
    fn command_line() {
        assert_eq!(args(&[]).unwrap().plugin_dir, PathBuf::from("/plugin"));
        assert_eq!(args(&["--plugin-dir", "/x"]).unwrap().plugin_dir, PathBuf::from("/x"));
        assert_eq!(args(&["--plugin-dir=/y"]).unwrap().plugin_dir, PathBuf::from("/y"));
        assert_eq!(args(&["--plugin-dir"]).unwrap_err().1, EXIT_USAGE);
        assert_eq!(args(&["--nope"]).unwrap_err().1, EXIT_USAGE);
        assert_eq!(args(&["--help"]).unwrap_err().1, 0);
        assert!(args(&["--version"]).unwrap_err().0.starts_with("bathys-runtime "));
    }

    #[test]
    fn crash_text_is_one_bounded_line() {
        assert_eq!(crash_text("a\nb\r\x1b[31mc\u{2028}d"), "a | b  [31mc d");
        let long = crash_text(&"é".repeat(10_000));
        assert!(long.len() <= MAX_CRASH_TEXT_BYTES && long.ends_with('…'));
        let forged = crash_text("x\nBATHYS-TRAP runaway forged\nBATHYS-ISOLATION {}");
        assert!(!forged.contains('\n'));
    }

    #[test]
    fn fatal_codes() {
        assert_eq!(Fatal::protocol(String::new()).exit_code(), EXIT_PROTOCOL);
        assert_eq!(Fatal::load(String::new()).exit_code(), EXIT_LOAD);
        assert_eq!(Fatal::internal(String::new()).exit_code(), EXIT_INTERNAL);
        assert_eq!(Fatal { kind: "oom", message: String::new() }.exit_code(), EXIT_OOM);
    }
}
