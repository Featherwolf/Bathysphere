// SPDX-License-Identifier: GPL-2.0-or-later
/**
 * The web UI's copies of host rules, compared with their sources so they cannot drift:
 * - the access table (src/api/access.ts) with `bathys_proto::api::op_access`, `SPEC_OPS` and the §8.2
 *   op list in SPEC.md, and the trusted-only setting keys with `HostSettings::key_requires_trusted`;
 * - the permission words with `bathys_proto::manifest::Permission` (the §4 consent wording);
 * - the push names with `push_names::ALL`;
 * - the WebSocket path and subprotocol names with bathys-proto's export in proto-tables.json;
 * - every tree the fake hostd delivers passes the renderer's delivered-tree gate (the same rules as
 *   `bathys_proto::ui::validate_delivered`);
 * - static rules for the sources and the built page: no HTML sinks, no eval, no inline styles or
 *   scripts, SPDX headers, and only same-origin references in index.html.
 */
import assert from "node:assert/strict";
import { readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative } from "node:path";
import { describe, test } from "node:test";
import { checkDeliveredTree } from "@bathysphere/renderer/headless";
import { HOST_SETTING_KEYS, OP_ACCESS, settingRequiresTrusted } from "../../src/api/access.js";
import { PUSHES, WS_PATH, WS_PROTOCOL, WS_TOKEN_PROTOCOL_PREFIX } from "../../src/api/protocol.js";
import { PERMISSION_WORDS } from "../../src/model/labels.js";
import { DIST, RENDERER, REPO, WEB } from "../paths.js";
import { mediaTree, NEWS_DOC } from "../fake-hostd/fixtures.js";

const API_RS = readFileSync(join(REPO, "crates/bathys-proto/src/api.rs"), "utf8");
const PERM_RS = readFileSync(join(REPO, "crates/bathys-proto/src/manifest/permission.rs"), "utf8");
const SPEC = readFileSync(join(REPO, "docs/spec/SPEC.md"), "utf8");

