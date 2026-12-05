// SPDX-License-Identifier: MIT
//! QuickJS setup and the event loop (§5.2).
//!
//! ## No parser in the plugin's context
//!
//! QuickJS can only parse source in a context that has the `Eval` intrinsic, and that intrinsic
//! is what `eval`, `new Function(...)` (and the async/generator variants) and dynamic `import()`
//! of source need too. So the runtime uses two contexts on one QuickJS runtime:
//!
//! 1. a short-lived **compile context** (with `Eval`) compiles `prelude.js` and `main.js` to
//!    bytecode and is dropped;
//! 2. the **plugin context** (no `Eval`) loads that bytecode and runs it. Any attempt to compile
//!    code there fails inside QuickJS ("eval is not supported"), whatever the plugin does to the
//!    globals; the prelude also replaces `eval` and the constructors with functions that throw a
//!    clear `EvalError`.
//!
//! Static imports are resolved while compiling and dynamic ones when they run; both reach
//! `deny_module_loader`, which refuses every module (§3.1: `main.js` is one bundled module).
//!
//! ## Memory
//!
//! QuickJS allocates through [`LimitedAllocator`] (heap cap from `init`); once it refuses an
//! allocation the interrupt handler stops running JavaScript and the loop exits with a crash
//! line. The GC threshold starts at [`INITIAL_GC_THRESHOLD`] and is capped every turn so that a
//! cycle collection always runs before the heap limit is reached.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr, CString};
use std::io::Write;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};

use bathys_proto::manifest::Surface;
use bathys_proto::rpc::{
    encode_line, json_nesting_depth, ErrorCode, RuntimeToHost, MAX_ACTIVE_TIMERS, MAX_JSON_DEPTH, MAX_LINE_BYTES,
    MAX_MESSAGE_ID, MAX_PARTS_BYTES, MAX_TIMER_MS,
};
use rquickjs::context::intrinsic;
use rquickjs::promise::PromiseState;
use rquickjs::{qjs, Array, Context, Ctx, Function, Object, Persistent, Promise, Runtime, Value};

use crate::alloc::{self, LimitedAllocator};
use crate::{natives, stack, wire, Fatal};

/// Stack limit for QuickJS (§5.2: 512 KiB). Natively `JS_SetMaxStackSize`; on wasm32 the shadow
/// stack is this size (`build.rs`) and [`stack::arm`] turns QuickJS's check on below it, so deep
/// recursion is a catchable `RangeError` on both.
pub const STACK_SIZE: usize = 512 * 1024;

/// Deepest nesting of arrays and objects a plugin's `JSON.parse` accepts (prelude). QuickJS's JSON
/// parser recurses on the wasm stack, out of reach of the stack check, so this bound is what keeps a
/// deep text from trapping the sandbox; real data stays far below it. Protocol lines in both
/// directions have the lower bound [`MAX_JSON_DEPTH`] (§5.2: 128 levels, envelope included).
pub const JSON_PARSE_MAX_DEPTH: usize = 1000;

/// GC threshold at start: high enough that loading a bundled plugin does not run the cycle
/// collector over and over, low next to the heap cap. Reference counting frees acyclic garbage
/// immediately; the threshold only paces cycle collection.
pub const INITIAL_GC_THRESHOLD: usize = 2 * 1024 * 1024;

/// Flush the output buffer early once it holds this much.
const FLUSH_AT: usize = 256 * 1024;

/// Invokes received before `ready` are kept (in order) up to these limits.
const MAX_EARLY_INVOKES: usize = 64;
const MAX_EARLY_INVOKE_BYTES: usize = 4 * 1024 * 1024;

/// Largest integer JavaScript numbers hold exactly (ids beyond it cannot round-trip).
const MAX_SAFE_ID: u64 = (1 << 53) - 1;

/// Error codes a rejected invoke handler's `code` may carry through (anything else is EPLUGIN).
pub fn error_codes() -> Vec<&'static str> {
    ErrorCode::ALL.iter().map(|c| c.as_str()).collect()
}

/// Surfaces `pushTree` accepts (§5.2, `modal` included).
pub fn surfaces() -> Vec<&'static str> {
    Surface::ALL.iter().map(|s| s.as_str()).collect()
}

/// Set while compiling, so the module loader can tell static from dynamic imports.
static COMPILING: AtomicBool = AtomicBool::new(false);

const PRELUDE: &str = concat!(include_str!("js/prelude.js"), "\0");

// ---------------------------------------------------------------------------------------------
// Output
// ---------------------------------------------------------------------------------------------

/// Buffered stdout. Lines accumulate during a turn and are written when the loop flushes (or
/// earlier when the buffer grows past `FLUSH_AT` (256 KiB)).
pub struct Output {
    buf: Vec<u8>,
    sink: Box<dyn Write>,
    broken: bool,
}

impl Output {
    /// Output over `sink`.
    pub fn new(sink: Box<dyn Write>) -> Output {
        Output { buf: Vec::with_capacity(16 * 1024), sink, broken: false }
    }

