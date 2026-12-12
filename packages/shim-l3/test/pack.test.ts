// SPDX-License-Identifier: GPL-2.0-or-later
// Anchor pack validation (src/pack.ts) is a port of compat-ci's bathys_compat.anchors.validate:
// the shipped packs are valid, and on thousands of mutants of them both validators give the same
// verdict (run through python3 when it and compat-ci are present). A sample of the mutants is
// kept as a corpus in compat-ci (tests/fixtures/l3/pack-mutants.json, with this validator's
// verdicts), which compat-ci's own tests replay; this test checks the corpus still has this
// validator's verdicts, and BATHYS_WRITE_PACK_MUTANTS=1 rewrites it. Also the Vite CSS-module
// class hash against the README's worked examples and compat-ci's xxh.py, `applies` and
// `choosePack`.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { applies, choosePack, order, PackError, validatePack, type Pack } from "../src/pack";
import { cssModuleClass, xxh64 } from "../src/xxh64";

const PKG = join(dirname(fileURLToPath(import.meta.url)), "..");
const COMPAT = join(PKG, "../../tools/compat-ci");
const raw = (era: string): Record<string, unknown> => JSON.parse(readFileSync(join(PKG, `anchors/${era}.json`), "utf8"));
const PACKS = { webpack: raw("webpack"), vite: raw("vite") };

/** Verdicts of compat-ci's validator for each pack (true = valid), or null without python3/compat-ci. */
function pythonVerdicts(packs: unknown[]): (string | true)[] | null {
  if (!existsSync(join(COMPAT, "bathys_compat/anchors.py"))) return null;
  const code = `
import json, sys
sys.path.insert(0, ${JSON.stringify(COMPAT)})
from bathys_compat.anchors import validate, PackError
out = []
for p in json.load(sys.stdin):
    try:
        validate(p)
        out.append(True)
    except PackError as e:
        out.append(str(e) or "error")
    except Exception as e:
        out.append("crash: " + type(e).__name__ + ": " + str(e))
json.dump(out, sys.stdout)
`;
  const r = spawnSync("python3", ["-I", "-c", code], { input: JSON.stringify(packs), encoding: "utf8", maxBuffer: 64 << 20 });
  if (r.error || r.status !== 0) return null;
  return JSON.parse(r.stdout) as (string | true)[];
}

function jsVerdict(p: unknown): string | true {
  try {
    validatePack(p);
    return true;
  } catch (e) {
    if (e instanceof PackError) return e.message;
    return `crash: ${String(e)}`;
  }
}

