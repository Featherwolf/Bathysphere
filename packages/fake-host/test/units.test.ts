// SPDX-License-Identifier: MIT
// Unit tests of the host-side rules: the §5.2 line decoder, the §5.3 params checks, the launch
// options parser (schemas/fixtures/launch-options), and the tables generated from bathys-proto.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, test } from "node:test";
import {
  applyLaunchOptions,
  BrokerError,
  decodeRuntimeLine,
  encodeHostMessage,
  getLaunchOptions,
  HOST_INTERNAL_METHODS,
  HOST_INTERNAL_STORES,
  HOST_RELEASE_VERSION,
  memberNever,
  methodNever,
  normalizeParams,
  PROTO_TABLES,
  ProtocolViolation,
} from "@bathysphere/fake-host";
import { fixturesDir, pkg, readJson, repo } from "./helpers.js";

const violation = (line: string): string => {
  try {
    decodeRuntimeLine(line);
    return "ok";
  } catch (e) {
    assert.ok(e instanceof ProtocolViolation, String(e));
    return e.message;
  }
};

describe("§5.2 runtime lines", () => {
  test("well-formed messages decode", () => {
    assert.deepEqual(decodeRuntimeLine('{"t":"ready"}'), { t: "ready" });
    assert.deepEqual(decodeRuntimeLine('{"t":"call","id":7,"m":"storage.get"}'), { t: "call", id: 7, m: "storage.get", p: {} });
    assert.deepEqual(decodeRuntimeLine('{"t":"call","id":7,"m":"x","p":[1]}'), { t: "call", id: 7, m: "x", p: [1] }, "a non-object p is an EINVAL result, not a violation");
    assert.deepEqual(decodeRuntimeLine('{"t":"reply","id":3,"ok":false,"e":{"code":"EPLUGIN","message":"m"}}'), { t: "reply", id: 3, ok: false, e: { code: "EPLUGIN", message: "m" } });
    assert.deepEqual(decodeRuntimeLine('{"t":"tree","surface":"modal","id":"m:1","tree":{"type":"panel"}}'), { t: "tree", surface: "modal", id: "m:1", tree: { type: "panel" } });
    assert.deepEqual(decodeRuntimeLine('{"t":"timer.set","id":1,"ms":2147483647}'), { t: "timer.set", id: 1, ms: 2147483647 });
    assert.deepEqual(decodeRuntimeLine('{"t":"log","level":"warn","msg":"x"}'), { t: "log", level: "warn", msg: "x" });
  });

  test("every envelope problem is a violation", () => {
    const cases: Array<[string, RegExp]> = [
      ["[1]", /exactly one JSON object/],
      ['{"t":"ready"} {"t":"ready"}', /invalid message/],
      ["not json", /invalid message/],
      ['{"id":1}', /missing `t`/],
      ['{"t":1}', /must be a string/],
      ['{"t":"nope"}', /unknown message type/],
      ['{"t":"ready","x":1}', /unknown field `x`/],
      ['{"t":"call","id":-1,"m":"a"}', /integer from 0/],
      ['{"t":"call","id":1.5,"m":"a"}', /integer from 0/],
      ['{"t":"call","id":9007199254740992,"m":"a"}', /integer from 0/],
      ['{"t":"call","id":1}', /missing `m`/],
      ['{"t":"reply","id":1,"ok":true}', /neither/],
      ['{"t":"reply","id":1,"ok":true,"v":1,"e":{"code":"EPLUGIN","message":""}}', /both/],
      ['{"t":"reply","id":1,"ok":false,"v":1}', /must carry `e`/],
      ['{"t":"reply","id":1,"ok":false,"e":{"code":"ENOPE","message":""}}', /error code/],
      ['{"t":"reply","id":1,"ok":false,"e":{"code":"EPLUGIN"}}', /message/],
      ['{"t":"tree","surface":"panel","id":"main","tree":{}}', /missing `inst`/],
      ['{"t":"tree","surface":"modal","id":"m:1","inst":1,"tree":{}}', /modal tree has no `inst`/],
      ['{"t":"tree","surface":"sidebar","id":"x","inst":1,"tree":{}}', /invalid `surface`/],
      ['{"t":"timer.set","id":1,"ms":2147483648}', /at most 2\^31/],
      ['{"t":"log","level":"trace","msg":""}', /invalid `level`/],
      ['{"t":"log","level":"info","msg":"\\ud800"}', /lone UTF-16 surrogate/],
    ];
    for (const [line, re] of cases) assert.match(violation(line), re, line);
    assert.match(violation(`{"t":"log","level":"info","msg":"${"a".repeat(1024 * 1024)}"}`), /1048576-byte limit/);
  });

  test("host lines replace lone surrogates and respect the line limit", () => {
    const line = encodeHostMessage({ t: "result", id: 1, ok: true, v: { s: "a\ud800b" } });
    assert.equal(line, '{"t":"result","id":1,"ok":true,"v":{"s":"a�b"}}');
    assert.throws(() => encodeHostMessage({ t: "result", id: 1, ok: true, v: "x".repeat(1024 * 1024) }), RangeError);
  });
});

