// SPDX-License-Identifier: MIT
/**
 * vm mode's runtime: a Node program that behaves like bathys-runtime and speaks the same §5.2
 * protocol on stdin/stdout (`node --experimental-vm-modules runtime.js --plugin-dir <dir>`). It
 * reads `init`, loads `<plugin-dir>/<manifest.main>` as an ES module into a `node:vm` context that
 * has only the runtime's globals (the bridge in `prelude.js`), refuses code generation from
 * strings, has no `Intl` or `WebAssembly`, and links no imports. Timers go to the host. Run in its
 * own process with `--max-old-space-size`, so a memory bomb ends only this process, as the
 * sandbox's memory cap would.
 *
 * Over the optional IPC channel it tells the host when it is idle: `{idle: n, out: m}` after the
 * n-th host line has been handled and its jobs have run, m being the lines written so far. The
 * host uses that for `settle()` and as the watchdog's heartbeat. Exit codes and crash lines are
 * the runtime's: 0 shutdown or end of input, 2 usage, 3 bad init, 4 load failure, 6 internal, and
 * `BATHYS-CRASH <kind> <message>` on stderr.
 */
import { readFileSync, statSync } from "node:fs";
import { join } from "node:path";
import vm from "node:vm";
import { fileURLToPath } from "node:url";
import { jsonNestingDepth, MAX_JSON_DEPTH } from "../json-depth.js";
import { PROTO_TABLES } from "../tables.js";

interface Hooks {
  deliver(line: string): void;
  reportError(prefix: string, e: unknown): void;
  hasInvokeHandler(): boolean;
  emitLog(level: string, msg: string): void;
}

const argv = process.argv.slice(2);
const dirAt = argv.indexOf("--plugin-dir");
if (dirAt < 0 || !argv[dirAt + 1]) {
  process.stderr.write("usage: runtime.js --plugin-dir <dir>\n");
  process.exit(2);
}
const data = {
  pluginDir: argv[dirAt + 1]!,
  preludePath: fileURLToPath(new URL("./prelude.js", import.meta.url)),
  errorCodes: [...PROTO_TABLES.errorCodes] as string[],
  surfaces: [...PROTO_TABLES.surfaces] as string[],
  hostApiVersion: PROTO_TABLES.hostApiVersion as string,
};
const MAX_LINE = 1024 * 1024;
const MAX_MAIN_BYTES = 8 * 1024 * 1024;
let linesOut = 0;

function post(line: string): void {
  linesOut++;
  process.stdout.write(`${line}\n`);
}

/** The runtime replaces lone surrogates in every line it writes (JSON.stringify escapes them). */
function replaceLoneSurrogateEscapes(json: string): string {
  if (!json.includes("\\u")) return json;
  let out = "";
  let last = 0;
  for (let i = 0; i < json.length; i++) {
    if (json.charCodeAt(i) !== 92) continue;
    const next = json[i + 1];
    if (next === "u") {
      const hex = json.slice(i + 2, i + 6);
      const cp = Number.parseInt(hex, 16);
      if (hex.length === 4 && cp >= 0xd800 && cp <= 0xdfff) {
        // JSON.stringify writes pairs raw, so an escaped surrogate is a lone one, unless a text
        // carries an escaped pair (a high escape followed by a low escape): keep that.
        const isHigh = cp <= 0xdbff;
        const after = json.slice(i + 6, i + 12);
        const lowNext = isHigh && /^\\u[dD][c-fC-F][0-9a-fA-F]{2}$/.test(after);
        if (lowNext) {
          i += 11;
          continue;
        }
        out += json.slice(last, i) + "\\ufffd";
        last = i + 6;
      }
      i += 5;
    } else {
      i++;
    }
  }
  return out + json.slice(last);
}