function opConsts(): Map<string, string> {
  const block = API_RS.slice(API_RS.indexOf("pub mod op_names"), API_RS.indexOf("pub mod push_names"));
  return new Map([...block.matchAll(/pub const ([A-Z_]+): &str = "([^"]+)";/g)].map((m) => [m[1]!, m[2]!]));
}

describe("access table matches bathys-proto", () => {
  const names = opConsts();
  test("every §8.2 op, in order", () => {
    const list = API_RS.slice(API_RS.indexOf("pub const SPEC_OPS"), API_RS.indexOf("];", API_RS.indexOf("pub const SPEC_OPS")));
    const specOps = [...list.matchAll(/\b([A-Z_]+),/g)].map((m) => names.get(m[1]!)!);
    assert.equal(specOps.length, 47);
    assert.deepEqual(Object.keys(OP_ACCESS), specOps);
    // And the §8.2 code block of SPEC.md names the same ops.
    const s82 = SPEC.slice(SPEC.indexOf("### 8.2 WebSocket messages"));
    const block = s82.slice(s82.indexOf("```\n") + 4, s82.indexOf("\n```", s82.indexOf("```\n") + 4));
    const fromSpec = block.split(/\n| ; /).map((e) => e.trim().split(" ")[0]!).filter(Boolean);
    assert.deepEqual(fromSpec, specOps);
  });

  test("access classes", () => {
    const fn = API_RS.slice(API_RS.indexOf("pub fn op_access"), API_RS.indexOf("pub const CONNECTION_BOUND_OPS"));
    const want = new Map<string, string>();
    for (const m of fn.matchAll(/((?:[A-Z_]+\s*\|\s*)*[A-Z_]+)\s*=>\s*Access::(\w+)/g)) {
      const cls = { Trusted: "trusted", TrustedNotRemote: "trustedNotRemote", NotRemote: "notRemote", Pairing: "pairing" }[m[2]!];
      for (const c of m[1]!.split("|").map((x) => x.trim())) want.set(names.get(c)!, cls!);
    }
    assert.ok(want.size >= 20);
    for (const [op, access] of Object.entries(OP_ACCESS)) assert.equal(access, want.get(op) ?? "any", op);
  });

  test("trusted-only settings keys", () => {
    const keys = API_RS.slice(API_RS.indexOf("pub const KEYS: [&'static str; 9]"));
    const list = [...keys.slice(0, keys.indexOf("];")).matchAll(/"([^"]+)"/g)].map((m) => m[1]!);
    assert.deepEqual([...HOST_SETTING_KEYS], list.filter((k) => k !== "rollout.installSeed"), "settings.get keys, in §4 order");
    const fn = API_RS.slice(API_RS.indexOf("pub fn key_requires_trusted"), API_RS.indexOf("/// Value of a dotted key."));
    for (const k of list) {
      const prefix = [...fn.matchAll(/key\.starts_with\("([^"]+)"\)/g)].some((m) => k.startsWith(m[1]!));
      const exact = [...fn.matchAll(/key == "([^"]+)"/g)].some((m) => m[1] === k);
      assert.equal(settingRequiresTrusted(k), prefix || exact, k);
    }
    assert.equal(settingRequiresTrusted("autoUpdate"), false);
  });

  test("push names", () => {
    const block = API_RS.slice(API_RS.indexOf("pub mod push_names"), API_RS.indexOf("pub const ALL", API_RS.indexOf("pub mod push_names")));
    assert.deepEqual([...PUSHES], [...block.matchAll(/pub const [A-Z_]+: &str = "([^"]+)";/g)].map((m) => m[1]!));
  });

  test("the WebSocket path and subprotocol names are bathys-proto's (proto-tables.json `webSocket`)", () => {
    const tables = JSON.parse(readFileSync(join(REPO, "schemas/gen/proto-tables.json"), "utf8")) as { webSocket: Record<string, string> };
    assert.deepEqual({ path: WS_PATH, protocol: WS_PROTOCOL, tokenProtocolPrefix: WS_TOKEN_PROTOCOL_PREFIX }, tables.webSocket);
  });
});

test("permission words match the consent prompt's (bathys_proto Permission)", () => {
  const rows = [...PERM_RS.matchAll(/^\s*[A-Za-z]+ = "([a-z.A-Z]+)", L\d,\s*"([^"]+)";/gm)].map((m) => [m[1]!, m[2]!]);
  assert.equal(rows.length, 27, "every §3.3 permission");
  assert.deepEqual(Object.entries(PERMISSION_WORDS), rows);
});

describe("the fake hostd's trees pass the delivered-tree gate", () => {
  test("media fixture and the news doc", () => {
    assert.equal(checkDeliveredTree(mediaTree(RENDERER)), null);
    assert.equal(checkDeliveredTree({ type: "panel", children: [{ type: "richText", key: "n", chunk: 1100, doc: NEWS_DOC }] }), null);
  });
});

function walk(dir: string, out: string[] = []): string[] {
  for (const name of readdirSync(dir)) {
    if (name === "node_modules" || name === "dist" || name.startsWith(".") || name === "screenshots") continue;
    const p = join(dir, name);
    if (statSync(p).isDirectory()) walk(p, out);
    else out.push(p);
  }
  return out;
}

describe("static rules", () => {
  const files = walk(WEB).filter((p) => /\.(ts|mjs|css|html|svg)$/.test(p));

  test("SPDX header on every source file", () => {
    for (const p of files) {
      const head = readFileSync(p, "utf8").split("\n").slice(0, 3).join("\n");
      assert.match(head, /SPDX-License-Identifier: GPL-2\.0-or-later/, relative(WEB, p));
    }
  });

  test("no HTML sinks, eval or inline style in the app's sources", () => {
    const src = walk(join(WEB, "src")).filter((p) => p.endsWith(".ts"));
    assert.ok(src.length > 15);
    for (const p of src) {
      const code = readFileSync(p, "utf8").replace(/^\s*(\/\/|\*).*$/gm, "");
      for (const bad of [/\.innerHTML\b/, /\.outerHTML\b/, /insertAdjacentHTML/, /document\.write/, /\beval\(/, /new Function\(/, /\.style\.(?!setProperty)/, /setAttribute\(\s*["']style["']/, /DOMParser/, /createContextualFragment/]) {
        assert.doesNotMatch(code, bad, `${relative(WEB, p)}: ${bad}`);
      }
    }
  });

  test("the built page works under the §8.1 CSP: no inline script or style, same-origin references only", () => {
    const html = readFileSync(join(DIST, "index.html"), "utf8");
    assert.doesNotMatch(html, /<script(?![^>]*\bsrc=)[^>]*>/i, "no inline script");
    assert.doesNotMatch(html, /\sstyle=/i, "no style attribute");
    assert.doesNotMatch(html, /<style/i, "no style element");
    for (const m of html.matchAll(/\b(?:src|href)="([^"]+)"/g)) assert.match(m[1]!, /^\/app\//, m[1]!);
    const js = readFileSync(join(DIST, "app/main.js"), "utf8");
    for (const bad of ["innerHTML", "outerHTML", "insertAdjacentHTML", "document.write", "new Function("]) assert.ok(!js.includes(bad), bad);
    assert.ok(readFileSync(join(DIST, "app/NOTICE.txt"), "utf8").includes("BSD 3-Clause"), "EnhancedGV's notice ships with the bundle");
  });
});
