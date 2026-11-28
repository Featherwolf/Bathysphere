// SPDX-License-Identifier: MIT
// Permissions vs host.* calls (a warning in both directions), the wrapper → broker-method table
// checked against the real SDK, and the tools/review integration.
import assert from "node:assert/strict";
import { describe, test } from "node:test";
import { analyze, HOST_ALIASES, loadProject, methodForHostPath, permissionDiagnostics, permissionTable, protoTables, reviewDiagnostics, reviewStaleness, scanUses, locateReview, type ReviewReport } from "@bathysphere/plugin-cli";
import { host } from "@bathysphere/sdk";
import { manifest, project, writeFiles } from "./helpers.js";

const METHODS = new Set(protoTables().methods.map((m) => m.name));

/** Every function-valued leaf of the SDK's `host` object, as a dotted path. */
function leaves(o: Record<string, unknown>, prefix = ""): string[] {
  return Object.entries(o).flatMap(([k, v]) => {
    const p = prefix ? `${prefix}.${k}` : k;
    if (typeof v === "function") return [p];
    if (v && typeof v === "object") return leaves(v as Record<string, unknown>, p);
    return [];
  });
}

describe("the host.* → broker method table", () => {
  test("matches what every wrapper of the real SDK calls", async () => {
    let called: string | undefined;
    const g = globalThis as unknown as { __bathys?: unknown };
    g.__bathys = {
      version: 1,
      manifest: {},
      layers: { l0: true, l1: true, l2: true, l3: true },
      locale: "en",
      call: async (m: string) => {
        called ??= m;
        throw Object.assign(new Error("recorded"), { code: "EINVAL" });
      },
      onInvoke() {},
      pushTree() {},
      log() {},
    };
    try {
      const mismatches: string[] = [];
      let checked = 0;
      for (const path of leaves(host as unknown as Record<string, unknown>)) {
        if (path === "call" || path === "steam.call") continue; // raw: the method is an argument
        if (path === "ui.modal.open") continue; // needs an open surface context; checked below
        called = undefined;
        const fn = path.split(".").reduce<unknown>((o, k) => (o as Record<string, unknown>)[k], host) as (...a: unknown[]) => unknown;
        // No arguments: the wrapper either calls the bridge or refuses with a HostError naming its method.
        let method: string | undefined;
        try {
          // Events that need no permission (the SDK leaves out names the manifest cannot receive).
          const args = path === "events.on" ? ["session.resume", () => {}] : path === "events.once" ? ["overlay.shown", () => {}] : [];
          const r = fn(...args);
          if (r && typeof (r as Promise<unknown>).then === "function") await (r as Promise<unknown>).catch((e: { method?: string }) => (method = e.method));
        } catch (e) {
          method = (e as { method?: string }).method;
        }
        await new Promise((r) => setTimeout(r, 0));
        method = called ?? method;
        if (method === undefined) {
          mismatches.push(`${path}: no broker method observed`);
          continue;
        }
        checked++;
        const ours = methodForHostPath(path, METHODS);
        if (ours !== method) mismatches.push(`${path}: table says ${ours}, the SDK calls ${method}`);
      }
      assert.deepEqual(mismatches, []);
      assert.ok(checked > 80, `checked ${checked} wrappers`);
      assert.equal(methodForHostPath("ui.modal.open", METHODS), "ui.modal.open");
      for (const target of Object.values(HOST_ALIASES)) assert.ok(METHODS.has(target), target);
    } finally {
      delete g.__bathys;
    }
  });
});

