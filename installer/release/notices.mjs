#!/usr/bin/env node
// SPDX-License-Identifier: GPL-2.0-or-later
//
// notices.mjs: writes LICENSES/THIRD-PARTY-NOTICES.txt for a release (installer/release/README.md).
//
//   node notices.mjs --src DIR --artifacts FILE --allowlist FILE --texts DIR --version VER
//                    --python-sources FILE --python-licences DIR --out FILE
//
// --src is the staged source tree build-release.sh built from (Cargo.lock, node_modules, the npm
// dist/ outputs); --python-sources is python-sources.tsv and --python-licences the licences/
// folder build-python.sh made. The file lists, for every shipped file:
//   - every Rust crate linked into it: `cargo tree -e normal,no-proc-macro` for the artifact's
//     package and target (artifacts.tsv), so dev, build and proc-macro dependencies are left out;
//   - the C and assembly code compiled in by those crates (NATIVE below; an unknown crate that
//     builds or links native code stops the build until it is reviewed and added);
//   - the toolchain libraries linked in (Rust's standard library, musl, wasi-libc, libunwind);
//   - every npm package bundled into web/ and the shims, found by running esbuild over the same
//     entry points with a metafile (devDependencies that only build or test are not bundled, so
//     they do not appear);
//   - CPython and the libraries built into share/bathysphere/python/ (python-sources.tsv), with
//     every licence file build-python.sh copied from their sources.
// Licence texts are the files found in each package (LICENSE*, LICENCE*, COPYING*, NOTICE*,
// COPYRIGHT*, PATENTS*, UNLICENSE*, and Cargo's license-file). Identical texts are printed once.
// A package whose licence requires its text but ships none fails the build, unless the allowlist
// names it. The output is deterministic: no times, no absolute paths.

import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { basename, dirname, join, relative, sep } from "node:path";

// ---------------------------------------------------------------------------------------------
// Reviewed tables.

// Crates that build or link native code (a `links` key, or a build dependency on cc, cmake,
// bindgen, pkg-config or nasm-rs). `kind`: "compiled" (C or assembly ends up in the binary; its
// texts are searched for in the whole crate), "dynamic" (links or loads a library of the device at
// run time; nothing is compiled in), "bindings" (Rust bindings to another entry here).
const NATIVE = {
  "aws-lc-sys": { kind: "compiled", what: "AWS-LC, the C and assembly crypto library the crate builds" },
  "aws-lc-rs": { kind: "bindings", what: "Rust bindings to AWS-LC (aws-lc-sys)" },
  ring: { kind: "compiled", what: "ring's C and assembly, derived from BoringSSL" },
  "rquickjs-sys": { kind: "compiled", what: "QuickJS-ng, the JavaScript engine of the plugin runtime (C)" },
  "libwebp-sys": { kind: "compiled", what: "libwebp, the WebP encoder used by the media worker (C)" },
  rav1d: { kind: "compiled", what: "rav1d's own code; its optional assembly is not enabled in this build" },
  wasmtime: { kind: "compiled", what: "Wasmtime's own small C helpers" },
  "wasmtime-internal-fiber": { kind: "compiled", what: "Wasmtime's own fiber switching code" },
  "wasmtime-internal-jit-debug": { kind: "compiled", what: "Wasmtime's own GDB JIT interface (C)" },
  "libudev-sys": { kind: "dynamic", what: "links the device's libudev at run time; nothing is compiled in" },
  "x11-dl": { kind: "dynamic", what: "loads the device's X11 libraries at run time; nothing is compiled in" },
  "wayland-sys": { kind: "dynamic", what: "loads the device's Wayland libraries at run time; nothing is compiled in" },
  "wayland-backend": { kind: "dynamic", what: "Wayland client code; loads the device's libwayland at run time" },
  "smithay-client-toolkit": { kind: "dynamic", what: "uses the device's Wayland libraries at run time" },
};
const NATIVE_BUILD_DEPS = new Set(["cc", "cmake", "bindgen", "pkg-config", "nasm-rs", "autotools"]);

