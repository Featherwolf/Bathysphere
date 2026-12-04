// SPDX-License-Identifier: GPL-2.0-or-later
// The review's SPEC tables (src/spec.ts, src/manifest.ts, src/instructions.ts, src/callable.ts) against
// their sources of truth, so they cannot drift silently again (they did from v1.0 to v1.1):
// - schemas/gen/proto-tables.json, generated from bathys-proto by crates/bathys-proto/tests/tables.rs;
// - the bathys-proto, bathys-store and runtime sources for lists that file does not carry (read only);
// - packages/shim/src JSON allowlists.
// Every check skips (with the reason) when the repository file is not there.

import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { describe, it } from "node:test";
import {
  ACTION_TYPES, type ActionRule, ACTIVATION_WINDOWS, ALL_METHODS, ALWAYS_ALLOWED_MESSAGES, ALWAYS_ALLOWED_METHODS, BRIDGE_MEMBERS, CONSENT_FIELDS, CONTRIBUTION_LAYER, ERROR_CODES,
  EVENTS, HARDWARE_CONSENT_PERMISSIONS, HOST_API_VERSION, HOST_INTERNAL_EVENTS, KNOWN_EVENTS, KNOWN_PERMISSIONS, LAUNCH_VARS, MEDIA_GROUPS,
  METHOD_PERMISSION, NOT_IN_V1_1, PACKAGE_LIMITS, PERMISSIONS, PERMISSION_BASE_LAYER, PERMISSION_METHODS, PROFILE_RULE_KNOBS, SYSTEM_SET_METHODS, UI_HANDLER_PROPS,
  UI_NODE_TYPES, WIDENS,
} from "../src/spec.js";
import {
  CONTRIB_FIELDS, DENYLIST_SUFFIX_CHARS, ENV_DENIED_NAMES, ENV_SECRET_PARTS, ENV_SECRET_SUBSTRINGS, HOME_READ_DENIED_NAMES, HOME_READ_DENYLIST, HOME_READ_PREFIXES,
  SYSTEM_READ_DENYLIST, SYSTEM_READ_PREFIXES, TOP_KEYS,
} from "../src/manifest.js";
import {
  ADMIN_WORDS, COMMAND_STRING_PROGRAMS, FLATPAK_SYSTEM_SUBCOMMANDS, MACHINECTL_SHELLS, MAX_COMMAND_NESTING, PIPE_SHELLS, PIPE_WRAPPERS, RESERVED_COMMAND_PREFIXES,
  SYSTEM_BUS_OPTIONS, SYSTEM_BUS_PROGRAMS, USER_FLAG_PROGRAMS, WRAPPERS,
} from "../src/instructions.js";
import {
  BUILTIN_CALLABLE, HOST_INTERNAL_METHODS, HOST_INTERNAL_STORES, KEY_WORDS, NEVER_METHODS, NEVER_METHOD_PREFIXES, NEVER_NAMESPACES, NEVER_STORE, NEVER_WORDS, NEVER_WRITES_IN, OS_BRANCH_WORD,
  READ_PREFIXES, SYSTEM_POWER_WORDS,
} from "../src/callable.js";
import { CLASS_NAMES, PROPERTY_NAMES, PROPERTY_VALUES, REGEX_SYNTAX_VERSION } from "../src/unicode-props.js";
import os from "node:os";
import { TEST_DIR } from "./helpers.js";

const REPO = path.resolve(TEST_DIR, "../../..");
const at = (...p: string[]) => path.join(REPO, ...p);
const skipUnless = (...files: string[]) => (files.every((f) => fs.existsSync(f)) ? false : `${files.find((f) => !fs.existsSync(f))} not present`);

