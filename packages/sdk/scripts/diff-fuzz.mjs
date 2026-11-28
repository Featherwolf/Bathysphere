// SPDX-License-Identifier: MIT
// Differential fuzzing of the SDK's validateWireTree against bathys-proto's validate_tree.
//
// This script mutates the shared UI-tree fixtures (schemas/fixtures/ui-trees/: valid, invalid and
// sdk-generated) with a seeded PRNG, runs every mutant through the built SDK's validateWireTree
// (dist/), and writes one JSON line per mutant:
//
//   {"i": <n>, "base": "<fixture>", "ctx"?: {"instructions": {<id>: <steps>}, "settings": [..]},
//    "tree": <the mutant, exactly as JSON.stringify sends it>,
//    "sdk": {"ok": true} | {"code": "<UiErrorKind code>", "pointer": "<JSON Pointer>"} | {"crash": "<error>"}}
//
// crates/bathys-proto/tests/sdk_diff.rs reads such a file and checks that validate_tree (or
// validate_tree_with, when the line has a ctx) gives the same verdict: accepted, or rejected with
// the same code at the same pointer.
//
//   node scripts/diff-fuzz.mjs --count 20000 --seed 7 --out /tmp/diff.jsonl
//   BATHYS_SDK_DIFF_CORPUS=/tmp/diff.jsonl cargo test -p bathys-proto --test sdk_diff
//
// The committed regression corpus (schemas/fixtures/ui-trees/diff-corpus.jsonl) is this script's
// output for a fixed seed and count over the small fixtures, plus the hand-written REGRESSIONS
// below (every disagreement the fuzzer found). The Rust test always checks it; the SDK's test
// suite checks that it is up to date (`--corpus --check`), so a change on either side that breaks
// agreement fails one of the two suites.
//
//   node scripts/diff-fuzz.mjs --corpus           rewrite the committed corpus
//   node scripts/diff-fuzz.mjs --corpus --check   exit 1 if it is stale
import { existsSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, relative } from "node:path";
import { fileURLToPath } from "node:url";
import { TreeError, validateWireTree } from "../dist/index.js";

const sdkRoot = join(dirname(fileURLToPath(import.meta.url)), "..");
const repo = join(sdkRoot, "..", "..");
const treesDir = join(repo, "schemas", "fixtures", "ui-trees");
const corpusPath = join(treesDir, "diff-corpus.jsonl");

const CORPUS_SEED = 20261128;
const CORPUS_COUNT = 1000;
/** Bases above this size are left out of the committed corpus (it stays small). */
const CORPUS_MAX_BASE_BYTES = 6 * 1024;
/** Regression and boundary cases above this size run only in long runs (`--out`). */
const CORPUS_MAX_FIXED_BYTES = 32 * 1024;

// ---------------------------------------------------------------------------------------------
// PRNG (sfc32, seeded through splitmix32)
// ---------------------------------------------------------------------------------------------

function makeRng(seed) {
  let s = seed >>> 0;
  const split = () => {
    s = (s + 0x9e3779b9) >>> 0;
    let z = s;
    z = Math.imul(z ^ (z >>> 16), 0x85ebca6b) >>> 0;
    z = Math.imul(z ^ (z >>> 13), 0xc2b2ae35) >>> 0;
    return (z ^ (z >>> 16)) >>> 0;
  };
  let a = split();
  let b = split();
  let c = split();
  let d = split();
  const next = () => {
    const t = (((a + b) >>> 0) + d) >>> 0;
    d = (d + 1) >>> 0;
    a = b ^ (b >>> 9);
    b = (c + (c << 3)) >>> 0;
    c = ((c << 21) | (c >>> 11)) >>> 0;
    c = (c + t) >>> 0;
    return t >>> 0;
  };
  for (let i = 0; i < 12; i++) next();
  const below = (n) => (n <= 1 ? 0 : next() % n);
  return {
    next,
    below,
    chance: (percent) => next() % 100 < percent,
    pick: (items) => items[below(items.length)],
  };
}

// ---------------------------------------------------------------------------------------------
// Value dictionaries: on and next to every §6 rule boundary
// ---------------------------------------------------------------------------------------------

const rep = (s, n) => s.repeat(n);

const TEXT_POOL = ["a", "Z", "0", "9", "-", "_", ".", "/", "\\", ":", " ", "\n", "\t", "\u0000", "\u001f", "\u007f", "\u0085", "\u009f",
  "é", "€", "😀", " ", "​", "­", "﻿", "\u{e0001}", "\u{110bd}", "*", "@", "?", "#", "%", '"', "~", "{", "}", "{}", "<", "&"];

function randomText(rng) {
  const n = rng.below(10);
  let s = "";
  for (let i = 0; i < n; i++) s += rng.pick(TEXT_POOL);
  return s;
}

const LENGTHS = [0, 1, 2, 31, 32, 33, 63, 64, 65, 79, 80, 81, 199, 200, 201, 4095, 4096, 4097];

function sizedString(rng) {
  switch (rng.below(5)) {
    case 0:
      return rep("a", rng.pick(LENGTHS));
    case 1:
      // 2-byte characters: chars vs bytes.
      return rep("é", rng.pick([1, 16, 32, 33, 40, 41, 64, 65, 80, 81, 100, 101, 200, 201, 2047, 2048, 2049]));
    case 2:
      // Astral characters: 2 UTF-16 units, 4 bytes, 1 char.
      return rep("😀", rng.pick([1, 16, 17, 32, 33, 40, 41, 64, 65, 80, 81, 200, 201, 1023, 1024, 1025]));
    case 3:
      return rep("€", rng.pick([1, 32, 33, 1365, 1366, 1367]));
    default:
      return `${rep("a", rng.pick([4093, 4094, 4095]))}${rng.pick(["é", "€", "😀"])}`;
  }
}

