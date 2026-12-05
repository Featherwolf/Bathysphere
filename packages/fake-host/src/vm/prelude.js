// SPDX-License-Identifier: MIT
// The fake host's in-sandbox bridge for vm mode (SPEC §5.2): evaluated in the plugin's vm
// context before main.js, it installs `__bathys` and the runtime's web globals and returns the
// hooks the worker calls for host messages. It mirrors the behaviour of bathys-runtime's bridge
// (same lines on the wire, same errors), written independently from the SPEC and from that
// runtime's observable behaviour.
//
// The script's completion value is `install(native, boot)`:
//   native: functions from the worker realm (line output, URL parsing); they take and return
//           primitives or plain arrays of strings only, and plugin code never sees them
//   boot:   values from `init` plus protocol constants
(function () {
  "use strict";
  let installed = false;

  return function install(native, boot) {
    if (installed) throw new Error("bathys bridge: install() called twice");
    installed = true;

    const G = globalThis;
    const stringify = JSON.stringify;
    const parseJSON = JSON.parse;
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
    const NumberCtor = Number;
    const NumberIsSafeInteger = Number.isSafeInteger;
    const MathTrunc = Math.trunc;
    const DateNow = Date.now;
    const FnToString = Function.prototype.toString;
    const mapGet = Map.prototype.get;
    const mapSet = Map.prototype.set;
    const mapHas = Map.prototype.has;
    const mapDelete = Map.prototype.delete;
    const setHas = Set.prototype.has;
    const mget = (m, k) => apply(mapGet, m, [k]);
    const mset = (m, k, v) => apply(mapSet, m, [k, v]);
    const mhas = (m, k) => apply(mapHas, m, [k]);
    const mdel = (m, k) => apply(mapDelete, m, [k]);
    const shas = (s, k) => apply(setHas, s, [k]);

    const MAX_LINE = boot.maxLineBytes;
    const MAX_LINE_DEPTH = boot.maxLineDepth;
    const MAX_ID = boot.maxId;
    const CODES = new SafeSet(boot.errorCodes);
    const SURFACES = new SafeSet(boot.surfaces);
    const SURFACE_LIST = boot.surfaces.join(", ");
    const LEVELS = new SafeSet(["debug", "info", "warn", "error"]);
    const MAX_ERROR_MESSAGE = 4096;
    const TIMER_MAX_MS = 2147483647;
    const MAX_TIMERS = boot.maxActiveTimers;

    const nativeWrite = native.write;
    const nativeLog = native.log;

    /**
     * Writes one line; returns 0, the line's size when it is over the cap, or -2 when it nests
     * more than MAX_LINE_DEPTH arrays and objects (nothing is written in either case).
     */
    function send(line) {
      if (line.length > MAX_LINE) return line.length;
      return nativeWrite(line);
    }

    function emitLog(level, msg) {
      nativeLog(level, msg);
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
      return s.length > n ? s.slice(0, n - 1) + "…" : s;
    }

    function isObjectLike(v) {
      return v !== null && (typeof v === "object" || typeof v === "function");
    }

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

    function codeOf(err) {
      try {
        if (isObjectLike(err) && typeof err.code === "string" && shas(CODES, err.code)) return err.code;
      } catch {
        // fall through
      }
      return "EPLUGIN";
    }

    function hostError(code, message) {
      const e = new ErrorCtor(message);
      e.code = code;
      return e;
    }

    function refusal(kind, n) {
      if (n === -2) {
        return `the ${kind} line would nest more than ${MAX_LINE_DEPTH} arrays and objects (envelope included) and was not written`;
      }
      return `the ${kind} line would be at least ${n} bytes, over the ${MAX_LINE}-byte limit`;
    }

    // -----------------------------------------------------------------------------------------
    // Value formatting (console.*, __bathys.log, uncaught errors)
    // -----------------------------------------------------------------------------------------
    const DEPTH = 2;
    const ITEMS = 100;
    const LONG_STRING = 10000;

    function quote(s) {
      return stringify(s.length > LONG_STRING ? s.slice(0, LONG_STRING) + "…" : s);
    }

    function fnName(f) {
      try {
        return typeof f.name === "string" && f.name !== "" ? f.name : "(anonymous)";
      } catch {
        return "(anonymous)";
      }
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
      stack = stack.replace(/\s+$/, "");
      // V8 starts the stack with "Name: message"; keep only the frames after it.
      const frames = stack.split("\n").filter((l) => /^\s+at /.test(l));
      let out = frames.length ? `${head}\n${frames.join("\n")}` : head;
      if (hasCause && depth < 3) out += `\n[cause]: ${formatValue(cause, depth + 1, [], true)}`;
      return out;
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
        if (tagOf(v) === "ArrayBuffer") return `ArrayBuffer { byteLength: ${v.byteLength} }`;
      } catch {
        return `[${tagOf(v)}]`;
      }
      if (depth > DEPTH) return ArrayIsArray(v) ? "[Array]" : `[${ctorName(v) || "Object"}]`;
      seen.push(v);
      try {
        const parts = [];
        let more = 0;
        let open = "{";
        let close = "}";
        let prefix = "";
        const indexed = ArrayIsArray(v) || ArrayBuffer.isView(v);
        if (indexed) {
          open = "[";
          close = "]";
          if (!ArrayIsArray(v)) prefix = `${tagOf(v)}(${v.length}) `;
          const n = v.length;
          for (let i = 0; i < n; i++) {
            if (parts.length >= ITEMS) {
              more = n - i;
              break;
            }
            parts.push(formatValue(v[i], depth + 1, seen, true));
          }
        } else if (v instanceof SafeMap) {
          prefix = `Map(${v.size}) `;
          for (const [k, x] of v) {
            if (parts.length >= ITEMS) {
              more = v.size - parts.length;
              break;
            }
            parts.push(`${formatValue(k, depth + 1, seen, true)} => ${formatValue(x, depth + 1, seen, true)}`);
          }
        } else if (v instanceof SafeSet) {
          prefix = `Set(${v.size}) `;
          for (const x of v) {
            if (parts.length >= ITEMS) {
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
          for (const k of ObjectKeys(v)) {
            if (indexed && /^(0|[1-9]\d*)$/.test(k)) continue;
            if (parts.length >= ITEMS) {
              more++;
              continue;
            }
            const d = ObjectGetOwnPropertyDescriptor(v, k);
            if (d === undefined) continue;
            const shown = "value" in d ? formatValue(d.value, depth + 1, seen, true) : d.get && d.set ? "[Getter/Setter]" : d.get ? "[Getter]" : "[Setter]";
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
            if (c === "s") {
              rep = typeof a === "string" ? a : typeof a === "bigint" ? `${a}n` : isObjectLike(a) ? formatValue(a, 1, [], true) : formatValue(a, 0, [], false);
            } else if (c === "d" || c === "i") {
              if (typeof a === "bigint") rep = `${a}n`;
              else if (typeof a === "symbol") rep = "NaN";
              else {
                const n = NumberCtor(a);
                rep = StringCtor(c === "i" ? MathTrunc(n) : n);
              }
            } else if (c === "f") {
              rep = typeof a === "symbol" ? "NaN" : StringCtor(parseFloat(a));
            } else if (c === "j") {
              try {
                rep = stringify(a);
              } catch (e) {
                rep = `[${messageOf(e)}]`;
              }
            } else if (c === "o" || c === "O") {
              rep = formatValue(a, 0, [], true);
            } else if (c === "c") {
              rep = "";
            } else continue;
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

    // -----------------------------------------------------------------------------------------
    // __bathys
    // -----------------------------------------------------------------------------------------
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
          if (typeof p !== "string" || p.charCodeAt(0) !== 123) {
            throw hostError("EINVAL", `__bathys.call(${stringify(method)}): params must be a JSON object`);
          }
        }
        const id = ++callSeq;
        const n = send('{"t":"call","id":' + id + ',"m":' + stringify(method) + ',"p":' + p + "}");
        if (n !== 0) throw hostError("EINVAL", `__bathys.call(${stringify(method)}): ${refusal("call", n)}`);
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
      if (typeof text !== "string" || text.charCodeAt(0) !== 123) {
        throw new TypeErrorCtor("__bathys.pushTree: the tree must be an object (a §6 UI tree)");
      }
      const n = send('{"t":"tree","surface":' + stringify(surface) + ',"id":' + stringify(id) + instPart + ',"tree":' + text + "}");
      if (n !== 0) {
        // §5.2: the tree is dropped with a log line, and the plugin learns it here too.
        const why = `__bathys.pushTree: ${refusal("tree", n)}`;
        emitLog("warn", why);
        const e = new RangeErrorCtor(why);
        ObjectDefineProperty(e, "code", { value: "EINVAL", writable: true, enumerable: false, configurable: true });
        throw e;
      }
    }

    function log(level, ...args) {
      if (typeof level !== "string" || !shas(LEVELS, level)) {
        throw new TypeErrorCtor("__bathys.log: level must be one of debug, info, warn, error");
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

    const bridge = {
      version: 1,
      api: boot.api,
      manifest: deepFreeze(parseJSON(boot.manifestJson)),
      layers: deepFreeze(parseJSON(boot.layersJson)),
      locale: boot.locale,
      call,
      onInvoke,
      pushTree,
      log,
      // The device's UTC offsets (§5.2): the fake host sends none, in init or a `zone` line.
      utcOffsetMin: undefined,
      utcOffsets: undefined,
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
      if (text === undefined) text = "{}";
      const n = send('{"t":"reply","id":' + id + ',"ok":true,"v":' + text + "}");
      if (n !== 0) replyError(id, "EPLUGIN", refusal("reply", n));
    }

    // -----------------------------------------------------------------------------------------
    // console
    // -----------------------------------------------------------------------------------------
    let indent = "";
    const counts = new SafeMap();
    const timeLabels = new SafeMap();

    function consoleEmit(level, text) {
      if (indent !== "") text = indent + text.replace(/\n/g, "\n" + indent);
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
    const consoleObject = {
      log: method("info"),
      info: method("info"),
      debug: method("debug"),
      warn: method("warn"),
      error: method("error"),
      dir: (v) => consoleEmit("info", formatValue(v, 0, [], true)),
      table: (v) => consoleEmit("info", formatValue(v, 0, [], true)),
      trace(...args) {
        const stack = (new ErrorCtor().stack || "")
          .split("\n")
          .filter((l) => /^\s+at /.test(l))
          .join("\n");
        consoleEmit("debug", `Trace${args.length ? ": " + formatArgs(args) : ""}${stack ? "\n" + stack : ""}`);
      },
      assert(cond, ...args) {
        if (!cond) consoleEmit("error", `Assertion failed${args.length ? ": " + formatArgs(args) : ""}`);
      },
      count(l) {
        const k = label(l);
        const n = (mget(counts, k) || 0) + 1;
        mset(counts, k, n);
        consoleEmit("info", `${k}: ${n}`);
      },
      countReset(l) {
        mdel(counts, label(l));
      },
      time(l) {
        mset(timeLabels, label(l), DateNow());
      },
      timeLog(l, ...args) {
        const k = label(l);
        const t = mget(timeLabels, k);
        if (t === undefined) consoleEmit("warn", `No such label '${k}' for console.timeLog()`);
        else consoleEmit("info", `${k}: ${DateNow() - t}ms${args.length ? " " + formatArgs(args) : ""}`);
      },
      timeEnd(l) {
        const k = label(l);
        const t = mget(timeLabels, k);
        if (t === undefined) consoleEmit("warn", `No such label '${k}' for console.timeEnd()`);
        else {
          mdel(timeLabels, k);
          consoleEmit("info", `${k}: ${DateNow() - t}ms`);
        }
      },
      group(...args) {
        if (args.length) consoleEmit("info", formatArgs(args));
        indent += "  ";
      },
      groupEnd() {
        indent = indent.slice(2);
      },
    };
    consoleObject.groupCollapsed = consoleObject.group;
    defineGlobal("console", consoleObject);

    // -----------------------------------------------------------------------------------------
    // Timers: the host runs them (timer.set / timer.clear / timer)
    // -----------------------------------------------------------------------------------------
    let timerSeq = 0;
    const timers = new SafeMap();

    function delayOf(ms) {
      let n = typeof ms === "symbol" ? NaN : NumberCtor(ms);
      if (!(n >= 0)) n = 0;
      n = MathTrunc(n);
      return n > TIMER_MAX_MS ? TIMER_MAX_MS : n;
    }

    function arm(id, ms) {
      send('{"t":"timer.set","id":' + id + ',"ms":' + ms + "}");
    }

    function setTimer(name, repeat, fn, ms, args) {
      if (typeof fn !== "function") {
        throw new TypeErrorCtor(`${name}: the callback must be a function (string callbacks would need eval, which this runtime disables)`);
      }
      // §5.2: more than 1,000 active timers is a protocol violation, so the 1,001st is refused here.
      if (timers.size >= MAX_TIMERS) {
        const e = new RangeErrorCtor(`${name}: this plugin already has ${MAX_TIMERS} active timers (SPEC §5.2 limit)`);
        ObjectDefineProperty(e, "code", { value: "EQUOTA", writable: true, enumerable: false, configurable: true });
        throw e;
      }
      const id = ++timerSeq;
      const t = { fn, args, ms: delayOf(ms), repeat, armed: true };
      mset(timers, id, t);
      arm(id, t.ms);
      return id;
    }

    function clearTimer(id) {
      const key = typeof id === "number" ? id : NumberCtor(id);
      const t = mget(timers, key);
      if (t === undefined) return;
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

    function reportError(prefix, e) {
      emitLog("error", `${prefix}${formatValue(e, 0, [], false)}`);
    }

    defineGlobal("queueMicrotask", function queueMicrotask(callback) {
      if (typeof callback !== "function") throw new TypeErrorCtor("queueMicrotask: the callback must be a function");
      apply(promiseThen, apply(promiseResolve, PromiseCtor, []), [
        () => {
          try {
            callback();
          } catch (e) {
            reportError("Uncaught exception in a microtask: ", e);
          }
        },
      ]);
    });

    // -----------------------------------------------------------------------------------------
    // TextEncoder / TextDecoder (UTF-8 only)
    // -----------------------------------------------------------------------------------------
    function utf8Encode(s) {
      const out = [];
      for (let i = 0; i < s.length; i++) {
        let c = s.charCodeAt(i);
        if (c >= 0xd800 && c <= 0xdbff && i + 1 < s.length) {
          const d = s.charCodeAt(i + 1);
          if (d >= 0xdc00 && d <= 0xdfff) {
            c = 0x10000 + ((c - 0xd800) << 10) + (d - 0xdc00);
            i++;
          } else c = 0xfffd;
        } else if (c >= 0xd800 && c <= 0xdfff) c = 0xfffd;
        if (c < 0x80) out.push(c);
        else if (c < 0x800) out.push(0xc0 | (c >> 6), 0x80 | (c & 63));
        else if (c < 0x10000) out.push(0xe0 | (c >> 12), 0x80 | ((c >> 6) & 63), 0x80 | (c & 63));
        else out.push(0xf0 | (c >> 18), 0x80 | ((c >> 12) & 63), 0x80 | ((c >> 6) & 63), 0x80 | (c & 63));
      }
      return new Uint8Array(out);
    }

    /** Decodes UTF-8 (WHATWG: maximal subparts become U+FFFD). Returns [text, bytes used]. */
    function utf8Decode(b, fatal, stream) {
      let s = "";
      let i = 0;
      const n = b.length;
      const bad = () => {
        if (fatal) {
          const e = new TypeErrorCtor("The encoded data was not valid for encoding utf-8");
          throw e;
        }
        s += "�";
      };
      while (i < n) {
        const c = b[i];
        if (c < 0x80) {
          s += StringCtor.fromCharCode(c);
          i++;
          continue;
        }
        let need = 0;
        let cp = 0;
        let lo = 0x80;
        let hi = 0xbf;
        if (c >= 0xc2 && c <= 0xdf) {
          need = 1;
          cp = c & 0x1f;
        } else if (c >= 0xe0 && c <= 0xef) {
          need = 2;
          cp = c & 0xf;
          if (c === 0xe0) lo = 0xa0;
          if (c === 0xed) hi = 0x9f;
        } else if (c >= 0xf0 && c <= 0xf4) {
          need = 3;
          cp = c & 0x7;
          if (c === 0xf0) lo = 0x90;
          if (c === 0xf4) hi = 0x8f;
        } else {
          bad();
          i++;
          continue;
        }
        let j = 1;
        let ok = true;
        for (; j <= need; j++) {
          if (i + j >= n) {
            ok = false;
            break;
          }
          const x = b[i + j];
          const l = j === 1 ? lo : 0x80;
          const h = j === 1 ? hi : 0xbf;
          if (x < l || x > h) {
            ok = false;
            break;
          }
          cp = (cp << 6) | (x & 0x3f);
        }
        if (!ok) {
          if (i + j >= n && stream) return [s, i];
          bad();
          i += j;
          continue;
        }
        s += StringCtor.fromCodePoint(cp);
        i += need + 1;
      }
      return [s, i];
    }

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
      if (input instanceof ArrayBuffer || input instanceof SharedArrayBuffer) return new Uint8Array(input);
      if (ArrayBuffer.isView(input)) return new Uint8Array(input.buffer, input.byteOffset, input.byteLength);
      throw new TypeErrorCtor(`${who}: input must be an ArrayBuffer or an ArrayBufferView`);
    }

    const UTF8_LABELS = new SafeSet(["unicode-1-1-utf-8", "unicode11utf8", "unicode20utf8", "utf-8", "utf8", "x-unicode20utf8"]);

    class TextDecoder {
      #fatal;
      #ignoreBOM;
      #pending = null;
      #bomSeen = false;
      constructor(label = "utf-8", options = undefined) {
        const l = StringCtor(label).replace(/^[\t\n\f\r ]+|[\t\n\f\r ]+$/g, "").toLowerCase();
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
        if (r[1] < bytes.length) this.#pending = bytes.slice(r[1]);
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

    // -----------------------------------------------------------------------------------------
    // atob / btoa (HTML forgiving-base64)
    // -----------------------------------------------------------------------------------------
    const B64 = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    function invalidCharacter(message) {
      const e = new ErrorCtor(message);
      ObjectDefineProperty(e, "name", { value: "InvalidCharacterError", writable: true, enumerable: false, configurable: true });
      return e;
    }
    defineGlobal("btoa", function btoa(data) {
      if (arguments.length === 0) throw new TypeErrorCtor("btoa: 1 argument required");
      const s = StringCtor(data);
      let out = "";
      for (let i = 0; i < s.length; i += 3) {
        const a = s.charCodeAt(i);
        const b = i + 1 < s.length ? s.charCodeAt(i + 1) : 0;
        const c = i + 2 < s.length ? s.charCodeAt(i + 2) : 0;
        if (a > 255 || b > 255 || c > 255) throw invalidCharacter("btoa: the string contains characters outside of the Latin1 range");
        const n = (a << 16) | (b << 8) | c;
        out += B64[(n >> 18) & 63] + B64[(n >> 12) & 63] + (i + 1 < s.length ? B64[(n >> 6) & 63] : "=") + (i + 2 < s.length ? B64[n & 63] : "=");
      }
      return out;
    });
    defineGlobal("atob", function atob(data) {
      if (arguments.length === 0) throw new TypeErrorCtor("atob: 1 argument required");
      let s = StringCtor(data).replace(/[\t\n\f\r ]/g, "");
      if (s.length % 4 === 0) s = s.replace(/={1,2}$/, "");
      if (s.length % 4 === 1 || /[^A-Za-z0-9+/]/.test(s)) throw invalidCharacter("atob: the string is not correctly base64-encoded");
      let out = "";
      let buf = 0;
      let bits = 0;
      for (let i = 0; i < s.length; i++) {
        buf = (buf << 6) | B64.indexOf(s[i]);
        bits += 6;
        if (bits >= 8) {
          bits -= 8;
          out += StringCtor.fromCharCode((buf >> bits) & 255);
        }
      }
      return out;
    });

    // -----------------------------------------------------------------------------------------
    // structuredClone (JSON-compatible values plus the usual built-ins and cycles)
    // -----------------------------------------------------------------------------------------
    function cloneError(what) {
      const e = new ErrorCtor(`structuredClone: ${what} could not be cloned`);
      ObjectDefineProperty(e, "name", { value: "DataCloneError", writable: true, enumerable: false, configurable: true });
      return e;
    }
    const ERRORS = { Error, EvalError, RangeError, ReferenceError, SyntaxError, TypeError, URIError };
    defineGlobal("structuredClone", function structuredClone(value, options = undefined) {
      if (arguments.length === 0) throw new TypeErrorCtor("structuredClone: 1 argument required");
      if (isObjectLike(options) && options.transfer !== undefined && options.transfer !== null && options.transfer.length > 0) {
        throw cloneError("a transfer list");
      }
      const memo = new SafeMap();
      const clone = (v) => {
        if (typeof v === "symbol") throw cloneError(safeString(v));
        if (typeof v === "function") throw cloneError(`function ${fnName(v)}`);
        if (v === null || typeof v !== "object") return v;
        if (mhas(memo, v)) return mget(memo, v);
        const keep = (o) => (mset(memo, v, o), o);
        if (ArrayIsArray(v)) {
          const out = keep(new Array(v.length));
          for (const k of ObjectKeys(v)) out[k] = clone(v[k]);
          return out;
        }
        if (v instanceof Date) return keep(new Date(v.getTime()));
        if (v instanceof RegExp) return keep(new RegExp(v.source, v.flags));
        if (v instanceof SafeMap) {
          const out = keep(new SafeMap());
          for (const [k, x] of v) out.set(clone(k), clone(x));
          return out;
        }
        if (v instanceof SafeSet) {
          const out = keep(new SafeSet());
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
          const C = ERRORS[v.name] || ErrorCtor;
          const out = keep(new C(v.message));
          if (typeof v.stack === "string") ObjectDefineProperty(out, "stack", { value: v.stack, writable: true, configurable: true });
          if ("cause" in v) out.cause = clone(v.cause);
          return out;
        }
        if (v instanceof Boolean) return keep(new Boolean(v.valueOf()));
        if (v instanceof Number) return keep(new Number(v.valueOf()));
        if (v instanceof String) return keep(new String(v.valueOf()));
        if (v instanceof PromiseCtor || v instanceof WeakMap || v instanceof WeakSet || v instanceof WeakRef) throw cloneError(tagOf(v));
        const out = keep({});
        for (const k of ObjectKeys(v)) out[k] = clone(v[k]);
        return out;
      };
      return clone(value);
    });

    // -----------------------------------------------------------------------------------------
    // URL and URLSearchParams (WHATWG; parsing by the worker realm's URL)
    // -----------------------------------------------------------------------------------------
    const urlParse = native.urlParse;
    const urlSet = native.urlSet;
    const formParse = native.formParse;
    const formSerialize = native.formSerialize;
    const H = 0, ORIGIN = 1, PROTOCOL = 2, USERNAME = 3, PASSWORD = 4, HOST = 5, HOSTNAME = 6, PORT = 7, PATHNAME = 8, SEARCH = 9, HASH = 10;
    const copy = (a) => (a === null ? null : [...a]);

    const paramsOwner = new WeakMap();
    let setParamsList;
    let setUrlQuery;

    function toUSV(v) {
      return StringCtor(v).toWellFormed();
    }
    function pairsOf(flat) {
      const out = [];
      for (let i = 0; i + 1 < flat.length; i += 2) out.push([flat[i], flat[i + 1]]);
      return out;
    }
    function argc(args, n, name) {
      if (args.length < n) throw new TypeErrorCtor(`URLSearchParams.${name}: ${n} argument${n > 1 ? "s" : ""} required`);
    }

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
        this.#list = pairsOf(copy(formParse(toUSV(init))));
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

    class URL {
      #c;
      #params = null;
      constructor(url, base = undefined) {
        if (arguments.length === 0) throw new TypeErrorCtor("URL: 1 argument required");
        const input = toUSV(url);
        const c = copy(base === undefined ? urlParse(input) : urlParse(input, toUSV(base)));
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
        this.#c = copy(urlSet(this.#c[H], name, toUSV(value)));
      }
      #syncParams() {
        if (this.#params !== null) setParamsList(this.#params, pairsOf(copy(formParse(this.#c[SEARCH]))));
      }
      static {
        setUrlQuery = (u, serialized) => {
          u.#c = copy(urlSet(u.#c[H], "search", serialized));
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

    // -----------------------------------------------------------------------------------------
    // No eval and no Function constructors (§5.2). The context also refuses code generation from
    // strings, so these give the same EvalError the runtime gives instead of a different message.
    // -----------------------------------------------------------------------------------------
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

    // -----------------------------------------------------------------------------------------
    // Hooks for the worker's event loop
    // -----------------------------------------------------------------------------------------
    return {
      /** One host line (`result`, `invoke` or `timer`), parsed in this realm. */
      deliver(line) {
        const msg = parseJSON(line);
        if (msg.t === "result") {
          const p = mget(pendingCalls, msg.id);
          if (p === undefined) {
            emitLog("debug", `runtime: ignoring a result for unknown call id ${msg.id}`);
            return;
          }
          mdel(pendingCalls, msg.id);
          if (msg.ok === true) p.resolve(msg.v === undefined ? null : msg.v);
          else {
            const e = msg.e || {};
            p.reject(hostError(typeof e.code === "string" ? e.code : "EINTERNAL", typeof e.message === "string" ? e.message : ""));
          }
        } else if (msg.t === "invoke") {
          const id = msg.id;
          const h = invokeHandler;
          if (h === null) {
            replyError(id, "EPLUGIN", "the plugin did not register an invoke handler (__bathys.onInvoke)");
            return;
          }
          let r;
          try {
            r = h(msg.m, msg.p === undefined ? {} : msg.p);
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
        } else if (msg.t === "timer") {
          const t = mget(timers, msg.id);
          if (t === undefined || !t.armed) return;
          t.armed = false;
          if (!t.repeat) mdel(timers, msg.id);
          try {
            apply(t.fn, G, t.args);
          } catch (e) {
            reportError("Uncaught exception in a timer callback: ", e);
          }
          if (t.repeat && mget(timers, msg.id) === t) {
            t.armed = true;
            arm(msg.id, t.ms);
          }
        }
      },
      reportError,
      hasInvokeHandler() {
        return invokeHandler !== null;
      },
      emitLog,
    };
  };
})();
