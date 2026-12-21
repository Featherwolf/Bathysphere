// SPDX-License-Identifier: MIT
/**
 * A plugin project on disk and the package it becomes (SPEC §3.1).
 *
 * ```
 * <project>/
 *   manifest.json            the plugin's manifest (§3.2), copied into the package as is
 *   src/main.tsx             the entry (or main.ts, main.jsx, main.js), bundled into the manifest's `main`
 *   assets/                  png, jpg/jpeg, webp, json, cube, txt (≤ 20 MiB), copied as is
 *   i18n/<lang>.json         string tables, copied as is
 *   plugin.json package.json *.py py_modules/   with a manifest `backend` (a Decky fork's Python backend), copied as is
 *   README.md LICENSE CHANGELOG.md
 *   package.json             optional "bathysphere": {"entry", "outDir"}
 *   dist/                    `bathys-plugin build` output: exactly the package's files
 *   .bathys/                 source map and other build byproducts (never packed)
 * ```
 */
import { existsSync, lstatSync, readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative, resolve, sep } from "node:path";
import { CliError, type Diagnostic } from "./diagnostics.js";

export const ENTRY_CANDIDATES = ["src/main.tsx", "src/main.ts", "src/main.jsx", "src/main.js"] as const;
/** A Decky fork's frontend entry (`build --decky`, SPEC §5.6). */
export const DECKY_ENTRY_CANDIDATES = ["src/index.tsx", "src/index.ts", "src/index.jsx", "src/index.js"] as const;
export const DOC_FILES = ["README.md", "LICENSE", "CHANGELOG.md"] as const;
/** §3.1 asset types. `jpeg` is accepted because §3.2 icons may end in `.jpeg`. */
export const ASSET_EXTENSIONS = new Set(["png", "jpg", "jpeg", "webp", "json", "cube", "txt"]);
export const MAX_ASSETS_BYTES = 20 * 1024 * 1024;
export const MAX_ENTRIES = 2000;
export const MAX_UNCOMPRESSED_BYTES = 50 * 1024 * 1024;
export const MAX_PATH_BYTES = 256;
/** A package-path segment (§3.2): no hidden, empty, `.` or `..` segments. */
const SEG = /^[A-Za-z0-9_-][A-Za-z0-9._-]*$/;

export interface ProjectOptions {
  /** Entry module, relative to the project (default: the first of {@link ENTRY_CANDIDATES}). */
  entry?: string;
  /** Build output directory, relative to the project (default `dist`). */
  outDir?: string;
  /** A Decky fork, bundled with @bathysphere/decky (`build --decky`, SPEC §5.6). */
  decky?: boolean;
}

export interface Project {
  root: string;
  manifestPath: string;
  /** Absolute entry module, if one exists. */
  entry: string | undefined;
  /** Absolute build output directory (the unpacked package). */
  outDir: string;
  /** Absolute directory for build byproducts (source map, test bundles). */
  workDir: string;
  packageJson: Record<string, unknown> | undefined;
  /** A Decky fork (`build --decky`). */
  decky?: boolean;
}

function readJsonObject(path: string): Record<string, unknown> | undefined {
  if (!existsSync(path)) return undefined;
  try {
    const v: unknown = JSON.parse(readFileSync(path, "utf8"));
    return v && typeof v === "object" && !Array.isArray(v) ? (v as Record<string, unknown>) : undefined;
  } catch {
    return undefined;
  }
}

/** Is `child` inside `parent` (or equal to it)? */
export function isInside(parent: string, child: string): boolean {
  const r = relative(parent, child);
  return r === "" || (!r.startsWith("..") && !r.startsWith(sep) && !/^[A-Za-z]:/.test(r));
}