describe("the source scan", () => {
  test("finds host chains, aliases, destructuring, raw calls and event listeners, with source lines", async () => {
    const p = project({
      "src/main.tsx": [
        'import { host, call as raw } from "@bathysphere/sdk";', // 1
        'import * as sdk from "@bathysphere/sdk";', // 2
        "type T = { a: number };", // 3
        "const s = host.storage;", // 4
        "const { toasts } = host;", // 5
        "export async function go(t: T) {", // 6
        "  await s.get('x');", // 7
        "  await toasts.show('hi');", // 8
        "  await host.steam.apps.list();", // 9
        "  await raw('clipboard.write', { text: 'x' });", // 10
        "  await sdk.host.fs.readBytes('a');", // 11
        "  host.events.on('battery.changed', () => {});", // 12
        "  await (globalThis as any).__bathys.call('steam.user.current', {});", // 13
        "  await host.call('steam.apps.launch', { appid: 1 });", // 14
        "  return <x>{t.a}</x>;", // 15
        "}",
      ].join("\n"),
    });
    try {
      const { uses, failures } = await scanUses(p.dir, [`${p.dir}/src/main.tsx`], METHODS);
      assert.deepEqual(failures, []);
      const got = uses.map((u) => `${u.line}:${u.method}`).sort();
      assert.deepEqual(got, ["10:clipboard.write", "11:fs.read", "12:event:battery.changed", "12:events.subscribe", "13:steam.user.current", "14:steam.apps.launch", "7:storage.get", "8:toasts.show", "9:steam.apps.list"].sort());
      assert.ok(uses.every((u) => u.file === "src/main.tsx"));
    } finally {
      p.cleanup();
    }
  });

  test("validate warns about missing and unused permissions, with positions", async () => {
    const p = project(
      {
        "src/main.ts": 'import { host } from "@bathysphere/sdk";\nexport async function f() {\n  await host.storage.get("k");\n  await host.system.tdp.set(5);\n  host.events.on("app.started", () => {});\n}\n',
      },
      manifest({ permissions: ["storage", "network", "steam.shortcuts.read"], network: ["api.example.com"] }),
    );
    try {
      const a = await analyze(loadProject(p.dir), { review: false });
      assert.equal(a.permissionSource, "source scan");
      const w = a.diagnostics.filter((d) => d.code.startsWith("permissions."));
      const missing = w.filter((d) => d.code === "permissions.missing").map((d) => [d.file, d.line, /permission "([^"]+)"/.exec(d.message)![1]]);
      assert.deepEqual(missing.sort(), [["src/main.ts", 4, "system.performance"]]);
      // An event listener without its permission has its own code: the SDK drops it from events.subscribe.
      const events = a.diagnostics.filter((d) => d.code === "events.permission-missing").map((d) => [d.file, d.line, /permission "([^"]+)"/.exec(d.message)![1]]);
      assert.deepEqual(events, [["src/main.ts", 5, "steam.apps.read"]]);
      const unused = w.filter((d) => d.code === "permissions.unused");
      assert.deepEqual(unused.map((d) => d.pointer).sort(), ["/permissions/1", "/permissions/2"]);
      assert.ok(unused.every((d) => d.severity === "warning" && typeof d.line === "number"));
      assert.deepEqual(a.diagnostics.filter((d) => d.severity === "error"), []);
    } finally {
      p.cleanup();
    }
  });

  test("network with nothing to reach is a permission.network-unused warning; the manifest stays valid", async () => {
    const cases: Array<[Record<string, unknown>, string[]]> = [
      [{ permissions: ["network"] }, ["/permissions/0"]],
      [{ permissions: ["storage", "network"], network: [], media: { images: ["@steam-media"] } }, ["/permissions/1"]],
      [{ permissions: ["network"], network: ["api.example.com"] }, []],
      [{ permissions: ["network"], media: { images: ["cdn.example.com"] } }, []],
      [{ permissions: ["storage"] }, []],
    ];
    for (const [over, want] of cases) {
      const p = project({ "src/main.ts": "export {};\n" }, manifest(over));
      try {
        const a = await analyze(loadProject(p.dir), { review: false });
        const got = a.diagnostics.filter((d) => d.code === "permission.network-unused");
        assert.deepEqual(got.map((d) => d.pointer), want, JSON.stringify(over));
        assert.ok(got.every((d) => d.severity === "warning" && typeof d.line === "number"), JSON.stringify(got));
        assert.deepEqual(a.diagnostics.filter((d) => d.code.startsWith("manifest.") && d.severity === "error"), [], JSON.stringify(over));
        // A media hostname uses "network" without any host.* call.
        const mediaHost = JSON.stringify(over.media ?? {}).includes("cdn.example.com");
        if (mediaHost) assert.deepEqual(a.diagnostics.filter((d) => d.code === "permissions.unused"), [], JSON.stringify(over));
      } finally {
        p.cleanup();
      }
    }
  });

  test("permissions implied by other methods and manifest events count as used", () => {
    const t = protoTables();
    const rows = permissionTable(["steam.apps.read", "steam.shortcuts.read", "files.plugin", "network", "system.info"], [
      { method: "steam.apps.list", via: "host.steam.apps.list", file: "a.ts", line: 1, column: 1 },
      { method: "net.fetch", via: "host.net.fetch", file: "a.ts", line: 2, column: 1 },
    ], t, ["battery.changed"]);
    assert.deepEqual(permissionDiagnostics(rows, "test"), []);
  });
});