function logLine(level: string, msg: string): string {
  let m = msg.toWellFormed();
  let line = JSON.stringify({ t: "log", level, msg: m });
  if (Buffer.byteLength(line, "utf8") > MAX_LINE) {
    // Cut the message so the line fits; hostd cuts it to 4 KiB anyway.
    while (Buffer.byteLength(line, "utf8") > MAX_LINE) {
      m = m.slice(0, Math.floor(m.length * 0.9));
      line = JSON.stringify({ t: "log", level, msg: `${m}…` });
    }
  }
  return line;
}

const native = {
  /** 0 when written; else nothing is written: the size over the cap, or -2 nested too deeply. */
  write(line: string): number {
    const text = replaceLoneSurrogateEscapes(line).toWellFormed();
    const n = Buffer.byteLength(text, "utf8");
    if (n > MAX_LINE) return n;
    if (jsonNestingDepth(text) > MAX_JSON_DEPTH) return -2;
    post(text);
    return 0;
  },
  log(level: string, msg: string): void {
    post(logLine(level, String(msg)));
  },
  urlParse(input: string, base?: string): string[] | null {
    let u: URL;
    try {
      u = base === undefined ? new URL(input) : new URL(input, base);
    } catch {
      return null;
    }
    return parts(u);
  },
  urlSet(href: string, name: string, value: string): string[] {
    const u = new URL(href);
    (u as unknown as Record<string, string>)[name] = value;
    return parts(u);
  },
  formParse(s: string): string[] {
    const out: string[] = [];
    for (const [k, v] of new URLSearchParams(s)) out.push(k, v);
    return out;
  },
  formSerialize(flat: string[]): string {
    const p = new URLSearchParams();
    for (let i = 0; i + 1 < flat.length; i += 2) p.append(String(flat[i]), String(flat[i + 1]));
    return p.toString();
  },
};

function parts(u: URL): string[] {
  return [u.href, u.origin, u.protocol, u.username, u.password, u.host, u.hostname, u.port, u.pathname, u.search, u.hash];
}

let exiting = false;
function crash(kind: "protocol" | "load" | "oom" | "internal", message: string, code: number): never {
  exiting = true;
  try {
    post(logLine("error", `runtime: ${kind}: ${message}`));
  } catch {
    // ignore
  }
  process.stderr.write(`BATHYS-CRASH ${kind} ${message.replace(/[\r\n]+/g, " | ")}\n`);
  process.exitCode = code;
  setImmediate(() => process.exit(code));
  throw new ExitSignal();
}

class ExitSignal extends Error {}

function checkMain(main: string): string | undefined {
  if (main.length === 0) return "manifest.main is empty";
  if (main.length > 255) return "manifest.main is longer than 255 bytes";
  if (!/^[A-Za-z0-9._/-]+$/.test(main)) return `manifest.main ${JSON.stringify(main)} has characters outside [A-Za-z0-9._/-]`;
  if (main.startsWith("/")) return `manifest.main ${JSON.stringify(main)} is absolute`;
  const m = main.startsWith("./") ? main.slice(2) : main;
  if (m.split("/").some((s) => s === "" || s === "." || s === "..")) {
    return `manifest.main ${JSON.stringify(main)} must be a plain relative path (no empty, \`.\` or \`..\` segments)`;
  }
  return undefined;
}

let handled = 0;
let received = 0;
let hooks: Hooks | undefined;
let ready = false;
const early: string[] = [];
let initDone = false;

function scheduleIdle(): void {
  setImmediate(() => {
    if (exiting) return;
    process.send?.({ idle: handled, out: linesOut });
  });
}

/** Safe integer id of a host message, if it has one. */
function idOf(msg: { id?: unknown }): number | undefined {
  return typeof msg.id === "number" && Number.isSafeInteger(msg.id) && msg.id >= 0 ? msg.id : undefined;
}

