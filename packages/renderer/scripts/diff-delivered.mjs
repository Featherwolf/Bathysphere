// SPDX-License-Identifier: MIT
// Differential check of the renderer's gate (src/gate.ts) against bathys_proto::ui::validate_delivered.
// Usage: node scripts/diff-delivered.mjs <checker> [count]
// <checker> is a binary that reads delivered trees as JSON lines on stdin and prints `ok` or
// `<code> <pointer>` per line; with bathys-proto as a path dependency its main() is:
//
//   for line in std::io::stdin().lock().lines() {
//       let v: serde_json::Value = serde_json::from_str(&line.unwrap()).unwrap();
//       match bathys_proto::ui::validate_delivered(&v, false) {
//           Ok(_) => println!("ok"),
//           Err(e) => println!("{} {}", e.kind.code(), e.pointer),
//       }
//   }
//
// Mutants of the delivered fixtures (schemas/fixtures/ui-trees/delivered) come from a seeded generator
// (SEED=<n> to vary it), so runs are reproducible. Exit status 1 on any verdict disagreement.
import { spawnSync } from "node:child_process";
import { readdirSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { build } from "esbuild";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const [checker, countArg] = process.argv.slice(2);
if (!checker) {
  console.error("usage: node scripts/diff-delivered.mjs <checker> [count]");
  process.exit(2);
}
const COUNT = Number(countArg ?? 20000);
const tmp = join(root, ".test-out", "gate-bundle.mjs");
await build({ entryPoints: [join(root, "src/gate.ts")], outfile: tmp, bundle: true, format: "esm", platform: "node", target: "node22", logLevel: "warning" });
const { checkDeliveredTree } = await import(pathToFileURL(tmp).href);

let seed = Number(process.env.SEED ?? 0x9e3779b9) >>> 0;
const rnd = () => ((seed = (seed * 1664525 + 1013904223) >>> 0) / 2 ** 32);
const pick = (a) => a[Math.floor(rnd() * a.length)];
const dir = join(root, "../../schemas/fixtures/ui-trees/delivered");
const bases = readdirSync(dir).filter((f) => f.endsWith(".json")).map((f) => JSON.parse(readFileSync(join(dir, f), "utf8")));
const TYPES = ["panel", "section", "row", "column", "text", "image", "divider", "spacer", "progress", "badge", "button", "toggle", "slider", "select", "textField", "list", "listItem", "tabs", "code", "callout", "instructions", "setting", "video", "richText", "mediaGallery", "card", "chips", "skeleton", "tags", "field"];
const VALUES = [null, 0, 1, -1, 2.5, 4097, true, false, "", "x", "h:1", "h:01", "neutral", "start", "toggle", "slider", "select", "text", [], {}, ["a"], [{ value: "x", label: "X" }], { title: "t", body: "b" }, "x".repeat(4100), "x".repeat(4300), "data:image/png;base64,AAAA", `data-sha256:${"a".repeat(64)}`, `data-sha256:${"A".repeat(64)}`, "https://cdn.example.com/a.png", "https://cdn.example.com:8443/a.png", "asset:a.png", "asset:../a.png", { v: 1, blocks: [] }, { v: 2, blocks: [] }];
const PROPS = ["key", "text", "label", "value", "onClick", "onChange", "src", "alt", "doc", "chunk", "clamp", "date", "number", "html", "children", "tone", "variant", "items", "options", "details", "actions", "focusStop", "secret", "poster", "sources", "dash", "size", "width", "aspect", "control", "homeOnly", "min", "max", "step", "zzz"];

function nodes(t, out = []) {
  if (t && typeof t === "object" && !Array.isArray(t)) {
    out.push(t);
    if (Array.isArray(t.children)) for (const c of t.children) nodes(c, out);
  }
  return out;
}

function mutate(tree) {
  const t = structuredClone(tree);
  const ns = nodes(t);
  const n = pick(ns);
  switch (Math.floor(rnd() * 9)) {
    case 0: {
      const keys = Object.keys(n).filter((k) => k !== "children");
      if (keys.length) delete n[pick(keys)];
      break;
    }
    case 1:
      n[pick(PROPS)] = structuredClone(pick(VALUES));
      break;
    case 2:
      n.type = pick(TYPES);
      break;
    case 3:
      if (Array.isArray(n.children)) n.children.push({ type: pick(TYPES), ...(rnd() < 0.5 ? { key: "k1" } : {}) });
      else n.children = [{ type: "text", text: "child" }];
      break;
    case 4: {
      const other = pick(ns);
      if (other !== n && typeof other.key === "string") n.key = other.key;
      else n.key = "dup";
      break;
    }
    case 5:
      if (n.type === "richText" && n.doc && Array.isArray(n.doc.blocks)) n.doc.blocks.push(pick([{ t: "p", inl: [{ t: "text", s: "x", b: false }] }, { t: "zz" }, { t: "h", level: 4, inl: [] }, { t: "img", src: "http://x.example.com/a.png", alt: "" }, { t: "p", inl: [{ t: "a", href: "https://a.example.com/", inl: [{ t: "a", href: "https://b.example.com/", inl: [] }] }] }]));
      else n.type = "richText";
      break;
    case 6:
      if (n.type === "image" || n.type === "video") n[n.type === "image" ? "src" : "poster"] = pick(VALUES.filter((v) => typeof v === "string"));
      else if (n.type === "mediaGallery" && Array.isArray(n.items) && n.items[0]) n.items[0].thumb = pick(VALUES.filter((v) => typeof v === "string"));
      else n.text = "x".repeat(4096 + Math.floor(rnd() * 300));
      break;
    case 7:
      if (n.type === "text") Object.assign(n, rnd() < 0.5 ? { date: 1 } : { number: 2 });
      else n[pick(PROPS)] = pick(VALUES);
      break;
    default:
      t.children = Array.isArray(t.children) ? [...t.children, { type: "card", onClick: "h:3", children: [{ type: "button", label: "x", onClick: "h:4" }] }] : t.children;
  }
  return t;
}

const trees = [];
for (let i = 0; i < COUNT; i++) {
  let t = pick(bases);
  const depth = 1 + Math.floor(rnd() * 3);
  for (let d = 0; d < depth; d++) t = mutate(t);
  trees.push(t);
}
const res = spawnSync(checker, ["--jsonl"], { input: trees.map((t) => JSON.stringify(t)).join("\n") + "\n", maxBuffer: 1 << 30 });
if (res.status !== 0) throw new Error(`checker failed: ${res.stderr}`);
const rust = res.stdout.toString().trim().split("\n");
let both = 0, okAgree = 0, verdictDiff = 0, codeDiff = 0, pointerDiff = 0;
const samples = [];
trees.forEach((t, i) => {
  const r = rust[i];
  const g = checkDeliveredTree(t);
  if (r === "ok" && !g) return okAgree++;
  if (r === "ok" || !g) {
    verdictDiff++;
    if (samples.length < 12) samples.push({ i, rust: r, gate: g ? `${g.code} ${g.pointer}` : "ok" });
    return;
  }
  both++;
  const [code, pointer = ""] = r.split(" ");
  if (code !== g.code) {
    codeDiff++;
    if (process.env.SHOW_CODES && samples.length < 25) samples.push({ i, rust: r, gate: `${g.code} ${g.pointer}` });
  }
  else if (pointer !== g.pointer) pointerDiff++;
});
console.log(JSON.stringify({ trees: COUNT, bothValid: okAgree, bothInvalid: both, verdictDisagree: verdictDiff, sameVerdictOtherCode: codeDiff, sameCodeOtherPointer: pointerDiff }, null, 1));
for (const s of samples) console.log(JSON.stringify(s));
process.exit(verdictDiff === 0 ? 0 : 1);
