// SPDX-License-Identifier: MIT
// The sandbox itself in both modes: the §5.2 globals (what exists, eval and the Function
// constructors blocked, the web globals' behaviour, console formatting), and how a sandbox ends
// (load failures, protocol violations, the vm watchdog, out of memory, shutdown). The native
// runtime and the vm bridge must agree on everything observable.
import assert from "node:assert/strict";
import { describe, test } from "node:test";
import { FakeHost, type Mode } from "@bathysphere/fake-host";
import { MODES, NATIVE_SKIP, probeManifest, startProbe } from "./helpers.js";

const GLOBALS = String.raw`
const attempt = (f) => { try { const r = f(); return "ran: " + String(r); } catch (e) { return e.name; } };
const t = {};
t.globals = () => {
  const types = {};
  for (const n of ["console", "setTimeout", "clearTimeout", "setInterval", "clearInterval", "queueMicrotask", "TextEncoder", "TextDecoder",
                   "atob", "btoa", "structuredClone", "URL", "URLSearchParams", "__bathys", "Intl", "eval", "Function", "process", "require",
                   "fetch", "performance", "window", "document", "navigator", "WebAssembly", "Buffer", "setImmediate", "XMLHttpRequest", "WebSocket"]) {
    types[n] = typeof globalThis[n];
  }
  return { types, bridge: Object.keys(__bathys).sort(), frozen: Object.isFrozen(__bathys) && Object.isFrozen(__bathys.manifest),
           version: __bathys.version, api: __bathys.api, locale: __bathys.locale, steamLanguage: __bathys.steamLanguage, layers: __bathys.layers };
};
t.blocked = () => ({
  eval: attempt(() => eval("1 + 1")),
  indirectEval: attempt(() => (0, eval)("1 + 1")),
  Function: attempt(() => new Function("return 1")()),
  ctorOfFn: attempt(() => (function () {}).constructor("return 1")()),
  async: attempt(() => (async function () {}).constructor("return 1")),
  generator: attempt(() => (function* () {}).constructor("yield 1")),
  asyncGenerator: attempt(() => (async function* () {}).constructor("yield 1")),
  reflect: attempt(() => Reflect.construct(Function, ["return 1"])),
  stringTimer: attempt(() => setTimeout("1 + 1", 0)),
  instanceofFunction: (() => 1) instanceof Function,
  json: JSON.parse('{"a":[1]}').a[0],
});
t.dynamicImport = async () => {
  try {
    await import("data:text/javascript,export default 1");
    return "ran";
  } catch (e) {
    return e.name + ": " + e.message;
  }
};
t.web = async () => {
  const enc = new TextEncoder(), dec = new TextDecoder();
  const order = [];
  queueMicrotask(() => order.push("micro"));
  order.push("sync");
  await null;
  const u = new URL("https://Example.com:443/a/../b?x=1&y=2#h");
  u.searchParams.append("z", "é");
  const src = { n: 1, d: new Date(86400000), m: new Map([["k", 1]]), s: new Set([1]), b: new Uint8Array([1, 2]), self: null };
  src.self = src;
  const c = structuredClone(src);
  return {
    encode: Array.from(enc.encode("aé€😀")),
    lone: Array.from(enc.encode("x" + String.fromCharCode(0xd800) + "y")),
    decode: dec.decode(new Uint8Array([0x61, 0xc3, 0xa9, 0xff, 0xf0, 0x9f, 0x98, 0x80])),
    stream: (() => { const d = new TextDecoder(); return d.decode(new Uint8Array([0xe2, 0x82]), { stream: true }) + "|" + d.decode(); })(),
    fatal: attempt(() => new TextDecoder("utf-8", { fatal: true }).decode(new Uint8Array([0xff]))),
    badLabel: attempt(() => new TextDecoder("latin1")),
    btoa: [btoa(""), btoa("f"), btoa("fo"), btoa("foo"), btoa("ÿþ")],
    atob: [atob("Zm9v"), atob(" Zm 9v\n"), atob("Zm8"), atob("/w==").charCodeAt(0)],
    atobErrors: [attempt(() => btoa("Ā")), attempt(() => atob("Zm9vY")), attempt(() => atob("Zm9v=")), attempt(() => atob("@@@@"))],
    url: [u.href, u.host, u.hostname, u.port, u.pathname, u.search, u.hash, u.origin, URL.canParse("nope"), attempt(() => new URL("nope"))],
    params: [...new URLSearchParams("a=1&b=2&a=3")].map((p) => p.join("=")).join("&"),
    clone: [c !== src, c.self === c, c.d instanceof Date, c.d.getTime(), c.m.get("k"), c.s.has(1), c.b instanceof Uint8Array, Array.from(c.b)],
    cloneErrors: [attempt(() => structuredClone(() => 1)), attempt(() => structuredClone(Symbol("s"))), attempt(() => structuredClone(Promise.resolve()))],
    order,
  };
};
t.console = () => {
  console.log("plain", 1, true, null, undefined);
  console.log({ a: 1, b: [1, 2, { c: "x" }], "d-e": "y" });
  console.log("%s is %d years and %i", "Bob", 42.5, 3.9, "extra");
  console.info([1, [2, [3, [4]]]]);
  console.warn(new Map([["k", { v: 1 }]]), new Set([1, "two"]));
  console.error(function named() {}, class Foo {}, Symbol("s"), 10n);
  console.debug(new Uint8Array([1, 2, 3]));
  console.count(); console.count(); console.count("x");
  console.group("g"); console.log("inside\nlines"); console.groupEnd(); console.log("out");
  console.assert(false, "nope"); console.assert(true, "silent");
  __bathys.log("warn", "via bridge", { k: [1] });
  const cyc = { n: 1 }; cyc.me = cyc; console.log(cyc);
  console.log("x".repeat(5000).length);
  return {};
};
__bathys.onInvoke((m, p) => t[m](p));
`;