interface ProtoTables {
  hostApiVersion: string;
  permissions: { name: string; layer: string }[];
  methods: { name: string; permission: string | null }[];
  events: { name: string; permission: string | null }[];
  eventNames: string[];
  nodes: { type: string; props: { name: string; kind: string }[] }[];
  contributionKinds: string[];
  consentFields: string[];
  mediaGroups: { groups: Record<string, string[]> };
  launchVars: { vars: Record<string, unknown> };
  hardwareConsentPermissions: string[];
  notInV1_1: string[];
  errorCodes: string[];
  callable: { neverWords: string[]; readPrefixes: string[]; coreStores: string[] };
  knobs: { name: string; permission: string }[];
  widens: { permission: string; methods: string[]; adds: string }[];
  pluginCallable: { methods: Record<string, { permission: string }>; stores: Record<string, Record<string, { permission: string }>> };
  hostInternalEvents: string[];
}

const TABLES = at("schemas", "gen", "proto-tables.json");
const tables = (): ProtoTables => JSON.parse(fs.readFileSync(TABLES, "utf8")) as ProtoTables;

/** The string literals of a Rust `const NAME: &[&str] = &[...]` (or `[&str; N] = [...]`) in a source file. */
function rustStrings(file: string, name: string): string[] {
  const src = fs.readFileSync(file, "utf8");
  const m = new RegExp(`(?:const|static) ${name}\\b[^=]*=\\s*&?\\[([\\s\\S]*?)\\];`).exec(src);
  assert.ok(m, `${name} not found in ${file}`);
  return [...m[1]!.matchAll(/"((?:[^"\\]|\\.)*)"/g)].map((x) => JSON.parse(`"${x[1]}"`) as string);
}

describe("SPEC tables equal bathys-proto's (schemas/gen/proto-tables.json)", { skip: skipUnless(TABLES) }, () => {
  it("host API version", () => assert.equal(HOST_API_VERSION, tables().hostApiVersion));

  it("system.profiles rule knobs need their knob's permission (hardware.rs Knob::permission)", () => {
    const knobs = new Map(tables().knobs.map((k) => [k.name, k.permission]));
    for (const [k, perm] of Object.entries(PROFILE_RULE_KNOBS)) assert.equal(perm, knobs.get(k), k);
    // §5.3: the rule `set` keys are exactly these eight.
    assert.deepEqual(Object.keys(PROFILE_RULE_KNOBS).sort(), ["boost", "chargeBehaviour", "cpuLimits", "energy", "epp", "fan", "gpuRange", "socBalance"]);
  });

  it("permissions: the 27 names in §3.3 order and their base layers", () => {
    assert.deepEqual(PERMISSIONS.map((p) => [p.name, p.layer]), tables().permissions.map((p) => [p.name, p.layer.toUpperCase()]));
    assert.equal(KNOWN_PERMISSIONS.length, 27);
    assert.deepEqual(NOT_IN_V1_1, tables().notInV1_1);
    for (const p of NOT_IN_V1_1) assert.ok(!KNOWN_PERMISSIONS.includes(p), p);
    assert.deepEqual(HARDWARE_CONSENT_PERMISSIONS, tables().hardwareConsentPermissions);
  });

  it("broker methods: all 89 in §5.3 order with their permission", () => {
    assert.deepEqual(ALL_METHODS.map((m) => [m, METHOD_PERMISSION.get(m) || null]), tables().methods.map((m) => [m.name, m.permission]));
    // The always-allowed row of §3.3; ui.openUrl needs its own permission.
    assert.deepEqual(ALWAYS_ALLOWED_METHODS, [
      "plugin.info", "plugin.asset.read", "settings.get", "events.subscribe", "system.hardware.release", "ui.refresh", "ui.confirm", "ui.details", "ui.modal.open",
      "ui.modal.close", "ui.navigate", "backend.call", "actions.run",
    ]);
    assert.ok(!ALWAYS_ALLOWED_METHODS.includes("ui.openUrl"));
    assert.deepEqual(PERMISSION_METHODS["steam.shortcuts.read"], []);
    for (const [perm, ms] of Object.entries(PERMISSION_METHODS)) for (const m of ms) assert.equal(METHOD_PERMISSION.get(m), perm);
  });

  it("events, their permissions and the host-internal names", () => {
    assert.deepEqual(EVENTS.map((e) => [e.name, e.permission]), tables().events.map((e) => [e.name, e.permission]));
    assert.deepEqual([...KNOWN_EVENTS], tables().eventNames);
    assert.deepEqual(EVENTS.filter((e) => e.needsL2).map((e) => e.name), ["gamePage.opened"]);
  });

  it("UI node types and handler props (§6.1)", () => {
    assert.deepEqual([...UI_NODE_TYPES], tables().nodes.map((n) => n.type));
    const handlers = new Set(tables().nodes.flatMap((n) => n.props.filter((p) => p.kind === "Handler").map((p) => p.name)));
    assert.deepEqual([...handlers].sort(), [...UI_HANDLER_PROPS].sort());
  });

  it("contribution kinds, consent fields, media groups, launch variables, error codes", () => {
    assert.deepEqual(Object.keys(CONTRIBUTION_LAYER), tables().contributionKinds);
    assert.deepEqual(Object.keys(CONTRIB_FIELDS).sort(), [...tables().contributionKinds].sort());
    assert.deepEqual(CONSENT_FIELDS, tables().consentFields);
    assert.deepEqual(MEDIA_GROUPS, tables().mediaGroups.groups);
    assert.deepEqual([...LAUNCH_VARS].sort(), Object.keys(tables().launchVars.vars).sort());
    assert.deepEqual(ERROR_CODES, tables().errorCodes);
    assert.deepEqual(NEVER_WORDS, tables().callable.neverWords);
    assert.deepEqual(READ_PREFIXES, tables().callable.readPrefixes);
    assert.ok(tables().callable.coreStores.includes(NEVER_STORE));
  });

  it("widening permissions (caps::WIDENS), the shipped plugin-callable list and the host-internal events", () => {
    assert.deepEqual(WIDENS.map((w) => ({ permission: w.permission, methods: [...w.methods], adds: w.adds })), tables().widens.map((w) => ({ permission: w.permission, methods: w.methods, adds: w.adds })));
    assert.deepEqual(BUILTIN_CALLABLE, { methods: tables().pluginCallable.methods, stores: tables().pluginCallable.stores });
    assert.deepEqual([...HOST_INTERNAL_EVENTS], tables().hostInternalEvents);
  });
});

