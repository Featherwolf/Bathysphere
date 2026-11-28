// SPDX-License-Identifier: GPL-2.0-or-later
// The §7.2 lists: the shipped plugin-callable.json is empty for goal 1 (D-PLUGIN-CALLABLE) and
// byte-equal to hostd's crates/bathys-steam/plugin-callable.json; the rules every entry must meet
// (read-only contract methods with a known arity and a valid permission, none on the never-list)
// are checked on the test fixture these unit tests are built with
// (test/plugin-callable.fixture.json); host-internal.json lists only contract methods and core
// stores, and every contract method the shim's own code calls; the never-list data agrees with
// bathys-proto and the spec.
import assert from "node:assert/strict";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { CONTRACT } from "../src/contract.generated";
import { L3_OPS } from "../src/l3port";
import { HOST_INTERNAL, isPluginCallable, isReadOnlyName, methodNever, NEVER, neverKey, PLUGIN_CALLABLE, STORE_PATH } from "../src/lists";

const pkg = join(dirname(fileURLToPath(import.meta.url)), "..");
const repo = join(pkg, "..", "..");
const read = (p: string): string => readFileSync(join(repo, p), "utf8");
const methods = CONTRACT.METHODS as Record<string, { min: number; max: number } | null>;
const stores: readonly string[] = CONTRACT.STORES;

/** Rust `pub const NAME: [&str; N] = [ ... ];` from bathys-proto's callable.rs. */
function rustList(src: string, name: string): string[] {
  const m = new RegExp(`pub const ${name}: \\[&str; \\d+\\] = \\[([^\\]]*)\\]`).exec(src);
  assert.ok(m, `${name} in callable.rs`);
  return [...m[1]!.matchAll(/"([^"]*)"/g)].map((x) => x[1]!);
}

/** The §3.3 permission names, from bathys-proto. */
function permissions(): Set<string> {
  const src = read("crates/bathys-proto/src/manifest/permission.rs");
  return new Set([...src.matchAll(/^\s+[A-Z][A-Za-z0-9]+ = "([a-z][a-zA-Z.]*)", L[0-3]/gm)].map((m) => m[1]!));
}

test("never-list.json matches bathys-proto's callable.rs", () => {
  const src = read("crates/bathys-proto/src/callable.rs");
  assert.deepEqual(NEVER.words, rustList(src, "NEVER_WORDS"));
  assert.deepEqual(NEVER.namespaces, rustList(src, "NEVER_NAMESPACES"));
  assert.deepEqual(NEVER.writesIn, rustList(src, "NEVER_WRITES_IN"));
  assert.deepEqual(NEVER.methods, rustList(src, "NEVER_METHODS"));
  assert.deepEqual(NEVER.methodPrefixes, rustList(src, "NEVER_METHOD_PREFIXES"));
  assert.deepEqual(NEVER.systemPowerWords, rustList(src, "SYSTEM_POWER_WORDS"));
  assert.deepEqual(NEVER.readPrefixes, rustList(src, "READ_PREFIXES"));
  assert.deepEqual(NEVER.forbiddenSegments, rustList(src, "FORBIDDEN_SEGMENTS"));
  assert.deepEqual([...stores], rustList(src, "CORE_STORES"));
});

test("never-list.json matches SPEC §7.2", () => {
  const spec = read("docs/spec/SPEC.md");
  const s = spec.slice(spec.indexOf("### 7.2 Plugin-callable allowlist"), spec.indexOf("### 7.3")).replace(/\s+/g, " ");
  for (const w of NEVER.words) assert.ok(s.includes(`\`${w}\``), w);
  for (const n of NEVER.namespaces) assert.ok(s.includes(`\`${n}.*\``), n);
  for (const n of NEVER.writesIn) assert.ok(s.includes(`writes in \`${n}.*\``), n);
  for (const m of NEVER.methods) assert.ok(s.includes(`\`${m}\``), m);
  for (const p of NEVER.methodPrefixes) assert.ok(s.includes(`\`${p}*\``), p);
  assert.ok(s.includes("`^(Get|Is|Has|BIs|BHas|BCan)[A-Z]`"));
  assert.ok(s.includes(`\`stores\` never lists \`${NEVER.neverStore}\``));
});