    /// A JSON line built by the prelude (see [`wire::push_json_line`]).
    pub fn push_json(&mut self, json: &[u8]) -> Result<(), wire::LineRefused> {
        wire::push_json_line(&mut self.buf, json)?;
        self.buf.push(b'\n');
        self.maybe_flush();
        Ok(())
    }

    /// A log line (see [`wire::push_log_line`]).
    pub fn push_log(&mut self, level: &str, msg: &[u8], total_units: usize, cut: bool) {
        wire::push_log_line(&mut self.buf, level, msg, total_units, cut);
        self.buf.push(b'\n');
        self.maybe_flush();
    }

    /// A complete line (including `\n`) encoded by `bathys_proto`.
    pub fn push_encoded(&mut self, line: &[u8]) {
        debug_assert!(line.ends_with(b"\n") && line.len() <= MAX_LINE_BYTES + 1);
        self.buf.extend_from_slice(line);
        self.maybe_flush();
    }

    fn maybe_flush(&mut self) {
        if self.buf.len() >= FLUSH_AT {
            self.flush();
        }
    }

    /// Write everything buffered. A failed write (the host closed the pipe) marks the output
    /// broken; later output is dropped and [`Output::is_broken`] tells the loop to stop.
    pub fn flush(&mut self) {
        if !self.broken && !self.buf.is_empty() {
            if self.sink.write_all(&self.buf).and_then(|()| self.sink.flush()).is_err() {
                self.broken = true;
            }
        } else if !self.broken {
            let _ = self.sink.flush();
        }
        self.buf.clear();
        if self.buf.capacity() > 4 * FLUSH_AT {
            self.buf.shrink_to(16 * 1024);
        }
    }

    /// Has a write failed?
    pub fn is_broken(&self) -> bool {
        self.broken
    }
}

// ---------------------------------------------------------------------------------------------
// Module loader
// ---------------------------------------------------------------------------------------------

unsafe extern "C" fn deny_module_loader(
    ctx: *mut qjs::JSContext,
    module_name: *const c_char,
    _opaque: *mut c_void,
) -> *mut qjs::JSModuleDef {
    // SAFETY: QuickJS passes a NUL-terminated module name.
    let name = unsafe { CStr::from_ptr(module_name) }.to_string_lossy();
    let msg = if COMPILING.load(Ordering::Relaxed) {
        format!(
            "static import of {name:?} is not supported: main.js must be one bundled ES module without imports \
             (SPEC §3.1; build the plugin with `bathys-plugin build`)"
        )
    } else {
        format!("dynamic import({name:?}) is not supported in the Bathysphere plugin runtime (SPEC §5.2)")
    };
    let msg = CString::new(msg.replace('\0', "")).unwrap_or_default();
    // SAFETY: valid context; "%s" consumes exactly one C string argument.
    unsafe { qjs::JS_ThrowTypeError(ctx, c"%s".as_ptr(), msg.as_ptr()) };
    std::ptr::null_mut()
}

// ---------------------------------------------------------------------------------------------
// Compilation
// ---------------------------------------------------------------------------------------------

/// Text of the pending exception of `ctx` (compile context: no prelude formatter available).
fn exception_text(ctx: &Ctx<'_>) -> String {
    let e = ctx.catch();
    if let Some(obj) = e.as_object() {
        let get = |k: &str| -> Option<String> {
            let v: Value = obj.get(k).ok()?;
            let s = v.as_string()?;
            natives::lossy(ctx, s).ok()
        };
        let name = get("name").unwrap_or_else(|| "Error".into());
        let message = get("message").unwrap_or_default();
        let stack = get("stack").unwrap_or_default();
        let head = if message.is_empty() { name } else { format!("{name}: {message}") };
        let stack = stack.trim_end();
        if stack.is_empty() {
            head
        } else {
            format!("{head}\n{stack}")
        }
    } else if let Some(s) = e.as_string() {
        natives::lossy(ctx, s).unwrap_or_default()
    } else {
        format!("{e:?}")
    }
}

/// Compile `source` (NUL-terminated) in `ctx` and return its bytecode.
fn compile(ctx: &Ctx<'_>, source: &[u8], filename: &CStr, flags: u32) -> Result<Vec<u8>, String> {
    debug_assert_eq!(source.last(), Some(&0));
    let raw = ctx.as_raw().as_ptr();
    COMPILING.store(true, Ordering::Relaxed);
    // SAFETY: `source` is NUL-terminated and `len` excludes the NUL, as JS_Eval requires.
    let val = unsafe {
        qjs::JS_Eval(
            raw,
            source.as_ptr().cast(),
            (source.len() - 1) as _,
            filename.as_ptr(),
            (flags | qjs::JS_EVAL_FLAG_COMPILE_ONLY) as i32,
        )
    };
    COMPILING.store(false, Ordering::Relaxed);
    // SAFETY: `val` is an owned value of `raw`.
    if unsafe { qjs::JS_IsException(val) } {
        return Err(exception_text(ctx));
    }
    let mut size: qjs::size_t = 0;
    // SAFETY: `val` is a compiled function or module; the returned buffer is owned by us.
    let buf = unsafe { qjs::JS_WriteObject(raw, &mut size, val, qjs::JS_WRITE_OBJ_BYTECODE as i32) };
    // SAFETY: we own `val`.
    unsafe { qjs::JS_FreeValue(raw, val) };
    if buf.is_null() {
        return Err(exception_text(ctx));
    }
    // SAFETY: JS_WriteObject returned `size` bytes at `buf`, freed with js_free.
    let bytes = unsafe { std::slice::from_raw_parts(buf, size as usize) }.to_vec();
    unsafe { qjs::js_free(raw, buf.cast()) };
    Ok(bytes)
}