describe("§5.3 params", () => {
  const sdkCalls = readJson(fixturesDir, "broker", "sdk-calls.json").calls as Array<{ m: string; p: unknown }>;
  const code = (m: string, p: unknown): string => {
    try {
      normalizeParams(m, p);
      return "ok";
    } catch (e) {
      assert.ok(e instanceof BrokerError);
      return e.code;
    }
  };

  test("every call the SDK makes (sdk-calls.json) is valid", () => {
    for (const c of sdkCalls) assert.equal(code(c.m, c.p), "ok", `${c.m} ${JSON.stringify(c.p)}`);
  });

  test("the method list is §5.3's and bathys-proto's", () => {
    const spec = readFileSync(join(repo, "docs", "spec", "SPEC.md"), "utf8");
    const block = spec.slice(spec.indexOf("### 5.3 Broker methods")).split("```")[1]!;
    const names = block.split("\n").flatMap((l) => l.split(" ; ")).map((e) => /^\s*([a-zA-Z][a-zA-Z.]*)\s/.exec(e)?.[1]).filter((x): x is string => !!x);
    assert.deepEqual(names, PROTO_TABLES.methods.map(([m]) => m));
    for (const m of names) assert.notEqual(code(m, { __unknown: 1 }), "ok", `${m} refuses unknown fields`);
  });

  test("strict objects: unknown fields, wrong types and null are EINVAL", () => {
    assert.equal(code("storage.get", { key: "a", extra: 1 }), "EINVAL");
    assert.equal(code("storage.get", {}), "EINVAL");
    assert.equal(code("storage.get", { key: 1 }), "EINVAL");
    assert.equal(code("storage.get", []), "EINVAL");
    assert.equal(code("toasts.show", { title: "t", body: null }), "EINVAL");
    assert.equal(code("storage.set", { key: "k", value: null }), "ok");
    assert.equal(code("storage.set", { key: "k", value: { a: [null] } }), "ok");
    assert.equal(code("steam.apps.launchOptions.set", { appid: 1, vars: { XESS: null } }), "ok");
    assert.equal(code("steam.call", { method: "Apps.GetX", args: [null] }), "EINVAL");
    assert.equal(code("ui.modal.open", { surface: "panel", id: "a", inst: 1, tree: { type: "panel", children: [{ type: "progress", value: null }] } }), "ok");
    assert.equal(code("system.tdp.set", { watts: 12.5 }), "EINVAL");
    assert.equal(code("system.tdp.set", { watts: -1 }), "EINVAL");
    assert.equal(code("steam.apps.details", { appid: 0 }), "EINVAL");
    assert.equal(code("steam.apps.details", { appid: 4294967296 }), "EINVAL");
    assert.equal(code("steam.apps.details", { appid: 4294967295 }), "ok");
  });

  test("static limits", () => {
    assert.equal(code("storage.get", { key: "" }), "EINVAL");
    assert.equal(code("storage.get", { key: "k".repeat(257) }), "EINVAL");
    assert.equal(code("storage.get", { key: "a\u0007" }), "EINVAL");
    assert.equal(code("storage.set", { key: "k", value: "x".repeat(512 * 1024) }), "EQUOTA");
    assert.equal(code("secrets.set", { key: "k", value: "x".repeat(64 * 1024 + 1) }), "EQUOTA");
    assert.equal(code("fs.read", { path: "../x" }), "EINVAL");
    assert.equal(code("fs.read", { path: "/etc/passwd" }), "EINVAL");
    assert.equal(code("fs.read", { path: ".hidden" }), "EINVAL");
    assert.equal(code("fs.read", { path: "a.txt", length: 0 }), "EINVAL");
    assert.equal(code("fs.write", { path: "a", data: "x".repeat(768 * 1024 + 1) }), "EQUOTA");
    assert.equal(code("fs.write", { path: "a", data: "abc", encoding: "base64" }), "EINVAL");
    assert.equal(code("toasts.show", { title: "" }), "EINVAL");
    assert.equal(code("toasts.show", { title: "😀".repeat(64) }), "ok", "chars, not UTF-16 units");
    assert.equal(code("toasts.show", { title: "t", durationMs: 999 }), "EINVAL");
    assert.equal(code("net.fetch", { url: "http://api.example.com/" }), "EINVAL");
    assert.equal(code("net.fetch", { url: "https://u:p@api.example.com/" }), "EINVAL");
    assert.equal(code("net.fetch", { url: "https://api.example.com:8443/" }), "EINVAL");
    assert.equal(code("net.fetch", { url: "https://api.example.com:443/" }), "ok");
    assert.equal(code("net.fetch", { url: "https://10.0.0.1/" }), "EINVAL");
    assert.equal(code("net.fetch", { url: "https://printer.local/" }), "EINVAL");
    assert.equal(code("net.fetch", { url: "https://a.example.com/", method: "TRACE" }), "EINVAL");
    assert.equal(code("net.fetch", { url: "https://a.example.com/", headers: { ":path": "/" } }), "EINVAL");
    assert.equal(code("net.fetch", { url: "https://a.example.com/", headers: { "X-A": "1", "x-a": "2" } }), "EINVAL");
    assert.equal(code("net.fetch", { url: "https://a.example.com/", headers: { "X-A": "a\r\nb" } }), "EINVAL");
    assert.equal(code("net.fetch", { url: "https://a.example.com/", timeoutMs: 30_001 }), "EINVAL");
    assert.equal(code("steam.gamefiles.find", { appid: 1, root: "install", names: [] }), "EINVAL");
    assert.equal(code("steam.gamefiles.find", { appid: 1, root: "install", names: ["a/b"] }), "EINVAL");
    assert.equal(code("steam.gamefiles.find", { appid: 1, root: "install", names: ["*.dll"], depth: 11 }), "EINVAL");
    assert.equal(code("steam.gamefiles.read", { appid: 1, root: "prefix", path: "a/../b" }), "EINVAL");
    assert.equal(code("steam.gamefiles.read", { appid: 1, root: "prefix", path: "ü/ß.txt" }), "ok");
    assert.equal(code("steam.artwork.set", { appid: 1, kind: "grid", path: "a.gif" }), "EINVAL");
    assert.equal(code("steam.artwork.set", { appid: 1, kind: "banner", path: "a.png" }), "EINVAL");
    assert.equal(code("steam.call", { method: "nodot" }), "EINVAL");
    assert.equal(code("steam.store.get", { store: "appStore", path: "a.__proto__" }), "EINVAL");
    assert.equal(code("system.boost.set", { mode: "follow", watts: 10 }), "EINVAL");
    assert.equal(code("system.cpuLimits.set", {}), "EINVAL");
    assert.equal(code("system.cpuLimits.set", { maxPerfPct: 29 }), "EINVAL");
    assert.equal(code("system.chargeBehaviour.set", { value: "inhibit-charge" }), "EINVAL");
    assert.equal(code("system.fan.set", { mode: "turbo" }), "EINVAL");
    assert.equal(code("system.hardware.release", { knobs: ["tdp"] }), "EINVAL");
    assert.equal(code("system.profiles.set", { rules: [{ id: "a", when: {}, set: {} }] }), "EINVAL");
    assert.equal(code("system.profiles.set", { rules: [{ id: "a", when: { power: "ac" }, set: { fan: "auto" } }, { id: "b", when: { power: "ac" }, set: { fan: "max" } }] }), "EINVAL");
    assert.equal(code("system.profiles.set", { rules: [{ id: "a", when: { batteryBelow: 4 }, set: { fan: "auto" } }] }), "EINVAL");
    assert.equal(code("ui.confirm", { title: "t", body: "", ok: "OK" }), "EINVAL");
    assert.equal(code("ui.confirm", { title: "t".repeat(81), body: "b", ok: "OK" }), "EINVAL");
    assert.equal(code("ui.modal.close", { modalId: "m:01" }), "EINVAL");
    assert.equal(code("ui.openUrl", { url: "steam://run/1" }), "EINVAL");
    assert.equal(code("events.subscribe", { names: ["nope"] }), "EINVAL");
  });
});