const HANDLERS = ["h:0", "h:1", "h:7", "h:42", "h:01", "h:00", "h:", "h:-1", "h:+1", "h:1.5", "h:1e3", "h: 1", "h:1 ", "H:1", "h:١",
  "h:9007199254740991", "h:9007199254740992", "h:9999999999999999", "h:10000000000000000", "h:99999999999999999", "h:0x10", "x:1"];

const HOSTS = ["cdn.akamai.steamstatic.com", "example.com", "a.b", "EXAMPLE.com", "exa_mple.com", "-a.com", "a-.com", "1.2.3.4", "a.123",
  "localhost", "a.localhost", "x.local", "x.internal", "x.lan", "x.localdomain", "x.home.arpa", "home.arpa", "com", "a..b", "a.b.",
  "[::1]", "*.example.com", "é.com", "xn--e1afmkfd.xn--p1ai", `${rep("a", 63)}.com`, `${rep("a", 64)}.com`,
  `${rep(`${rep("a", 62)}.`, 4)}com`];

function url(rng) {
  const host = rng.pick(HOSTS);
  const pre = rng.pick(["https://", "https://", "https://", "http://", "HTTPS://", "https:/", "ftp://", "https://user@", "https://u:p@", ""]);
  const port = rng.pick(["", "", "", ":443", ":8443", ":", ":99999", ":0", ":44a"]);
  const tail = rng.pick(["", "/", "/a.png", "/a.png?x=1", "/a#f", "?q", "#f", "/a b", "/a\\b", "/é", "/a\u0000", "/%20", "/" + rep("p", 2030),
    "/" + rep("p", 2040), "/\u007f"]);
  return `${pre}${host}${port}${tail}`;
}

const ASSETS = ["asset:assets/a.png", "asset:a.webp", "asset:assets/a.jpg", "asset:assets/a.jpeg", "asset:assets/a.PNG", "asset:assets/a.gif",
  "asset:assets/a", "asset:../a.png", "asset:/a.png", "asset:", "asset:.a.png", "asset:assets/.a.png", "asset:assets//a.png",
  "asset:assets/./a.png", "asset:a b.png", "asset:é.png", "asset:-a.png", "asset:_a.png", "asset:a..png", "asset:a.png.",
  `asset:${rep("a", 252)}.png`, `asset:${rep("a", 253)}.png`, `asset:${rep("a/", 126)}a.png`];

function dataUrl(rng) {
  const mime = rng.pick(["png", "jpeg", "webp", "gif", "svg+xml", "PNG", "jpg"]);
  const payload = rng.pick(["iVBORw0KGgo=", "AAAA", "AA==", "A===", "AAA", "", "AA=A", "AA AA", "A-_A", "====", rep("A", 64)]);
  const sep = rng.pick([";base64,", ";base64,", ";base64,", ",", ";BASE64,", ";charset=utf-8;base64,"]);
  return `data:image/${mime}${sep}${payload}`;
}

function bigDataUrl(rng) {
  const prefix = "data:image/png;base64,";
  const max = 256 * 1024;
  const quads = Math.floor((max - prefix.length) / 4) + rng.pick([-1, 0, 1]);
  return `${prefix}${rep("A", quads * 4)}`;
}

function imageSrc(rng) {
  switch (rng.below(9)) {
    case 0:
    case 1:
      return rng.pick(ASSETS);
    case 2:
    case 3:
      return dataUrl(rng);
    case 4:
    case 5:
      return url(rng);
    case 6:
      return rng.pick([`data-sha256:${rep("a", 64)}`, `data-sha256:${rep("A", 64)}`, `data-sha256:${rep("0", 63)}`, "data:", "data:image/", ""]);
    case 7:
      return rng.chance(10) ? bigDataUrl(rng) : rng.pick(ASSETS);
    default:
      return randomText(rng);
  }
}

const NUMBERS = [0, -0, 1, -1, 2, 3, 4, 5, 0.5, -0.5, 1.5, 0.25, 0.999999, 1.000001, 11, 12, 13, 19, 20, 21, 31, 32, 33, 49, 50, 51, 63, 64, 65,
  79, 80, 81, 999, 1000, 1001, 1100, 1999, 2000, 2001, 4095, 4096, 4097, 59999, 60000, 60001, 253402300799, 253402300800, -253402300799,
  1e21, 1e-7, 1e-6, 2 ** 31, 2 ** 32, 2 ** 53 - 1, 2 ** 53, 2 ** 53 + 2, 2 ** 64, 1.8446744073709552e19, 2e19, 1e300, -1e300, 5e-324,
  Number.MAX_VALUE, 0.1, 0.30000000000000004, 1e-300, 4096.5, 0.0001];

function number(rng) {
  return rng.pick(NUMBERS);
}

const ENUM_VALUES = ["start", "center", "end", "Start", "centre", "body", "caption", "heading", "mono", "muted", "neutral", "good", "warn", "bad",
  "Bad", "primary", "secondary", "danger", "short", "medium", "long", "contain", "cover", "fill", "thumb", "inline", "hero", "muted", "off",
  "on", "html", "bbcode", "markdown", "md", "lines", "hero", "strip", "bars", "image", "video", "", " neutral"];

const ICON_VALUES = ["add", "check", "deck-unknown", "thumbs-up", "Add", "addd", "", "asset:assets/i.png", "asset:i.webp", "asset:i.gif", "asset:../i.png",
  "asset:", "https://example.com/i.png", "star ", "external-link", "eye-off"];