function dispatch(line: string, msg: { t?: unknown; id?: unknown }): void {
  // §5.2: a line nests at most 128 arrays and objects, envelope included. As in bathys-runtime,
  // a deeper host line settles its call with EINVAL, gets an EINVAL reply, or is logged and ignored.
  const depth = jsonNestingDepth(line);
  if (depth > MAX_JSON_DEPTH) {
    const why = `the host line nests ${depth} arrays and objects; at most ${MAX_JSON_DEPTH} are allowed`;
    const id = idOf(msg);
    if (msg.t === "result" && id !== undefined) {
      hooks!.deliver(JSON.stringify({ t: "result", id, ok: false, e: { code: "EINVAL", message: why } }));
    } else if (msg.t === "invoke" && id !== undefined) {
      post(JSON.stringify({ t: "reply", id, ok: false, e: { code: "EINVAL", message: why } }));
    } else {
      hooks!.emitLog("error", `runtime: ignoring a ${JSON.stringify(msg.t)} message: ${why}`);
    }
    return;
  }
  if (msg.t === "result" || msg.t === "timer") {
    hooks!.deliver(line);
  } else if (msg.t === "invoke") {
    if (!ready) early.push(line);
    else hooks!.deliver(line);
  } else if (msg.t === "shutdown") {
    exiting = true;
    setImmediate(() => process.exit(0));
  } else if (msg.t === "init") {
    hooks!.emitLog("warn", "runtime: ignoring a second init");
  } else {
    hooks!.emitLog("warn", `runtime: ignoring an unknown message type ${JSON.stringify(msg.t)}`);
  }
}

function onLine(line: string): void {
  if (exiting) return;
  received++;
  try {
    if (!initDone) {
      initDone = true;
      start(line);
    } else if (line.trim() !== "") {
      let msg: { t?: unknown };
      try {
        msg = JSON.parse(line) as { t?: unknown };
      } catch (e) {
        hooks!.emitLog("error", `runtime: ignoring a malformed host line (${Buffer.byteLength(line)} bytes): ${(e as Error).message}`);
        return;
      }
      dispatch(line, msg);
    }
  } catch (e) {
    if (!(e instanceof ExitSignal)) {
      try {
        crash("internal", e instanceof Error ? e.message : String(e), 6);
      } catch {
        // exiting
      }
    }
  } finally {
    handled++;
    scheduleIdle();
  }
}