function report(findings: Partial<ReviewReport["findings"][number]>[], permissions: ReviewReport["permissions"] = []): ReviewReport {
  return {
    schema: "bathys-review/check@1",
    findings: findings.map((f) => ({ rule: "x", severity: "low", category: "c", file: "main.js", line: 1, message: "m", ...f })),
    permissions,
    manifest: { valid: true, schemaChecked: true },
    maxSeverity: "low",
  };
}

describe("tools/review", () => {
  test("findings map to diagnostics: package rules at high are errors, others warnings", () => {
    const r = report([
      { rule: "package.symlink", severity: "high", message: "a symlink" },
      { rule: "obfuscation.packed", severity: "high", message: "packed strings" },
      { rule: "manifest.source", severity: "medium", file: "manifest.json" },
      { rule: "trigger.counter-gate", severity: "low" },
      { rule: "permissions.unused", severity: "medium" },
    ]);
    assert.deepEqual(reviewDiagnostics(r).map((d) => [d.code, d.severity]), [["review.package.symlink", "error"], ["review.obfuscation.packed", "warning"], ["review.manifest.source", "warning"]]);
    assert.equal(reviewDiagnostics(r, true).length, 4);
  });

  test("a review older than bathys-proto is detected; its versioned findings are dropped", () => {
    const old = report([
      { rule: "broker.unknown-method", message: '"ui.modal.open" is not a v1 broker method' },
      { rule: "manifest.api-unsatisfied", severity: "high", message: "api range does not include 1.0.0" },
      { rule: "package.symlink", severity: "high" },
    ]);
    const stale = reviewStaleness(old, METHODS, true);
    assert.match(stale!, /ui\.modal\.open/);
    const d = reviewDiagnostics(old, true, stale);
    assert.deepEqual(d.map((x) => x.code), ["review.stale", "review.package.symlink"]);
    assert.equal(reviewStaleness(report([{ rule: "broker.unknown-method", message: '"made.up" is not a v1 broker method' }]), METHODS, true), undefined);
  });

  test("validate runs the real tools/review when it is in the repository", async (t) => {
    const cli = locateReview();
    if (!cli) return t.skip("tools/review is not built");
    const p = project({ "src/main.js": 'import { host } from "@bathysphere/sdk";\nexport default async () => host.storage.get("k");\n' }, manifest({ permissions: ["storage"] }));
    try {
      const a = await analyze(loadProject(p.dir), { review: true });
      assert.equal(a.reviewCli, cli);
      assert.deepEqual(a.diagnostics.filter((d) => d.severity === "error"), []);
      // Whatever its version, the permission table comes from somewhere and storage counts as used.
      assert.ok(a.permissions!.some((r) => r.permission === "storage" && r.used));
      if (a.diagnostics.some((d) => d.code === "review.stale")) t.diagnostic("tools/review predates host API 1.1; the source scan checked permissions");
    } finally {
      p.cleanup();
    }
  });

  test("BATHYS_REVIEW_CLI=off turns it off; a review that fails to run is a warning", async () => {
    const p = project({ "src/main.js": "export default 1;\n" });
    try {
      process.env.BATHYS_REVIEW_CLI = "off";
      const a = await analyze(loadProject(p.dir), { review: true });
      assert.equal(a.reviewCli, undefined);
      writeFiles(p.dir, { "fake-review.js": "process.exit(3);\n" });
      process.env.BATHYS_REVIEW_CLI = `${p.dir}/fake-review.js`;
      const b = await analyze(loadProject(p.dir), { review: true });
      assert.ok(b.diagnostics.some((d) => d.code === "review.failed" && d.severity === "warning"));
      assert.equal(b.permissionSource, "source scan");
    } finally {
      delete process.env.BATHYS_REVIEW_CLI;
      p.cleanup();
    }
  });
});