function labelled(rng, idKey, idValue) {
  const it = {};
  if (rng.chance(95)) it[idKey] = idValue;
  if (rng.chance(95)) it.label = rng.chance(80) ? rng.pick(["A", "B", "Label", ""]) : anyValue(rng);
  if (rng.chance(5)) it[rng.pick(["extra", "id", "value", "key"])] = anyValue(rng);
  return it;
}

function list(rng, n, make) {
  const out = [];
  for (let i = 0; i < n; i++) out.push(make(i));
  return out;
}

const COUNT_CHOICES = [0, 1, 2, 3, 8, 9, 12, 13, 32, 33, 64, 65];

function optionList(rng, idKey, numeric) {
  const n = rng.pick(COUNT_CHOICES);
  return list(rng, n, (i) => labelled(rng, idKey, numeric ? rng.pick([i, 0, 5, 10, -1, 100, 1.5]) : rng.chance(90) ? `v${i}` : rng.pick(["v0", 1, null, ""])));
}

function details(rng) {
  if (rng.chance(10)) return anyValue(rng);
  const d = {};
  if (rng.chance(92)) d.title = rng.chance(70) ? "Details" : rng.pick(["", rep("a", 80), rep("a", 81), rep("😀", 80), rep("😀", 81), 5]);
  if (rng.chance(92)) d.body = rng.chance(70) ? "Body" : rng.pick(["", rep("a", 4096), rep("a", 4097), rep("é", 2049), null]);
  if (rng.chance(30)) d.lines = rng.chance(70) ? ["a", "b"] : rng.pick([[], [""], list(rng, 32, () => "l"), list(rng, 33, () => "l"), [rep("a", 200)], [rep("a", 201)], [1], "x"]);
  if (rng.chance(5)) d[rng.pick(["ok", "extra", "Title"])] = "x";
  return d;
}

function action(rng) {
  if (rng.chance(10)) return anyValue(rng);
  const a = {};
  if (rng.chance(92)) a.label = rng.chance(70) ? "Act" : rng.pick(["", rep("a", 32), rep("a", 33), rep("😀", 32), rep("😀", 33), 3]);
  if (rng.chance(92)) a.handler = rng.pick(HANDLERS);
  if (rng.chance(5)) a[rng.pick(["onClick", "extra"])] = "h:1";
  return a;
}

function actions(rng) {
  if (rng.chance(10)) return anyValue(rng);
  const o = {};
  if (rng.chance(70)) o.secondary = action(rng);
  if (rng.chance(50)) o.options = action(rng);
  if (rng.chance(5)) o[rng.pick(["tertiary", "Secondary", ""])] = action(rng);
  return o;
}

function videoSources(rng) {
  if (rng.chance(10)) return anyValue(rng);
  const n = rng.pick([0, 1, 1, 2, 8, 9]);
  return list(rng, n, () => {
    const s = {};
    if (rng.chance(95)) s.url = rng.chance(60) ? "https://video.akamai.steamstatic.com/v.mp4" : url(rng);
    if (rng.chance(40)) s.type = rng.pick(["video/mp4", "", rep("t", 128), rep("t", 129), 5]);
    if (rng.chance(4)) s.src = "x";
    return s;
  });
}

function galleryItems(rng) {
  if (rng.chance(8)) return anyValue(rng);
  const n = rng.pick([0, 1, 1, 2, 3, 64, 65]);
  return list(rng, n, (i) => {
    const kind = rng.chance(90) ? rng.pick(["image", "video"]) : rng.pick(["audio", "", 1]);
    const it = { kind };
    if (rng.chance(95)) it.key = rng.chance(90) ? `g${i}` : rng.pick(["g0", "", 7]);
    if (rng.chance(95)) it.thumb = rng.chance(70) ? "https://cdn.akamai.steamstatic.com/t.jpg" : imageSrc(rng);
    if (kind === "image" || rng.chance(10)) {
      if (rng.chance(95)) it.full = rng.chance(70) ? "https://cdn.akamai.steamstatic.com/f.jpg" : imageSrc(rng);
    }
    if (kind === "video" || rng.chance(10)) {
      if (rng.chance(95)) it.poster = rng.chance(70) ? "asset:assets/p.png" : imageSrc(rng);
      if (rng.chance(95)) it.sources = videoSources(rng);
      if (rng.chance(30)) it.dash = rng.chance(60) ? "https://video.akamai.steamstatic.com/m.mpd" : url(rng);
    }
    if (rng.chance(30)) it.title = rng.chance(80) ? "Title" : sizedString(rng);
    if (rng.chance(4)) it[rng.pick(["src", "extra"])] = "x";
    return it;
  });
}

function tagItems(rng) {
  if (rng.chance(10)) return anyValue(rng);
  const n = rng.pick([0, 1, 3, 64, 65]);
  return list(rng, n, () => (rng.chance(85) ? "tag" : rng.pick(["", rep("a", 64), rep("a", 65), rep("😀", 64), rep("😀", 65), 1, null])));
}

function steps(rng) {
  if (rng.chance(10)) return anyValue(rng);
  const n = rng.pick([0, 1, 2, 3, 12, 13]);
  return list(rng, n, (i) => (rng.chance(80) ? i : rng.pick([0, 1, 2, 3, 11, 12, -1, 1.5, 2.0, "1", null])));
}