describe("tables equal the bathys-proto sources", () => {
  const PROTO = at("crates", "bathys-proto", "src");
  it("caps.rs: hardware set methods, activation windows, always-allowed messages, host-internal events", { skip: skipUnless(path.join(PROTO, "caps.rs")) }, () => {
    const caps = path.join(PROTO, "caps.rs");
    assert.deepEqual(SYSTEM_SET_METHODS, rustStrings(caps, "SYSTEM_SET_METHODS"));
    assert.deepEqual([...ALWAYS_ALLOWED_MESSAGES], rustStrings(caps, "ALWAYS_ALLOWED_MESSAGES"));
    assert.deepEqual([...HOST_INTERNAL_EVENTS], rustStrings(caps, "HOST_INTERNAL_EVENTS"));
    const src = fs.readFileSync(caps, "utf8");
    const win = /ACTIVATION_WINDOWS[^=]*=\s*&\[([^\]]*)\]/.exec(src)![1]!;
    assert.deepEqual(Object.fromEntries([...win.matchAll(/\("([^"]+)",\s*(\d+)\)/g)].map((m) => [m[1], Number(m[2])])), ACTIVATION_WINDOWS);
  });

  it("manifest/parse.rs: top-level fields, scoped-read prefixes and denylists, env-name rules", { skip: skipUnless(path.join(PROTO, "manifest", "parse.rs")) }, () => {
    const parse = path.join(PROTO, "manifest", "parse.rs");
    assert.deepEqual([...TOP_KEYS], rustStrings(parse, "TOP_LEVEL_FIELDS"));
    assert.deepEqual(HOME_READ_PREFIXES, rustStrings(parse, "HOME_READ_PREFIXES"));
    assert.deepEqual(HOME_READ_DENYLIST, rustStrings(parse, "HOME_READ_DENYLIST"));
    assert.deepEqual(SYSTEM_READ_PREFIXES, rustStrings(parse, "SYSTEM_READ_PREFIXES"));
    assert.deepEqual(SYSTEM_READ_DENYLIST, rustStrings(parse, "SYSTEM_READ_DENYLIST"));
    assert.deepEqual(HOME_READ_DENIED_NAMES, rustStrings(parse, "HOME_READ_DENIED_NAMES"));
    const suffix = /DENYLIST_SUFFIX_CHARS: &\[char\] = &\[([^\]]*)\];/.exec(fs.readFileSync(parse, "utf8"));
    assert.ok(suffix, "DENYLIST_SUFFIX_CHARS");
    assert.deepEqual(DENYLIST_SUFFIX_CHARS, [...suffix[1]!.matchAll(/'(.)'/g)].map((m) => m[1]!));
    assert.deepEqual(ENV_SECRET_SUBSTRINGS, rustStrings(parse, "ENV_SECRET_SUBSTRINGS"));
    assert.deepEqual(ENV_SECRET_PARTS, rustStrings(parse, "ENV_SECRET_PARTS"));
    assert.deepEqual(ENV_DENIED_NAMES, rustStrings(parse, "ENV_DENIED_NAMES"));
  });

  it("manifest/instructions.rs, allowlists.rs, callable.rs", { skip: skipUnless(path.join(PROTO, "manifest", "instructions.rs"), path.join(PROTO, "callable.rs")) }, () => {
    const ins = path.join(PROTO, "manifest", "instructions.rs");
    const lists: Record<string, readonly string[]> = {
      ADMIN_WORDS, PIPE_SHELLS, FLATPAK_SYSTEM_SUBCOMMANDS, USER_FLAG_PROGRAMS, SYSTEM_BUS_PROGRAMS, SYSTEM_BUS_OPTIONS, MACHINECTL_SHELLS, RESERVED_COMMAND_PREFIXES,
      COMMAND_STRING_PROGRAMS, PIPE_WRAPPERS,
    };
    for (const [name, value] of Object.entries(lists)) assert.deepEqual([...value], rustStrings(ins, name), name);
    const insSrc = fs.readFileSync(ins, "utf8");
    assert.equal(MAX_COMMAND_NESTING, Number(/MAX_COMMAND_NESTING: usize = (\d+);/.exec(insSrc)![1]));
    const body = /pub const WRAPPERS: &\[Wrapper\] = &\[([\s\S]*?)\n\];/.exec(insSrc)![1]!;
    const strs = (b: string) => [...b.matchAll(/"((?:[^"\\]|\\.)*)"/g)].map((x) => x[1]!);
    const rows = [...body.matchAll(/wrapper\(\s*"([^"]+)",\s*&\[([\s\S]*?)\],\s*(\d+),?\s*\)/g)].map((m) => ({ name: m[1]!, argOptions: strs(m[2]!), operands: Number(m[3]) }));
    assert.deepEqual(WRAPPERS.map((w) => ({ name: w.name, argOptions: [...w.argOptions], operands: w.operands })), rows);
    assert.deepEqual(LAUNCH_VARS, rustStrings(path.join(PROTO, "manifest", "allowlists.rs"), "V1_1_LAUNCH_VARS"));
    const callable = path.join(PROTO, "callable.rs");
    assert.deepEqual(NEVER_NAMESPACES, rustStrings(callable, "NEVER_NAMESPACES"));
    assert.deepEqual(NEVER_METHODS, rustStrings(callable, "NEVER_METHODS"));
    assert.deepEqual(NEVER_METHOD_PREFIXES, rustStrings(callable, "NEVER_METHOD_PREFIXES"));
    assert.deepEqual(SYSTEM_POWER_WORDS, rustStrings(callable, "SYSTEM_POWER_WORDS"));
    assert.deepEqual(HOST_INTERNAL_METHODS, rustStrings(callable, "HOST_INTERNAL_METHODS"));
    const stores = /HOST_INTERNAL_STORES: &\[\(&str, &\[&str\]\)\] = &\[([\s\S]*?)\n\];/.exec(fs.readFileSync(callable, "utf8"));
    assert.ok(stores, "HOST_INTERNAL_STORES");
    const parsed = Object.fromEntries([...stores[1]!.matchAll(/\("([^"]+)",\s*&\[([^\]]*)\]\)/g)].map((m) => [m[1]!, [...m[2]!.matchAll(/"([^"]*)"/g)].map((x) => x[1]!)]));
    assert.deepEqual(HOST_INTERNAL_STORES, parsed);
  });

  it("manifest/permission.rs base layers agree with the Layer cells of §3.3", { skip: skipUnless(path.join(PROTO, "manifest", "permission.rs")) }, () => {
    // steam.user.read is plain L0 in v1.1 (loginusers.vdf); the L2 permissions are steam.shim and steam.apps.launchOptions.
    assert.equal(PERMISSION_BASE_LAYER["steam.user.read"], "L0");
    assert.deepEqual(PERMISSIONS.filter((p) => p.layer === "L2").map((p) => p.name), ["steam.shim", "steam.apps.launchOptions"]);
  });
});