// npm bundles: what each shipped file is built from. Options mirror the package's build script.
const NPM_BUNDLES = [
  { shipped: "share/bathysphere/web/app/main.js", entry: "apps/web/src/main.ts", platform: "browser" },
  { shipped: "share/bathysphere/web/app/app.css", entry: "apps/web/src/styles/app.css", platform: "browser" },
  { shipped: "share/bathysphere/shim/shim.js", entry: "packages/shim/src/entry.ts", platform: "browser" },
  { shipped: "share/bathysphere/shim/shim-l3.js", entry: "packages/shim-l3/src/entry.ts", platform: "browser", loader: { ".css": "text" } },
];
// Workspace packages whose dist/ files are themselves bundles: their inputs are analysed in turn.
const RENDERER = { platform: "neutral", mainFields: ["module", "main"], conditions: ["import", "default"], loader: { ".css": "text" } };
const WORKSPACE_BUNDLES = {
  "packages/renderer/dist/index.js": { entry: "packages/renderer/src/index.ts", ...RENDERER },
  "packages/renderer/dist/headless.js": { entry: "packages/renderer/src/headless.ts", ...RENDERER },
};

// SPDX ids whose terms do not require shipping the licence text with a binary or bundle.
const NO_TEXT_NEEDED = new Set(["Unlicense", "CC0-1.0", "0BSD", "MIT-0", "BSL-1.0", "Zlib", "WTFPL", "CC-PDDC", "blessing"]);

const LICENCE_FILE = /^(licen[cs]e|copying|copyright|notice|patents|unlicense)([-._ ].*)?$/i;
const SKIP_DIRS = new Set(["test", "tests", "testdata", "testing", "googletest", "fuzz", "benches", "bench", "examples", "docs", "doc", ".git", "node_modules", "target"]);

// ---------------------------------------------------------------------------------------------

const die = (msg) => {
  process.stderr.write(`notices.mjs: error: ${msg}\n`);
  process.exit(1);
};
const warn = (msg) => process.stderr.write(`notices.mjs: ${msg}\n`);

function args() {
  const a = {};
  const v = process.argv.slice(2);
  for (let i = 0; i < v.length; i++) {
    const k = v[i];
    if (!k.startsWith("--") || i + 1 >= v.length) die(`bad argument ${k}`);
    a[k.slice(2)] = v[++i];
  }
  for (const k of ["src", "artifacts", "allowlist", "texts", "version", "python-sources", "python-licences", "out"]) if (!a[k]) die(`--${k} is required`);
  if (a["overlay-linker"] && !["zig", "host"].includes(a["overlay-linker"])) die("--overlay-linker is zig or host");
  if (a["overlay-linker"] === "zig" && !a["zig-license"]) die("--overlay-linker zig needs --zig-license");
  return a;
}

function run(cmd, argv, cwd) {
  const r = spawnSync(cmd, argv, { cwd, encoding: "utf8", maxBuffer: 512 * 1024 * 1024 });
  if (r.status !== 0) die(`${cmd} ${argv.join(" ")} failed:\n${r.stderr || r.error}`);
  return r.stdout;
}

const sha = (s) => createHash("sha256").update(s).digest("hex");

function readText(path) {
  let b;
  try {
    if (!statSync(path).isFile() || statSync(path).size > 1024 * 1024) return null;
    b = readFileSync(path);
  } catch {
    return null;
  }
  if (b.includes(0)) return null;
  const t = b.toString("utf8");
  if (t.includes("�")) return null;
  const norm = t.replace(/\r\n?/g, "\n").replace(/[ \t]+$/gm, "").replace(/^\n+/, "").trimEnd();
  return norm.length ? `${norm}\n` : null;
}

// Licence-like files in dir (recursive when deep), as [relative path, text].
function licenceFiles(dir, deep) {
  const out = [];
  const walk = (d, depth) => {
    let names;
    try {
      names = readdirSync(d).sort();
    } catch {
      return;
    }
    for (const n of names) {
      const p = join(d, n);
      let st;
      try {
        st = statSync(p);
      } catch {
        continue;
      }
      if (st.isDirectory()) {
        if (deep && depth < 6 && !SKIP_DIRS.has(n.toLowerCase())) walk(p, depth + 1);
      } else if (LICENCE_FILE.test(n) && !/\.(rs|c|h|py|js|ts|go|sh|json|toml|yml|yaml|cmake|html?)$/i.test(n)) {
        const t = readText(p);
        if (t) out.push([relative(dir, p).split(sep).join("/"), t]);
      }
    }
  };
  walk(dir, 0);
  return out;
}