/** Any JSON value, biased toward boundaries. */
function anyValue(rng) {
  switch (rng.below(16)) {
    case 0:
      return null;
    case 1:
      return rng.chance(50);
    case 2:
    case 3:
      return number(rng);
    case 4:
      return sizedString(rng);
    case 5:
      return randomText(rng);
    case 6:
      return rng.pick(HANDLERS);
    case 7:
      return imageSrc(rng);
    case 8:
      return rng.pick(ENUM_VALUES);
    case 9:
      return [];
    case 10:
      return {};
    case 11:
      return [rng.pick(ENUM_VALUES)];
    case 12:
      return { title: "t", body: "b" };
    case 13:
      return [{ value: "a", label: "A" }];
    case 14:
      return url(rng);
    default:
      return rng.pick(["{}", "a{}b", "{}{}", "", "x"]);
  }
}

/** A value for prop `name`, mostly of the right shape, often on a boundary. */
function propValue(rng, name) {
  if (rng.chance(12)) return anyValue(rng);
  switch (name) {
    case "onClick":
    case "onChange":
    case "onSubmit":
    case "onToggle":
    case "onIndexChange":
      return rng.pick(HANDLERS);
    case "collapsible":
    case "defaultOpen":
    case "wrap":
    case "focusStop":
    case "lazy":
    case "zoomable":
    case "disabled":
    case "secret":
    case "copy":
    case "loop":
      return rng.chance(90) ? rng.chance(50) : rng.pick(["true", 1, 0, null]);
    case "gap":
      return rng.pick([0, 1, 2, 3, 4, 5, -1, 2.5, 4.0, "2"]);
    case "align":
    case "variant":
    case "tone":
    case "dateStyle":
    case "fit":
    case "size":
    case "autoplay":
    case "format":
    case "shape":
      return rng.pick(ENUM_VALUES);
    case "icon":
      return rng.pick(ICON_VALUES);
    case "src":
    case "srcFull":
    case "poster":
      return imageSrc(rng);
    case "dash":
      return url(rng);
    case "width":
    case "height":
      return rng.pick([1, 0, 4096, 4097, 0.5, 1.5, 4096.5, -1, 32, "32"]);
    case "aspect":
      return rng.pick(["16:9", "1:1", "999:1", "1000:1", "0:1", "01:2", "16:09", "16:", ":9", "16:9:1", "16x9", "١:٢", " 16:9", "16:9 ", ""]);
    case "date":
      return rng.pick([0, 1, -1, 1764201600, 253402300799, 253402300800, 1.5, 2 ** 53, 1e21, "0"]);
    case "number":
      return rng.chance(85) ? number(rng) : rng.pick(["1", null, true]);
    case "min":
    case "max":
    case "step":
      return rng.pick([0, 1, -1, 3, 10, 15, 0.5, 1e-300, 1e300, -1e300, 2 ** 53]);
    case "value":
      switch (rng.below(5)) {
        case 0:
          return rng.chance(50);
        case 1:
          return number(rng);
        case 2:
          return rng.pick(["a", "b", "v0", "v1", "one", "two", "x", ""]);
        case 3:
          return rng.pick([null, 0, 0.5, 1, 1.0000001, -0.0001]);
        default:
          return sizedString(rng);
      }
    case "options":
      return rng.chance(85) ? optionList(rng, "value", false) : anyValue(rng);
    case "notches":
      return rng.chance(85) ? optionList(rng, "value", true) : anyValue(rng);
    case "tabs":
      return rng.chance(85) ? optionList(rng, "id", false) : anyValue(rng);
    case "details":
      return details(rng);
    case "actions":
      return actions(rng);
    case "actionLabel":
      return rng.pick(["Open", "", rep("a", 32), rep("a", 33), rep("😀", 32), rep("😀", 33), rep("é", 32), 1]);
    case "title":
    case "subtitle":
    case "label":
    case "description":
    case "valueLabel":
    case "placeholder":
    case "trailing":
    case "alt":
      return rng.chance(50) ? rng.pick(["x", "", "{}", "a{}b", "{}{}"]) : sizedString(rng);
    case "text":
      return rng.chance(50) ? rng.pick(["x", "", "{}", "a{}b", "{}{}", "line\nbreak", "tab\there", "nul\u0000", "​zw", "­soft", " ",
        "\u0085nel", "\u{e0041}"]) : sizedString(rng);
    case "id":
      return rng.pick(["battery-report", "x", "nope", "", 1]);
    case "key":
      return rng.pick(["k1", "k2", "root", "sync", "mode", "name", "nope", "", 1, null, rep("k", 4096), rep("k", 4097)]);
    case "steps":
      return steps(rng);
    case "sources":
      return videoSources(rng);
    case "html":
      return rng.pick(["<b>x</b>", "", "x", rep("a", 256 * 1024), rep("a", 256 * 1024 + 1), rep("é", 128 * 1024 + 1), 5]);
    case "chunk":
      return rng.pick([0, 1, 79, 80, 1100, 2000, 2001, -1, 80.5, "80"]);
    case "clamp":
      return rng.pick([0, 1, 50, 51, 2.5]);
    case "items":
      return rng.chance(50) ? galleryItems(rng) : tagItems(rng);
    case "dwellMs":
      return rng.pick([999, 1000, 5000, 60000, 60001, 1000.5]);
    case "startIndex":
      return rng.pick([0, 1, 2, 63, 64, -1, 0.5]);
    case "clampLines":
      return rng.pick([0, 1, 20, 21]);
    case "count":
      return rng.pick([0, 1, 12, 13]);
    case "children":
      return rng.chance(80) ? [nodeTemplate(rng)] : anyValue(rng);
    case "type":
      return rng.pick(NODE_TYPES);
    default:
      return anyValue(rng);
  }
}

const NODE_TYPES = ["panel", "section", "row", "column", "text", "image", "divider", "spacer", "progress", "badge", "button", "toggle", "slider",
  "select", "textField", "list", "listItem", "tabs", "code", "callout", "instructions", "setting", "video", "richText", "mediaGallery", "card",
  "chips", "skeleton", "tags", "field", "Panel", "unknown", ""];