/** Loads the project in `dir` (a directory with `manifest.json`). */
export function loadProject(dir: string, opts: ProjectOptions = {}): Project {
  const root = resolve(dir);
  if (!existsSync(root) || !statSync(root).isDirectory()) throw new CliError(`${root} is not a directory`);
  const manifestPath = join(root, "manifest.json");
  if (!existsSync(manifestPath)) throw new CliError(`no manifest.json in ${root} (is this a plugin project? \`bathys-plugin create <dir>\` makes one)`);
  const packageJson = readJsonObject(join(root, "package.json"));
  const cfg = (packageJson?.bathysphere && typeof packageJson.bathysphere === "object" ? packageJson.bathysphere : {}) as Record<string, unknown>;
  const entryRel = opts.entry ?? (typeof cfg.entry === "string" ? cfg.entry : undefined);
  let entry: string | undefined;
  if (entryRel !== undefined) {
    entry = resolve(root, entryRel);
    if (!existsSync(entry)) throw new CliError(`the entry ${entryRel} does not exist`);
  } else {
    const found = (opts.decky ? DECKY_ENTRY_CANDIDATES : ENTRY_CANDIDATES).find((c) => existsSync(join(root, c)));
    entry = found ? join(root, found) : undefined;
  }
  const outRel = opts.outDir ?? (typeof cfg.outDir === "string" ? cfg.outDir : "dist");
  const outDir = resolve(root, outRel);
  if (outDir === root || !isInside(root, outDir)) throw new CliError(`the output directory must be inside the project and not the project itself (got ${outRel})`);
  for (const reserved of ["src", "assets", "i18n", "node_modules", ".git"]) {
    if (isInside(join(root, reserved), outDir)) throw new CliError(`the output directory cannot be ${reserved}/ or inside it`);
  }
  if (entry && isInside(outDir, entry)) throw new CliError("the entry is inside the output directory");
  return { root, manifestPath, entry, outDir, workDir: join(root, ".bathys"), packageJson, ...(opts.decky ? { decky: true } : {}) };
}

/** One file that goes into the package: its package path and where it comes from. */
export interface PackageSource {
  path: string;
  abs: string;
  size: number;
}

/** Sniffs image and binary types from magic bytes (as tools/review does). */
export function sniff(buf: Uint8Array): string {
  const b = Buffer.from(buf.buffer, buf.byteOffset, buf.byteLength);
  if (b.length >= 8 && b.subarray(0, 8).equals(Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]))) return "png";
  if (b.length >= 3 && b[0] === 0xff && b[1] === 0xd8 && b[2] === 0xff) return "jpg";
  if (b.length >= 12 && b.subarray(0, 4).toString("ascii") === "RIFF" && b.subarray(8, 12).toString("ascii") === "WEBP") return "webp";
  if (b.length >= 4 && b[0] === 0x7f && b.subarray(1, 4).toString("ascii") === "ELF") return "elf";
  if (b.length >= 2 && b[0] === 0x4d && b[1] === 0x5a) return "pe";
  if (b.length >= 4 && b[0] === 0x00 && b.subarray(1, 4).toString("ascii") === "asm") return "wasm";
  if (b.length >= 4 && [0xcafebabe, 0xfeedface, 0xfeedfacf, 0xcefaedfe, 0xcffaedfe].includes(b.readUInt32BE(0))) return "macho";
  if (b.length >= 2 && b[0] === 0x1f && b[1] === 0x8b) return "gzip";
  if (b.length >= 4 && b.subarray(0, 4).toString("binary") === "PK\u0003\u0004") return "zip";
  return isUtf8Text(b) ? "text" : "binary";
}

/** UTF-8 without NUL bytes. */
export function isUtf8Text(b: Uint8Array): boolean {
  if (b.includes(0)) return false;
  try {
    new TextDecoder("utf-8", { fatal: true }).decode(b);
    return true;
  } catch {
    return false;
  }
}

function checkName(rel: string, diags: Diagnostic[]): boolean {
  const segs = rel.split("/");
  const bad = segs.find((s) => !SEG.test(s));
  if (bad !== undefined) {
    diags.push({ severity: "error", code: "package.bad-path", file: rel, message: `"${bad}" is not a valid package path segment ([A-Za-z0-9_-] then [A-Za-z0-9._-]; SPEC §3.1, §3.2)` });
    return false;
  }
  if (Buffer.byteLength(rel) > MAX_PATH_BYTES) {
    diags.push({ severity: "error", code: "package.bad-path", file: rel, message: `the path is longer than ${MAX_PATH_BYTES} bytes` });
    return false;
  }
  return true;
}

