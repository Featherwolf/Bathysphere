// SPDX-License-Identifier: GPL-2.0-or-later
// shim-l3's resolver pieces on Steam's real UI files: the newest webpack build and the newest Vite
// build the shipped packs were verified on (their `verified` commits), read from a SteamTracking
// clone through git plumbing (ls-tree, cat-file) as data. Nothing from the clone is evaluated or
// compiled: the checks are static.
//
// - webpack: the chunk files split into module factories (the units `String(factory)` gives at
//   runtime); for every lookup with markers, the units holding them per shim-l3's lexer include
//   the unit compat-ci resolved the lookup to; class maps give exactly one class, compat-ci's.
// - Vite: the same per chunk file; the chunks export what the runtime reaches through import()
//   (compat-ci's export names, React through exported rolldown CommonJS wrappers that
//   isCommonJsWrapper recognizes); the entry's static imports and mapDeps list come out of
//   chunkRefs; CSS-module and global classes occur in the build's stylesheets.
//
// Set BATHYS_STEAMTRACKING to a SteamTracking clone (a partial or shallow clone holding the two
// commits is enough). Without it, or without the blobs, the test is skipped. Network fetches are
// blocked (GIT_ALLOW_PROTOCOL=file), so a partial clone never faults blobs in from here.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { validatePack, type Lookup, type Pack } from "../src/pack";
import { chunkRefs, isCommonJsWrapperSource } from "../src/registry/vite";
import { lookupMarkers, packWant } from "../src/resolver";
import { decodeString, holds, lex, scan, type Hits } from "../src/tokens";
import { CLONE, GIT_ENV, steamui } from "./steamtracking";

const PKG = join(dirname(fileURLToPath(import.meta.url)), "..");
const COMPAT = join(PKG, "../../tools/compat-ci");
/** The shipped pack with the `elements` point of the test packs (test/elements-point.json), which is verified here too. */
function packJson(era: string): Record<string, unknown> {
  const p = JSON.parse(readFileSync(join(PKG, `anchors/${era}.json`), "utf8")) as { lookups: unknown[]; points: Record<string, unknown> };
  const e = (JSON.parse(readFileSync(join(PKG, "test/elements-point.json"), "utf8")) as Record<string, { point: unknown; lookups: unknown[] }>)[era]!;
  p.lookups.push(...e.lookups);
  p.points["elements"] = e.point;
  return p as unknown as Record<string, unknown>;
}
const pack = (era: string): Pack => validatePack(packJson(era));
const commitOf = (p: Pack): string => p.verified?.[p.verified.length - 1]?.commit ?? "";