const PROP_NAMES = ["title", "subtitle", "collapsible", "defaultOpen", "onToggle", "gap", "align", "wrap", "text", "variant", "tone", "focusStop", "date",
  "dateStyle", "number", "icon", "src", "alt", "width", "height", "srcFull", "fit", "aspect", "size", "lazy", "zoomable", "value", "label", "description",
  "disabled", "onChange", "onClick", "details", "actionLabel", "actions", "min", "max", "step", "valueLabel", "notches", "options", "placeholder",
  "onSubmit", "secret", "trailing", "tabs", "copy", "id", "steps", "key", "poster", "sources", "dash", "autoplay", "loop", "html", "format", "chunk",
  "clamp", "items", "dwellMs", "startIndex", "onIndexChange", "clampLines", "shape", "count", "children", "type", "doc", "onclick", "~a/b", "", "é",
  "__proto__", "constructor", "toString", "hasOwnProperty", "0", "10", "2",
  // Code point order (the host's map order) differs from UTF-16 order for these.
  "\ufeff", "\uffff", "😀", "a\u0000", "\u00e9t"];

let templateCounter = 0;

/** A small node of a random type, valid on its own. */
function nodeTemplate(rng) {
  const k = () => `t${templateCounter++ % 50}`;
  const h = () => rng.pick(["h:1", "h:2", "h:3", "h:9007199254740991"]);
  switch (rng.below(30)) {
    case 0:
      return { type: "section", title: "S", children: [{ type: "text", text: "in" }] };
    case 1:
      return { type: "section", key: k(), collapsible: true, defaultOpen: false, onToggle: h(), children: [] };
    case 2:
      return { type: "row", gap: 2, align: "center", wrap: true, children: [{ type: "badge", text: "B" }] };
    case 3:
      return { type: "column", gap: 0, children: [{ type: "spacer" }, { type: "divider" }] };
    case 4:
      return { type: "text", text: "Played {}", date: 1764201600, dateStyle: "long" };
    case 5:
      return { type: "text", number: 1.5, tone: "good", icon: "info", focusStop: true };
    case 6:
      return { type: "image", src: "asset:assets/a.png", alt: "", width: 32, height: 32 };
    case 7:
      return { type: "image", src: "https://cdn.akamai.steamstatic.com/a.jpg", alt: "a", size: "hero", aspect: "16:9", zoomable: true };
    case 8:
      return { type: "progress", value: rng.chance(50) ? null : 0.5, tone: "warn" };
    case 9:
      return { type: "button", label: "Go", onClick: h(), details: { title: "T", body: "B" }, actionLabel: "Run" };
    case 10:
      return { type: "button", label: "Off", disabled: true, onClick: h(), actions: { secondary: { label: "X", handler: h() } } };
    case 11:
      return { type: "toggle", label: "T", value: true, onChange: h() };
    case 12:
      return { type: "slider", label: "S", min: 0, max: 10, step: 1, value: 5, notches: [{ value: 0, label: "0" }], onChange: h() };
    case 13:
      return { type: "select", label: "S", options: [{ value: "a", label: "A" }, { value: "b", label: "B" }], value: "a", onChange: h() };
    case 14:
      return { type: "textField", label: "N", value: "", secret: rng.chance(50), onSubmit: h() };
    case 15:
      return { type: "list", children: [{ type: "listItem", label: "L", onClick: h() }, { type: "listItem", label: "M", description: "{} ago", number: 3 }] };
    case 16:
      return { type: "tabs", tabs: [{ id: "one", label: "One" }], value: "one", onChange: h(), children: [{ type: "text", text: "x" }] };
    case 17:
      return { type: "code", text: "upower --dump", copy: rng.chance(70) };
    case 18:
      return { type: "callout", title: "C", text: "t", tone: "bad" };
    case 19:
      return { type: "instructions", id: "battery-report", steps: [0, 1] };
    case 20:
      return { type: "setting", key: rng.pick(["sync", "mode", "nope"]) };
    case 21:
      return { type: "video", key: k(), poster: "asset:assets/p.png", sources: [{ url: "https://video.akamai.steamstatic.com/v.mp4", type: "video/mp4" }] };
    case 22:
      return { type: "richText", html: "<p>Hi</p>", format: "html", chunk: rng.pick([0, 1100]), clamp: 3 };
    case 23:
      return { type: "mediaGallery", key: k(), items: [{ kind: "image", key: "g", thumb: "asset:assets/t.png", full: "asset:assets/f.png" }], startIndex: 0 };
    case 24:
      return { type: "card", tone: "good", onClick: h(), clampLines: 3, children: [{ type: "text", text: "c" }] };
    case 25:
      return { type: "card", children: [{ type: "button", label: "In", onClick: h() }] };
    case 26:
      return { type: "chips", value: "a", options: [{ value: "a", label: "A" }], onChange: h() };
    case 27:
      return { type: "skeleton", shape: "lines", count: 3 };
    case 28:
      return { type: "tags", items: ["a", "b"] };
    default:
      return { type: "field", label: "F", value: "v{}", number: 2 };
  }
}

// ---------------------------------------------------------------------------------------------
// Mutations
// ---------------------------------------------------------------------------------------------

/** Set an own property, `__proto__` included (plain assignment would change the prototype). */
function setOwn(obj, k, v) {
  Object.defineProperty(obj, k, { value: v, enumerable: true, writable: true, configurable: true });
}

function isObj(v) {
  return typeof v === "object" && v !== null && !Array.isArray(v);
}