// SPDX expression → list of alternatives (each a list of ids). Good enough for the expressions
// crates and npm packages use: AND binds tighter than OR, parentheses, WITH exceptions.
function alternatives(expr) {
  const toks = expr.replace(/\(/g, " ( ").replace(/\)/g, " ) ").replace(/\//g, " OR ").split(/\s+/).filter(Boolean);
  let i = 0;
  const parseOr = () => {
    let alts = parseAnd();
    while (toks[i] === "OR" || toks[i] === "or") {
      i++;
      alts = alts.concat(parseAnd());
    }
    return alts;
  };
  const parseAnd = () => {
    let alts = parseAtom();
    while (toks[i] === "AND" || toks[i] === "and") {
      i++;
      const r = parseAtom();
      const next = [];
      for (const a of alts) for (const b of r) next.push([...a, ...b]);
      alts = next;
    }
    return alts;
  };
  const parseAtom = () => {
    if (toks[i] === "(") {
      i++;
      const a = parseOr();
      if (toks[i] === ")") i++;
      return a;
    }
    const id = toks[i++] || "NOASSERTION";
    if (toks[i] === "WITH") i += 2;
    return [[id.replace(/\+$/, "")]];
  };
  const r = parseOr();
  return r.length ? r : [["NOASSERTION"]];
}
const needsText = (expr) => alternatives(expr).every((alt) => alt.some((id) => !NO_TEXT_NEEDED.has(id)));

function loadAllowlist(path) {
  const set = new Map();
  for (const [n, raw] of readFileSync(path, "utf8").split("\n").entries()) {
    const line = raw.replace(/#.*/, "").trim();
    if (!line) continue;
    const m = /^(crate|npm):(\S+)@(\S+)(?:\s+text=(\S+))?$/.exec(line);
    if (!m) die(`${path}:${n + 1}: expected crate:<name>@<version|*> [text=<source>,...] or npm:...`);
    const sources = m[4] ? m[4].split(",") : [];
    for (const src of sources) if (!/^(crate:\S+@\S+|file:[A-Za-z0-9._-]+|path:[A-Za-z0-9._/-]+)$/.test(src) || src.includes("..")) die(`${path}:${n + 1}: bad text source ${src}`);
    set.set(`${m[1]}:${m[2]}@${m[3]}`, { used: false, sources });
  }
  return set;
}

// ---------------------------------------------------------------------------------------------

const A = args();
const SRC = A.src;
const allow = loadAllowlist(A.allowlist);
// The allowlist entry for a package, or null.
const allowed = (kind, name, version) => {
  for (const k of [`${kind}:${name}@${version}`, `${kind}:${name}@*`]) {
    const e = allow.get(k);
    if (e) {
      e.used = true;
      return e;
    }
  }
  return null;
};

// Texts: id → {text, label, users:Set}
const texts = new Map();
let nextText = 1;
const textId = (text, label) => {
  const h = sha(text);
  let t = texts.get(h);
  if (!t) {
    t = { id: `T${nextText++}`, text, label, users: new Set() };
    texts.set(h, t);
  }
  return t;
};
const problems = [];

// --- Rust ------------------------------------------------------------------------------------

const artifacts = [];
for (const raw of readFileSync(A.artifacts, "utf8").split("\n")) {
  const line = raw.replace(/#.*/, "").trim();
  if (!line) continue;
  const [shipped, pkg, bin, target, profile] = line.split(/\s+/);
  if (!profile) die(`${A.artifacts}: bad line: ${raw}`);
  artifacts.push({ shipped, pkg, bin, target: target === "gnu" ? "x86_64-unknown-linux-gnu" : target, profile });
}

// Only the platforms the release ships: the build fetched no crates for others (android-activity
// and the like), and --offline cannot get them.
const platforms = [...new Set(artifacts.map((a) => a.target))].flatMap((t) => ["--filter-platform", t]);
const meta = JSON.parse(run("cargo", ["metadata", "--format-version", "1", "--locked", "--offline", ...platforms], SRC));
const byNameVer = new Map(meta.packages.map((p) => [`${p.name} ${p.version}`, p]));
const srcRoot = dirname(meta.workspace_root ? join(meta.workspace_root, "Cargo.toml") : join(SRC, "Cargo.toml"));
const isLocal = (p) => p.source == null && !relative(srcRoot, p.manifest_path).startsWith("..");

const crates = new Map(); // "name version" → {pkg, users:Set}
for (const a of artifacts) {
  const out = run(
    "cargo",
    ["tree", "--locked", "--offline", "-p", a.pkg, "--target", a.target, "-e", "normal,no-proc-macro", "--prefix", "none", "--no-dedupe", "--format", "{p}"],
    SRC,
  );
  let n = 0;
  for (const l of out.split("\n")) {
    const m = /^(\S+) v(\S+)/.exec(l.trim());
    if (!m) continue;
    const key = `${m[1]} ${m[2]}`;
    const p = byNameVer.get(key);
    if (!p) die(`cargo tree names ${key}, which cargo metadata does not know`);
    if (!crates.has(key)) crates.set(key, { pkg: p, users: new Set() });
    crates.get(key).users.add(a.shipped);
    n++;
  }
  if (n === 0) die(`cargo tree listed nothing for ${a.pkg} (${a.target})`);
}

const rustEntries = [];
for (const key of [...crates.keys()].sort()) {
  const { pkg: p, users } = crates.get(key);
  const licence = p.license || (p.license_file ? `see ${p.license_file}` : "");
  const e = { name: p.name, version: p.version, licence: licence || "not stated", users: [...users].sort(), texts: [], notes: [] };
  if (isLocal(p)) {
    e.local = true;
    e.notes.push(`Part of Bathysphere. The licence text is in LICENSES/ (${p.license || "see the crate"}).`);
    rustEntries.push(e);
    continue;
  }
  e.source = p.source?.startsWith("registry+") ? `https://crates.io/crates/${p.name}/${p.version}` : p.source || "";
  e.repository = p.repository || "";
  const dir = dirname(p.manifest_path);
  const buildDeps = p.dependencies.filter((d) => d.kind === "build").map((d) => d.name);
  const nativeMark = p.links || buildDeps.some((d) => NATIVE_BUILD_DEPS.has(d));
  const nat = NATIVE[p.name];
  if (nativeMark && !nat) {
    problems.push(`crate ${p.name} ${p.version} builds or links native code (links=${p.links || "-"}, build deps: ${buildDeps.join(", ")}) and is not reviewed: add it to NATIVE in notices.mjs`);
  }
  if (nat) e.native = nat;
  const files = licenceFiles(dir, nat?.kind === "compiled");
  if (p.license_file) {
    const t = readText(join(dir, p.license_file));
    if (t && !files.some(([f]) => f === p.license_file)) files.push([p.license_file, t]);
  }
  for (const [f, t] of files) {
    const tt = textId(t, `${p.name} ${p.version}: ${f}`);
    tt.users.add(key);
    e.texts.push(`[${tt.id}] ${f}`);
  }
  if (!licence) problems.push(`crate ${p.name} ${p.version} states no licence`);
  if (e.texts.length === 0 && (!licence || needsText(licence))) {
    const a = allowed("crate", p.name, p.version);
    if (!a) problems.push(`crate ${p.name} ${p.version} (${licence}) ships no licence text`);
    else {
      for (const src of a.sources) {
        let found = [];
        if (src.startsWith("crate:")) {
          const [n, v] = src.slice(6).split("@");
          const q = byNameVer.get(`${n} ${v}`);
          if (!q) die(`licence-allowlist: ${src} (for ${p.name}) is not in the dependency graph`);
          found = licenceFiles(dirname(q.manifest_path), false).map(([f, t]) => [`${n} ${v}: ${f}`, t]);
        } else if (src.startsWith("file:")) {
          const t = readText(join(A.texts, src.slice(5)));
          if (t) found = [[`${src.slice(5)} (copied from the upstream repository)`, t]];
        } else {
          const t = readText(join(dir, src.slice(5)));
          if (t) found = [[src.slice(5), t]];
        }
        if (!found.length) die(`licence-allowlist: ${src} (for ${p.name} ${p.version}) has no licence text`);
        for (const [f, t] of found) {
          const tt = textId(t, `${p.name} ${p.version}: ${f}`);
          tt.users.add(key);
          e.texts.push(`[${tt.id}] ${f}`);
        }
      }
      e.notes.push(a.sources.length ? "The package ships no licence file; the texts named come from its upstream project (licence-allowlist.txt)." : "The package ships no licence file (licence-allowlist.txt).");
    }
  }
  rustEntries.push(e);
}

// --- toolchain -------------------------------------------------------------------------------

const rustcV = run("rustc", ["-vV"], SRC);
const rustcRelease = /release: (\S+)/.exec(rustcV)?.[1] || "unknown";
const rustcCommit = /commit-hash: (\S+)/.exec(rustcV)?.[1] || "unknown";
const sysroot = run("rustc", ["--print", "sysroot"], SRC).trim();
const libCopyright = join(sysroot, "share/doc/rust/COPYRIGHT-library.html");
if (!existsSync(libCopyright)) die(`${libCopyright} is missing: the Rust standard library's notices come from it (install the toolchain with rustup)`);
const htmlToText = (h) =>
  h
    .replace(/<(script|style)[\s\S]*?<\/\1>/gi, "")
    .replace(/<\/(p|div|h[1-6]|li|tr|pre|ul|ol|table|section)>/gi, "\n")
    .replace(/<br\s*\/?>/gi, "\n")
    .replace(/<[^>]+>/g, "")
    .replace(/&lt;/g, "<")
    .replace(/&gt;/g, ">")
    .replace(/&quot;/g, '"')
    .replace(/&#39;|&apos;/g, "'")
    .replace(/&#(\d+);/g, (_, n) => String.fromCodePoint(Number(n)))
    .replace(/&#x([0-9a-f]+);/gi, (_, n) => String.fromCodePoint(parseInt(n, 16)))
    .replace(/&nbsp;/g, " ")
    .replace(/&amp;/g, "&")
    .replace(/[ \t]+$/gm, "")
    .replace(/\n{3,}/g, "\n\n")
    .trim() + "\n";
const vendored = (f) => {
  const t = readText(join(A.texts, f));
  if (!t) die(`${join(A.texts, f)} is missing`);
  return t;
};
const byTarget = (pred) => artifacts.filter((a) => pred(a.target)).map((a) => a.shipped).sort();
const all = artifacts.map((a) => a.shipped).sort();
const musl = byTarget((t) => t.includes("musl"));
const wasm = byTarget((t) => t.startsWith("wasm32"));
const gnu = byTarget((t) => t.endsWith("-gnu"));
const zig = A["overlay-linker"] === "zig";
const unwindUsers = zig ? [...musl, ...gnu].sort() : musl;
const tool = [
  {
    name: `Rust standard library (rustc ${rustcRelease}, ${rustcCommit})`,
    licence: "MIT OR Apache-2.0, with parts under other permissive licences listed in the text",
    users: all,
    files: [["COPYRIGHT-library.html from the Rust toolchain", htmlToText(readFileSync(libCopyright, "utf8"))]],
  },
  {
    name: "musl libc (statically linked; the copy in the Rust toolchain's x86_64-unknown-linux-musl target)",
    licence: "MIT",
    users: musl,
    files: [["COPYRIGHT (musl 1.2.5)", vendored("musl-COPYRIGHT.txt")]],
  },
  {
    name: `LLVM libunwind (statically linked; the copy in the Rust toolchain's x86_64-unknown-linux-musl target${zig ? `, and zig's copy in ${gnu.join(" and ")}` : ""})`,
    licence: "Apache-2.0 WITH LLVM-exception OR NCSA OR MIT",
    users: unwindUsers,
    files: [["libunwind/LICENSE.TXT (LLVM 22.1.0)", vendored("llvm-libunwind-LICENSE.txt")]],
  },
  {
    name: "wasi-libc (statically linked; the copy in the Rust toolchain's wasm32-wasip1 target, wasi-sdk 33)",
    licence: "(Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT) AND BSD-2-Clause AND MIT AND CC0-1.0",
    users: wasm,
    files: [
      ["LICENSE", vendored("wasi-libc-LICENSE.txt")],
      ["LICENSE-APACHE-LLVM", vendored("wasi-libc-LICENSE-APACHE-LLVM.txt")],
      ["LICENSE-APACHE", vendored("wasi-libc-LICENSE-APACHE.txt")],
      ["LICENSE-MIT", vendored("wasi-libc-LICENSE-MIT.txt")],
      ["libc-bottom-half/cloudlibc/LICENSE", vendored("wasi-libc-cloudlibc-LICENSE.txt")],
      ["libc-top-half/musl/COPYRIGHT", vendored("musl-COPYRIGHT.txt")],
    ],
    notes: ["wasi-libc's malloc is dlmalloc by Doug Lea, released to the public domain (CC0-1.0)."],
  },
];
if (zig) {
  const zt = readText(A["zig-license"]);
  if (!zt) die(`${A["zig-license"]} is not a readable licence text`);
  tool.push({
    name: `Zig ${A["zig-version"] || ""}`.trim() + `'s compiler_rt and C start-up code (statically linked into ${gnu.join(" and ")} by zig, the linker)`,
    licence: "MIT",
    users: gnu,
    files: [["zig's LICENSE", zt]],
    notes: [
      "The glibc start-up files zig links (crt1.o, crti.o, crtn.o) are LGPL-2.1-or-later with glibc's exception that allows linking them into any program without restriction.",
    ],
  });
}
for (const t of tool) {
  t.texts = t.files.map(([f, text]) => {
    const tt = textId(text, `${t.name.split(" (")[0]}: ${f}`);
    tt.users.add(t.name);
    return `[${tt.id}] ${f}`;
  });
}

// --- npm -------------------------------------------------------------------------------------

const req = createRequire(join(SRC, "package.json"));
let esbuild;
try {
  esbuild = req("esbuild");
} catch (e) {
  die(`esbuild is not installed in ${SRC}/node_modules (${e.message})`);
}
const npm = new Map(); // dir → {name, version, licence, users:Set, dir, local}
const pkgDirOf = (input) => {
  const parts = input.split("/");
  const nm = parts.lastIndexOf("node_modules");
  if (nm >= 0) {
    const n = parts[nm + 1]?.startsWith("@") ? 2 : 1;
    return parts.slice(0, nm + 1 + n).join("/");
  }
  // A workspace file: the nearest directory with a package.json below the root.
  for (let i = parts.length - 1; i > 0; i--) {
    const d = parts.slice(0, i).join("/");
    if (existsSync(join(SRC, d, "package.json"))) return d;
  }
  return null;
};
const seenBundles = new Set();
async function analyse(spec, shipped) {
  const key = `${spec.entry} ${shipped}`;
  if (seenBundles.has(key)) return;
  seenBundles.add(key);
  if (!existsSync(join(SRC, spec.entry))) die(`npm entry ${spec.entry} does not exist`);
  const r = await esbuild.build({
    absWorkingDir: SRC,
    entryPoints: [spec.entry],
    bundle: true,
    write: false,
    metafile: true,
    outfile: "out.js",
    platform: spec.platform,
    format: spec.platform === "browser" && spec.entry.endsWith(".ts") ? "iife" : "esm",
    mainFields: spec.mainFields,
    conditions: spec.conditions,
    loader: spec.loader,
    logLevel: "silent",
  });
  for (const input of Object.keys(r.metafile.inputs)) {
    if (input.startsWith("<") || input.includes(":")) continue;
    const dir = pkgDirOf(input);
    if (!dir) die(`cannot tell which package ${input} belongs to`);
    const pj = JSON.parse(readFileSync(join(SRC, dir, "package.json"), "utf8"));
    const local = !dir.split("/").includes("node_modules");
    if (!npm.has(dir)) npm.set(dir, { dir, name: pj.name || basename(dir), version: pj.version || "?", licence: typeof pj.license === "string" ? pj.license : (pj.licenses || []).map((l) => l.type).join(" OR "), users: new Set(), local });
    npm.get(dir).users.add(shipped);
    if (local && input.includes("/dist/")) {
      const inner = WORKSPACE_BUNDLES[input];
      const deps = Object.keys({ ...pj.dependencies, ...pj.devDependencies, ...pj.peerDependencies, ...pj.optionalDependencies });
      if (inner) await analyse(inner, shipped);
      else if (deps.length && input.endsWith(".js")) die(`${input} is a built file of a workspace package with dependencies; add its sources to WORKSPACE_BUNDLES in notices.mjs`);
    }
  }
}
for (const b of NPM_BUNDLES) await analyse(b, b.shipped);

const npmEntries = [];
for (const p of [...npm.values()].sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : a.version < b.version ? -1 : 1))) {
  const e = { name: p.name, version: p.version, licence: p.licence || "not stated", users: [...p.users].sort(), texts: [], notes: [], local: p.local };
  const files = licenceFiles(join(SRC, p.dir), false);
  for (const [f, t] of files) {
    const tt = textId(t, `${p.name} ${p.version}: ${f}`);
    tt.users.add(`npm ${p.name}`);
    e.texts.push(`[${tt.id}] ${f}`);
  }
  if (p.local) {
    e.notes.push(`Part of Bathysphere (${p.dir}).${files.some(([f]) => /^notice/i.test(f)) ? " Its NOTICE names code adapted from other projects." : ""}`);
  } else {
    e.source = `https://www.npmjs.com/package/${p.name}/v/${p.version}`;
    if (!p.licence) problems.push(`npm ${p.name} ${p.version} states no licence`);
    if (files.length === 0 && (!p.licence || needsText(p.licence))) {
      const a = allowed("npm", p.name, p.version);
      if (!a) problems.push(`npm ${p.name} ${p.version} (${p.licence}) ships no licence text`);
      else {
        for (const src of a.sources) {
          const t = src.startsWith("file:") ? readText(join(A.texts, src.slice(5))) : src.startsWith("path:") ? readText(join(SRC, p.dir, src.slice(5))) : null;
          if (!t) die(`licence-allowlist: ${src} (for npm ${p.name}) has no licence text`);
          const tt = textId(t, `${p.name} ${p.version}: ${src.slice(5)}`);
          tt.users.add(`npm ${p.name}`);
          e.texts.push(`[${tt.id}] ${src.slice(5)}`);
        }
        e.notes.push("The package ships no licence file (licence-allowlist.txt).");
      }
    }
  }
  npmEntries.push(e);
}

// --- Python ----------------------------------------------------------------------------------

const PY_NOTES = {
  cpython: [
    "The interpreter and its standard library. Doc/license.rst also lists the software CPython incorporates (libmpdec, expat, mimalloc and others) with their licences; Modules/_hacl/LICENSE is the notice of HACL*, whose hash functions it uses.",
    "The interpreter uses the device's glibc at run time. It is linked with the build machine's C start-up files: glibc's (LGPL-2.1-or-later, with glibc's exception that allows linking them into any program) and GCC's crtbegin, crtend and libgcc (GPL-3.0-or-later with the GCC Runtime Library Exception).",
  ],
  sqlite: ["SQLite is in the public domain: its authors give a blessing instead of a licence, so there is no text."],
};
const filesIn = (d) => (existsSync(d) ? readdirSync(d).sort() : []).flatMap((n) => (statSync(join(d, n)).isDirectory() ? filesIn(join(d, n)) : [join(d, n)]));
const pyEntries = [];
for (const raw of readFileSync(A["python-sources"], "utf8").split("\n")) {
  const line = raw.replace(/#.*/, "").trim();
  if (!line) continue;
  const [name, version, sha256, licence, , url] = line.split(/\s+/);
  if (!url) die(`${A["python-sources"]}: bad line: ${raw}`);
  const e = { name, version, licence, source: `${url} (SHA-256 ${sha256})`, users: ["share/bathysphere/python/"], texts: [], notes: PY_NOTES[name] || [] };
  const dir = join(A["python-licences"], name);
  for (const f of filesIn(dir)) {
    const t = readText(f);
    if (!t) die(`${f} is not a readable licence text`);
    const rel = relative(dir, f).split(sep).join("/");
    const tt = textId(t, `${name} ${version}: ${rel}`);
    tt.users.add(`python ${name}`);
    e.texts.push(`[${tt.id}] ${rel}`);
  }
  if (e.texts.length === 0 && needsText(licence)) problems.push(`python ${name} ${version} (${licence}) has no licence text in ${dir}`);
  pyEntries.push(e);
}

for (const [k, { used }] of allow) if (!used) warn(`allowlist entry ${k} matched nothing (remove it if the gap is gone)`);
if (problems.length) die(`licence problems:\n  ${problems.join("\n  ")}\n(fix the package, or list the gap in ${A.allowlist} with a comment saying why)`);

// --- output ----------------------------------------------------------------------------------

const L = [];
const rule = (c = "-") => L.push(c.repeat(78));
const entry = (kind, e) => {
  L.push(`${kind}: ${e.name} ${e.version}${e.local ? " (Bathysphere)" : ""}`);
  L.push(`  Licence: ${e.licence}`);
  if (e.source) L.push(`  Source: ${e.source}`);
  if (e.repository) L.push(`  Repository: ${e.repository}`);
  if (e.native) L.push(`  Native code: ${e.native.what}`);
  L.push(`  In: ${e.users.join(", ")}`);
  if (e.texts.length) L.push(`  Texts: ${e.texts.join(", ")}`);
  for (const n of e.notes) L.push(`  Note: ${n}`);
  L.push("");
};

L.push(`Bathysphere ${A.version}: third-party notices`);
rule("=");
L.push("");
L.push("Bathysphere is free software under the GNU General Public License, version 2 or (at your");
L.push("option) any later version; some parts are MIT or BSD-3-Clause. Those texts are the other");
L.push("files in this LICENSES/ folder. The exact source of this release is");
L.push(`bathysphere-${A.version}-src.tar.gz, published next to it.`);
L.push("");
L.push("This file lists the software by other people that is built into this release, the");
L.push("licence of each part, and the licence texts that came with it. Each entry says which");
L.push("shipped files contain it (In:) and which texts below apply (Texts:). Identical texts are");
L.push("printed once. Source links point to the exact published versions.");
L.push("");
L.push("bin/bathys-overlay also uses libraries of the device at run time (glibc, libgcc_s, libudev,");
L.push("libGL or libEGL, libX11), bin/bathys-helper uses glibc, libgcc_s and Linux-PAM (libpam), and");
L.push("share/bathysphere/python/ uses glibc. They are not part of this release.");
L.push("");
L.push("Contents");
L.push("  1. Toolchain libraries linked in");
L.push("  2. Rust crates");
L.push("  3. npm packages bundled into the web UI and the Steam shims");
L.push("  4. CPython and the libraries built into it");
L.push("  5. Licence texts");
L.push("");
const counts = (arr) => {
  const c = new Map();
  for (const e of arr) c.set(e.licence, (c.get(e.licence) || 0) + 1);
  return [...c].sort((a, b) => b[1] - a[1] || (a[0] < b[0] ? -1 : 1)).map(([l, n]) => `${n} x ${l}`);
};
L.push(`Summary: ${rustEntries.length} Rust crates, ${npmEntries.length} npm packages, ${tool.length} toolchain libraries, CPython and ${pyEntries.length - 1} libraries built into it, ${texts.size} distinct licence texts.`);
L.push("");
L.push("1. Toolchain libraries linked in");
rule();
L.push("");
for (const t of tool) {
  L.push(`Library: ${t.name}`);
  L.push(`  Licence: ${t.licence}`);
  L.push(`  In: ${t.users.join(", ") || "-"}`);
  L.push(`  Texts: ${t.texts.join(", ")}`);
  for (const n of t.notes || []) L.push(`  Note: ${n}`);
  L.push("");
}
L.push("2. Rust crates");
rule();
L.push("");
L.push("Licences: " + counts(rustEntries.filter((e) => !e.local)).join("; "));
L.push("");
for (const e of rustEntries) entry("Rust crate", e);
L.push("3. npm packages bundled into the web UI and the Steam shims");
rule();
L.push("");
for (const e of npmEntries) entry("npm package", e);
L.push("4. CPython and the libraries built into it");
rule();
L.push("");
for (const e of pyEntries) entry("Library", e);
L.push("5. Licence texts");
rule();
L.push("");
for (const t of [...texts.values()]) {
  const others = t.users.size - 1;
  L.push(`[${t.id}] ${t.label}${others > 0 ? ` (also used by ${others} other entr${others === 1 ? "y" : "ies"})` : ""}`);
  rule();
  L.push(t.text.trimEnd());
  L.push("");
  rule("=");
  L.push("");
}
writeFileSync(A.out, L.join("\n").replace(/\n+$/, "\n"));
warn(`wrote ${A.out}: ${rustEntries.length} crates, ${npmEntries.length} npm packages, ${texts.size} texts`);