test("plugin-callable rules (on the test fixture): read-only contract methods with a known arity, none on the never-list", () => {
  const perms = permissions();
  assert.ok(perms.has("steam.apps.read") && perms.has("system.info"), "permission names parsed");
  assert.equal(PLUGIN_CALLABLE.schema, "bathysphere.plugin-callable/1");
  const names = Object.keys(PLUGIN_CALLABLE.methods);
  assert.ok(names.length > 0);
  for (const name of names) {
    const e = PLUGIN_CALLABLE.methods[name]!;
    assert.ok(Object.prototype.hasOwnProperty.call(methods, name), `${name} is in the contract`);
    assert.notEqual(methods[name], null, `${name} has a known arity`);
    assert.ok(isReadOnlyName(name), `${name} has a read-only name`);
    assert.ok(!/^[A-Za-z]+\.Register/.test(name), `${name} takes no callback`);
    assert.equal(methodNever(name), undefined, `${name} is not on the never-list`);
    assert.ok(isPluginCallable(name));
    assert.deepEqual(Object.keys(e).sort(), ["permission", "reason", "since"]);
    assert.ok(perms.has(e.permission), `${name}: ${e.permission} is a §3.3 permission`);
    assert.notEqual(e.permission, "steam.shim", `${name}: permission names the data, not steam.shim`);
    if (/shortcut/i.test(name)) assert.equal(e.permission, "steam.shortcuts.read");
    assert.ok(e.reason.trim().length > 0 && [...e.reason].length <= 500);
    assert.match(e.since, /^(0|[1-9][0-9]{0,4})\.(0|[1-9][0-9]{0,4})(\.(0|[1-9][0-9]{0,4}))?$/);
    assert.ok(!Object.prototype.hasOwnProperty.call(HOST_INTERNAL.methods, name), `${name} is not host-internal`);
  }
  for (const [store, members] of Object.entries(PLUGIN_CALLABLE.stores)) {
    assert.ok(stores.includes(store), `${store} is a core store`);
    assert.notEqual(store, NEVER.neverStore);
    assert.ok(Object.keys(members).length > 0, `${store} lists members`);
    for (const [path, e] of Object.entries(members)) {
      assert.match(path, STORE_PATH);
      for (const seg of path.split(".")) {
        assert.ok(!neverKey(seg), `${store}.${path}: ${seg} is on the never-list`);
        assert.ok(!NEVER.forbiddenSegments.includes(seg));
      }
      assert.ok(perms.has(e.permission) && e.permission !== "steam.shim");
      if (/shortcut/i.test(path)) assert.equal(e.permission, "steam.shortcuts.read");
    }
  }
});

test("the never rules refuse what §7.2 names", () => {
  for (const m of [
    "User.GetLoginUsers",
    "Apps.GetLaunchOptionsForApp",
    "Apps.SetAppLaunchOptions",
    "Apps.SetShortcutName",
    "Apps.AddShortcut",
    "Auth.GetLocalHostname",
    "Console.ExecCommand",
    "Messaging.PostMessage",
    "WebChat.GetLocalAvatarBase64",
    "System.ShutdownPC",
    "System.RestartPC",
    "System.SuspendPC",
    "System.FormatStorage",
    "System.RebootToAlternateSystemPartition",
    "Updates.GetCurrentOSBranch",
    "Updates.ApplyUpdates",
    "Settings.SetSetting",
    "User.StartLogin",
    "Downloads.SuspendLanPeerContent",
    "Apps.RegisterForAppDetails",
    "GameSessions.RegisterForAppLifetimeNotifications",
    "Apps.GetCachedPassword",
    "Friends.GetWalletBalance",
    "Apps.BIsMachineThing",
  ]) {
    assert.notEqual(methodNever(m), undefined, m);
  }
  for (const k of ["strToken", "AUTHSESSIONID", "m_strPassword", "email", "strLaunchOptions", "sMachineName", "nPurchaseCount"]) {
    assert.ok(neverKey(k), k);
  }
  for (const k of ["appid", "display_name", "m_runningAppIDs", "nPlaytimeForever"]) assert.ok(!neverKey(k), k);
  const callable = Object.keys(methods).filter((k) => isReadOnlyName(k) && methodNever(k) === undefined && methods[k] !== null);
  assert.ok(callable.length > 20, `${callable.length} candidates remain`);
});