/** Every node object in the tree, with its parent's children array (for structural moves). */
function collectNodes(v, out = [], parent = undefined, index = -1, depth = 0) {
  if (!isObj(v) || depth > 40) return out;
  out.push({ node: v, parent, index });
  if (Array.isArray(v.children)) v.children.forEach((c, i) => collectNodes(c, out, v.children, i, depth + 1));
  return out;
}

/** Every container (object or array) in the tree. */
function collectContainers(v, out = [], depth = 0) {
  if (typeof v !== "object" || v === null || depth > 40) return out;
  out.push(v);
  for (const x of Array.isArray(v) ? v : Object.values(v)) collectContainers(x, out, depth + 1);
  return out;
}

function cutString(rng, s) {
  const cps = [...s];
  return cps.slice(0, rng.below(cps.length + 1)).join("");
}

function mutateGeneric(rng, root) {
  const all = collectContainers(root);
  const c = rng.pick(all);
  if (Array.isArray(c)) {
    switch (rng.below(6)) {
      case 0:
        if (c.length) c.splice(rng.below(c.length), 1);
        return;
      case 1:
        if (c.length) c.splice(rng.below(c.length + 1), 0, structuredClone(c[rng.below(c.length)]));
        return;
      case 2:
        if (c.length > 1) {
          const i = rng.below(c.length);
          const j = rng.below(c.length);
          [c[i], c[j]] = [c[j], c[i]];
        }
        return;
      case 3:
        c.splice(rng.below(c.length + 1), 0, anyValue(rng));
        return;
      case 4:
        if (c.length) c[rng.below(c.length)] = anyValue(rng);
        return;
      default:
        if (c.length && typeof c[0] === "string") c[rng.below(c.length)] = cutString(rng, c[0]) + randomText(rng);
        return;
    }
  }
  const keys = Object.keys(c);
  switch (rng.below(6)) {
    case 0:
      if (keys.length) delete c[rng.pick(keys)];
      return;
    case 1:
      if (keys.length) {
        const k = rng.pick(keys);
        const v = c[k];
        delete c[k];
        setOwn(c, rng.pick(PROP_NAMES), v);
      }
      return;
    case 2:
      if (keys.length) {
        const k = rng.pick(keys);
        const v = c[k];
        if (typeof v === "string") c[k] = rng.chance(50) ? cutString(rng, v) : v + randomText(rng);
        else c[k] = anyValue(rng);
      }
      return;
    case 3:
      setOwn(c, rng.pick(PROP_NAMES), anyValue(rng));
      return;
    default:
      if (keys.length) {
        const k = rng.pick(keys);
        c[k] = propValue(rng, k);
      }
  }
}

function mutateNode(rng, root) {
  const nodes = collectNodes(root);
  if (nodes.length === 0) return mutateGeneric(rng, root);
  const { node, parent, index } = rng.pick(nodes);
  switch (rng.below(12)) {
    case 0:
    case 1:
    case 2: {
      // Set a prop to a boundary value.
      const name = rng.chance(70) && Object.keys(node).length ? rng.pick(Object.keys(node)) : rng.pick(PROP_NAMES);
      setOwn(node, name, propValue(rng, name));
      return;
    }
    case 3: {
      const keys = Object.keys(node);
      if (keys.length) delete node[rng.pick(keys)];
      return;
    }
    case 4:
      node.type = rng.pick(NODE_TYPES);
      return;
    case 5:
    case 6: {
      if (!Array.isArray(node.children)) node.children = [];
      node.children.splice(rng.below(node.children.length + 1), 0, nodeTemplate(rng));
      return;
    }
    case 7:
      if (parent) parent.splice(index, 1);
      return;
    case 8:
      if (parent) parent.splice(index, 0, structuredClone(node));
      return;
    case 9: {
      // Move a node elsewhere.
      const other = rng.pick(nodes);
      if (parent && other.node !== node && Array.isArray(other.node.children)) {
        parent.splice(index, 1);
        other.node.children.push(node);
      }
      return;
    }
    case 10: {
      // Duplicate a key of another node.
      const keyed = nodes.filter((n) => typeof n.node.key === "string");
      if (keyed.length) node.key = rng.pick(keyed).node.key;
      else node.key = "k1";
      return;
    }
    default:
      if (parent) parent[index] = nodeTemplate(rng);
      else root.children = [nodeTemplate(rng)];
  }
}

function mutant(rng, base) {
  const v = structuredClone(base);
  const n = 1 + rng.below(3);
  for (let i = 0; i < n; i++) {
    if (rng.chance(70)) mutateNode(rng, v);
    else mutateGeneric(rng, v);
  }
  return v;
}

// ---------------------------------------------------------------------------------------------
// Contexts, bases, verdicts
// ---------------------------------------------------------------------------------------------

/** What `validate_tree_with` gets: instructions (id → steps) and setting keys. */
const CONTEXTS = [
  { instructions: { "battery-report": 3, x: 1 }, settings: ["sync", "mode", "name", "showPlaytime"] },
  { instructions: {}, settings: [] },
  { instructions: { "battery-report": 1 }, settings: ["mode"] },
];

function loadBases(maxBytes) {
  const bases = [];
  for (const dir of ["valid", "invalid", "sdk-generated"]) {
    const d = join(treesDir, dir);
    if (!existsSync(d)) continue;
    for (const f of readdirSync(d).filter((x) => x.endsWith(".json")).sort()) {
      const text = readFileSync(join(d, f), "utf8");
      if (Buffer.byteLength(text) > maxBytes) continue;
      bases.push({ name: `${dir}/${f}`, value: JSON.parse(text) });
    }
  }
  // Synthetic bases: one panel holding a template of every kind, so each node type is mutated often.
  const rng = makeRng(1);
  for (let i = 0; i < 30; i++) {
    const children = [];
    for (let j = 0; j < 3; j++) children.push(nodeTemplate(rng));
    bases.push({ name: `synthetic/${i}`, value: { type: "panel", title: "Synthetic", children } });
  }
  return bases;
}