/// Bytecode of the prelude script and of `main.js`.
pub struct Compiled {
    prelude: Vec<u8>,
    main: Vec<u8>,
}

// ---------------------------------------------------------------------------------------------
// Engine
// ---------------------------------------------------------------------------------------------

/// What [`Engine::boot`] needs from `init`.
pub struct BootInfo<'a> {
    /// Raw manifest JSON.
    pub manifest: &'a str,
    /// Raw layers JSON.
    pub layers: &'a str,
    /// `init.locale`.
    pub locale: &'a str,
    /// `init.api`.
    pub api: &'a str,
    /// `init.steamLanguage`.
    pub steam_language: Option<&'a str>,
    /// `init.utcOffsetMin`.
    pub utc_offset_min: Option<i32>,
    /// Raw `init.utcOffsets` JSON.
    pub utc_offsets: Option<&'a str>,
}

struct Hooks {
    result: Persistent<Function<'static>>,
    invoke: Persistent<Function<'static>>,
    timer: Persistent<Function<'static>>,
    zone: Persistent<Function<'static>>,
    report_error: Persistent<Function<'static>>,
    has_invoke_handler: Persistent<Function<'static>>,
    pending: Persistent<Function<'static>>,
}

struct Rejection {
    key: usize,
    reason: Persistent<Value<'static>>,
}

/// Flow after one host line.
pub enum Flow {
    /// Keep going.
    Continue,
    /// `shutdown` received.
    Shutdown,
}

/// One QuickJS runtime with the plugin context.
pub struct Engine {
    rt: Runtime,
    ctx: Context,
    hooks: Option<Hooks>,
    out: Rc<RefCell<Output>>,
    rejections: Rc<RefCell<Vec<Rejection>>>,
    ignore_rejection: Option<usize>,
    early_invokes: Vec<Vec<u8>>,
    early_invoke_bytes: usize,
    /// The `part` lines received so far for each pending call, joined (§5.5).
    parts: HashMap<u64, String>,
    /// Outcome of [`stack::arm`]: the recursion budget, or why it could not be set.
    pub stack_budget: Result<usize, String>,
}

impl Drop for Engine {
    fn drop(&mut self) {
        // Persistent handles must go before the context and runtime they point into.
        self.hooks = None;
        self.rejections.borrow_mut().clear();
    }
}

fn value_key(v: &Value<'_>) -> usize {
    // SAFETY: reading the pointer bits of a live value; only used as an identity key.
    unsafe { qjs::JS_VALUE_GET_PTR(v.as_raw()) as usize }
}

fn internal(e: rquickjs::Error) -> Fatal {
    if alloc::oom_hit() {
        Fatal::oom()
    } else {
        Fatal::internal(format!("QuickJS: {e}"))
    }
}

impl Engine {
    /// Create the QuickJS runtime with a heap limit of `heap_limit` bytes and compile `main_src`.
    pub fn new(
        heap_limit: usize,
        out: Rc<RefCell<Output>>,
        main_src: Vec<u8>,
        main_name: &str,
    ) -> Result<(Engine, Compiled), Fatal> {
        let rt = Runtime::new_with_alloc(LimitedAllocator::new(heap_limit)).map_err(internal)?;
        rt.set_max_stack_size(STACK_SIZE);
        rt.set_gc_threshold(INITIAL_GC_THRESHOLD);
        rt.set_interrupt_handler(Some(Box::new(alloc::oom_hit)));

        let rejections: Rc<RefCell<Vec<Rejection>>> = Rc::default();
        let tracked = rejections.clone();
        rt.set_host_promise_rejection_tracker(Some(Box::new(move |ctx, promise, reason, is_handled| {
            let key = value_key(&promise);
            let mut list = tracked.borrow_mut();
            if is_handled {
                list.retain(|r| r.key != key);
            } else {
                list.push(Rejection { key, reason: Persistent::save(&ctx, reason) });
            }
        })));

        // Compile in a throwaway context that has a parser.
        let compiler = Context::full(&rt).map_err(internal)?;
        // SAFETY: the runtime just created on this thread; nothing runs in it yet.
        let stack_budget = unsafe { stack::arm(compiler.get_runtime_ptr()) };
        // SAFETY: the runtime pointer is live; the loader is a plain function without state.
        unsafe {
            qjs::JS_SetModuleLoaderFunc(
                compiler.get_runtime_ptr(),
                None,
                Some(deny_module_loader),
                std::ptr::null_mut(),
            )
        };
        let compiled = compiler.with(|ctx| -> Result<Compiled, Fatal> {
            let prelude = compile(
                &ctx,
                PRELUDE.as_bytes(),
                c"<bathys:prelude>",
                qjs::JS_EVAL_TYPE_GLOBAL | qjs::JS_EVAL_FLAG_STRICT,
            )
            .map_err(|e| Fatal::internal(format!("prelude failed to compile: {e}")))?;
            let mut src = main_src;
            src.push(0);
            let name = CString::new(main_name).map_err(|_| Fatal::load("manifest.main contains NUL".into()))?;
            let main = compile(&ctx, &src, &name, qjs::JS_EVAL_TYPE_MODULE).map_err(|e| {
                if alloc::oom_hit() {
                    Fatal::oom()
                } else {
                    Fatal::load(format!("{main_name} failed to compile: {e}"))
                }
            })?;
            Ok(Compiled { prelude, main })
        })?;
        drop(compiler);

        // The plugin's context: every standard intrinsic except the parser (and `performance`,
        // which §5.2 does not list).
        let ctx = Context::custom::<(
            intrinsic::Date,
            intrinsic::RegExpCompiler,
            intrinsic::RegExp,
            intrinsic::Json,
            intrinsic::Proxy,
            intrinsic::MapSet,
            intrinsic::TypedArrays,
            intrinsic::Promise,
            intrinsic::BigInt,
            intrinsic::WeakRef,
        )>(&rt)
        .map_err(internal)?;
        rt.run_gc();

        Ok((
            Engine {
                rt,
                ctx,
                hooks: None,
                out,
                rejections,
                ignore_rejection: None,
                early_invokes: Vec::new(),
                early_invoke_bytes: 0,
                parts: HashMap::new(),
                stack_budget,
            },
            compiled,
        ))
    }

