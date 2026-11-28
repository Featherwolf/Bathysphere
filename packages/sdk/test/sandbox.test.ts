// SPDX-License-Identifier: MIT
// Runs a plugin bundled with the SDK in a vm context that offers only what the Bathysphere
// runtime offers (SPEC §5.2): __bathys, console, timers, queueMicrotask, TextEncoder/TextDecoder,
// atob/btoa, structuredClone, URL/URLSearchParams. No Intl. Anything Node- or DOM-specific the SDK
// touched would throw here.
import assert from "node:assert/strict";
import { readdirSync, readFileSync, statSync } from "node:fs";
import { dirname, join } from "node:path";
import { describe, test } from "node:test";
import { fileURLToPath } from "node:url";
import vm from "node:vm";
import { build, type Plugin } from "esbuild";
import { FakeBathys, findByType, settle } from "./helpers/fake-bathys.js";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const dist = join(root, "dist");

const sdkFromDist: Plugin = {
  name: "sdk-from-dist",
  setup(b) {
    b.onResolve({ filter: /^@bathysphere\/sdk(\/.*)?$/ }, (args) => {
      const sub = args.path.slice("@bathysphere/sdk".length);
      const file = sub === "" ? "index.js" : `${sub.slice(1)}.js`;
      return { path: join(dist, file) };
    });
  },
};

async function bundle(format: "iife" | "esm"): Promise<string> {
  const result = await build({
    entryPoints: [join(root, "test", "fixtures", "sample-plugin.tsx")],
    bundle: true,
    write: false,
    format,
    platform: "neutral",
    target: "es2022",
    jsx: "automatic",
    jsxImportSource: "@bathysphere/sdk",
    plugins: [sdkFromDist],
    logLevel: "silent",
  });
  return result.outputFiles[0]!.text;
}

function walk(dir: string): string[] {
  return readdirSync(dir).flatMap((n) => {
    const p = join(dir, n);
    return statSync(p).isDirectory() ? walk(p) : [p];
  });
}

const FORBIDDEN = /\b(process|Buffer|require|window|document|navigator|XMLHttpRequest|WebSocket|localStorage|setImmediate|__dirname|__filename)\b|\bimport\s*\(|globalThis\.fetch|from\s+["']node:/;

describe("runtime environment", () => {
  test("dist/ and a bundled plugin reference no Node or DOM APIs", async () => {
    const offenders: string[] = [];
    for (const file of walk(dist).filter((f) => f.endsWith(".js"))) {
      const m = FORBIDDEN.exec(readFileSync(file, "utf8"));
      if (m) offenders.push(`${file}: ${m[0]}`);
    }
    const esm = await bundle("esm");
    const m = FORBIDDEN.exec(esm);
    if (m) offenders.push(`bundle: ${m[0]}`);
    assert.deepEqual(offenders, []);
    // SPEC §3.1: main.js is one bundled module with no imports.
    assert.doesNotMatch(esm, /^\s*import\s/m);
  });

  test("a bundled plugin works in a context with only the runtime's globals", async () => {
    const code = await bundle("iife");
    const fake = new FakeBathys({
      manifestVersion: 1,
      id: "io.github.test.counter",
      name: "Counter",
      version: "1.0.0",
      description: "d",
      api: "^1.1",
      main: "main.js",
      contributes: {
        panels: [{ id: "main", title: "Counter" }],
        gamePageSections: [{ id: "notes", title: "Notes" }],
        commands: [{ id: "reset", title: "Reset" }],
      },
      permissions: ["storage", "notifications", "steam.apps.read"],
    });
    const stored: Record<string, unknown> = { count: 2 };
    fake.respond("storage.get", (p) => stored[p.key as string] ?? null);
    fake.respond("storage.set", (p) => void (stored[p.key as string] = p.value));
    fake.respond("storage.delete", (p) => void delete stored[p.key as string]);
    fake.respond("events.subscribe", {});
    fake.respond("toasts.show", {});

    const consoleShim = Object.fromEntries(
      (["log", "debug", "info", "warn", "error"] as const).map((lvl) => [lvl, (...a: unknown[]) => fake.log(lvl === "log" ? "info" : lvl, ...a)]),
    );
    const context = vm.createContext({
      __bathys: fake,
      console: consoleShim,
      setTimeout,
      clearTimeout,
      setInterval,
      clearInterval,
      queueMicrotask,
      TextEncoder,
      TextDecoder,
      atob,
      btoa,
      structuredClone,
      URL,
      URLSearchParams,
    });
    // vm contexts have their own Intl; the runtime has none, so take it away.
    vm.runInContext("delete globalThis.Intl", context);
    for (const name of ["process", "Buffer", "require", "window", "document", "fetch", "setImmediate", "Intl"]) {
      assert.equal(vm.runInContext(`typeof ${name}`, context), "undefined", name);
    }
    vm.runInContext(code, context, { filename: "main.js" });
    assert.ok(fake.handler, "plugin registered with onInvoke");
    await settle();
    assert.deepEqual(fake.callsTo("events.subscribe").map((c) => c.params), [{ names: ["app.started"] }]);
    assert.deepEqual(fake.logs.filter((l) => l.level === "warn"), []);

    await fake.ok("activate", { settings: {} });
    const tree = await fake.ok("render", { surface: "panel", id: "main", inst: 1, ctx: {} });
    assert.equal(tree.title, "Counter");
    assert.equal(findByType(tree, "text").text, "Count: 2");

    await fake.ok("ui.event", { surface: "panel", id: "main", inst: 1, handler: findByType(tree, "button").onClick });
    assert.equal(stored.count, 3);
    assert.equal(findByType(fake.lastPush()!.tree, "text").text, "Count: 3");

    await fake.ok("ui.event", { surface: "panel", id: "main", inst: 1, handler: findByType(fake.lastPush()!.tree, "toggle").onChange, value: true });
    assert.equal(findByType(fake.lastPush()!.tree, "toggle").value, true);

    await fake.ok("event", { name: "app.started", payload: { appid: 730 } });
    await settle();
    assert.deepEqual(fake.callsTo("toasts.show").map((c) => c.params), [{ title: "Started 730" }]);
    const section = await fake.ok("render", { surface: "gamePageSection", id: "notes", inst: 2, ctx: { appid: 730, name: "CS2", isShortcut: false, installed: true } });
    assert.deepEqual(section, { type: "panel", title: "App 730", children: [{ type: "text", text: "last started 730" }] });

    await fake.ok("command", { id: "reset", ctx: {} });
    assert.equal("count" in stored, false);
    const pushedPanel = fake.pushes.filter((p) => p.surface === "panel").at(-1)!;
    assert.equal(findByType(pushedPanel.tree, "text").text, "Count: 0");

    const err = await fake.invoke("render", { surface: "panel", id: "missing", inst: 3, ctx: {} });
    assert.equal(!err.ok && err.e.code, "EINVAL");
  });
});