describe("tables equal the runtime, store and shim", () => {
  const PRELUDE = at("crates", "bathys-runtime", "src", "js", "prelude.js");
  it("the __bathys bridge members are exactly the runtime prelude's", { skip: skipUnless(PRELUDE) }, () => {
    const src = fs.readFileSync(PRELUDE, "utf8");
    const body = /const bridge = \{([\s\S]*?)\};/.exec(src)![1]!;
    const keys = [...body.matchAll(/^\s*([A-Za-z_$][\w$]*)\s*[:,]/gm)].map((m) => m[1]!);
    for (const m of src.matchAll(/bridge\.([A-Za-z_$][\w$]*)\s*=/g)) keys.push(m[1]!);
    assert.deepEqual([...new Set(keys)].sort(), [...BRIDGE_MEMBERS].sort());
  });

  const STORE = at("crates", "bathys-store", "src", "package", "mod.rs");
  it("package limits equal bathys-store's archive limits", { skip: skipUnless(STORE) }, () => {
    const src = fs.readFileSync(STORE, "utf8");
    const num = (name: string) => {
      const e = new RegExp(`pub const ${name}: \\w+ = ([^;]+);`).exec(src)![1]!.replace(/MAX_UNCOMPRESSED_BYTES/g, String(PACKAGE_LIMITS.maxUncompressedBytes));
      // Sums of products of integer literals (`50 * 1024 * 1024`, `x + 1024 * 1024`).
      return e.replace(/_/g, "").split("+").map((t) => t.split("*").map((x) => Number(x.trim())).reduce((a, b) => a * b, 1)).reduce((a, b) => a + b, 0);
    };
    assert.equal(num("MAX_ENTRIES"), PACKAGE_LIMITS.maxEntries);
    assert.equal(num("MAX_UNCOMPRESSED_BYTES"), PACKAGE_LIMITS.maxUncompressedBytes);
    assert.equal(num("MAX_ASSETS_BYTES"), PACKAGE_LIMITS.maxAssetsBytes);
    assert.equal(num("MAX_COMPRESSED_BYTES"), PACKAGE_LIMITS.maxCompressedBytes);
    assert.equal(num("MAX_PATH_BYTES"), PACKAGE_LIMITS.maxPathBytes);
    assert.equal(num("MAX_MANIFEST_FILE_BYTES"), PACKAGE_LIMITS.maxManifestFileBytes);
  });

  const TYPES = at("crates", "bathys-helper", "action-types.json");
  it("the action types equal crates/bathys-helper/action-types.json (what the helper compiles in)", { skip: skipUnless(TYPES) }, () => {
    const types = (JSON.parse(fs.readFileSync(TYPES, "utf8")) as { types: { id: string; description: string; params: Record<string, ActionRule> }[] }).types;
    assert.deepEqual(ACTION_TYPES, Object.fromEntries(types.map((t) => [t.id, { description: t.description, params: t.params }])));
    for (const t of types) for (const r of Object.values(t.params)) if ("regex" in r) new RegExp(r.regex, "u");
  });

  const SHIM = at("packages", "shim", "src");
  const CALLABLE = at("crates", "bathys-steam", "plugin-callable.json");
  it("the plugin-callable copy equals crates/bathys-steam/plugin-callable.json (what hostd compiles in), the never-list never-list.json", { skip: skipUnless(CALLABLE, path.join(SHIM, "never-list.json")) }, () => {
    const pc = JSON.parse(fs.readFileSync(CALLABLE, "utf8")) as { methods: Record<string, { permission: string }>; stores: Record<string, Record<string, { permission: string }>> };
    assert.deepEqual(BUILTIN_CALLABLE.methods, Object.fromEntries(Object.entries(pc.methods).map(([k, v]) => [k, { permission: v.permission }])));
    assert.deepEqual(BUILTIN_CALLABLE.stores, Object.fromEntries(Object.entries(pc.stores).map(([s, ms]) => [s, Object.fromEntries(Object.entries(ms).map(([k, v]) => [k, { permission: v.permission }]))])));
    const nl = JSON.parse(fs.readFileSync(path.join(SHIM, "never-list.json"), "utf8")) as Record<string, unknown>;
    assert.deepEqual(NEVER_WORDS, nl.words);
    assert.deepEqual(NEVER_NAMESPACES, nl.namespaces);
    assert.deepEqual(NEVER_METHODS, nl.methods);
    assert.deepEqual(NEVER_METHOD_PREFIXES, nl.methodPrefixes);
    assert.deepEqual(SYSTEM_POWER_WORDS, nl.systemPowerWords);
    assert.equal(NEVER_STORE, nl.neverStore);
    assert.deepEqual(NEVER_WRITES_IN, nl.writesIn);
    assert.equal(OS_BRANCH_WORD, nl.osBranchWord);
    assert.deepEqual(KEY_WORDS, nl.keyWords);
  });

  // src/unicode-props.ts is generated from regex-syntax's tables; check it when the crate source is in the cargo registry.
  const registry = path.join(process.env.CARGO_HOME ?? path.join(os.homedir(), ".cargo"), "registry", "src");
  const crate = fs.existsSync(registry) ? fs.readdirSync(registry).map((d) => path.join(registry, d, `regex-syntax-${REGEX_SYNTAX_VERSION}`, "src", "unicode_tables")).find((d) => fs.existsSync(d)) : undefined;
  it(`the \\p name tables equal regex-syntax ${REGEX_SYNTAX_VERSION}'s`, { skip: crate ? false : `regex-syntax ${REGEX_SYNTAX_VERSION} source not in the cargo registry` }, () => {
    const lock = fs.readFileSync(at("Cargo.lock"), "utf8");
    assert.match(lock, new RegExp(`name = "regex-syntax"\\nversion = "${REGEX_SYNTAX_VERSION.replace(/\./g, "\\.")}"`), "Cargo.lock pins another regex-syntax");
    const pairs = (src: string) => [...src.matchAll(/\("([^"]+)", "([^"]+)"\)/g)].map((m) => [m[1]!, m[2]!] as [string, string]);
    assert.deepEqual([...PROPERTY_NAMES], pairs(fs.readFileSync(path.join(crate!, "property_names.rs"), "utf8")));
    const pv = fs.readFileSync(path.join(crate!, "property_values.rs"), "utf8");
    for (const [prop, vals] of PROPERTY_VALUES) {
      const m = new RegExp(`\\(\\s*"${prop}",\\s*&\\[([\\s\\S]*?)\\]\\s*,?\\s*\\)`).exec(pv);
      assert.ok(m, prop);
      assert.deepEqual([...vals], pairs(m[1]!), prop);
    }
    const byName = (f: string) => { const src = fs.readFileSync(path.join(crate!, f), "utf8"); const i = src.indexOf("BY_NAME"); return [...src.slice(i, src.indexOf("];", i)).matchAll(/\("([^"]+)",/g)].map((m) => m[1]!); };
    for (const [k, f] of [["bool", "property_bool.rs"], ["gc", "general_category.rs"], ["sc", "script.rs"], ["scx", "script_extension.rs"], ["age", "age.rs"], ["gcb", "grapheme_cluster_break.rs"], ["sb", "sentence_break.rs"], ["wb", "word_break.rs"]] as const) {
      assert.deepEqual([...CLASS_NAMES[k]!], byName(f), k);
    }
  });
});