/** Walks `dir` (a project subdirectory) for package files; hidden files are skipped with a note. */
function walk(root: string, sub: string, out: PackageSource[], diags: Diagnostic[], filter?: (rel: string) => boolean): void {
  const abs = join(root, sub);
  if (!existsSync(abs)) return;
  const st = lstatSync(abs);
  if (st.isSymbolicLink()) {
    diags.push({ severity: "error", code: "package.symlink", file: sub, message: "symbolic links cannot be packed (SPEC §3.1: regular files and directories only)" });
    return;
  }
  if (!st.isDirectory()) {
    diags.push({ severity: "error", code: "package.bad-path", file: sub, message: `${sub} must be a directory` });
    return;
  }
  const names = readdirSync(abs).sort();
  for (const name of names) {
    const rel = `${sub}/${name}`;
    const p = join(root, rel);
    const s = lstatSync(p);
    if (name.startsWith(".")) {
      diags.push({ severity: "info", code: "package.hidden-skipped", file: rel, message: "hidden file or directory left out of the package" });
      continue;
    }
    if (s.isSymbolicLink()) {
      diags.push({ severity: "error", code: "package.symlink", file: rel, message: "symbolic links cannot be packed (SPEC §3.1: regular files and directories only)" });
      continue;
    }
    if (s.isDirectory()) {
      if (checkName(rel, diags)) walk(root, rel, out, diags, filter);
      continue;
    }
    if (!s.isFile()) {
      diags.push({ severity: "error", code: "package.special-entry", file: rel, message: "devices, fifos and sockets cannot be packed" });
      continue;
    }
    if (filter && !filter(rel)) continue;
    if (checkName(rel, diags)) out.push({ path: rel, abs: p, size: s.size });
  }
}

/**
 * The files that come from the project as they are (not built): `manifest.json`, `assets/**`,
 * `i18n/*.json` and the docs, and with a `backend` (a Decky fork's Python backend, SPEC §3.1) its
 * `plugin.json` and `package.json`, the `.py` files beside the manifest, `py_modules/**` and what `defaults/` holds, at the
 * package root as Decky's build puts it, with a warning for each other folder (not packed, §5.6). Content checks (asset types, i18n JSON) are in
 * {@link checkStaticFiles}.
 */
export function collectStaticFiles(project: Project, backend = false): { files: PackageSource[]; diagnostics: Diagnostic[] } {
  const diags: Diagnostic[] = [];
  const files: PackageSource[] = [];
  const st = lstatSync(project.manifestPath);
  if (st.isSymbolicLink() || !st.isFile()) diags.push({ severity: "error", code: "package.symlink", file: "manifest.json", message: "manifest.json must be a regular file" });
  else files.push({ path: "manifest.json", abs: project.manifestPath, size: st.size });
  walk(project.root, "assets", files, diags);
  if (backend) {
    for (const name of readdirSync(project.root).sort().filter((n) => n === "plugin.json" || n === "package.json" || n.endsWith(".py"))) {
      const s = lstatSync(join(project.root, name));
      if (s.isFile() && checkName(name, diags)) files.push({ path: name, abs: join(project.root, name), size: s.size });
    }
    walk(project.root, "py_modules", files, diags);
    // §5.6: nothing else of the backend's is packed, so a folder it reads would be missing when it runs.
    const built = new Set(["src", "node_modules", "assets", "i18n", "py_modules", "defaults", relative(project.root, project.outDir)]);
    for (const name of readdirSync(project.root).sort()) {
      if (name.startsWith(".") || built.has(name) || !lstatSync(join(project.root, name)).isDirectory()) continue;
      diags.push({ severity: "warning", code: "package.backend-folder-left-out", file: name, message: `${name}/ is not packed: with a backend, build copies only plugin.json, package.json, the .py files beside the manifest, py_modules/ and what defaults/ holds (SPEC §5.6), so a backend that reads ${name}/ fails when it runs` });
    }
  }
  const i18n = join(project.root, "i18n");
  if (existsSync(i18n)) {
    walk(project.root, "i18n", files, diags, (rel) => {
      if (/^i18n\/[^/]+\.json$/.test(rel)) return true;
      diags.push({ severity: "warning", code: "package.unexpected-file", file: rel, message: "only i18n/<lang>.json files are packed (SPEC §3.1); left out" });
      return false;
    });
  }
  for (const doc of DOC_FILES) {
    const p = join(project.root, doc);
    if (!existsSync(p)) continue;
    const s = lstatSync(p);
    if (s.isSymbolicLink() || !s.isFile()) {
      diags.push({ severity: "error", code: "package.symlink", file: doc, message: `${doc} must be a regular file` });
      continue;
    }
    files.push({ path: doc, abs: p, size: s.size });
  }
  if (!existsSync(join(project.root, "LICENSE")) && !(backend && existsSync(join(project.root, "defaults", "LICENSE")))) {
    const alt = ["LICENSE.md", "LICENSE.txt", "LICENCE", "COPYING"].find((n) => existsSync(join(project.root, n)));
    diags.push({ severity: "warning", code: "package.license-missing", file: "LICENSE", message: `no LICENSE file; the catalog requires one (SPEC §3.1)${alt ? ` (rename ${alt} to LICENSE: only that name is packed)` : ""}` });
  }
  if (!existsSync(join(project.root, "README.md"))) {
    diags.push({ severity: "warning", code: "package.readme-missing", file: "README.md", message: "no README.md; the catalog requires one (SPEC §3.1)" });
  }
  if (backend) {
    // Decky's build copies what defaults/ holds to the plugin's root (§5.6), where the backend reads it.
    const defaults: PackageSource[] = [];
    walk(project.root, "defaults", defaults, diags);
    for (const f of defaults) {
      const path = f.path.slice("defaults/".length);
      if (files.some((x) => x.path === path)) {
        diags.push({ severity: "error", code: "package.bad-path", file: f.path, message: `${f.path} would be packed as ${path}, which the package already holds` });
      } else files.push({ ...f, path });
    }
  }
  return { files, diagnostics: diags };
}