async function globals(mode: Mode) {
  const host = await FakeHost.start({ bundle: GLOBALS, manifest: probeManifest(), mode, activate: false, steamLanguage: "brazilian", locale: "pt-BR" });
  try {
    const g = await host.invoke("globals");
    const blocked = { ...((await host.invoke("blocked")) as object), dynamicImport: await host.invoke("dynamicImport") };
    const web = await host.invoke("web");
    const before = host.logs.length;
    await host.invoke("console");
    await host.settle();
    const logs = host.logs.slice(before).map((l) => `${l.level}: ${l.msg}`);
    return { g, blocked, web, logs };
  } finally {
    await host.stop();
  }
}

const cache = new Map<Mode, ReturnType<typeof globals>>();
const get = (m: Mode) => {
  if (!cache.has(m)) cache.set(m, globals(m));
  return cache.get(m)!;
};

for (const mode of MODES) {
  describe(`sandbox globals, ${mode} mode`, () => {
    test("only the §5.2 globals exist; the bridge is frozen and carries init", async () => {
      const { g } = (await get(mode)) as { g: any };
      for (const n of ["console", "TextEncoder", "TextDecoder", "URL", "URLSearchParams", "__bathys"]) assert.match(g.types[n], /^(object|function)$/, n);
      for (const n of ["setTimeout", "clearTimeout", "setInterval", "clearInterval", "queueMicrotask", "atob", "btoa", "structuredClone", "eval", "Function"]) {
        assert.equal(g.types[n], "function", n);
      }
      for (const n of ["Intl", "process", "require", "fetch", "performance", "window", "document", "navigator", "WebAssembly", "Buffer", "setImmediate", "XMLHttpRequest", "WebSocket"]) {
        assert.equal(g.types[n], "undefined", `${n} must not exist`);
      }
      assert.deepEqual(g.bridge, ["api", "call", "layers", "locale", "log", "manifest", "onInvoke", "pushTree", "steamLanguage", "utcOffsetMin", "utcOffsets", "version"]);
      assert.equal(g.frozen, true);
      assert.equal(g.version, 1);
      assert.equal(g.api, "1.2.0");
      assert.equal(g.locale, "pt-BR");
      assert.equal(g.steamLanguage, "brazilian");
      // Panels → L1; a Quick Access tab → L3, and L3 brings L2 (shim-l3 needs the shim, §3.3).
      assert.deepEqual(g.layers, { l0: false, l1: true, l2: true, l3: true });
    });

    test("eval and every Function constructor throw EvalError; string timers and import() TypeError", async () => {
      const { blocked } = (await get(mode)) as { blocked: Record<string, unknown> };
      for (const k of ["eval", "indirectEval", "Function", "ctorOfFn", "async", "generator", "asyncGenerator", "reflect"]) assert.equal(blocked[k], "EvalError", k);
      // The same words in both modes (the vm bridge copies the runtime's message).
      assert.equal(blocked.dynamicImport, 'TypeError: dynamic import("data:text/javascript,export default 1") is not supported in the Bathysphere plugin runtime (SPEC §5.2)');
      assert.equal(blocked.stringTimer, "TypeError");
      assert.equal(blocked.instanceofFunction, true);
      assert.equal(blocked.json, 1);
    });

    test("TextEncoder/TextDecoder, atob/btoa, URL, structuredClone, queueMicrotask behave as the standards say", async () => {
      const { web } = (await get(mode)) as { web: any };
      assert.deepEqual(web.encode, [0x61, 0xc3, 0xa9, 0xe2, 0x82, 0xac, 0xf0, 0x9f, 0x98, 0x80]);
      assert.deepEqual(web.lone, [0x78, 0xef, 0xbf, 0xbd, 0x79]);
      assert.equal(web.decode, "aé�\u{1F600}");
      assert.equal(web.stream, "|�");
      assert.equal(web.fatal, "TypeError");
      assert.equal(web.badLabel, "RangeError");
      assert.deepEqual(web.btoa, ["", "Zg==", "Zm8=", "Zm9v", "//4="]);
      assert.deepEqual(web.atob, ["foo", "foo", "fo", 255]);
      assert.deepEqual(web.atobErrors, ["InvalidCharacterError", "InvalidCharacterError", "InvalidCharacterError", "InvalidCharacterError"]);
      assert.deepEqual(web.url, ["https://example.com/b?x=1&y=2&z=%C3%A9#h", "example.com", "example.com", "", "/b", "?x=1&y=2&z=%C3%A9", "#h", "https://example.com", false, "TypeError"]);
      assert.equal(web.params, "a=1&b=2&a=3");
      assert.deepEqual(web.clone, [true, true, true, 86400000, 1, true, true, [1, 2]]);
      assert.deepEqual(web.cloneErrors, ["DataCloneError", "DataCloneError", "DataCloneError"]);
      assert.deepEqual(web.order, ["sync", "micro"]);
    });

    test("console.* formats like the runtime", async () => {
      const { logs } = await get(mode);
      assert.deepEqual(logs, [
        "info: plain 1 true null undefined",
        `info: { a: 1, b: [ 1, 2, { c: "x" } ], "d-e": "y" }`,
        "info: Bob is 42.5 years and 3 extra",
        "info: [ 1, [ 2, [ 3, [Array] ] ] ]",
        `warn: Map(1) { "k" => { v: 1 } } Set(2) { 1, "two" }`,
        "error: [Function: named] [class Foo] Symbol(s) 10n",
        "debug: Uint8Array(3) [ 1, 2, 3 ]",
        "info: default: 1",
        "info: default: 2",
        "info: x: 1",
        "info: g",
        "info:   inside\n  lines",
        "info: out",
        "error: Assertion failed: nope",
        "warn: via bridge { k: [ 1 ] }",
        "info: { n: 1, me: [Circular] }",
        "info: 5000",
      ]);
    });
  });
}