    /// Run the prelude (`install(native, boot)`) and evaluate `main.js`. Returns the module
    /// evaluation promise, to be awaited with [`Engine::main_state`].
    pub fn boot(&mut self, compiled: Compiled, info: &BootInfo<'_>) -> Result<Persistent<Promise<'static>>, Fatal> {
        let out = self.out.clone();
        let ctx_handle = self.ctx.clone();
        let (hooks, promise, key) =
            ctx_handle.with(|ctx| -> Result<(Hooks, Persistent<Promise<'static>>, usize), Fatal> {
                let raw = ctx.as_raw().as_ptr();
                // Prelude: read the script bytecode and run it; its completion value is `install`.
                // SAFETY: bytecode produced by JS_WriteObject in this runtime.
                let val = unsafe {
                    qjs::JS_ReadObject(
                        raw,
                        compiled.prelude.as_ptr(),
                        compiled.prelude.len() as _,
                        qjs::JS_READ_OBJ_BYTECODE as i32,
                    )
                };
                if unsafe { qjs::JS_IsException(val) } {
                    return Err(Fatal::internal(format!("prelude bytecode: {}", exception_text(&ctx))));
                }
                // SAFETY: JS_EvalFunction takes ownership of `val`.
                let installer = unsafe { qjs::JS_EvalFunction(raw, val) };
                if unsafe { qjs::JS_IsException(installer) } {
                    return Err(Fatal::internal(format!("prelude: {}", exception_text(&ctx))));
                }
                // SAFETY: owned value of this context.
                let installer = unsafe { Value::from_raw(ctx.clone(), installer) };
                let installer = installer
                    .into_function()
                    .ok_or_else(|| Fatal::internal("prelude did not return install()".into()))?;

                let native = natives::build(&ctx, &out).map_err(internal)?;
                let boot = Self::boot_object(&ctx, info)?;
                let hooks: Object = match installer.call((native, boot)) {
                    Ok(h) => h,
                    Err(rquickjs::Error::Exception) => {
                        return Err(Fatal::internal(format!("prelude install(): {}", exception_text(&ctx))))
                    }
                    Err(e) => return Err(internal(e)),
                };
                let get = |name: &str| -> Result<Persistent<Function<'static>>, Fatal> {
                    let f: Function = hooks.get(name).map_err(internal)?;
                    Ok(Persistent::save(&ctx, f))
                };
                let hooks = Hooks {
                    result: get("result")?,
                    invoke: get("invoke")?,
                    timer: get("timer")?,
                    zone: get("zone")?,
                    report_error: get("reportError")?,
                    has_invoke_handler: get("hasInvokeHandler")?,
                    pending: get("pending")?,
                };

                // main.js: load, resolve (it has no imports: compiling refused them) and evaluate,
                // exactly as quickjs-libc's js_std_eval_binary does.
                // SAFETY: bytecode produced by JS_WriteObject in this runtime.
                let module = unsafe {
                    qjs::JS_ReadObject(
                        raw,
                        compiled.main.as_ptr(),
                        compiled.main.len() as _,
                        qjs::JS_READ_OBJ_BYTECODE as i32,
                    )
                };
                if unsafe { qjs::JS_IsException(module) } {
                    return Err(Fatal::load(format!("main.js: {}", exception_text(&ctx))));
                }
                // SAFETY: `module` is the module value JS_ReadObject returned.
                if unsafe { qjs::JS_ResolveModule(raw, module) } < 0 {
                    unsafe { qjs::JS_FreeValue(raw, module) };
                    return Err(Fatal::load(format!("main.js: {}", exception_text(&ctx))));
                }
                // SAFETY: JS_EvalFunction takes ownership of `module` and returns the evaluation promise.
                let promise = unsafe { qjs::JS_EvalFunction(raw, module) };
                if unsafe { qjs::JS_IsException(promise) } {
                    let text = exception_text(&ctx);
                    return Err(if alloc::oom_hit() {
                        Fatal::oom()
                    } else {
                        Fatal::load(format!("main.js threw: {text}"))
                    });
                }
                // SAFETY: owned value of this context.
                let promise = unsafe { Value::from_raw(ctx.clone(), promise) };
                let promise = promise
                    .into_promise()
                    .ok_or_else(|| Fatal::internal("module evaluation returned no promise".into()))?;
                let key = value_key(promise.as_value());
                Ok((hooks, Persistent::save(&ctx, promise), key))
            })?;
        self.ignore_rejection = Some(key);
        self.hooks = Some(hooks);
        Ok(promise)
    }