describe("launch options (schemas/fixtures/launch-options/cases.json)", () => {
  const f = readJson(fixturesDir, "launch-options", "cases.json") as {
    decl: { vars: Array<{ name: string; values: string }>; args: Array<{ value: string }> };
    cases: Array<{ name: string; op: "get" | "set"; text: string; vars?: Record<string, string | null>; args?: { add?: string[]; remove?: string[] }; expect: any }>;
  };
  test(`all ${f.cases.length} cases`, () => {
    assert.ok(f.cases.length >= 50);
    for (const c of f.cases) {
      if (c.op === "get") {
        const r = getLaunchOptions(c.text, f.decl, false);
        assert.deepEqual({ managed: r.managed, warnings: r.warnings }, c.expect, c.name);
        continue;
      }
      let got: unknown;
      try {
        got = { text: applyLaunchOptions(c.text, f.decl, c.vars ?? {}, c.args ?? {}) };
      } catch (e) {
        assert.ok(e instanceof BrokerError, `${c.name}: ${String(e)}`);
        got = { error: e.code };
      }
      assert.deepEqual(got, c.expect, c.name);
    }
  });
});

describe("tables from bathys-proto", () => {
  test("src/tables.ts is generated from the current schemas/gen/proto-tables.json", () => {
    const out = execFileSync(process.execPath, [join(pkg, "scripts", "gen-tables.mjs"), "--check"], { encoding: "utf8" });
    assert.match(out, /up to date/);
  });
});