/**
 * Content rules for package files (§3.1, and what tools/review checks): asset types and magic
 * bytes, the 20 MiB asset limit, i18n tables are JSON objects, no compiled binaries, docs are text.
 */
export function checkStaticFiles(files: readonly { path: string; data: Uint8Array }[]): Diagnostic[] {
  const diags: Diagnostic[] = [];
  let assetBytes = 0;
  for (const f of files) {
    const kind = sniff(f.data);
    if (["elf", "pe", "macho", "wasm"].includes(kind)) {
      diags.push({ severity: "error", code: "package.executable", file: f.path, message: `a compiled ${kind} binary cannot be packed; plugins run only their bundled main module in the sandbox` });
      continue;
    }
    if (f.path.startsWith("assets/")) {
      assetBytes += f.data.byteLength;
      const dot = f.path.lastIndexOf(".");
      const ext = dot > f.path.lastIndexOf("/") ? f.path.slice(dot + 1) : "";
      if (!ASSET_EXTENSIONS.has(ext)) {
        diags.push({ severity: "error", code: "package.asset-type", file: f.path, message: `asset type "${ext ? `.${ext}` : "(none)"}" is not allowed (SPEC §3.1: png, jpg, webp, json, cube, txt; lowercase)` });
      } else if (["png", "jpg", "jpeg", "webp"].includes(ext) && kind !== (ext === "jpeg" ? "jpg" : ext)) {
        diags.push({ severity: "error", code: "package.asset-mismatch", file: f.path, message: `a file named .${ext} that is really ${kind}` });
      } else if (["json", "cube", "txt"].includes(ext) && kind !== "text") {
        diags.push({ severity: "error", code: "package.asset-mismatch", file: f.path, message: `a .${ext} asset that is not UTF-8 text` });
      } else if (ext === "json") {
        try {
          JSON.parse(Buffer.from(f.data).toString("utf8"));
        } catch (e) {
          diags.push({ severity: "error", code: "package.json", file: f.path, message: `not valid JSON: ${e instanceof Error ? e.message : String(e)}` });
        }
      }
    } else if (f.path.startsWith("i18n/")) {
      try {
        const v: unknown = JSON.parse(Buffer.from(f.data).toString("utf8"));
        if (!v || typeof v !== "object" || Array.isArray(v)) throw new Error("the string table must be a JSON object");
      } catch (e) {
        diags.push({ severity: "error", code: "package.json", file: f.path, message: `i18n table is not a JSON object: ${e instanceof Error ? e.message : String(e)}` });
      }
    } else if ((DOC_FILES as readonly string[]).includes(f.path) && kind !== "text") {
      diags.push({ severity: "error", code: "package.not-text", file: f.path, message: `${f.path} must be UTF-8 text` });
    }
  }
  if (assetBytes > MAX_ASSETS_BYTES) {
    diags.push({ severity: "error", code: "package.too-large", file: "assets", message: `assets/ holds ${assetBytes} bytes; at most 20 MiB (SPEC §3.1)` });
  }
  return diags;
}

/** Paths that differ only in ASCII case (bathys-store refuses them). */
export function caseClashes(paths: Iterable<string>): [string, string][] {
  const seen = new Map<string, string>();
  const out: [string, string][] = [];
  for (const p of paths) {
    const k = p.replace(/[A-Z]/g, (c) => c.toLowerCase());
    const prev = seen.get(k);
    if (prev !== undefined && prev !== p) out.push([prev, p]);
    else seen.set(k, p);
  }
  return out;
}