describe("sandbox globals: native and vm modes agree", { skip: NATIVE_SKIP }, () => {
  test("every probe result and every log line", async () => {
    const [vm, native] = await Promise.all([get("vm"), get("native")]);
    assert.deepEqual(native, vm);
  });
});

for (const mode of MODES) {
  describe(`sandbox lifecycle, ${mode} mode`, () => {
    test("a main.js that throws: start() rejects with the load failure", async () => {
      await assert.rejects(
        FakeHost.start({ bundle: 'throw new Error("boom at load");', manifest: probeManifest(), mode }),
        (e: Error) => /ended before ready \(load\)/.test(e.message) && /boom at load/.test(e.message),
      );
    });

    test("an activate that throws: start() rejects, and the sandbox does not outlive it", async () => {
      // Found by hand: the sandbox kept running after the rejected start, and its pipes kept the
      // test process from exiting.
      const processes = () => process.getActiveResourcesInfo().filter((r) => r === "ProcessWrap").length;
      // The previous test's sandbox handle may still be closing: count from a quiet start.
      for (let i = 0; i < 100 && processes() > 0; i++) await new Promise((r) => setTimeout(r, 10));
      const before = processes();
      const src = '__bathys.onInvoke((m) => { if (m === "activate") throw new Error("boom in activate"); return {}; });';
      await assert.rejects(FakeHost.start({ bundle: src, manifest: probeManifest(), mode }), /activate: EPLUGIN: boom in activate/);
      // The child's handle closes shortly after its exit (once its pipes have drained).
      for (let i = 0; i < 100 && processes() > before; i++) await new Promise((r) => setTimeout(r, 10));
      assert.equal(processes(), before, "no sandbox process left");
    });

    test("a main.js with an import cannot load", async () => {
      await assert.rejects(FakeHost.start({ bundle: 'import x from "./other.js";\n__bathys.onInvoke(() => x);', manifest: probeManifest(), mode }), /ended before ready \(load\)/);
    });

    test("top-level await on a broker call is answered before ready", async () => {
      const src = 'const info = await __bathys.call("plugin.info");\n__bathys.onInvoke(() => info);';
      const host = await FakeHost.start({ bundle: src, manifest: probeManifest(), mode, activate: false });
      try {
        assert.equal(((await host.invoke("anything")) as { id: string }).id, "io.github.test.probe");
        assert.equal(host.calls[0]?.method, "plugin.info");
      } finally {
        await host.stop();
      }
    });

    test("the 1,001st active timer is refused in the sandbox (RangeError, code EQUOTA), never sent", async () => {
      const src = String.raw`
        __bathys.onInvoke(() => {
          for (let i = 0; i < 1000; i++) setTimeout(() => {}, 60000);
          try { setTimeout(() => {}, 1); return "sent"; } catch (e) { return [e.name, e.code, e.message]; }
        });`;
      const host = await FakeHost.start({ bundle: src, manifest: probeManifest(), mode, clock: "manual", activate: false });
      try {
        assert.deepEqual(await host.invoke("go"), ["RangeError", "EQUOTA", "setTimeout: this plugin already has 1000 active timers (SPEC §5.2 limit)"]);
        assert.equal(host.running, true);
        assert.equal(host.clock.kind, "manual");
      } finally {
        await host.stop();
      }
    });

    test("a line nested deeper than 128 levels is never sent: call EINVAL, reply EPLUGIN, pushTree throws", async () => {
      // call {"t":"call",…,"p":{"v":V}} and tree {…,"tree":{"children":V}} nest 2 + depth(V);
      // reply {"t":"reply",…,"v":V} nests 1 + depth(V).
      const src = String.raw`
        const nest = (n) => { let v = 1; for (let i = 0; i < n; i++) v = [v]; return v; };
        __bathys.onInvoke(async (m, p) => {
          if (m === "call") { try { await __bathys.call("plugin.info", { v: nest(p.n) }); return "settled"; } catch (e) { return [e.code, e.message]; } }
          if (m === "reply") return nest(p.n);
          if (m === "tree") { try { __bathys.pushTree("panel", "main", { type: "panel", children: nest(p.n) }, 1); return "pushed"; } catch (e) { return [e.name, e.code, e.message]; } }
          return null;
        });`;
      const host = await FakeHost.start({ bundle: src, manifest: probeManifest(), mode, activate: false });
      try {
        const sent = host.calls.length;
        await host.invoke("call", { n: 126 });
        assert.equal(host.calls.length, sent + 1, "128 levels are sent");
        const [code, message] = (await host.invoke("call", { n: 127 })) as [string, string];
        assert.equal(code, "EINVAL");
        assert.match(message, /call line would nest more than 128 arrays and objects/);
        assert.equal(host.calls.length, sent + 1, "nothing was sent");
        await host.invoke("reply", { n: 127 });
        const o = await host.invokeOutcome("reply", { n: 128 });
        assert.equal(o.ok, false);
        if (!o.ok) {
          assert.equal(o.e.code, "EPLUGIN");
          assert.match(o.e.message, /reply line would nest more than 128/);
        }
        assert.equal(await host.invoke("tree", { n: 126 }), "pushed");
        const [name, treeCode, treeMessage] = (await host.invoke("tree", { n: 127 })) as [string, string, string];
        assert.deepEqual([name, treeCode], ["RangeError", "EINVAL"]);
        assert.match(treeMessage, /tree line would nest more than 128/);
        await host.settle();
        assert.ok(
          host.logs.some((l) => l.level === "warn" && l.msg.startsWith("__bathys.pushTree: the tree line would nest")),
          "dropped with a log line",
        );
        assert.equal(host.running, true);
        assert.equal(host.crashes.length, 0);
      } finally {
        await host.stop();
      }
    });

    test("a host line deeper than 128 levels is answered, not processed: an invoke gets EINVAL, a deep init ends the runtime", async () => {
      // An invoke {"t":"invoke",…,"p":{"v":V}} nests 2 + depth(V). The runtime answers a deeper one
      // with EINVAL itself (the handler never sees it) and keeps running.
      const src = String.raw`
        let seen = 0;
        __bathys.onInvoke(async (m, p) => { if (m === "deep") { seen++; return "handled"; } if (m === "seen") return seen; return null; });`;
      const nest = (n: number): unknown => {
        let v: unknown = 1;
        for (let i = 0; i < n; i++) v = [v];
        return v;
      };
      const host = await FakeHost.start({ bundle: src, manifest: probeManifest(), mode, activate: false });
      try {
        assert.equal(await host.invoke("deep", { v: nest(126) }), "handled", "128 levels are processed");
        const o = await host.invokeOutcome("deep", { v: nest(127) });
        assert.equal(o.ok, false);
        if (!o.ok) {
          assert.equal(o.e.code, "EINVAL");
          assert.match(o.e.message, /the host line nests 129 arrays and objects; at most 128 are allowed/);
        }
        assert.equal(await host.invoke("seen", {}), 1, "the handler never saw the deep invoke");
        assert.equal(host.running, true);
        assert.equal(host.crashes.length, 0);
      } finally {
        await host.stop();
      }
      // init {"t":"init",…,"settings":{"k":V}} nests 2 + depth(V): a protocol failure (exit 3).
      await assert.rejects(
        FakeHost.start({ bundle: src, manifest: probeManifest(), mode, fixtures: { settings: { k: nest(127) as never } } }),
        (e: Error) => /ended before ready \(protocol\)/.test(e.message) && /init line nests 129 arrays and objects/.test(e.message),
      );
    });

    test("restart() starts a new sandbox run and re-renders open surfaces", async () => {
      // 1 s, not less: a busy machine can keep a healthy start or render from answering within
      // 300 ms of wall time, which the fake host's watchdog counts (stricter than the real
      // sandbox, whose 2 s budget counts the wasm thread's CPU time, with a 10 s wall backstop).
      const host = await startProbe(mode, {}, { watchdogMs: 1000 });
      try {
        const s = await host.render("panel", "main");
        const first = s.inst;
        if (host.mode === "vm") {
          // A runaway invoke: the watchdog traps the sandbox (a crash), then the test restarts it.
          await host.invokeOutcome("test.spin", {});
          await host.waitFor(() => !host.running);
          assert.equal(host.exit?.kind, "trap");
        }
        // (The native binary has no watchdog of its own: bathys-sandbox has it for runtime.wasm.)
        await host.restart();
        assert.equal(host.running, true);
        assert.notEqual(s.inst, first);
        assert.equal(s.tree.title, `panel:main:${s.inst}`);
      } finally {
        await host.stop();
      }
    });

    test("stop(): deactivate, shutdown, a clean exit", async () => {
      const host = await startProbe(mode);
      const exit = await host.stop();
      assert.equal(exit?.kind, "shutdown");
      assert.equal(exit?.code, 0);
      assert.deepEqual(host.crashes, []);
      assert.deepEqual(host.invokes.map((i) => i.method), ["activate", "deactivate"]);
    });
  });
}