describe("the release version in User-Agent (§5.4)", () => {
  test("HOST_RELEASE_VERSION is the workspace version in Cargo.toml (hostd's CARGO_PKG_VERSION)", () => {
    const cargo = readFileSync(join(repo, "Cargo.toml"), "utf8");
    const ws = /\[workspace\.package\][\s\S]*?\nversion = "([^"]+)"/.exec(cargo);
    assert.ok(ws, "workspace.package version");
    assert.equal(HOST_RELEASE_VERSION, ws[1]);
  });
});

describe("§7.2 host-internal names", () => {
  test("match bathys-proto (via the shim's host-internal list, which a proto test compares)", () => {
    const shim = readJson(join(repo, "packages", "shim", "src", "host-internal.json")) as {
      methods: Record<string, unknown>;
      stores: Record<string, Record<string, unknown>>;
    };
    assert.deepEqual([...HOST_INTERNAL_METHODS].sort(), Object.keys(shim.methods).sort());
    assert.deepEqual(
      Object.fromEntries(Object.entries(HOST_INTERNAL_STORES).map(([s, m]) => [s, [...m].sort()])),
      Object.fromEntries(Object.entries(shim.stores).map(([s, m]) => [s, Object.keys(m).sort()])),
    );
  });

  test("plugins cannot name them", () => {
    // bathys_proto `method_never` checks the `User.*` write rule first.
    assert.equal(methodNever("User.RegisterForPrepareForSystemSuspendProgress"), "writes in `User.*` are never callable");
    assert.equal(methodNever("Apps.RegisterForAppDetails"), "host-internal; plugins cannot name it");
    assert.equal(methodNever("GameSessions.RegisterForAppLifetimeNotifications"), "host-internal; plugins cannot name it");
    assert.equal(methodNever("System.RegisterForOnSuspendRequest"), "System power, format and reboot methods are never callable");
    assert.equal(memberNever("SteamUIStore", "MainRunningAppID"), "host-internal; plugins cannot name it");
    assert.equal(memberNever("g_PopupManager", "window.location.pathname"), "host-internal; plugins cannot name it");
    assert.equal(memberNever("g_PopupManager", "window.locationbar"), undefined, "a path below a member, not a prefix of its name");
    assert.equal(memberNever("SteamUIStore", "m_runningApps"), undefined);
  });
});