/** compat-ci's l3-check result for the pack on `rev` (lookup id -> result), or null. */
function compatResults(rev: string, era: string): Map<string, Record<string, unknown>> | null {
  if (!existsSync(join(COMPAT, "bathys_compat/l3check.py"))) return null;
  const dir = mkdtempSync(join(tmpdir(), "bathys-l3-"));
  try {
    const json = join(dir, "r.json");
    const packFile = join(dir, `${era}.json`);
    writeFileSync(packFile, JSON.stringify(packJson(era)));
    const code = `import sys; sys.path.insert(0, ${JSON.stringify(COMPAT)}); from bathys_compat.cli import main; sys.exit(main(sys.argv[1:]))`;
    const r = spawnSync("python3", ["-I", "-c", code, "l3-check", "--steamtracking", CLONE, "--rev", rev, "--offline", "--pack", packFile, "--json", json], {
      cwd: dir,
      env: GIT_ENV,
      encoding: "utf8",
      timeout: 300_000,
    });
    if (r.status !== 0 || !existsSync(json)) return null;
    const rep = JSON.parse(readFileSync(json, "utf8")) as { packs: { lookups: { id: string; status: string; result: Record<string, unknown> }[] }[] };
    return new Map(rep.packs[0]!.lookups.filter((l) => l.status === "resolved").map((l) => [l.id, l.result]));
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

interface UnitText {
  id: string;
  file: string;
  text: string;
}

/**
 * Webpack module factories of SteamTracking's formatted chunk files and of the entry (library.js,
 * whose runtime holds its own modules, which the runtime registry has too): each `<id>: (…) => {`
 * (or `function (…) {`) at the module object's indentation (the file's first) starts a factory,
 * which runs to the next one. Ids are kept once, as in the runtime registry.
 */
function webpackUnits(files: Map<string, string>): UnitText[] {
  const out: UnitText[] = [];
  const seen = new Set<string>();
  for (const [file, text] of files) {
    if (!file.endsWith(".js") || !text.includes("webpackChunksteamui")) continue;
    const indent = /^( {6}| {8})\d+: (?:\([^)\n]*\)|[\w$]+) => \{$/m.exec(text)?.[1] ?? "      ";
    const start = new RegExp(`^${indent}(\\d+): ((?:\\([^)\\n]*\\)|[\\w$]+) => \\{|function \\([^)\\n]*\\) \\{)$`, "gm");
    const marks = [...text.matchAll(start)];
    marks.forEach((m, i) => {
      const id = m[1]!;
      const end = i + 1 < marks.length ? marks[i + 1]!.index! : text.length;
      if (seen.has(id)) return;
      seen.add(id);
      out.push({ id, file, text: text.slice(m.index! + indent.length + id.length + 2, end) });
    });
  }
  return out;
}

function markerLookups(p: Pack): (Lookup & { kind: "module" | "component" | "export" })[] {
  return p.lookups.filter((l): l is Lookup & { kind: "module" | "component" | "export" } => l.kind === "module" || l.kind === "component" || l.kind === "export");
}

/** Values of `key: "<string>"` pairs in a source (a class map's entries), per key. */
function stringProps(src: string, keys: string[]): Map<string, Set<string>> {
  const out = new Map(keys.map((k) => [k, new Set<string>()]));
  let lastIdent = "";
  lex(src, {
    ident(w) {
      lastIdent = w;
    },
    str(raw, prevChar) {
      if (prevChar === ":" && out.has(lastIdent)) out.get(lastIdent)!.add(decodeString(raw));
      lastIdent = "";
    },
  });
  return out;
}

/** Class names in the selectors of a stylesheet's text (rule preludes only, not declarations). */
function cssClasses(css: string): Set<string> {
  const out = new Set<string>();
  const noComments = css.replace(/\/\*[\s\S]*?\*\//g, "");
  for (const m of noComments.matchAll(/([^{}]*)\{/g)) for (const c of m[1]!.matchAll(/\.(-?[_a-zA-Z][\w-]*)/g)) out.add(c[1]!);
  return out;
}

function checkUnits(t: { diagnostic(s: string): void }, p: Pack, units: UnitText[], compat: Map<string, Record<string, unknown>> | null, era: "webpack" | "vite"): void {
  const want = packWant(p);
  const hits = new Map<UnitText, Hits>();
  for (const u of units) {
    const h = scan(u.text, want);
    if (h.size) hits.set(u, h);
  }
  const counts: string[] = [];
  for (const lk of markerLookups(p)) {
    const m = lookupMarkers(lk);
    const holding = units.filter((u) => {
      const h = hits.get(u);
      return h !== undefined && holds(h, m);
    });
    counts.push(`${lk.id}=${holding.length}`);
    assert.ok(holding.length >= 1, `${era} ${lk.id}: no unit holds its markers`);
    assert.ok(holding.length <= 8, `${era} ${lk.id}: ${holding.length} units hold its markers`);
    const r = compat?.get(lk.id);
    if (r && typeof r["unit"] === "string") {
      const want = era === "webpack" ? r["unit"] : r["file"];
      assert.ok(
        holding.some((u) => (era === "webpack" ? u.id : u.file) === want),
        `${era} ${lk.id}: compat-ci resolved it to ${String(want)}, shim-l3's lexer finds the markers in ${holding.map((u) => u.id).join(", ")}`,
      );
    }
  }
  // Class maps: exactly one class over every unit holding all keys, and it is compat-ci's; a map
  // without `key` (the elements point's whole maps) is one unit, compat-ci's.
  for (const lk of p.lookups) {
    if (lk.kind !== "cssClass" || lk.find.via !== "classMap") continue;
    const keys = lk.find.keys;
    const key = lk.find.key;
    const values = new Set<string>();
    for (const [u, h] of hits) {
      if (!keys.every((k) => h.has(`p:${k}`) || h.has(`s:${k}`))) continue;
      const props = stringProps(u.text, keys);
      if (!keys.every((k) => props.get(k)!.size > 0)) continue;
      if (key === undefined) values.add(u.id);
      else for (const v of props.get(key)!) values.add(v);
    }
    assert.equal(values.size, 1, `${era} ${lk.id}: class map values ${[...values].join(", ")}`);
    const r = compat?.get(lk.id);
    if (r) assert.equal([...values][0], r[key === undefined ? "unit" : "class"], `${era} ${lk.id} agrees with compat-ci`);
    counts.push(`${lk.id}=${[...values][0]}`);
  }
  t.diagnostic(`${era}: ${units.length} units; units holding each lookup's markers: ${counts.join(" ")}; ${compat ? `compared with compat-ci's ${compat.size} resolved lookups` : "compat-ci not run"}`);
}

function checkCss(p: Pack, files: Map<string, string>, era: string): void {
  const classes = new Set<string>();
  for (const [f, text] of files) if (f.endsWith(".css")) for (const c of cssClasses(text)) classes.add(c);
  for (const lk of p.lookups) {
    if (lk.kind !== "cssClass" || lk.find.via === "classMap") continue;
    const cls = lk.find.via === "cssModule" ? lk.find.value : lk.find.name;
    assert.ok(classes.has(cls), `${era} ${lk.id}: .${cls} is in no stylesheet selector`);
  }
}

test("webpack build (the webpack pack's newest verified commit): units, markers, class maps, stylesheets", (t) => {
  const p = pack("webpack");
  const rev = commitOf(p);
  const files = steamui(rev);
  if (!files) {
    t.skip(`set BATHYS_STEAMTRACKING to a SteamTracking clone holding ${rev}`);
    return;
  }
  const units = webpackUnits(files);
  assert.ok(units.length > 1000, `${units.length} module factories`);
  checkUnits(t, p, units, compatResults(rev, "webpack"), "webpack");
  checkCss(p, files, "webpack");
});

test("Vite build (the Vite pack's newest verified commit): chunks, exports, CommonJS wrappers, chunk references, stylesheets", (t) => {
  const p = pack("vite");
  const rev = commitOf(p);
  const files = steamui(rev);
  if (!files) {
    t.skip(`set BATHYS_STEAMTRACKING to a SteamTracking clone holding ${rev}`);
    return;
  }
  const chunks: UnitText[] = [...files].filter(([f]) => f.endsWith(".js")).map(([file, text]) => ({ id: file, file, text }));
  const compat = compatResults(rev, "vite");
  checkUnits(t, p, chunks, compat, "vite");
  checkCss(p, files, "vite");

  // What the runtime reaches through import(): the chunk's export list.
  const exportsOf = (text: string): Map<string, string> => {
    const out = new Map<string, string>();
    for (const m of text.matchAll(/^export \{([^}]*)\};?$/gm)) {
      for (const part of m[1]!.split(",")) {
        const [local, alias] = part.trim().split(/\s+as\s+/);
        if (local) out.set((alias ?? local).trim(), local.trim());
      }
    }
    return out;
  };
  for (const [id, r] of compat ?? []) {
    if (!Array.isArray(r["exports"])) continue;
    const ex = exportsOf(files.get(String(r["file"]))!);
    for (const name of r["exports"] as string[]) assert.equal(ex.get(name), r["binding"], `vite ${id}: ${r["file"]} exports ${r["binding"]} as ${name}`);
  }
  // React and ReactDOM: compat-ci finds them in module scope (reach "scope"); the runtime reaches
  // them through the CommonJS wrappers the chunk exports.
  if (compat) for (const id of ["core.react", "core.reactDom"]) assert.equal(compat.get(id)?.["reach"], "scope", id);
  const reactChunk = compat ? String(compat.get("core.react")!["file"]) : "domutils.js";
  const rex = exportsOf(files.get(reactChunk) ?? "");
  const locals = new Set(rex.values());
  for (const w of ["require_react", "require_react_dom"]) {
    assert.ok(locals.has(w), `${reactChunk} exports ${w}`);
    assert.match(files.get(reactChunk)!, new RegExp(`\\b${w} = __commonJSMin\\(`), `${w} is a rolldown CommonJS module`);
  }
  // rolldown's __commonJSMin returns `() => (t || (e((t = { exports: {} }).exports, t, t.exports), (e = null)), t.exports)`
  const rt = files.get("rolldown-runtime.js");
  if (rt) {
    const m = /\b(\w+) = \((\w+), (\w+)\) => (\(\) => \([\s\S]*?\.exports\s*\))/.exec(rt);
    assert.ok(m, "the CommonJS helper is in rolldown-runtime.js");
    assert.equal(isCommonJsWrapperSource(m[4]!), true, m[4]);
  }
  // react-dom/client (core.reactDomClient, the game-page slot's root): compat-ci finds its
  // CommonJS module body in module scope; the runtime reaches it through the exported rolldown
  // wrapper whose module sets `t.exports = <body>()` (the one ui.js imports for createRoot).
  const client = compat?.get("core.reactDomClient");
  if (compat) assert.ok(client, "compat-ci resolves core.reactDomClient on the Vite build");
  if (client && client["reach"] === "scope") {
    const file = String(client["file"]);
    const text = files.get(file)!;
    const body = String(client["binding"]).replace(/\$/g, "\\$");
    const w = new RegExp(`\\b([\\w$]+) = [\\w$]+\\(\\([\\w$]+, ([\\w$]+)\\) => \\{[\\s\\S]{0,800}?\\2\\.exports = ${body}\\(\\)`).exec(text);
    assert.ok(w, `${file}: a CommonJS wrapper module returns ${client["binding"]}`);
    assert.ok(new Set(exportsOf(text).values()).has(w[1]!), `${file} exports the react-dom/client wrapper ${w[1]}`);
  }
  // The Quick Access renderers are not exported (module scope only, which page code cannot read):
  // the Vite pack says reach live, so the runtime matches them on the live page (no degraded note).
  if (compat) for (const id of ["qam.browserView", "qam.embedded"]) assert.equal(compat.get(id)?.["reach"], "live", id);
  // Every other Vite lookup compat-ci finds in module scope only is reached through an exported
  // CommonJS wrapper (checked above for React, ReactDOM and react-dom/client).
  if (compat) {
    const scopeOnly = [...compat].filter(([, r]) => r["reach"] === "scope").map(([id]) => id).sort();
    assert.deepEqual(scopeOnly, ["core.react", "core.reactDom", "core.reactDomClient"]);
  }

  // The entry chunk's references.
  const lib = files.get("library.js")!;
  const refs = chunkRefs(lib);
  const statics = [...lib.matchAll(/^(?:import|export)\b[^;"']*?(?:from\s*)?"(\.{1,2}\/[^"]+\.js(?:\?[^"]*)?)";?$/gm)].map((m) => m[1]!);
  assert.ok(statics.length > 3);
  assert.deepEqual([...refs.imports].sort(), [...new Set(statics)].sort());
  const mapDeps = /m\.f = \[([\s\S]*?)\]/.exec(lib)![1]!;
  const deps = [...mapDeps.matchAll(/"([^"]+\.js(?:\?[^"]*)?)"/g)].map((m) => m[1]!);
  assert.ok(deps.length > 10, `${deps.length} lazy chunks in mapDeps`);
  for (const d of deps) assert.ok(refs.others.includes(d), `mapDeps entry ${d}`);
  t.diagnostic(`vite: ${chunks.length} chunk files in SteamTracking; library.js: ${refs.imports.length} static imports, ${deps.length} mapDeps chunks`);
});