/** Replace lone surrogates with U+FFFD everywhere (the SDK does this before sending; serde_json refuses them). */
function wellFormed(v) {
  if (typeof v === "string") return v.toWellFormed();
  if (Array.isArray(v)) return v.map(wellFormed);
  if (isObj(v)) {
    const o = {};
    for (const k of Object.keys(v)) setOwn(o, k.toWellFormed(), wellFormed(v[k]));
    return o;
  }
  return v;
}

function verdict(text, ctx) {
  try {
    validateWireTree(JSON.parse(text), ctx);
    return { ok: true };
  } catch (e) {
    if (e instanceof TreeError) return { code: e.code, pointer: e.pointer ?? "" };
    return { crash: String(e && e.stack ? e.stack.split("\n").slice(0, 3).join(" | ") : e) };
  }
}

/** A panel whose JSON.stringify form is exactly `bytes` long: `count` text nodes padded through their text. */
function sizedTree(bytes, { count = 200, extra = [], number } = {}) {
  const kids = [...extra];
  for (let i = 0; i < count; i++) kids.push(number === undefined ? { type: "text", text: "" } : { type: "text", text: "{}", number });
  const tree = { type: "panel", children: kids };
  const size = () => Buffer.byteLength(JSON.stringify(tree));
  let missing = bytes - size();
  if (missing < 0) throw new Error(`sizedTree: ${bytes} bytes is too small for ${count} nodes`);
  for (let i = extra.length; i < kids.length && missing > 0; i++) {
    const add = Math.min(missing, 4000);
    kids[i].text += "x".repeat(add);
    missing = bytes - size();
  }
  if (size() !== bytes) throw new Error(`sizedTree: got ${size()} bytes, wanted ${bytes}`);
  return tree;
}

/** Deterministic cases on every §6.3 limit (the random mutants rarely land exactly on one). */
function boundaryCases() {
  const out = [];
  const add = (name, tree, ctx) => out.push({ name, tree: structuredClone(tree), ctx });
  const KiB = 1024;
  const rich = { type: "richText", html: "<p>x</p>" };
  // Serialized tree: 512 KiB without richText, 960 KiB with it, measured as JSON.stringify writes it.
  add("bytes-512k", sizedTree(512 * KiB));
  add("bytes-512k+1", sizedTree(512 * KiB + 1));
  add("bytes-600k-richtext", sizedTree(600 * KiB, { extra: [rich] }));
  add("bytes-960k-richtext", sizedTree(960 * KiB, { count: 300, extra: [rich] }));
  add("bytes-960k+1-richtext", sizedTree(960 * KiB + 1, { count: 300, extra: [rich] }));
  // Numbers serde_json would write differently from JSON.stringify (2^64: 20 vs 21+ bytes, 1e21, 1e-7, 0.000001).
  for (const [label, n] of [["2^64", 2 ** 64], ["1e21", 1e21], ["1e-7", 1e-7], ["1e-6", 0.000001], ["1.5e20", 1.5e20]]) {
    add(`bytes-512k-numbers-${label}`, sizedTree(512 * KiB, { count: 1900, number: n }));
    add(`bytes-512k+1-numbers-${label}`, sizedTree(512 * KiB + 1, { count: 1900, number: n }));
  }
  // Nodes: 2,000 (root included) and 2,001.
  const spacers = (n) => ({ type: "panel", children: Array.from({ length: n - 1 }, () => ({ type: "spacer" })) });
  add("nodes-2000", spacers(2000));
  add("nodes-2001", spacers(2001));
  // Depth: 32 and 33 (root = 1).
  const deep = (d) => {
    let n = { type: "text", text: "leaf" };
    for (let i = 1; i < d - 1; i++) n = { type: "column", children: [n] };
    return { type: "panel", children: [n] };
  };
  add("depth-32", deep(32));
  add("depth-33", deep(33));
  // Handlers: 500 occurrences (actions handlers count), then one more.
  const handlers = (n) => {
    const kids = [];
    let left = n;
    let id = 0;
    while (left >= 3) {
      kids.push({ type: "button", label: "b", onClick: `h:${id++}`, actions: { secondary: { label: "x", handler: `h:${id++}` }, options: { label: "y", handler: "h:0" } } });
      left -= 3;
    }
    while (left-- > 0) kids.push({ type: "button", label: "b", onClick: "h:1" });
    return { type: "panel", children: kids };
  };
  add("handlers-500", handlers(500));
  add("handlers-501", handlers(501));
  // Distinct remote image URLs: 200, then 201; repeats and other props do not count twice.
  const images = (n) => ({
    type: "panel",
    children: Array.from({ length: n }, (_, i) => ({
      type: "image",
      src: `https://cdn.akamai.steamstatic.com/${i}.jpg`,
      srcFull: `https://cdn.akamai.steamstatic.com/${i}.jpg`,
      alt: "",
    })),
  });
  add("remote-images-200", images(200));
  add("remote-images-201", images(201));
  const gallery = images(199);
  gallery.children.push({ type: "mediaGallery", key: "g", items: [{ kind: "image", key: "a", thumb: "https://cdn.akamai.steamstatic.com/0.jpg", full: "https://cdn.akamai.steamstatic.com/new.jpg" }] });
  add("remote-images-200-gallery", gallery);
  gallery.children.push({ type: "video", key: "v", poster: "https://cdn.akamai.steamstatic.com/poster.jpg", sources: [{ url: "https://video.akamai.steamstatic.com/v.mp4" }] });
  add("remote-images-201-video-poster", gallery);
  // Data URLs: 256 KiB for the whole URL in every image-rule prop; other strings 4 KiB.
  const prefix = "data:image/png;base64,";
  const data = (extraQuads) => `${prefix}${"A".repeat((Math.floor((256 * KiB - prefix.length) / 4) + extraQuads) * 4)}`;
  for (const [label, d] of [["256k", data(0)], ["256k+4", data(1)]]) {
    add(`data-url-${label}-src`, { type: "panel", children: [{ type: "image", src: d, alt: "" }] });
    add(`data-url-${label}-srcFull`, { type: "panel", children: [{ type: "image", src: "asset:a.png", srcFull: d, alt: "" }] });
    add(`data-url-${label}-poster`, { type: "panel", children: [{ type: "video", key: "v", poster: d, sources: [{ url: "https://video.akamai.steamstatic.com/v.mp4" }] }] });
    add(`data-url-${label}-thumb`, { type: "panel", children: [{ type: "mediaGallery", key: "g", items: [{ kind: "image", key: "a", thumb: d, full: "asset:f.png" }] }] });
    add(`data-url-${label}-icon`, { type: "panel", children: [{ type: "badge", text: "b", icon: d }] });
  }
  // richText.html: 256 KiB, then one byte more (2-byte characters: bytes, not chars).
  add("html-256k", { type: "panel", children: [{ type: "richText", html: "a".repeat(256 * KiB) }] });
  add("html-256k+1", { type: "panel", children: [{ type: "richText", html: `${"é".repeat(128 * KiB)}a` }] });
  return out;
}