// A small deterministic PRNG (mulberry32), so a failure names a reproducible mutant.
function rng(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

type Json = null | boolean | number | string | Json[] | { [k: string]: Json };
const LEAVES: Json[] = ["", "x", "ab", 0, 1, -1, 1.5, 2 ** 31, 2 ** 31 + 1, true, false, null, [], {}, "x".repeat(201), "y".repeat(2001), "\ud800", "with space", "Ünïcode", "a.b", "library.app", "../a.module.scss", "a/../b.module.scss", "/x", "x/", "12345", "-x", "_x", "$x", ["a"], ["a", "a"], ["", "b"], { via: "global" }];
/**
 * Python's `$` also matches before a final "\n" and its `\w` is Unicode-aware, so compat-ci
 * accepts some strings the shim refuses (reported as a compat-ci issue). Leaves that only differ
 * there are listed separately; for them the test checks that the shim refuses, not agreement.
 */
const PY_LAX_LEAVES: Json[] = ["abc\n", "fooé", "a1\n"];

function paths(v: Json, at: (string | number)[] = [], out: (string | number)[][] = []): (string | number)[][] {
  out.push(at);
  if (Array.isArray(v)) v.forEach((x, i) => paths(x, [...at, i], out));
  else if (v && typeof v === "object") for (const k of Object.keys(v)) paths(v[k]!, [...at, k], out);
  return out;
}
function getAt(v: Json, p: (string | number)[]): Json {
  let x: Json = v;
  for (const k of p) x = (x as Record<string | number, Json>)[k]!;
  return x;
}

/** One random mutation of `pack` (a deep copy). */
function mutate(pack: Json, r: () => number, lax: boolean): Json {
  const p = structuredClone(pack) as { [k: string]: Json };
  const pick = <T>(xs: T[]): T => xs[Math.floor(r() * xs.length)]!;
  const lookups = p["lookups"] as { [k: string]: Json }[];
  const op = Math.floor(r() * 9);
  const all = paths(p).filter((x) => x.length > 0);
  switch (op) {
    case 0: {
      // drop a key or an array element
      const at = pick(all);
      const parent = getAt(p, at.slice(0, -1));
      const k = at[at.length - 1]!;
      if (Array.isArray(parent)) parent.splice(k as number, 1);
      else delete (parent as Record<string, Json>)[k];
      break;
    }
    case 1: {
      // an unknown key on some object
      const objs = paths(p).filter((x) => {
        const v = getAt(p, x);
        return v && typeof v === "object" && !Array.isArray(v);
      });
      (getAt(p, pick(objs)) as Record<string, Json>)[pick(["extra", "Find", "reach", "notKeys", "in", "types", "$schema", "verified"])] = pick(LEAVES);
      break;
    }
    case 2:
    case 3: {
      // a leaf replaced
      const at = pick(all);
      const parent = getAt(p, at.slice(0, -1)) as Record<string | number, Json>;
      parent[at[at.length - 1]!] = structuredClone(pick(lax ? PY_LAX_LEAVES : LEAVES));
      break;
    }
    case 4: {
      // a duplicate lookup, or one renamed
      const lk = pick(lookups);
      if (r() < 0.5) lookups.push(structuredClone(lk));
      else lk["id"] = pick(["renamed.lookup", "Bad", "a..b", lookups[0]!["id"]!]);
      break;
    }
    case 5: {
      // a lookup taken out of every point (unused), or a point losing a dependency
      const pts = p["points"] as Record<string, { lookups: Json[] }>;
      const id = pick(lookups)["id"];
      for (const pt of Object.values(pts)) if (Array.isArray(pt.lookups)) pt.lookups = pt.lookups.filter((x) => x !== id);
      break;
    }
    case 6: {
      // dependencies: `in` to an unknown, a non-module or a module lookup; domAnchor to a non-component
      const lk = pick(lookups.filter((l) => l["kind"] === "component" || l["kind"] === "export" || l["kind"] === "domAnchor"));
      const f = lk["find"] as Record<string, Json>;
      const target = pick([...lookups.map((l) => l["id"]!), "no.such"]);
      if (lk["kind"] === "domAnchor") f["component"] = target;
      else f["in"] = target;
      break;
    }
    case 7: {
      // a CSS module class with a different name or file (hash no longer matches), or a fixed-up one
      const css = lookups.filter((l) => (l["find"] as Record<string, Json>)["via"] === "cssModule");
      if (!css.length) {
        const lk = pick(lookups);
        lk["kind"] = pick(["cssClass", "module", "component", "export", "route", "domAnchor", "nope"]);
        break;
      }
      const f = pick(css)["find"] as Record<string, Json>;
      if (r() < 0.5) f["name"] = `${f["name"]}X`;
      else {
        f["name"] = "ScrollFade";
        f["file"] = "../shared/js/ui/gamepadui/scrollfade.module.scss";
        f["value"] = r() < 0.5 ? "bYH0yS6vdQ8-" : "bYH0yS6vdQ8";
      }
      break;
    }
    case 8: {
      // appliesTo / verified / version
      const at = p["appliesTo"] as Record<string, Json>;
      const which = Math.floor(r() * 5);
      if (which === 0) at["minClstamp"] = pick(["1", "99999999999", "1000000000000", "x", 5]);
      else if (which === 1) {
        at["minClstamp"] = "200";
        at["maxClstamp"] = pick(["100", "200", "300"]);
      } else if (which === 2) p["verified"] = [{ clstamp: pick(["1", "a"]), commit: pick(["0".repeat(40), "0".repeat(39), "A".repeat(40)]), date: pick(["2026-01-01", ""]) }];
      else if (which === 3) p["version"] = pick([0, 1, 2, 2 ** 31, 2 ** 31 + 1, 1.5, true, "1"]);
      else lookups.splice(0, lookups.length);
      break;
    }
  }
  return p;
}

// ---------------------------------------------------------------- the mutant corpus
const CORPUS = join(COMPAT, "tests/fixtures/l3/pack-mutants.json");
const CORPUS_SCHEMA = "bathysphere.l3-pack-mutants/1";
type Path = (string | number)[];
/** One edit: set (or add) a value at a path, delete a key, or splice an array. */
type Op = { set: Path; value: Json } | { del: Path } | { splice: Path; at: number; remove: number; insert: Json[] };

/** The edits that turn `a` into `b` (small: arrays are spliced, not replaced). */
function diff(a: Json, b: Json, at: Path = [], out: Op[] = []): Op[] {
  const obj = (v: Json): v is { [k: string]: Json } => !!v && typeof v === "object" && !Array.isArray(v);
  if (obj(a) && obj(b)) {
    for (const k of Object.keys(a)) if (!(k in b)) out.push({ del: [...at, k] });
    for (const k of Object.keys(b)) {
      if (!(k in a)) out.push({ set: [...at, k], value: b[k]! });
      else diff(a[k]!, b[k]!, [...at, k], out);
    }
  } else if (Array.isArray(a) && Array.isArray(b)) {
    if (a.length === b.length) a.forEach((x, i) => diff(x, b[i]!, [...at, i], out));
    else {
      let pre = 0;
      while (pre < a.length && pre < b.length && JSON.stringify(a[pre]) === JSON.stringify(b[pre])) pre++;
      let suf = 0;
      while (suf < a.length - pre && suf < b.length - pre && JSON.stringify(a[a.length - 1 - suf]) === JSON.stringify(b[b.length - 1 - suf])) suf++;
      out.push({ splice: at, at: pre, remove: a.length - pre - suf, insert: b.slice(pre, b.length - suf) });
    }
  } else if (JSON.stringify(a) !== JSON.stringify(b)) out.push({ set: at, value: b });
  return out;
}

function patch(base: Json, ops: Op[]): Json {
  let root = structuredClone(base);
  for (const op of ops) {
    const path = "set" in op ? op.set : "del" in op ? op.del : op.splice;
    if ("set" in op && path.length === 0) {
      root = structuredClone(op.value);
      continue;
    }
    const parent = "splice" in op ? path : path.slice(0, -1);
    let x = root as Record<string | number, Json>;
    for (const k of parent) x = x[k] as Record<string | number, Json>;
    if ("splice" in op) (x as unknown as Json[]).splice(op.at, op.remove, ...structuredClone(op.insert));
    else if ("del" in op) delete x[path[path.length - 1]!];
    else x[path[path.length - 1]!] = structuredClone(op.value);
  }
  return root;
}

interface Corpus {
  schema: string;
  note: string;
  bases: Record<string, Json>;
  mutants: { base: string; ops: Op[]; valid: boolean }[];
}

/** The corpus: the first 600 mutants of each pack and every newline/Unicode one, with this validator's verdicts. */
function makeCorpus(mutants: Json[], lax: Json[], eras: string[], perEra: number, laxPerEra: number): Corpus {
  const out: Corpus = {
    schema: CORPUS_SCHEMA,
    note: "Mutants of the shipped anchor packs with packages/shim-l3's verdicts (valid or not). Written by packages/shim-l3/test/pack.test.ts with BATHYS_WRITE_PACK_MUTANTS=1; replayed by tests/test_l3_anchors.py.",
    bases: Object.fromEntries(eras.map((e) => [e, PACKS[e as keyof typeof PACKS] as Json])),
    mutants: [],
  };
  eras.forEach((era, i) => {
    const base = PACKS[era as keyof typeof PACKS] as Json;
    const pick = [...mutants.slice(i * perEra, i * perEra + 600), ...lax.slice(i * laxPerEra, (i + 1) * laxPerEra)];
    for (const m of pick) out.mutants.push({ base: era, ops: diff(base, m), valid: jsVerdict(m) === true });
  });
  return out;
}

test("the shipped packs are valid, in dependency order, and agree with compat-ci", () => {
  for (const [era, p] of Object.entries(PACKS)) {
    const v = validatePack(structuredClone(p));
    assert.equal(v.appliesTo.bundler, era);
    const seen = new Set<string>();
    for (const lk of order(v.lookups)) {
      if (lk.kind === "domAnchor") assert.ok(seen.has(lk.find.component), `${lk.id} after its component`);
      seen.add(lk.id);
    }
  }
  const py = pythonVerdicts(Object.values(PACKS));
  if (py) assert.deepEqual(py, [true, true]);
});

test("only a `classes.<map>` lookup leaves out a class map's `key` (the elements point's whole maps); a `key` outside `keys` is refused, in both validators", () => {
  const ok = structuredClone(PACKS.webpack) as { lookups: unknown[]; points: Record<string, unknown> };
  const e = (JSON.parse(readFileSync(join(PKG, "test/elements-point.json"), "utf8")) as Record<string, { point: unknown; lookups: unknown[] }>)["webpack"]!;
  ok.lookups.push(...e.lookups);
  ok.points["elements"] = e.point;
  const nokey = structuredClone(PACKS.webpack) as { lookups: Record<string, unknown>[] };
  delete (nokey.lookups.find((l) => l["id"] === "gamePage.containerClass")!["find"] as Record<string, unknown>)["key"];
  const bad = structuredClone(PACKS.webpack) as { lookups: Record<string, unknown>[] };
  ((bad.lookups.find((l) => l["id"] === "gamePage.containerClass")!["find"]) as Record<string, unknown>)["key"] = "NotAKey";
  assert.equal(jsVerdict(ok), true);
  assert.match(String(jsVerdict(nokey)), /gamePage\.containerClass.*find: missing field key/);
  assert.match(String(jsVerdict(bad)), /find\.key: must be one of find\.keys/);
  const py = pythonVerdicts([ok, nokey, bad]);
  if (py) assert.deepEqual([py[0], typeof py[1], typeof py[2]], [true, "string", "string"]);
});

test("differential: thousands of pack mutants get the same verdict from the shim and compat-ci", (t) => {
  const mutants: Json[] = [];
  const lax: Json[] = [];
  for (const [i, p] of Object.values(PACKS).entries()) {
    const r = rng(0xb47 + i);
    for (let n = 0; n < 2500; n++) mutants.push(mutate(p as Json, r, false));
    for (let n = 0; n < 200; n++) lax.push(mutate(p as Json, r, true));
  }
  const js = mutants.map(jsVerdict);
  assert.ok(!js.some((v) => typeof v === "string" && v.startsWith("crash")), "validatePack never throws anything but PackError");
  const valid = js.filter((v) => v === true).length;
  assert.ok(valid > 100 && valid < mutants.length - 1000, `a useful mix of valid (${valid}) and invalid mutants`);
  const py = pythonVerdicts(mutants);
  if (!py) {
    t.skip("python3 or tools/compat-ci not available");
    return;
  }
  const differ = mutants.map((m, i) => ({ i, js: js[i], py: py[i], m })).filter((x) => (x.js === true) !== (x.py === true));
  assert.equal(differ.length, 0, `verdicts differ:\n${differ.slice(0, 3).map((d) => `#${d.i} js=${JSON.stringify(d.js)} py=${JSON.stringify(d.py)}`).join("\n")}`);
  // compat-ci refuses a malformed pack with PackError, never by crashing
  const crashes = py.filter((v): v is string => typeof v === "string" && v.startsWith("crash"));
  assert.deepEqual(crashes.slice(0, 3), [], "compat-ci raises nothing but PackError");
  // newline and non-ASCII leaves: compat-ci matches whole strings in ASCII, as the shim does
  const jsLax = lax.map(jsVerdict);
  const pyLax = pythonVerdicts(lax)!;
  const laxDiffer = jsLax.map((v, i) => ({ i, js: v, py: pyLax[i] })).filter((x) => (x.js === true) !== (x.py === true));
  assert.equal(laxDiffer.length, 0, `newline/Unicode verdicts differ:\n${laxDiffer.slice(0, 3).map((d) => `#${d.i} js=${JSON.stringify(d.js)} py=${JSON.stringify(d.py)}`).join("\n")}`);
  assert.ok(pyLax.every((v) => !(typeof v === "string" && v.startsWith("crash"))));
  t.diagnostic(`${mutants.length + lax.length} mutants, ${valid} valid, all verdicts agree`);
});

test("compat-ci's mutant corpus has this validator's verdicts (BATHYS_WRITE_PACK_MUTANTS=1 rewrites it)", (t) => {
  const mutants: Json[] = [];
  const lax: Json[] = [];
  const eras = Object.keys(PACKS);
  for (const [i, p] of Object.values(PACKS).entries()) {
    const r = rng(0xb47 + i);
    for (let n = 0; n < 2500; n++) mutants.push(mutate(p as Json, r, false));
    for (let n = 0; n < 200; n++) lax.push(mutate(p as Json, r, true));
  }
  // the edits reproduce every mutant exactly
  for (const [i, era] of eras.entries()) {
    const base = PACKS[era as keyof typeof PACKS] as Json;
    for (const m of [...mutants.slice(i * 2500, i * 2500 + 200), ...lax.slice(i * 200, i * 200 + 50)]) {
      assert.deepEqual(patch(base, diff(base, m)), m);
    }
  }
  if (process.env["BATHYS_WRITE_PACK_MUTANTS"] === "1") {
    // one mutant per line, so a regenerated corpus diffs readably
    const c = makeCorpus(mutants, lax, eras, 2500, 200);
    const head = JSON.stringify({ schema: c.schema, note: c.note, bases: c.bases }, null, 1).replace(/\n}$/, "");
    writeFileSync(CORPUS, `${head},\n "mutants": [\n${c.mutants.map((m) => "  " + JSON.stringify(m)).join(",\n")}\n ]\n}\n`);
    t.diagnostic(`wrote ${CORPUS}`);
  }
  if (!existsSync(CORPUS)) {
    t.skip("tools/compat-ci not available");
    return;
  }
  const corpus = JSON.parse(readFileSync(CORPUS, "utf8")) as Corpus;
  assert.equal(corpus.schema, CORPUS_SCHEMA);
  assert.ok(corpus.mutants.length >= 1000, "a corpus of some size");
  const stale = corpus.mutants.map((m, i) => ({ i, m })).filter(({ m }) => (jsVerdict(patch(corpus.bases[m.base]!, m.ops)) === true) !== m.valid);
  assert.equal(stale.length, 0, `the corpus has other verdicts than this validator for ${stale.length} mutants (first #${stale[0]?.i}); if the change is intended, rewrite it with BATHYS_WRITE_PACK_MUTANTS=1`);
  const valid = corpus.mutants.filter((m) => m.valid).length;
  assert.ok(valid > 50 && valid < corpus.mutants.length - 200, `a useful mix of valid (${valid}) and invalid mutants`);
});

test("CSS module class names: the README's worked examples and compat-ci's xxh.py", () => {
  assert.equal(cssModuleClass("../shared/js/ui/gamepadui/scrollfade.module.scss", "ScrollFade"), "bYH0yS6vdQ8-");
  // the pack's own values
  for (const lk of (PACKS.vite["lookups"] as { find: Record<string, string> }[]).filter((l) => l.find["via"] === "cssModule")) {
    assert.equal(cssModuleClass(lk.find["file"]!, lk.find["name"]!), lk.find["value"]);
  }
  // xxh64 reference vectors (xxHash's sanity values for seed 0)
  assert.equal(xxh64(new Uint8Array()), 0xef46db3751d8e999n);
  assert.equal(xxh64(new TextEncoder().encode("a")), 0xd24ec4f1a98c6e5bn);
  assert.equal(xxh64(new TextEncoder().encode("abc")), 0x44bc2cf5ad770999n);
  // and against compat-ci on lengths around every xxh64 stage boundary (1..4, 4..8, 8..32, >32), non-ASCII included
  const inputs: [string, string][] = [];
  for (let n = 0; n < 80; n++) inputs.push([`src/js/${"d/".repeat(n % 7)}f${n}.module.scss`, `N${"é".repeat(n % 5)}${"x".repeat(n)}`]);
  if (!existsSync(join(COMPAT, "bathys_compat/xxh.py"))) return;
  const code = `
import json, sys
sys.path.insert(0, ${JSON.stringify(COMPAT)})
from bathys_compat.xxh import css_module_class
json.dump([css_module_class(f, n) for f, n in json.load(sys.stdin)], sys.stdout)
`;
  const r = spawnSync("python3", ["-I", "-c", code], { input: JSON.stringify(inputs), encoding: "utf8" });
  if (r.status !== 0) return;
  assert.deepEqual(inputs.map(([f, n]) => cssModuleClass(f, n)), JSON.parse(r.stdout));
});

test("applies: bundler and CLSTAMP range", () => {
  const p = validatePack({ ...structuredClone(PACKS.webpack), appliesTo: { bundler: "webpack", minClstamp: "100", maxClstamp: "200" } }) as Pack;
  assert.equal(applies(p, "webpack", "150").ok, true);
  assert.equal(applies(p, "webpack", "100").ok, true);
  assert.equal(applies(p, "webpack", "200").ok, true);
  assert.match(applies(p, "webpack", "99").why, /below/);
  assert.match(applies(p, "webpack", "201").why, /above/);
  assert.match(applies(p, "vite", "150").why, /for webpack builds/);
  assert.match(applies(p, "webpack", null).why, /unknown/);
  assert.match(applies(p, "webpack", "15x").why, /unknown/);
  // twelve digits (the CLSTAMP limit) compare exactly, leading zeros included
  const big = validatePack({ ...structuredClone(PACKS.webpack), appliesTo: { bundler: "webpack", minClstamp: "999999999998" } }) as Pack;
  assert.equal(applies(big, "webpack", "999999999997").ok, false);
  assert.equal(applies(big, "webpack", "999999999999").ok, true);
  assert.equal(applies(big, "webpack", "0999999999999").ok, false, "13 digits are no CLSTAMP");
  assert.equal(applies(validatePack(structuredClone(PACKS.webpack)), "webpack", null).ok, true);
});

test("choosePack: valid, applying, highest version of one id; never two ids", () => {
  const w = structuredClone(PACKS.webpack);
  const v = structuredClone(PACKS.vite);
  const w2 = { ...structuredClone(PACKS.webpack), version: 99 };
  let r = choosePack([w, v], "webpack", "1");
  assert.ok("pack" in r && r.pack.id === "steamui-webpack" && r.index === 0);
  r = choosePack([w, w2, v], "webpack", "1");
  assert.ok("pack" in r && r.pack.version === 99 && r.index === 1);
  // a tie keeps the first; a refused pack (a field the schema does not have) never counts, so
  // the index names the pack in use (hostd's health reports it)
  r = choosePack([v, w2, { ...w2 }], "webpack", "1");
  assert.ok("pack" in r && r.index === 1);
  r = choosePack([{ ...structuredClone(PACKS.webpack), version: 100, notAPackField: true }, w2], "webpack", "1");
  assert.ok("pack" in r && r.pack.version === 99 && r.index === 1);
  r = choosePack([w, v], "vite", null);
  assert.ok("pack" in r && r.pack.id === "steamui-vite");
  r = choosePack([w, { ...structuredClone(PACKS.webpack), id: "other" }], "webpack", null);
  assert.ok("error" in r && /more than one pack applies \(other, steamui-webpack\)/.test(r.error));
  r = choosePack([{ ...w, schema: "nope" }], "webpack", null);
  assert.ok("error" in r && /no pack applies \(pack\[0\]\.schema/.test(r.error));
  r = choosePack([v], "webpack", null);
  assert.ok("error" in r && /steamui-vite: pack is for vite builds/.test(r.error));
  r = choosePack([], "webpack", null);
  assert.deepEqual(r, { error: "no data pack" });
  // a hostile candidate list: getters that throw, huge lists
  const evil = Object.defineProperty({}, "schema", { get() { throw new Error("boom"); }, enumerable: true });
  r = choosePack([evil, ...Array(100).fill(w)], "webpack", null);
  assert.ok("pack" in r);
});
