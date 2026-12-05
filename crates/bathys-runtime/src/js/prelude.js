// SPDX-License-Identifier: MIT
// Bathysphere plugin runtime prelude (SPEC §5.2).
//
// Compiled once per start and evaluated in the plugin's context before main.js. The script's
// completion value is `install(native, boot)`, which the runtime calls exactly once:
//   native: Rust primitives (line output, UTF-8, base64, URL parsing), never reachable from plugin code
//   boot:   values from `init` plus protocol constants taken from bathys-proto
// `install` defines `__bathys` and the web globals, disables eval and the Function constructors,
// and returns the hooks the Rust event loop calls for host messages.
//
// Every line the runtime writes is built here with JSON.stringify and handed to `native.write`,
// which replaces lone surrogates and enforces the 1 MiB line cap and the 128-level nesting limit
// (it returns the byte size instead of writing when the line is too long, -1 for a line with a
// raw control character and -2 for a line nested too deeply, so one write is always exactly one
// line hostd accepts).
//
// Plugin code runs in this same context and may replace any global or prototype method. Every
// value that goes into an envelope (ids, `ms`, surfaces, error codes) is therefore computed only
// with intrinsics captured below, before main.js runs, and called through Reflect.apply.
(function () {
  "use strict";
  let installed = false;

  return function install(native, boot) {
    if (installed) throw new Error("bathys prelude: install() called twice");
    installed = true;

    // ---------------------------------------------------------------------------------------
    // Captured intrinsics (plugin code that patches globals only breaks itself, but the
    // protocol keeps working).
    // ---------------------------------------------------------------------------------------
    const G = globalThis;
    const stringify = JSON.stringify;
    const ObjectKeys = Object.keys;
    const ObjectFreeze = Object.freeze;
    const ObjectIsFrozen = Object.isFrozen;
    const ObjectGetPrototypeOf = Object.getPrototypeOf;
    const ObjectGetOwnPropertyDescriptor = Object.getOwnPropertyDescriptor;
    const ObjectDefineProperty = Object.defineProperty;
    const ObjectProtoToString = Object.prototype.toString;
    const ArrayIsArray = Array.isArray;
    const apply = Reflect.apply;
    const PromiseCtor = Promise;
    const promiseResolve = Promise.resolve;
    const promiseThen = Promise.prototype.then;
    const SafeMap = Map;
    const SafeSet = Set;
    const ErrorCtor = Error;
    const TypeErrorCtor = TypeError;
    const RangeErrorCtor = RangeError;
    const EvalErrorCtor = EvalError;
    const StringCtor = String;
    const DateNow = Date.now;
    const FnToString = Function.prototype.toString;
    const MathTrunc = Math.trunc;
    const NumberCtor = Number;
    const NumberIsSafeInteger = Number.isSafeInteger;
    const SyntaxErrorCtor = SyntaxError;
    const JSONParse = JSON.parse;
    const StringProto = String.prototype;
    const strSlice = StringProto.slice;
    const strCharCodeAt = StringProto.charCodeAt;
    const strTrimEnd = StringProto.trimEnd;
    const MapProto = Map.prototype;
    const mapGet = MapProto.get;
    const mapSet = MapProto.set;
    const mapHas = MapProto.has;
    const mapDelete = MapProto.delete;
    const mapSize = ObjectGetOwnPropertyDescriptor(MapProto, "size").get;
    const setHas = Set.prototype.has;
    const mget = (m, k) => apply(mapGet, m, [k]);
    const mset = (m, k, v) => apply(mapSet, m, [k, v]);
    const mhas = (m, k) => apply(mapHas, m, [k]);
    const mdel = (m, k) => apply(mapDelete, m, [k]);
    const msize = (m) => apply(mapSize, m, []);
    const shas = (set, k) => apply(setHas, set, [k]);
    const slice = (s, a, b) => apply(strSlice, s, [a, b]);
    const charCodeAt = (s, i) => apply(strCharCodeAt, s, [i]);
    const trimEnd = (s) => apply(strTrimEnd, s, []);

    const MAX_LINE = boot.maxLineBytes;
    const CODES = new SafeSet(boot.errorCodes);
    const SURFACES = new SafeSet(boot.surfaces);
    const SURFACE_LIST = boot.surfaces.join(", ");
    const LEVELS = new SafeSet(boot.logLevels);
    const LEVEL_LIST = boot.logLevels.join(", ");
    const MAX_ERROR_MESSAGE = 4096;
    const TIMER_MAX_MS = boot.maxTimerMs;
    const MAX_TIMERS = boot.maxActiveTimers;
    const MAX_ID = boot.maxMessageId;
    const MAX_JSON_DEPTH = boot.maxJsonDepth;
    const MAX_LINE_DEPTH = boot.maxLineDepth;

    const nativeWrite = native.write;
    const nativeLog = native.log;
    const nativeJsonDepthOk = native.jsonDepthOk;

    /**
     * Writes one line; returns 0, the line's size when it is over the cap, -1 when it holds a raw
     * control character, or -2 when it nests more than MAX_LINE_DEPTH arrays and objects (nothing
     * is written in those cases).
     */
    function send(line) {
      // A UTF-8 encoding is never shorter than the UTF-16 length, so this pre-check is exact for
      // rejection and keeps huge strings from being copied out of the QuickJS heap.
      if (line.length > MAX_LINE) return line.length;
      return nativeWrite(line);
    }

    /** Why `send` refused a line (its non-zero result `n`). */
    function refusal(what, n) {
      if (n === -2) {
        return `the ${what} line would nest more than ${MAX_LINE_DEPTH} arrays and objects (envelope included) and was not written`;
      }
      return n < 0
        ? `the ${what} line holds a raw control character and was not written`
        : `the ${what} line would be at least ${n} bytes, over the ${MAX_LINE}-byte limit`;
    }

    function defineData(o, k, v) {
      ObjectDefineProperty(o, k, { value: v, writable: true, enumerable: true, configurable: true });
    }

    function emitLog(level, msg) {
      const total = msg.length;
      let cut = false;
      if (total > MAX_LINE) {
        msg = msg.slice(0, MAX_LINE);
        cut = true;
      }
      nativeLog(level, msg, total, cut);
    }

    function safeString(v) {
      try {
        return StringCtor(v);
      } catch {
        try {
          return apply(ObjectProtoToString, v, []);
        } catch {
          return "<unprintable>";
        }
      }
    }

    function clip(s, n) {
      return s.length > n ? slice(s, 0, n - 1) + "…" : s;
    }

    function isObjectLike(v) {
      return v !== null && (typeof v === "object" || typeof v === "function");
    }

    /** `err.message` for Error-like values, `String(err)` otherwise. */
    function messageOf(err) {
      try {
        if (isObjectLike(err) && typeof err.message === "string") {
          if (err.message !== "") return err.message;
          if (typeof err.name === "string" && err.name !== "") return err.name;
          return "Error";
        }
      } catch {
        // fall through
      }
      return safeString(err);
    }

    /** §5.2 code of a rejection: `err.code` when it is a protocol code, else EPLUGIN. */
    function codeOf(err) {
      try {
        if (isObjectLike(err)) {
          const c = err.code;
          if (typeof c === "string" && shas(CODES, c)) return c;
        }
      } catch {
        // fall through
      }
      return "EPLUGIN";
    }

    function hostError(code, message) {
      const e = new ErrorCtor(message);
      defineData(e, "code", code);
      return e;
    }

    // ---------------------------------------------------------------------------------------
    // Value formatting (console.*, __bathys.log, uncaught errors)
    // ---------------------------------------------------------------------------------------
    const INSPECT_DEPTH = 2;
    const INSPECT_ITEMS = 100;
    const INSPECT_STRING = 10000;

    function quote(s) {
      if (s.length > INSPECT_STRING) s = s.slice(0, INSPECT_STRING) + "…";
      return stringify(s);
    }

    function fnName(f) {
      try {
        return typeof f.name === "string" && f.name !== "" ? f.name : "(anonymous)";
      } catch {
        return "(anonymous)";
      }
    }

    function formatError(e, depth) {
      let name = "Error";
      let message = "";
      let stack = "";
      let code;
      let cause;
      let hasCause = false;
      try {
        name = safeString(e.name);
        message = safeString(e.message);
        if (typeof e.stack === "string") stack = e.stack;
        if (typeof e.code === "string" || typeof e.code === "number") code = e.code;
        if ("cause" in e) {
          hasCause = true;
          cause = e.cause;
        }
      } catch {
        // keep what we have
      }
      let head = code !== undefined ? `${name} [${code}]` : name;
      if (message !== "") head += `: ${message}`;
      stack = trimEnd(stack);
      let out;
      if (stack === "") out = head;
      else if (stack.startsWith(`${name}:`) || stack.startsWith(`${name}\n`)) out = stack;
      else out = `${head}\n${stack}`;
      if (hasCause && depth < 3) out += `\n[cause]: ${formatValue(cause, depth + 1, [], true)}`;
      return out;
    }

    function tagOf(v) {
      try {
        return apply(ObjectProtoToString, v, []).slice(8, -1);
      } catch {
        return "Object";
      }
    }

    function ctorName(v) {
      try {
        const proto = ObjectGetPrototypeOf(v);
        if (proto === null) return "[Object: null prototype]";
        const c = proto.constructor;
        if (typeof c === "function" && typeof c.name === "string" && c.name !== "Object") return c.name;
      } catch {
        // ignore
      }
      return "";
    }

    function formatKey(k) {
      return /^[A-Za-z_$][\w$]*$/.test(k) ? k : quote(k);
    }

    function formatValue(v, depth, seen, nested) {
      switch (typeof v) {
        case "string":
          return nested ? quote(v) : v;
        case "number":
          return Object.is(v, -0) ? "-0" : StringCtor(v);
        case "bigint":
          return `${v}n`;
        case "boolean":
        case "undefined":
          return StringCtor(v);
        case "symbol":
          return safeString(v);
        case "function": {
          let src = "";
          try {
            src = apply(FnToString, v, []);
          } catch {
            // ignore
          }
          return src.startsWith("class") ? `[class ${fnName(v)}]` : `[Function: ${fnName(v)}]`;
        }
      }
      if (v === null) return "null";
      if (seen.includes(v)) return "[Circular]";
      try {
        if (v instanceof ErrorCtor) return formatError(v, depth);
        if (v instanceof Date) return Number.isNaN(v.getTime()) ? "Invalid Date" : v.toISOString();
        if (v instanceof RegExp) return safeString(v);
        if (v instanceof PromiseCtor) return "Promise { }";
        if (v instanceof WeakMap || v instanceof WeakSet) return `${tagOf(v)} { <items unknown> }`;
        if (typeof v.byteLength === "number" && tagOf(v) === "ArrayBuffer") return `ArrayBuffer { byteLength: ${v.byteLength} }`;
      } catch {
        return `[${tagOf(v)}]`;
      }
      if (depth > INSPECT_DEPTH) return ArrayIsArray(v) ? "[Array]" : `[${ctorName(v) || "Object"}]`;
      seen.push(v);
      try {
        const parts = [];
        let more = 0;
        let open = "{";
        let close = "}";
        let prefix = "";
        if (ArrayIsArray(v) || ArrayBuffer.isView(v)) {
          open = "[";
          close = "]";
          if (!ArrayIsArray(v)) prefix = `${tagOf(v)}(${v.length}) `;
          const n = v.length;
          for (let i = 0; i < n; i++) {
            if (parts.length >= INSPECT_ITEMS) {
              more = n - i;
              break;
            }
            parts.push(formatValue(v[i], depth + 1, seen, true));
          }
        } else if (v instanceof SafeMap) {
          prefix = `Map(${v.size}) `;
          for (const [k, x] of v) {
            if (parts.length >= INSPECT_ITEMS) {
              more = v.size - parts.length;
              break;
            }
            parts.push(`${formatValue(k, depth + 1, seen, true)} => ${formatValue(x, depth + 1, seen, true)}`);
          }
        } else if (v instanceof SafeSet) {
          prefix = `Set(${v.size}) `;
          for (const x of v) {
            if (parts.length >= INSPECT_ITEMS) {
              more = v.size - parts.length;
              break;
            }
            parts.push(formatValue(x, depth + 1, seen, true));
          }
        } else {
          const name = ctorName(v);
          if (name !== "") prefix = `${name} `;
        }
        if (!(v instanceof SafeMap) && !(v instanceof SafeSet)) {
          const keys = ObjectKeys(v);
          const isIndexed = ArrayIsArray(v) || ArrayBuffer.isView(v);
          for (const k of keys) {
            if (isIndexed && /^(0|[1-9]\d*)$/.test(k)) continue;
            if (parts.length >= INSPECT_ITEMS) {
              more++;
              continue;
            }
            const d = ObjectGetOwnPropertyDescriptor(v, k);
            let shown;
            if (d === undefined) continue;
            if ("value" in d) shown = formatValue(d.value, depth + 1, seen, true);
            else shown = d.get && d.set ? "[Getter/Setter]" : d.get ? "[Getter]" : "[Setter]";
            parts.push(`${formatKey(k)}: ${shown}`);
          }
        }
        if (more > 0) parts.push(`... ${more} more item${more === 1 ? "" : "s"}`);
        if (parts.length === 0) return `${prefix}${open}${close}`;
        return `${prefix}${open} ${parts.join(", ")} ${close}`;
      } catch (e) {
        return `[${tagOf(v)}: ${messageOf(e)}]`;
      } finally {
        seen.pop();
      }
    }

    /** console.log-style formatting with %s %d %i %f %j %o %O %c %%. */
    function formatArgs(args) {
      let out = "";
      let i = 0;
      if (typeof args[0] === "string" && args.length > 1 && args[0].includes("%")) {
        const fmt = args[0];
        i = 1;
        let last = 0;
        for (let p = 0; p < fmt.length - 1; p++) {
          if (fmt.charCodeAt(p) !== 37) continue;
          const c = fmt[p + 1];
          let rep;
          if (c === "%") rep = "%";
          else if (i < args.length) {
            const a = args[i];
            switch (c) {
              case "s":
                rep = typeof a === "string" ? a : typeof a === "bigint" ? `${a}n` : isObjectLike(a) ? formatValue(a, 1, [], true) : formatValue(a, 0, [], false);
                break;
              case "d":
              case "i": {
                if (typeof a === "bigint") rep = `${a}n`;
                else if (typeof a === "symbol") rep = "NaN";
                else {
                  const n = Number(a);
                  rep = StringCtor(c === "i" ? Math.trunc(n) : n);
                }
                break;
              }
              case "f":
                rep = typeof a === "symbol" ? "NaN" : StringCtor(parseFloat(a));
                break;
              case "j":
                try {
                  rep = stringify(a);
                } catch (e) {
                  rep = `[${messageOf(e)}]`;
                }
                break;
              case "o":
              case "O":
                rep = formatValue(a, 0, [], true);
                break;
              case "c":
                rep = "";
                break;
              default:
                continue;
            }
            i++;
          } else continue;
          out += fmt.slice(last, p) + rep;
          last = p + 2;
          p++;
        }
        out += fmt.slice(last);
      } else if (args.length > 0) {
        out = formatValue(args[0], 0, [], false);
        i = 1;
      }
      for (; i < args.length; i++) out += " " + formatValue(args[i], 0, [], false);
      return out;
    }

    // ---------------------------------------------------------------------------------------
    // __bathys bridge (§5.2)
    // ---------------------------------------------------------------------------------------
    let callSeq = 0;
    const pendingCalls = new SafeMap();
    let invokeHandler = null;

    function call(method, params) {
      return new PromiseCtor((resolve, reject) => {
        if (typeof method !== "string" || method === "") {
          throw hostError("EINVAL", "__bathys.call: method must be a non-empty string");
        }
        let p = "{}";
        if (params !== undefined && params !== null) {
          try {
            p = stringify(params);
          } catch (e) {
            throw hostError("EINVAL", `__bathys.call(${stringify(method)}): params are not JSON-serializable: ${messageOf(e)}`);
          }
          if (typeof p !== "string" || charCodeAt(p, 0) !== 123 /* { */) {
            throw hostError("EINVAL", `__bathys.call(${stringify(method)}): params must be a JSON object`);
          }
        }
        const id = ++callSeq;
        const n = send('{"t":"call","id":' + id + ',"m":' + stringify(method) + ',"p":' + p + "}");
        if (n !== 0) {
          throw hostError("EINVAL", `__bathys.call(${stringify(method)}): ${refusal("call", n)}`);
        }
        mset(pendingCalls, id, { resolve, reject });
      });
    }

    function onInvoke(handler) {
      if (typeof handler !== "function") throw new TypeErrorCtor("__bathys.onInvoke: handler must be a function");
      invokeHandler = handler;
    }

    function pushTree(surface, id, tree, inst) {
      if (typeof surface !== "string" || !shas(SURFACES, surface)) {
        throw new TypeErrorCtor(`__bathys.pushTree: surface must be one of ${SURFACE_LIST}`);
      }
      if (typeof id !== "string") throw new TypeErrorCtor("__bathys.pushTree: id must be a string");
      // §5.2: a tree for a surface instance carries its `inst`; a modal tree (id = modalId) has none.
      let instPart = "";
      if (surface === "modal") {
        if (inst !== undefined) throw new TypeErrorCtor("__bathys.pushTree: a modal tree has no inst");
      } else {
        if (typeof inst !== "number" || !NumberIsSafeInteger(inst) || inst < 0 || inst > MAX_ID) {
          throw new TypeErrorCtor(`__bathys.pushTree: inst must be the integer surface instance from render (0..${MAX_ID})`);
        }
        instPart = ',"inst":' + inst;
      }
      let text;
      try {
        text = stringify(tree);
      } catch (e) {
        throw new TypeErrorCtor(`__bathys.pushTree: the tree is not JSON-serializable: ${messageOf(e)}`);
      }
      if (typeof text !== "string" || charCodeAt(text, 0) !== 123) {
        throw new TypeErrorCtor("__bathys.pushTree: the tree must be an object (a §6 UI tree)");
      }
      const n = send('{"t":"tree","surface":' + stringify(surface) + ',"id":' + stringify(id) + instPart + ',"tree":' + text + "}");
      if (n !== 0) {
        // §5.2: the tree is dropped with a log line, and the plugin learns it here too.
        const why = `__bathys.pushTree: ${refusal("tree", n)}`;
        emitLog("warn", why);
        const e = new RangeErrorCtor(why);
        defineData(e, "code", "EINVAL");
        throw e;
      }
    }

    function log(level, ...args) {
      if (typeof level !== "string" || !shas(LEVELS, level)) {
        throw new TypeErrorCtor(`__bathys.log: level must be one of ${LEVEL_LIST}`);
      }
      emitLog(level, formatArgs(args));
    }

    function deepFreeze(v) {
      if (isObjectLike(v) && !ObjectIsFrozen(v)) {
        ObjectFreeze(v);
        for (const k of ObjectKeys(v)) deepFreeze(v[k]);
      }
      return v;
    }

    // The device's UTC offsets: init's, then each `zone` line's (§5.2).
    let zone = { utcOffsetMin: boot.utcOffsetMin, utcOffsets: deepFreeze(boot.utcOffsets) };
    const bridge = {
      version: 1,
      api: boot.api,
      manifest: deepFreeze(boot.manifest),
      layers: deepFreeze(boot.layers),
      locale: boot.locale,
      call,
      onInvoke,
      pushTree,
      log,
      get utcOffsetMin() {
        return zone.utcOffsetMin;
      },
      get utcOffsets() {
        return zone.utcOffsets;
      },
    };
    if (boot.steamLanguage !== undefined) bridge.steamLanguage = boot.steamLanguage;
    ObjectFreeze(bridge);

    function defineGlobal(name, value) {
      ObjectDefineProperty(G, name, { value, writable: true, enumerable: false, configurable: true });
    }
    ObjectDefineProperty(G, "__bathys", { value: bridge, writable: false, enumerable: false, configurable: false });

    function replyError(id, code, message) {
      send('{"t":"reply","id":' + id + ',"ok":false,"e":{"code":' + stringify(code) + ',"message":' + stringify(clip(message, MAX_ERROR_MESSAGE)) + "}}");
    }

    function replyFromError(id, err) {
      replyError(id, codeOf(err), messageOf(err));
    }

    function replyValue(id, v) {
      let text;
      try {
        text = stringify(v);
      } catch (e) {
        replyError(id, "EPLUGIN", `the reply value is not JSON-serializable: ${messageOf(e)}`);
        return;
      }
      // §5.2: invokes that return nothing reply `{}` (undefined, functions and symbols
      // serialize to nothing).
      if (text === undefined) text = "{}";
      const n = send('{"t":"reply","id":' + id + ',"ok":true,"v":' + text + "}");
      if (n !== 0) replyError(id, "EPLUGIN", refusal("reply", n));
    }

    // ---------------------------------------------------------------------------------------
    // console
    // ---------------------------------------------------------------------------------------
    let groupIndent = "";
    const counts = new SafeMap();
    const timeLabels = new SafeMap();

    function consoleEmit(level, text) {
      if (groupIndent !== "") text = groupIndent + text.replace(/\n/g, "\n" + groupIndent);
      emitLog(level, text);
    }
    function method(level) {
      return function (...args) {
        consoleEmit(level, formatArgs(args));
      };
    }
    function label(l) {
      return l === undefined ? "default" : safeString(l);
    }
    const console = {
      log: method("info"),
      info: method("info"),
      debug: method("debug"),
      warn: method("warn"),
      error: method("error"),
      dir: (v) => consoleEmit("info", formatValue(v, 0, [], true)),
      table: (v) => consoleEmit("info", formatValue(v, 0, [], true)),
      trace(...args) {
        const stack = trimEnd((new ErrorCtor().stack || "").replace(/^[^\n]*\n?/, ""));
        consoleEmit("debug", `Trace${args.length ? ": " + formatArgs(args) : ""}${stack ? "\n" + stack : ""}`);
      },
      assert(cond, ...args) {
        if (!cond) consoleEmit("error", `Assertion failed${args.length ? ": " + formatArgs(args) : ""}`);
      },
      count(l) {
        const k = label(l);
        const n = (counts.get(k) || 0) + 1;
        counts.set(k, n);
        consoleEmit("info", `${k}: ${n}`);
      },
      countReset(l) {
        counts.delete(label(l));
      },
      time(l) {
        timeLabels.set(label(l), DateNow());
      },
      timeLog(l, ...args) {
        const k = label(l);
        const t = timeLabels.get(k);
        if (t === undefined) consoleEmit("warn", `No such label '${k}' for console.timeLog()`);
        else consoleEmit("info", `${k}: ${DateNow() - t}ms${args.length ? " " + formatArgs(args) : ""}`);
      },
      timeEnd(l) {
        const k = label(l);
        const t = timeLabels.get(k);
        if (t === undefined) consoleEmit("warn", `No such label '${k}' for console.timeEnd()`);
        else {
          timeLabels.delete(k);
          consoleEmit("info", `${k}: ${DateNow() - t}ms`);
        }
      },
      group(...args) {
        if (args.length) consoleEmit("info", formatArgs(args));
        groupIndent += "  ";
      },
      groupEnd() {
        groupIndent = groupIndent.slice(2);
      },
    };
    console.groupCollapsed = console.group;
    defineGlobal("console", console);

    // ---------------------------------------------------------------------------------------
    // Timers (timer.set / timer.clear / timer)
    // ---------------------------------------------------------------------------------------
    let timerSeq = 0;
    const timers = new SafeMap();

    function normalizeDelay(ms) {
      let n = typeof ms === "symbol" ? NaN : NumberCtor(ms);
      if (!(n >= 0)) n = 0;
      n = MathTrunc(n);
      return n > TIMER_MAX_MS ? TIMER_MAX_MS : n;
    }

    function armTimer(id, ms) {
      send('{"t":"timer.set","id":' + id + ',"ms":' + ms + "}");
    }

    function setTimer(name, repeat, fn, ms, args) {
      if (typeof fn !== "function") {
        throw new TypeErrorCtor(`${name}: the callback must be a function (string callbacks would need eval, which this runtime disables)`);
      }
      // §5.2: more than 1,000 active timers is a protocol violation, so the 1,001st is refused here.
      if (msize(timers) >= MAX_TIMERS) {
        const e = new RangeErrorCtor(`${name}: this plugin already has ${MAX_TIMERS} active timers (SPEC §5.2 limit)`);
        defineData(e, "code", "EQUOTA");
        throw e;
      }
      const delay = normalizeDelay(ms);
      const id = ++timerSeq;
      const t = { fn, args, ms: delay, repeat, armed: true };
      mset(timers, id, t);
      armTimer(id, delay);
      return id;
    }

    function clearTimer(id) {
      // WebIDL-style conversion, then only the integer ids setTimer returned name a timer, so
      // `key` in the line below is always one of them.
      const key = typeof id === "number" ? id : NumberCtor(id);
      if (!mhas(timers, key)) return;
      const t = mget(timers, key);
      mdel(timers, key);
      if (t.armed) send('{"t":"timer.clear","id":' + key + "}");
    }

    defineGlobal("setTimeout", function setTimeout(fn, ms, ...args) {
      return setTimer("setTimeout", false, fn, ms, args);
    });
    defineGlobal("setInterval", function setInterval(fn, ms, ...args) {
      return setTimer("setInterval", true, fn, ms, args);
    });
    defineGlobal("clearTimeout", function clearTimeout(id) {
      clearTimer(id);
    });
    defineGlobal("clearInterval", function clearInterval(id) {
      clearTimer(id);
    });

    // ---------------------------------------------------------------------------------------
    // TextEncoder / TextDecoder (UTF-8), atob / btoa
    // ---------------------------------------------------------------------------------------
    const utf8Encode = native.utf8Encode;
    const utf8Decode = native.utf8Decode;
    const UTF8_LABELS = new SafeSet(["unicode-1-1-utf-8", "unicode11utf8", "unicode20utf8", "utf-8", "utf8", "x-unicode20utf8"]);

    class TextEncoder {
      get encoding() {
        return "utf-8";
      }
      encode(input = "") {
        return utf8Encode(StringCtor(input));
      }
      encodeInto(source, destination) {
        if (!(destination instanceof Uint8Array)) throw new TypeErrorCtor("TextEncoder.encodeInto: destination must be a Uint8Array");
        const bytes = utf8Encode(StringCtor(source));
        let written = bytes.length <= destination.length ? bytes.length : destination.length;
        // Back up to a character boundary (never split a UTF-8 sequence).
        while (written > 0 && written < bytes.length && (bytes[written] & 0xc0) === 0x80) written--;
        let read = 0;
        for (let i = 0; i < written; i++) {
          const b = bytes[i];
          if ((b & 0xc0) !== 0x80) read += b >= 0xf0 ? 2 : 1;
        }
        destination.set(bytes.subarray(0, written));
        return { read, written };
      }
      get [Symbol.toStringTag]() {
        return "TextEncoder";
      }
    }

    function toBytes(input, who) {
      if (input instanceof Uint8Array) return input;
      if (input instanceof ArrayBuffer || (typeof SharedArrayBuffer === "function" && input instanceof SharedArrayBuffer)) return new Uint8Array(input);
      if (ArrayBuffer.isView(input)) return new Uint8Array(input.buffer, input.byteOffset, input.byteLength);
      throw new TypeErrorCtor(`${who}: input must be an ArrayBuffer or an ArrayBufferView`);
    }

    /** WHATWG "strip leading and trailing ASCII whitespace", in linear time. */
    function stripAsciiWhitespace(s) {
      const ws = (c) => c === 9 || c === 10 || c === 12 || c === 13 || c === 32;
      let a = 0;
      let b = s.length;
      while (a < b && ws(charCodeAt(s, a))) a++;
      while (b > a && ws(charCodeAt(s, b - 1))) b--;
      return slice(s, a, b);
    }

    class TextDecoder {
      #fatal;
      #ignoreBOM;
      #pending = null;
      #bomSeen = false;
      constructor(label = "utf-8", options = undefined) {
        const l = stripAsciiWhitespace(StringCtor(label)).toLowerCase();
        if (!UTF8_LABELS.has(l)) throw new RangeErrorCtor(`TextDecoder: the encoding "${label}" is not supported (this runtime decodes UTF-8 only)`);
        const o = options === undefined || options === null ? {} : options;
        this.#fatal = Boolean(o.fatal);
        this.#ignoreBOM = Boolean(o.ignoreBOM);
      }
      get encoding() {
        return "utf-8";
      }
      get fatal() {
        return this.#fatal;
      }
      get ignoreBOM() {
        return this.#ignoreBOM;
      }
      decode(input = undefined, options = undefined) {
        const stream = options !== undefined && options !== null && Boolean(options.stream);
        let bytes = input === undefined ? new Uint8Array(0) : toBytes(input, "TextDecoder.decode");
        if (this.#pending !== null) {
          const joined = new Uint8Array(this.#pending.length + bytes.length);
          joined.set(this.#pending, 0);
          joined.set(bytes, this.#pending.length);
          bytes = joined;
          this.#pending = null;
        }
        let r;
        try {
          r = utf8Decode(bytes, this.#fatal, stream);
        } catch (e) {
          this.#bomSeen = false;
          throw e;
        }
        let s = r[0];
        const used = r[1];
        if (used < bytes.length) this.#pending = bytes.slice(used);
        if (!this.#ignoreBOM && !this.#bomSeen && s.length > 0) {
          if (s.charCodeAt(0) === 0xfeff) s = s.slice(1);
          this.#bomSeen = true;
        }
        if (!stream) {
          this.#bomSeen = false;
          this.#pending = null;
        }
        return s;
      }
      get [Symbol.toStringTag]() {
        return "TextDecoder";
      }
    }
    defineGlobal("TextEncoder", TextEncoder);
    defineGlobal("TextDecoder", TextDecoder);

    const nativeAtob = native.atob;
    const nativeBtoa = native.btoa;
    defineGlobal("atob", function atob(data) {
      if (arguments.length === 0) throw new TypeErrorCtor("atob: 1 argument required");
      return nativeAtob(StringCtor(data));
    });
    defineGlobal("btoa", function btoa(data) {
      if (arguments.length === 0) throw new TypeErrorCtor("btoa: 1 argument required");
      return nativeBtoa(StringCtor(data));
    });

    // ---------------------------------------------------------------------------------------
    // structuredClone (JSON-compatible values, plus the usual built-ins and cycles)
    // ---------------------------------------------------------------------------------------
    function dataCloneError(what) {
      const e = new ErrorCtor(`structuredClone: ${what} could not be cloned`);
      e.name = "DataCloneError";
      return e;
    }
    const ERROR_CTORS = { Error, EvalError, RangeError, ReferenceError, SyntaxError, TypeError, URIError };

    defineGlobal("structuredClone", function structuredClone(value, options = undefined) {
      if (arguments.length === 0) throw new TypeErrorCtor("structuredClone: 1 argument required");
      if (isObjectLike(options) && options.transfer !== undefined && options.transfer !== null && options.transfer.length > 0) {
        throw dataCloneError("a transfer list");
      }
      const memo = new SafeMap();
      const clone = (v) => {
        if (typeof v === "symbol") throw dataCloneError(safeString(v));
        if (typeof v === "function") throw dataCloneError(`function ${fnName(v)}`);
        if (v === null || typeof v !== "object") return v;
        if (memo.has(v)) return memo.get(v);
        let out;
        const keep = (o) => (memo.set(v, o), o);
        if (ArrayIsArray(v)) {
          out = keep(new Array(v.length));
          for (const k of ObjectKeys(v)) out[k] = clone(v[k]);
          return out;
        }
        if (v instanceof Date) return keep(new Date(v.getTime()));
        if (v instanceof RegExp) return keep(new RegExp(v.source, v.flags));
        if (v instanceof SafeMap) {
          out = keep(new SafeMap());
          for (const [k, x] of v) out.set(clone(k), clone(x));
          return out;
        }
        if (v instanceof SafeSet) {
          out = keep(new SafeSet());
          for (const x of v) out.add(clone(x));
          return out;
        }
        if (v instanceof ArrayBuffer) return keep(v.slice(0));
        if (ArrayBuffer.isView(v)) {
          const buf = clone(v.buffer);
          if (v instanceof DataView) return keep(new DataView(buf, v.byteOffset, v.byteLength));
          return keep(new v.constructor(buf, v.byteOffset, v.length));
        }
        if (v instanceof ErrorCtor) {
          const C = ERROR_CTORS[v.name] || ErrorCtor;
          out = keep(new C(v.message));
          if (typeof v.stack === "string") ObjectDefineProperty(out, "stack", { value: v.stack, writable: true, configurable: true });
          if ("cause" in v) out.cause = clone(v.cause);
          return out;
        }
        if (v instanceof Boolean) return keep(new Boolean(v.valueOf()));
        if (v instanceof Number) return keep(new Number(v.valueOf()));
        if (v instanceof String) return keep(new String(v.valueOf()));
        if (v instanceof PromiseCtor || v instanceof WeakMap || v instanceof WeakSet || v instanceof WeakRef) throw dataCloneError(tagOf(v));
        out = keep({});
        for (const k of ObjectKeys(v)) out[k] = clone(v[k]);
        return out;
      };
      return clone(value);
    });

    // ---------------------------------------------------------------------------------------
    // URL and URLSearchParams (WHATWG; parsing and setters in Rust via the `url` crate)
    // ---------------------------------------------------------------------------------------
    const urlParse = native.urlParse;
    const urlSet = native.urlSet;
    const formParse = native.formParse;
    const formSerialize = native.formSerialize;
    const H = 0, ORIGIN = 1, PROTOCOL = 2, USERNAME = 3, PASSWORD = 4, HOST = 5, HOSTNAME = 6, PORT = 7, PATHNAME = 8, SEARCH = 9, HASH = 10;

    // URLSearchParams ↔ URL link, private to this closure (assigned in the classes' static blocks).
    const paramsOwner = new WeakMap(); // params -> url
    let setParamsList; // (params, list) -> void
    let setUrlQuery; // (url, serialized) -> void

    class URLSearchParams {
      #list = [];
      constructor(init = undefined) {
        if (init === undefined || init === null) return;
        if (typeof init === "object" || typeof init === "function") {
          if (init instanceof URLSearchParams) {
            this.#list = init.#list.map((p) => [p[0], p[1]]);
            return;
          }
          const iter = init[Symbol.iterator];
          if (iter !== undefined && iter !== null) {
            if (typeof iter !== "function") throw new TypeErrorCtor("URLSearchParams: init[Symbol.iterator] is not a function");
            for (const pair of init) {
              if (!isObjectLike(pair) || typeof pair[Symbol.iterator] !== "function") throw new TypeErrorCtor("URLSearchParams: each init pair must be a sequence");
              const items = [...pair];
              if (items.length !== 2) throw new TypeErrorCtor("URLSearchParams: each init pair must have exactly two items");
              this.#list.push([toUSV(items[0]), toUSV(items[1])]);
            }
            return;
          }
          for (const k of Reflect.ownKeys(init)) {
            if (typeof k !== "string") continue;
            const d = ObjectGetOwnPropertyDescriptor(init, k);
            if (d !== undefined && d.enumerable) this.#list.push([toUSV(k), toUSV(init[k])]);
          }
          return;
        }
        this.#list = pairsOf(formParse(StringCtor(init)));
      }
      static {
        setParamsList = (p, list) => {
          p.#list = list;
        };
      }
      #update() {
        const url = paramsOwner.get(this);
        if (url !== undefined) setUrlQuery(url, this.toString());
      }
      get size() {
        return this.#list.length;
      }
      append(name, value) {
        argc(arguments, 2, "append");
        this.#list.push([toUSV(name), toUSV(value)]);
        this.#update();
      }
      delete(name, value = undefined) {
        argc(arguments, 1, "delete");
        const n = toUSV(name);
        const v = value === undefined ? undefined : toUSV(value);
        this.#list = this.#list.filter((p) => !(p[0] === n && (v === undefined || p[1] === v)));
        this.#update();
      }
      get(name) {
        argc(arguments, 1, "get");
        const n = toUSV(name);
        const p = this.#list.find((x) => x[0] === n);
        return p === undefined ? null : p[1];
      }
      getAll(name) {
        argc(arguments, 1, "getAll");
        const n = toUSV(name);
        return this.#list.filter((x) => x[0] === n).map((x) => x[1]);
      }
      has(name, value = undefined) {
        argc(arguments, 1, "has");
        const n = toUSV(name);
        const v = value === undefined ? undefined : toUSV(value);
        return this.#list.some((p) => p[0] === n && (v === undefined || p[1] === v));
      }
      set(name, value) {
        argc(arguments, 2, "set");
        const n = toUSV(name);
        const v = toUSV(value);
        const i = this.#list.findIndex((p) => p[0] === n);
        if (i < 0) this.#list.push([n, v]);
        else {
          this.#list[i][1] = v;
          this.#list = this.#list.filter((p, j) => j <= i || p[0] !== n);
        }
        this.#update();
      }
      sort() {
        // Stable sort by name in UTF-16 code unit order (Array.prototype.sort is stable).
        this.#list.sort((a, b) => (a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0));
        this.#update();
      }
      forEach(callback, thisArg = undefined) {
        if (typeof callback !== "function") throw new TypeErrorCtor("URLSearchParams.forEach: callback must be a function");
        for (let i = 0; i < this.#list.length; i++) apply(callback, thisArg, [this.#list[i][1], this.#list[i][0], this]);
      }
      *entries() {
        for (let i = 0; i < this.#list.length; i++) yield [this.#list[i][0], this.#list[i][1]];
      }
      *keys() {
        for (let i = 0; i < this.#list.length; i++) yield this.#list[i][0];
      }
      *values() {
        for (let i = 0; i < this.#list.length; i++) yield this.#list[i][1];
      }
      [Symbol.iterator]() {
        return this.entries();
      }
      toString() {
        const flat = [];
        for (const p of this.#list) flat.push(p[0], p[1]);
        return formSerialize(flat);
      }
      get [Symbol.toStringTag]() {
        return "URLSearchParams";
      }
    }

    function argc(args, n, name) {
      if (args.length < n) throw new TypeErrorCtor(`URLSearchParams.${name}: ${n} argument${n > 1 ? "s" : ""} required`);
    }
    function toUSV(v) {
      const s = StringCtor(v);
      return typeof s.toWellFormed === "function" ? s.toWellFormed() : s;
    }
    function pairsOf(flat) {
      const out = [];
      for (let i = 0; i + 1 < flat.length; i += 2) out.push([flat[i], flat[i + 1]]);
      return out;
    }

    class URL {
      #c;
      #params = null;
      constructor(url, base = undefined) {
        if (arguments.length === 0) throw new TypeErrorCtor("URL: 1 argument required");
        const input = toUSV(url);
        const c = base === undefined ? urlParse(input) : urlParse(input, toUSV(base));
        if (c === null) throw new TypeErrorCtor(`Invalid URL: ${stringify(input)}${base === undefined ? "" : ` (base ${stringify(toUSV(base))})`}`);
        this.#c = c;
      }
      static canParse(url, base = undefined) {
        const input = toUSV(url);
        return (base === undefined ? urlParse(input) : urlParse(input, toUSV(base))) !== null;
      }
      static parse(url, base = undefined) {
        try {
          return base === undefined ? new URL(url) : new URL(url, base);
        } catch {
          return null;
        }
      }
      #set(name, value) {
        this.#c = urlSet(this.#c[H], name, toUSV(value));
      }
      #syncParams() {
        if (this.#params !== null) setParamsList(this.#params, pairsOf(formParse(this.#c[SEARCH])));
      }
      static {
        // URLSearchParams update steps: an empty list removes the query entirely (set_search("")).
        setUrlQuery = (u, serialized) => {
          u.#c = urlSet(u.#c[H], "search", serialized);
        };
      }
      get href() {
        return this.#c[H];
      }
      set href(v) {
        this.#set("href", v);
        this.#syncParams();
      }
      get origin() {
        return this.#c[ORIGIN];
      }
      get protocol() {
        return this.#c[PROTOCOL];
      }
      set protocol(v) {
        this.#set("protocol", v);
      }
      get username() {
        return this.#c[USERNAME];
      }
      set username(v) {
        this.#set("username", v);
      }
      get password() {
        return this.#c[PASSWORD];
      }
      set password(v) {
        this.#set("password", v);
      }
      get host() {
        return this.#c[HOST];
      }
      set host(v) {
        this.#set("host", v);
      }
      get hostname() {
        return this.#c[HOSTNAME];
      }
      set hostname(v) {
        this.#set("hostname", v);
      }
      get port() {
        return this.#c[PORT];
      }
      set port(v) {
        this.#set("port", v);
      }
      get pathname() {
        return this.#c[PATHNAME];
      }
      set pathname(v) {
        this.#set("pathname", v);
      }
      get search() {
        return this.#c[SEARCH];
      }
      set search(v) {
        this.#set("search", v);
        this.#syncParams();
      }
      get searchParams() {
        if (this.#params === null) {
          this.#params = new URLSearchParams(this.#c[SEARCH]);
          paramsOwner.set(this.#params, this);
        }
        return this.#params;
      }
      get hash() {
        return this.#c[HASH];
      }
      set hash(v) {
        this.#set("hash", v);
      }
      toString() {
        return this.#c[H];
      }
      toJSON() {
        return this.#c[H];
      }
      get [Symbol.toStringTag]() {
        return "URL";
      }
    }
    defineGlobal("URL", URL);
    defineGlobal("URLSearchParams", URLSearchParams);

    // ---------------------------------------------------------------------------------------
    // JSON.parse with a nesting limit. QuickJS parses (and later stringifies and clones) nested
    // arrays and objects recursively; on wasm32 a deep enough text from anywhere (a net.fetch body,
    // a stored value) would exhaust the wasm stack, which is a trap that kills the sandbox and that
    // no try/catch can see. Deeper texts throw a SyntaxError instead.
    // ---------------------------------------------------------------------------------------
    const jsonParse = function parse(text, reviver) {
      const s = StringCtor(text);
      if (!nativeJsonDepthOk(s, MAX_JSON_DEPTH)) {
        throw new SyntaxErrorCtor(`JSON.parse: arrays and objects nest deeper than ${MAX_JSON_DEPTH} levels (Bathysphere runtime limit)`);
      }
      return reviver === undefined ? apply(JSONParse, JSON, [s]) : apply(JSONParse, JSON, [s, reviver]);
    };
    ObjectDefineProperty(JSON, "parse", { value: jsonParse, writable: true, enumerable: false, configurable: true });

    // ---------------------------------------------------------------------------------------
    // Error.prepareStackTrace. quickjs-ng implements V8's hook, but its CallSite.getFunction()
    // also returns strict-mode functions, so a hook would see the prelude's own closures on the
    // stack whenever plugin code runs below them (a getter serialized by a reply, a rejection's
    // `code` read by the error mapping): the reply and result functions, the call executor, the
    // runtime's hooks. The engine's accessor is replaced by an inert one: plugin code can still
    // read and write the property, but QuickJS never calls it, and stacks stay plain strings.
    // ---------------------------------------------------------------------------------------
    {
      let inertPrepareStackTrace;
      ObjectDefineProperty(ErrorCtor, "prepareStackTrace", {
        get() {
          return inertPrepareStackTrace;
        },
        set(v) {
          inertPrepareStackTrace = v;
        },
        enumerable: false,
        configurable: false,
      });
    }

    // ---------------------------------------------------------------------------------------
    // No eval, no Function constructors (§5.2). The runtime already compiles nothing at run time
    // (the plugin context has no parser), so these only give a clear error.
    // ---------------------------------------------------------------------------------------
    function disabled(what) {
      return function () {
        throw new EvalErrorCtor(`${what} is disabled in the Bathysphere plugin runtime (SPEC §5.2)`);
      };
    }
    defineGlobal("eval", disabled("eval"));
    const fnProtos = [
      ["Function", Function.prototype],
      ["AsyncFunction", ObjectGetPrototypeOf(async function () {})],
      ["GeneratorFunction", ObjectGetPrototypeOf(function* () {})],
      ["AsyncGeneratorFunction", ObjectGetPrototypeOf(async function* () {})],
    ];
    for (const [name, proto] of fnProtos) {
      const blocked = disabled(`the ${name} constructor`);
      ObjectDefineProperty(blocked, "name", { value: name });
      ObjectDefineProperty(blocked, "prototype", { value: proto, writable: false, enumerable: false, configurable: false });
      ObjectDefineProperty(proto, "constructor", { value: blocked, writable: false, enumerable: false, configurable: false });
      if (name === "Function") defineGlobal("Function", blocked);
    }

    // ---------------------------------------------------------------------------------------
    // Hooks for the Rust event loop
    // ---------------------------------------------------------------------------------------
    function reportError(prefix, e) {
      emitLog("error", `${prefix}${formatValue(e, 0, [], false)}`);
    }

    return {
      /** `result` for a call: resolve/reject the pending promise. */
      result(id, ok, value, code, message) {
        if (!mhas(pendingCalls, id)) {
          emitLog("debug", `runtime: ignoring a result for unknown call id ${id}`);
          return;
        }
        const p = mget(pendingCalls, id);
        mdel(pendingCalls, id);
        if (ok) p.resolve(value);
        else p.reject(hostError(code, message));
      },
      /** `invoke`: run the plugin's handler and answer with `reply`. */
      invoke(id, method, params) {
        const h = invokeHandler;
        if (h === null) {
          replyError(id, "EPLUGIN", "the plugin did not register an invoke handler (__bathys.onInvoke)");
          return;
        }
        let r;
        try {
          r = h(method, params);
        } catch (e) {
          replyFromError(id, e);
          return;
        }
        let then;
        try {
          then = isObjectLike(r) ? r.then : undefined;
        } catch (e) {
          replyFromError(id, e);
          return;
        }
        if (typeof then !== "function") {
          replyValue(id, r);
          return;
        }
        apply(promiseThen, apply(promiseResolve, PromiseCtor, [r]), [(v) => replyValue(id, v), (e) => replyFromError(id, e)]);
      },
      /** `zone`: the device's time zone changed. */
      zone(utcOffsetMin, utcOffsets) {
        zone = { utcOffsetMin, utcOffsets: deepFreeze(utcOffsets) };
      },
      /** `timer`: run the callback; intervals re-arm after it. */
      timer(id) {
        if (!mhas(timers, id)) return;
        const t = mget(timers, id);
        if (!t.armed) return;
        t.armed = false;
        if (!t.repeat) mdel(timers, id);
        try {
          apply(t.fn, G, t.args);
        } catch (e) {
          reportError("Uncaught exception in a timer callback: ", e);
        }
        if (t.repeat && mhas(timers, id) && mget(timers, id) === t) {
          t.armed = true;
          armTimer(id, t.ms);
        }
      },
      reportError,
      hasInvokeHandler() {
        return invokeHandler !== null;
      },
      /** Is the call waiting for its result (a `part` line names one, §5.5)? */
      pending(id) {
        return mhas(pendingCalls, id);
      },
      emitLog,
    };
  };
})();