    fn boot_object<'js>(ctx: &Ctx<'js>, info: &BootInfo<'_>) -> Result<Object<'js>, Fatal> {
        let boot = Object::new(ctx.clone()).map_err(internal)?;
        let parse = |what: &str, text: &str| -> Result<Value<'js>, Fatal> {
            // run_inner already refused an init line deeper than MAX_JSON_DEPTH; checked again
            // here because QuickJS's parser recurses on the wasm stack.
            if !wire::json_depth_ok(text.as_bytes(), MAX_JSON_DEPTH) {
                return Err(Fatal::protocol(format!("init.{what} nests deeper than {MAX_JSON_DEPTH} levels")));
            }
            ctx.json_parse(text).map_err(|_| Fatal::protocol(format!("init.{what} is not valid JSON")))
        };
        let manifest = parse("manifest", info.manifest)?;
        let layers = parse("layers", info.layers)?;
        let set = |k: &str, v: Value<'js>| boot.set(k, v).map_err(internal);
        set("manifest", manifest)?;
        set("layers", layers)?;
        let string = |s: &str| -> Result<Value<'js>, Fatal> {
            Ok(rquickjs::String::from_str(ctx.clone(), s).map_err(internal)?.into_value())
        };
        set("locale", string(info.locale)?)?;
        set("api", string(info.api)?)?;
        if let Some(l) = info.steam_language {
            set("steamLanguage", string(l)?)?;
        }
        let num = |n: f64| Value::new_number(ctx.clone(), n);
        if let Some(m) = info.utc_offset_min {
            set("utcOffsetMin", num(m.into()))?;
        }
        if let Some(o) = info.utc_offsets {
            set("utcOffsets", parse("utcOffsets", o)?)?;
        }
        set("maxLineBytes", num(MAX_LINE_BYTES as f64))?;
        set("maxTimerMs", num(MAX_TIMER_MS as f64))?;
        set("maxActiveTimers", num(MAX_ACTIVE_TIMERS as f64))?;
        set("maxMessageId", num(MAX_MESSAGE_ID as f64))?;
        set("maxJsonDepth", num(JSON_PARSE_MAX_DEPTH as f64))?;
        set("maxLineDepth", num(MAX_JSON_DEPTH as f64))?;
        let list = |items: &[&str]| -> Result<Value<'js>, Fatal> {
            let arr = Array::new(ctx.clone()).map_err(internal)?;
            for (i, s) in items.iter().enumerate() {
                arr.set(i, *s).map_err(internal)?;
            }
            Ok(arr.into_value())
        };
        set("errorCodes", list(&error_codes())?)?;
        set("surfaces", list(&surfaces())?)?;
        set("logLevels", list(&["debug", "info", "warn", "error"])?)?;
        Ok(boot)
    }

    /// State of the `main.js` evaluation: `Ok(true)` done, `Ok(false)` still pending (top-level
    /// await), `Err` when it threw.
    pub fn main_state(&self, promise: &Persistent<Promise<'static>>) -> Result<bool, Fatal> {
        self.ctx.with(|ctx| {
            let p = promise.clone().restore(&ctx).map_err(internal)?;
            match p.state() {
                PromiseState::Pending => Ok(false),
                PromiseState::Resolved => Ok(true),
                PromiseState::Rejected => {
                    if alloc::oom_hit() {
                        return Err(Fatal::oom());
                    }
                    let reason = match p.result::<Value>() {
                        Some(Err(rquickjs::Error::Exception)) => ctx.catch(),
                        _ => Value::new_undefined(ctx.clone()),
                    };
                    Err(Fatal::load(format!("main.js threw: {}", self.format(&ctx, reason))))
                }
            }
        })
    }

    /// Format a value with the prelude's formatter (falls back to the exception text helper).
    fn format<'js>(&self, ctx: &Ctx<'js>, v: Value<'js>) -> String {
        // The prelude's reportError logs; for crash messages we need the text, so format here.
        if let Some(obj) = v.as_object() {
            let get = |k: &str| -> Option<String> {
                let x: Value = obj.get(k).ok()?;
                natives::lossy(ctx, x.as_string()?).ok()
            };
            let name = get("name").unwrap_or_else(|| "Error".into());
            let message = get("message").unwrap_or_default();
            let stack = get("stack").unwrap_or_default();
            let head = if message.is_empty() { name } else { format!("{name}: {message}") };
            let stack = stack.trim_end();
            return if stack.is_empty() { head } else { format!("{head}\n{stack}") };
        }
        match v.as_string() {
            Some(s) => natives::lossy(ctx, s).unwrap_or_default(),
            None => match ctx.json_stringify(v.clone()) {
                Ok(Some(s)) => natives::lossy(ctx, &s).unwrap_or_default(),
                _ => format!("{v:?}"),
            },
        }
    }

    /// Does the plugin have an invoke handler?
    pub fn has_invoke_handler(&self) -> bool {
        let Some(h) = &self.hooks else { return false };
        self.ctx
            .with(|ctx| h.has_invoke_handler.clone().restore(&ctx).and_then(|f| f.call::<_, bool>(())).unwrap_or(false))
    }

    /// Run all pending jobs, then report unhandled rejections and tune the GC threshold.
    pub fn run_jobs(&mut self) -> Result<(), Fatal> {
        self.drain_jobs()?;
        self.report_rejections()
    }

    /// Run all pending jobs (microtasks); uncaught exceptions in them are logged.
    pub fn drain_jobs(&mut self) -> Result<(), Fatal> {
        loop {
            self.check_oom()?;
            match self.rt.execute_pending_job() {
                Ok(true) => {}
                Ok(false) => break,
                Err(e) => {
                    // rquickjs 0.9 wraps the job's context pointer, which JS_ExecutePendingJob
                    // only lends, in an owning `Context` whose Drop calls JS_FreeContext. Take
                    // the reference that Drop will release (pinned in Cargo.toml; the debug
                    // teardown's leak checks catch a change in either direction).
                    // SAFETY: the pointer is the live plugin context.
                    unsafe { qjs::JS_DupContext(e.0.as_raw().as_ptr()) };
                    self.check_oom()?;
                    let reason = e.0.with(|ctx| Persistent::save(&ctx, ctx.catch()));
                    self.report("Uncaught exception in a microtask: ", reason)?;
                }
            }
        }
        self.check_oom()
    }

    /// Log promise rejections that are still unhandled at the end of a turn, then tune the GC.
    pub fn report_rejections(&mut self) -> Result<(), Fatal> {
        let pending: Vec<Rejection> = std::mem::take(&mut *self.rejections.borrow_mut());
        for r in pending {
            if Some(r.key) == self.ignore_rejection {
                continue;
            }
            self.report("Unhandled promise rejection: ", r.reason)?;
        }
        self.tune_gc();
        self.check_oom()
    }

    fn report(&self, prefix: &str, reason: Persistent<Value<'static>>) -> Result<(), Fatal> {
        let Some(h) = &self.hooks else { return Ok(()) };
        self.ctx.with(|ctx| {
            let f = h.report_error.clone().restore(&ctx).map_err(internal)?;
            let reason = reason.restore(&ctx).map_err(internal)?;
            match f.call::<_, ()>((prefix, reason)) {
                Ok(()) => Ok(()),
                Err(_) => {
                    let _ = ctx.catch();
                    self.check_oom()
                }
            }
        })
    }

    fn tune_gc(&self) {
        let used = alloc::used();
        let headroom = alloc::limit().saturating_sub(used);
        let cap = used + headroom / 2;
        let rt = self.ctx.get_runtime_ptr();
        // SAFETY: live runtime.
        unsafe {
            if qjs::JS_GetGCThreshold(rt) as usize > cap {
                qjs::JS_SetGCThreshold(rt, cap as _);
            }
        }
    }

    /// Run a full GC (after `ready`, so an idle plugin holds no start-up garbage).
    pub fn gc(&self) {
        self.rt.run_gc();
    }

    fn check_oom(&self) -> Result<(), Fatal> {
        if alloc::oom_hit() {
            Err(Fatal::oom())
        } else {
            Ok(())
        }
    }

    /// Flush buffered output; `Err` if the host has gone away.
    pub fn flush(&self) -> bool {
        let mut out = self.out.borrow_mut();
        out.flush();
        !out.is_broken()
    }

    /// Write a runtime log line.
    pub fn log(&self, level: &str, msg: &str) {
        self.out.borrow_mut().push_encoded(&{
            let mut l = wire::log_line(level, msg);
            l.push(b'\n');
            l
        });
    }

    /// Write `ready`.
    pub fn send_ready(&self) {
        if let Ok(line) = encode_line(&RuntimeToHost::Ready) {
            self.out.borrow_mut().push_encoded(&line);
        }
    }

    fn reply_error(&self, id: u64, code: ErrorCode, message: &str) {
        if let Ok(line) = encode_line(&RuntimeToHost::reply_err(id, code, message)) {
            self.out.borrow_mut().push_encoded(&line);
        }
    }

    /// Handle one host line. Before `ready` (`ready == false`), invokes are queued.
    pub fn dispatch(&mut self, line: &[u8], ready: bool) -> Result<Flow, Fatal> {
        let msg = match wire::decode(line) {
            Ok(m) => m,
            Err(e) => {
                self.log("error", &format!("runtime: ignoring a malformed host line ({} bytes): {e}", line.len()));
                return Ok(Flow::Continue);
            }
        };
        // §5.2: a line nests at most MAX_JSON_DEPTH arrays and objects, envelope included. The
        // payloads stay raw until QuickJS parses them, so a deeper line from the host is answered
        // here: the call it settles is rejected, the invoke gets an error reply, anything else is
        // logged and ignored.
        let depth = json_nesting_depth(line);
        if depth > MAX_JSON_DEPTH {
            let why = format!("the host line nests {depth} arrays and objects; at most {MAX_JSON_DEPTH} are allowed");
            match (&*msg.t, msg.id) {
                ("result", Some(id)) if id <= MAX_SAFE_ID => self.reject_call(id, "EINVAL", &why)?,
                ("invoke", Some(id)) if id <= MAX_SAFE_ID => self.reply_error(id, ErrorCode::Einval, &why),
                (t, _) => self.log("error", &format!("runtime: ignoring a {t:?} message: {why}")),
            }
            return Ok(Flow::Continue);
        }
        match &*msg.t {
            "result" => self.on_result(&msg)?,
            "part" => self.on_part(&msg)?,
            "invoke" if !ready => {
                if self.early_invokes.len() < MAX_EARLY_INVOKES
                    && self.early_invoke_bytes + line.len() <= MAX_EARLY_INVOKE_BYTES
                {
                    self.early_invoke_bytes += line.len();
                    self.early_invokes.push(line.to_vec());
                } else if let Some(id) = msg.id {
                    self.reply_error(
                        id,
                        ErrorCode::Einternal,
                        "the plugin is not ready yet (main.js is still being evaluated)",
                    );
                }
            }
            "invoke" => self.on_invoke(&msg)?,
            "timer" => self.on_timer(&msg)?,
            "zone" => self.on_zone(&msg)?,
            "shutdown" => return Ok(Flow::Shutdown),
            "init" => self.log("warn", "runtime: ignoring a second init"),
            other => self.log("warn", &format!("runtime: ignoring an unknown message type {other:?}")),
        }
        Ok(Flow::Continue)
    }

    /// Invokes that arrived before `ready`, in arrival order.
    pub fn take_early_invokes(&mut self) -> Vec<Vec<u8>> {
        self.early_invoke_bytes = 0;
        std::mem::take(&mut self.early_invokes)
    }

    fn call_hook<'js, A>(&self, ctx: &Ctx<'js>, f: &Persistent<Function<'static>>, args: A) -> Result<(), Fatal>
    where
        A: rquickjs::function::IntoArgs<'js>,
    {
        let f = f.clone().restore(ctx).map_err(internal)?;
        match f.call::<A, ()>(args) {
            Ok(()) => Ok(()),
            Err(rquickjs::Error::Exception) => {
                let e = ctx.catch();
                self.check_oom()?;
                let text = self.format(ctx, e);
                self.log("error", &format!("runtime: internal error in the prelude: {text}"));
                Ok(())
            }
            Err(e) => Err(internal(e)),
        }
    }

    /// Settle the pending call `id` with the error `code` (no-op before the prelude is installed).
    fn reject_call(&self, id: u64, code: &str, message: &str) -> Result<(), Fatal> {
        let Some(h) = &self.hooks else { return Ok(()) };
        self.ctx.with(|ctx| {
            let undefined = Value::new_undefined(ctx.clone());
            self.call_hook(&ctx, &h.result, (id as f64, false, undefined, code, message))
        })
    }

    fn on_result(&mut self, msg: &wire::Incoming<'_>) -> Result<(), Fatal> {
        let Some(id) = msg.id else {
            self.log("error", "runtime: ignoring a result without id");
            return Ok(());
        };
        if id > MAX_SAFE_ID {
            self.log("debug", &format!("runtime: ignoring a result for unknown call id {id}"));
            return Ok(());
        }
        // After `part` lines the value is their joined text (§5.5), which keeps the nesting rule of this line.
        let parts = self.parts.remove(&id);
        if msg.ok == Some(true)
            && parts.as_ref().is_some_and(|t| !wire::json_depth_ok(t.as_bytes(), MAX_JSON_DEPTH - 1))
        {
            let why = format!("the result's part lines nest more than {} arrays and objects", MAX_JSON_DEPTH - 1);
            return self.reject_call(id, "EINVAL", &why);
        }
        let Some(h) = &self.hooks else { return Ok(()) };
        self.ctx.with(|ctx| {
            let null = || Value::new_null(ctx.clone());
            let undefined = Value::new_undefined(ctx.clone());
            match msg.ok {
                Some(true) => {
                    let v = match parts.as_deref().or(msg.v.map(|raw| raw.get())) {
                        None => null(),
                        Some(text) => match ctx.json_parse(text) {
                            Ok(v) => v,
                            Err(_) => {
                                let _ = ctx.catch();
                                self.check_oom()?;
                                let m = "the runtime could not parse the result value";
                                return self.call_hook(&ctx, &h.result, (id as f64, false, undefined, "EINTERNAL", m));
                            }
                        },
                    };
                    self.call_hook(&ctx, &h.result, (id as f64, true, v, "", ""))
                }
                ok => {
                    let (code, message) = match (&msg.e, ok) {
                        (Some(e), Some(false)) => (
                            e.code.as_deref().filter(|c| !c.is_empty()).unwrap_or("EINTERNAL").to_owned(),
                            e.message.as_deref().unwrap_or("").to_owned(),
                        ),
                        (None, Some(false)) => {
                            ("EINTERNAL".to_owned(), "the host returned an error without `e`".to_owned())
                        }
                        _ => ("EINTERNAL".to_owned(), "the host sent a malformed result (missing `ok`)".to_owned()),
                    };
                    self.call_hook(&ctx, &h.result, (id as f64, false, undefined, code, message))
                }
            }
        })
    }

    /// `part` (Phase D, §5.5): a piece of a pending call's result, joined in order until its `result`. A part for no
    /// pending call is logged and dropped; a result over [`MAX_PARTS_BYTES`] fails its call with `EQUOTA`.
    fn on_part(&mut self, msg: &wire::Incoming<'_>) -> Result<(), Fatal> {
        let (Some(id), Some(data)) = (msg.id.filter(|&id| id <= MAX_SAFE_ID), msg.data.as_deref()) else {
            self.log("error", "runtime: ignoring a part without a valid id or data");
            return Ok(());
        };
        if !self.is_pending(id)? {
            self.log("debug", &format!("runtime: ignoring a part for unknown call id {id}"));
            return Ok(());
        }
        let text = self.parts.entry(id).or_default();
        if text.len() + data.len() > MAX_PARTS_BYTES {
            self.parts.remove(&id);
            return self.reject_call(id, "EQUOTA", &format!("the result is over {MAX_PARTS_BYTES} bytes"));
        }
        alloc::try_push_str(text, data).map_err(|e| {
            LimitedAllocator::refuse_native(e.0);
            Fatal::oom()
        })
    }

    /// Is call `id` waiting for its result?
    fn is_pending(&self, id: u64) -> Result<bool, Fatal> {
        let Some(h) = &self.hooks else { return Ok(false) };
        self.ctx.with(|ctx| h.pending.clone().restore(&ctx).map_err(internal)?.call((id as f64,)).map_err(internal))
    }

    fn on_invoke(&self, msg: &wire::Incoming<'_>) -> Result<(), Fatal> {
        let Some(id) = msg.id else {
            self.log("error", "runtime: ignoring an invoke without id");
            return Ok(());
        };
        if id > MAX_SAFE_ID {
            // A reply cannot name this id (§5.2: ids are 0..2^53−1, and a reply carrying a larger
            // one is itself a protocol violation), so the invoke is only logged.
            self.log("error", &format!("runtime: ignoring an invoke with id {id}, over 2^53 - 1"));
            return Ok(());
        }
        let Some(m) = msg.m.as_deref() else {
            self.reply_error(id, ErrorCode::Einval, "invoke without `m`");
            return Ok(());
        };
        let Some(h) = &self.hooks else { return Ok(()) };
        self.ctx.with(|ctx| {
            let params = match msg.p {
                Some(raw) if raw.get() != "null" => match ctx.json_parse(raw.get()) {
                    Ok(v) => v,
                    Err(_) => {
                        let _ = ctx.catch();
                        self.check_oom()?;
                        self.reply_error(id, ErrorCode::Einval, "the runtime could not parse the invoke params");
                        return Ok(());
                    }
                },
                _ => Object::new(ctx.clone()).map_err(internal)?.into_value(),
            };
            let method = rquickjs::String::from_str(ctx.clone(), m).map_err(internal)?;
            self.call_hook(&ctx, &h.invoke, (id as f64, method, params))
        })
    }

    /// `zone` (Phase D): `__bathys.utcOffsetMin` and `utcOffsets` from now on.
    fn on_zone(&self, msg: &wire::Incoming<'_>) -> Result<(), Fatal> {
        let Some(h) = &self.hooks else { return Ok(()) };
        self.ctx.with(|ctx| {
            let offsets = match msg.utc_offsets {
                Some(o) => ctx.json_parse(o.get()).map_err(internal)?,
                None => Value::new_undefined(ctx.clone()),
            };
            self.call_hook(&ctx, &h.zone, (msg.utc_offset_min, offsets))
        })
    }

    fn on_timer(&self, msg: &wire::Incoming<'_>) -> Result<(), Fatal> {
        let Some(id) = msg.id.filter(|&id| id <= MAX_SAFE_ID) else {
            self.log("error", "runtime: ignoring a timer message without a valid id");
            return Ok(());
        };
        let Some(h) = &self.hooks else { return Ok(()) };
        self.ctx.with(|ctx| self.call_hook(&ctx, &h.timer, (id as f64,)))
    }
}