describe("vm mode: the watchdog and the heap cap stand in for the sandbox's", () => {
  test("a runaway loop is trapped after watchdogMs", async () => {
    const host = await startProbe("vm", {}, { watchdogMs: 1000 });
    try {
      const o = await host.invokeOutcome("test.spin", {});
      assert.equal(o.ok, false);
      assert.equal(host.exit?.kind, "trap");
      assert.match(host.stderr.join("\n"), /BATHYS-TRAP/);
    } finally {
      await host.stop();
    }
  });

  test("a memory bomb ends the sandbox as out of memory", async () => {
    const src = '__bathys.onInvoke(() => { const a = []; for (;;) a.push(new Array(4e6).fill(Math.random())); });';
    const host = await FakeHost.start({ bundle: src, manifest: probeManifest(), mode: "vm", memoryLimitMb: 32, activate: false, watchdogMs: 0 });
    try {
      const o = await host.invokeOutcome("go", {});
      assert.equal(o.ok, false);
      assert.equal(host.exit?.kind, "oom");
    } finally {
      await host.stop();
    }
  });
});

describe("native mode: settle() and advance() wait for a runtime the machine has not scheduled", { skip: NATIVE_SKIP || (process.platform !== "linux" ? "needs Linux /proc" : false) }, () => {
  test("an interval keeps every tick while the runtime is held off the CPU", async () => {
    // Found by hand: under CPU load, advance() fired a timer, saw 25 ms without output, took the
    // runtime for idle and ended before its timer.set for the next tick arrived (ticks 1, not 2).
    // SIGSTOP holds the runtime the way a busy machine does, deterministically.
    const src = `let ticks = 0;
__bathys.onInvoke((m) => {
  if (m === "go") { const id = setInterval(() => { ticks++; if (ticks >= 3) clearInterval(id); }, 1000); return {}; }
  return m === "ticks" ? ticks : {};
});`;
    const host = await FakeHost.start({ bundle: src, manifest: probeManifest(), mode: "native", clock: "manual", activate: false });
    try {
      assert.ok(host.pid);
      await host.invoke("go");
      // Each advance spans two due times: the second exists only once the runtime has answered
      // the first with its timer.set.
      for (const [ms, want] of [[2500, 2], [1000, 3]] as const) {
        process.kill(host.pid!, "SIGSTOP");
        const resume = setTimeout(() => process.kill(host.pid!, "SIGCONT"), 150);
        try {
          await host.advance(ms);
        } finally {
          clearTimeout(resume);
          process.kill(host.pid!, "SIGCONT");
        }
        assert.equal(await host.invoke("ticks"), want, `after advancing ${ms} ms`);
      }
    } finally {
      await host.stop();
    }
  });
});

describe("native mode: out of memory is the runtime's own crash", { skip: NATIVE_SKIP }, () => {
  test("exit kind oom from BATHYS-CRASH", async () => {
    const src = '__bathys.onInvoke(() => { const a = []; for (;;) a.push(new Array(1e5).fill(Math.random())); });';
    const host = await FakeHost.start({ bundle: src, manifest: probeManifest(), mode: "native", memoryLimitMb: 32, activate: false });
    try {
      const o = await host.invokeOutcome("go", {});
      // The runtime answers the invoke (EPLUGIN "out of memory"), then exits with its oom code.
      assert.deepEqual(o, { ok: false, e: { code: "EPLUGIN", message: "out of memory" } });
      await host.waitFor(() => host.exit !== undefined);
      assert.equal(host.exit?.kind, "oom");
      assert.equal(host.exit?.code, 5);
      assert.match(host.stderr.join("\n"), /BATHYS-CRASH oom/);
    } finally {
      await host.stop();
    }
  });
});