/** Hand-written cases: every disagreement the fuzzer found, kept so neither side regresses. */
const REGRESSIONS = [];

function* generate(seed, count, maxBaseBytes) {
  const rng = makeRng(seed);
  const bases = loadBases(maxBaseBytes);
  for (let i = 0; i < count; i++) {
    const base = bases[i % bases.length];
    const tree = wellFormed(mutant(rng, base.value));
    const ctx = rng.chance(35) ? rng.pick(CONTEXTS) : undefined;
    yield { i, base: base.name, ctx, tree };
  }
}

function line(entry) {
  const text = JSON.stringify(entry.tree);
  const out = { i: entry.i, base: entry.base };
  if (entry.ctx) out.ctx = entry.ctx;
  // Splice the tree text in as written, so Rust parses exactly what the SDK validated.
  const head = JSON.stringify(out).slice(0, -1);
  return `${head},"tree":${text},"sdk":${JSON.stringify(verdict(text, entry.ctx))}}`;
}

// ---------------------------------------------------------------------------------------------
// CLI
// ---------------------------------------------------------------------------------------------

function arg(name, fallback) {
  const i = process.argv.indexOf(name);
  return i >= 0 && i + 1 < process.argv.length ? process.argv[i + 1] : fallback;
}

/** Regressions and boundary cases (those up to `maxBytes`), numbered -1, -2, … */
function fixedLines(maxBytes) {
  const fixed = [
    ...REGRESSIONS.map((r) => ({ ...r, name: `regression/${r.name}` })),
    ...boundaryCases().map((b) => ({ ...b, name: `boundary/${b.name}` })),
  ].filter((c) => Buffer.byteLength(JSON.stringify(c.tree)) <= maxBytes);
  return fixed.map((c, i) => line({ i: -1 - i, base: c.name, ctx: c.ctx, tree: c.tree }));
}

function corpusText() {
  const lines = fixedLines(CORPUS_MAX_FIXED_BYTES);
  for (const e of generate(CORPUS_SEED, CORPUS_COUNT, CORPUS_MAX_BASE_BYTES)) lines.push(line(e));
  return `${lines.join("\n")}\n`;
}

if (process.argv.includes("--corpus")) {
  const text = corpusText();
  if (process.argv.includes("--check")) {
    if (!existsSync(corpusPath) || readFileSync(corpusPath, "utf8") !== text) {
      console.error(`stale: ${relative(repo, corpusPath)}; run \`node packages/sdk/scripts/diff-fuzz.mjs --corpus\` and commit the result`);
      process.exit(1);
    }
    console.log(`${relative(repo, corpusPath)} is up to date`);
  } else {
    writeFileSync(corpusPath, text);
    console.log(`wrote ${relative(repo, corpusPath)} (${text.split("\n").length - 1} cases, ${Buffer.byteLength(text)} bytes)`);
  }
} else {
  const count = Number(arg("--count", "20000"));
  const seed = Number(arg("--seed", "1"));
  const out = arg("--out", undefined);
  const maxBase = Number(arg("--max-base-bytes", String(1024 * 1024)));
  if (!out) {
    console.error("usage: node scripts/diff-fuzz.mjs --count <n> --seed <s> --out <file.jsonl> | --corpus [--check]");
    process.exit(2);
  }
  const lines = fixedLines(Infinity);
  const tally = { ok: 0, rejected: 0, crash: 0 };
  for (const e of generate(seed, count, maxBase)) {
    const l = line(e);
    lines.push(l);
    if (l.endsWith('"sdk":{"ok":true}}')) tally.ok++;
    else if (l.includes('"sdk":{"crash":')) tally.crash++;
    else tally.rejected++;
  }
  writeFileSync(out, `${lines.join("\n")}\n`);
  console.log(`wrote ${count} mutants and ${lines.length - count} fixed cases to ${out}: mutants ${tally.ok} accepted, ${tally.rejected} rejected, ${tally.crash} SDK crashes`);
}