test("host-internal.json: contract methods and core stores only, none plugin-callable", () => {
  assert.equal(HOST_INTERNAL.schema, "bathysphere.shim-host-internal/1");
  for (const name of Object.keys(HOST_INTERNAL.methods)) {
    assert.ok(Object.prototype.hasOwnProperty.call(methods, name), `${name} is in the contract`);
    assert.notEqual(methods[name], null, `${name} has a known arity`);
    assert.ok(!Object.prototype.hasOwnProperty.call(PLUGIN_CALLABLE.methods, name));
    assert.notEqual(methodNever(name), undefined, `${name}: plugins cannot name host-internal methods`);
  }
  for (const store of Object.keys(HOST_INTERNAL.stores)) {
    assert.ok(stores.includes(store), `${store} is a core store`);
    assert.notEqual(store, NEVER.neverStore);
    for (const member of Object.keys(HOST_INTERNAL.stores[store]!)) {
      for (const seg of member.split(".")) assert.ok(!neverKey(seg), `${store}.${member}`);
    }
  }
  // SPEC v1.1 §7.2's named host-internal methods: those in the contract are listed; the two
  // System suspend/resume registrations are not in the contract (reported as a spec issue), and
  // the contract's User equivalents stand in for them.
  for (const m of ["Apps.SetAppLaunchOptions", "Apps.RegisterForAppDetails", "GameSessions.RegisterForAppLifetimeNotifications"]) {
    assert.ok(Object.prototype.hasOwnProperty.call(HOST_INTERNAL.methods, m), m);
  }
  for (const m of ["System.RegisterForOnSuspendRequest", "System.RegisterForOnResumeFromSuspend"]) {
    assert.ok(!Object.prototype.hasOwnProperty.call(methods, m), `${m} appeared in the contract: use it`);
  }
  assert.ok(Object.prototype.hasOwnProperty.call(HOST_INTERNAL.stores, "g_PopupManager"));
});

test("every contract method the shim's code names is on host-internal.json", () => {
  const src = join(pkg, "src");
  const named = new Set<string>();
  for (const f of readdirSync(src)) {
    if (!/\.ts$/.test(f) || f === "contract.generated.ts") continue;
    const code = readFileSync(join(src, f), "utf8").replace(/\/\/[^\n]*|\/\*[\s\S]*?\*\//g, "");
    for (const m of code.matchAll(/["'`]([A-Z][A-Za-z]+\.[A-Za-z]+)["'`]/g)) {
      if (Object.prototype.hasOwnProperty.call(methods, m[1]!)) named.add(m[1]!);
    }
  }
  assert.ok(named.size >= 5, [...named].join(", "));
  for (const m of named) assert.ok(Object.prototype.hasOwnProperty.call(HOST_INTERNAL.methods, m), `${m} is used but not host-internal`);
  for (const m of Object.keys(HOST_INTERNAL.methods)) assert.ok(named.has(m), `${m} is listed but unused`);
});

test("the shipped plugin-callable.json is empty (goal 1) and byte-equal to hostd's crates/bathys-steam/plugin-callable.json", () => {
  const shim = read("packages/shim/src/plugin-callable.json");
  assert.equal(shim, read("crates/bathys-steam/plugin-callable.json"), "hostd's file is the authority; the shim's copy equals it byte for byte");
  const list = JSON.parse(shim) as { schema: string; methods: object; stores: object };
  assert.equal(list.schema, "bathysphere.plugin-callable/1");
  assert.deepEqual(Object.keys(list.methods), [], "no method is reviewed for goal 1");
  assert.deepEqual(Object.keys(list.stores), [], "no store member is reviewed for goal 1");
  // The fixture the tests are built with is another file.
  assert.notDeepEqual(PLUGIN_CALLABLE.methods, {}, "the unit tests run with test/plugin-callable.fixture.json");
});

test("shim-l3's port sends exactly bathys-proto's shim ops other than the L2 shim's own", () => {
  // schemas/gen/proto-tables.json is generated from bathys-proto (shim::op_names::ALL)
  const tables = JSON.parse(read("schemas/gen/proto-tables.json")) as { shim: { ops: string[] } };
  const l2 = ["hello", "shim.result", "shim.event"];
  assert.deepEqual([...L3_OPS], tables.shim.ops.filter((op) => !l2.includes(op)));
});