function start(line: string): void {
  const depth = jsonNestingDepth(line);
  if (depth > MAX_JSON_DEPTH) {
    crash("protocol", `the init line nests ${depth} arrays and objects; at most ${MAX_JSON_DEPTH} are allowed`, 3);
  }
  let init: Record<string, unknown>;
  try {
    init = JSON.parse(line) as Record<string, unknown>;
  } catch (e) {
    crash("protocol", `line is not a valid message: ${(e as Error).message}`, 3);
  }
  if (init === null || typeof init !== "object" || init.t !== "init") {
    crash("protocol", `the first message must be init, got ${JSON.stringify((init as { t?: unknown } | null)?.t)}`, 3);
  }
  const manifest = init.manifest as Record<string, unknown> | undefined;
  if (manifest === null || typeof manifest !== "object" || Array.isArray(manifest)) crash("protocol", "init has no manifest", 3);
  const main = typeof manifest.main === "string" ? manifest.main : "main.js";
  const bad = checkMain(main);
  if (bad) crash("protocol", bad, 3);
  const api = typeof init.api === "string" ? init.api : data.hostApiVersion;
  const locale = typeof init.locale === "string" ? init.locale : "en";
  const layers = init.layers !== null && typeof init.layers === "object" ? init.layers : {};

  const path = join(data.pluginDir, main.startsWith("./") ? main.slice(2) : main);
  let source: string;
  try {
    const st = statSync(path);
    if (!st.isFile()) crash("load", `${path} is not a regular file`, 4);
    if (st.size > MAX_MAIN_BYTES) crash("load", `${path} is ${st.size} bytes; the runtime loads at most ${MAX_MAIN_BYTES}`, 4);
    source = readFileSync(path, "utf8");
  } catch (e) {
    if (e instanceof ExitSignal) throw e;
    crash("load", `cannot open ${path}: ${(e as Error).message}`, 4);
  }

  const context = vm.createContext(Object.create(null) as object, {
    name: "bathys-plugin",
    codeGeneration: { strings: false, wasm: false },
  });
  // The runtime (QuickJS) has neither; V8 contexts have both.
  vm.runInContext("delete globalThis.Intl; delete globalThis.WebAssembly; delete globalThis.console;", context);
  const install = new vm.Script(readFileSync(data.preludePath, "utf8"), { filename: "bathys-prelude.js" }).runInContext(context) as (
    native: unknown,
    boot: unknown,
  ) => Hooks;
  const boot = {
    maxLineBytes: MAX_LINE,
    maxLineDepth: MAX_JSON_DEPTH,
    maxId: Number.MAX_SAFE_INTEGER,
    maxActiveTimers: 1000,
    errorCodes: data.errorCodes,
    surfaces: data.surfaces,
    api,
    manifestJson: JSON.stringify(manifest),
    layersJson: JSON.stringify(layers),
    locale,
    steamLanguage: typeof init.steamLanguage === "string" ? init.steamLanguage : undefined,
  };
  hooks = install(native, boot);
  if (api.split(".")[0] !== data.hostApiVersion.split(".")[0]) {
    hooks.emitLog("warn", `runtime: init.api ${JSON.stringify(api)} differs in major version from this runtime's ${data.hostApiVersion}`);
  }

  const started = Date.now();
  let mod: vm.SourceTextModule;
  try {
    mod = new vm.SourceTextModule(source, {
      identifier: main,
      context,
      // The native runtime's words, so a plugin sees the same error in both modes.
      importModuleDynamically: ((specifier: string) => {
        throw new TypeError(`dynamic import(${JSON.stringify(String(specifier))}) is not supported in the Bathysphere plugin runtime (SPEC §5.2)`);
      }) as never,
    });
  } catch (e) {
    crash("load", `${main}: ${(e as Error).message}`, 4);
  }
  const evaluation = (async () => {
    await mod.link((specifier) => {
      throw new Error(`${main} imports ${JSON.stringify(specifier)}: a plugin is one bundled module with no imports (SPEC §3.1)`);
    });
    await mod.evaluate();
  })();
  evaluation.then(
    () => {
      if (exiting) return;
      if (!hooks!.hasInvokeHandler()) {
        hooks!.emitLog("warn", "runtime: main.js registered no invoke handler (__bathys.onInvoke); invokes will fail with EPLUGIN");
      }
      ready = true;
      post('{"t":"ready"}');
      hooks!.emitLog("debug", `runtime: ready in ${Date.now() - started} ms (fake host vm mode)`);
      for (const l of early.splice(0)) hooks!.deliver(l);
      scheduleIdle();
    },
    (e: unknown) => {
      if (exiting) return;
      const text = e !== null && typeof e === "object" && "message" in e ? `${String((e as Error).name)}: ${String((e as Error).message)}` : String(e);
      try {
        crash("load", `${main} failed: ${text}`, 4);
      } catch {
        // exiting
      }
    },
  );
}

process.on("unhandledRejection", (reason) => {
  if (exiting || !hooks) return;
  hooks.reportError("Unhandled promise rejection: ", reason);
});
process.on("uncaughtException", (e) => {
  if (e instanceof ExitSignal) return;
  if (exiting || !hooks) return;
  hooks.reportError("Uncaught exception: ", e);
});

// Host lines: split stdin at "\n" ourselves (UTF-8), one line at a time.
let rest = "";
process.stdin.setEncoding("utf8");
process.stdin.on("data", (chunk: string) => {
  const text = rest + chunk;
  const parts = text.split("\n");
  rest = parts.pop() ?? "";
  for (const line of parts) onLine(line);
});
process.stdin.on("end", () => {
  if (rest !== "") onLine(rest);
  exiting = true;
  setImmediate(() => process.exit(0));
});
process.on("disconnect", () => {
  // The host went away.
  process.exit(0);
});
