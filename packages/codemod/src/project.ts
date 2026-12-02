// SPDX-License-Identifier: MIT
/**
 * Reads a Decky plugin source directory (read-only): plugin.json, package.json, the frontend entry
 * (rollup's `input`, by default src/index.tsx), main.py, py_modules, assets, defaults, bin, docs.
 */
import { existsSync, lstatSync, readdirSync, readFileSync, statSync } from "node:fs";
import { dirname, extname, join, relative, resolve, sep } from "node:path";

export type JsonObject = Record<string, unknown>;

export interface DeckyProject {
  /** Absolute path of the plugin directory. */
  root: string;
  pluginJson: JsonObject | undefined;
  packageJson: JsonObject | undefined;
  /** The frontend entry, absolute. */
  entry: string | undefined;
  /** Every file below root (relative, `/`-separated), without node_modules, .git, dist and out. */
  files: string[];
  /** main.py's text, when present. */
  mainPy: string | undefined;
  /** Other Python files outside py_modules (backend/*.py and the like), relative. */
  pythonFiles: string[];
  /** Top-level entries of py_modules/. */
  pyModules: string[];
  /** Files under assets/ (relative to root). */
  assets: string[];
  /** Files under defaults/ and bin/ (relative to root). */
  extraDirs: Record<string, string[]>;
  license: string | undefined;
  readme: string | undefined;
  changelog: string | undefined;
  /** Which frontend API the plugin uses. */
  api: "@decky/api" | "decky-frontend-lib" | "mixed" | "unknown";
  /** Decky plugin.json flags (`root`, `debug`, `_root`). */
  flags: string[];
}

/** Directories a conversion never reads: dependencies, build outputs and tool caches. */
const SKIP_DIRS = new Set([
  "node_modules", ".git", "dist", "out", ".pnpm-store", "__pycache__", ".venv", "venv", ".test-out", ".bathys", ".ruff_cache", ".mypy_cache",
  ".pytest_cache",
]);
const MAX_FILES = 20000;

function walk(root: string, dir: string, out: string[]): void {
  if (out.length >= MAX_FILES) return;
  let names: string[];
  try {
    names = readdirSync(dir).sort();
  } catch {
    return;
  }
  for (const name of names) {
    if (out.length >= MAX_FILES) return;
    const p = join(dir, name);
    let st;
    try {
      st = lstatSync(p);
    } catch {
      continue;
    }
    if (st.isSymbolicLink()) continue;
    if (st.isDirectory()) {
      if (SKIP_DIRS.has(name)) continue;
      walk(root, p, out);
    } else if (st.isFile()) {
      out.push(relative(root, p).split(sep).join("/"));
    }
  }
}

function readJson(path: string): JsonObject | undefined {
  try {
    const v = JSON.parse(readFileSync(path, "utf8")) as unknown;
    return typeof v === "object" && v !== null && !Array.isArray(v) ? (v as JsonObject) : undefined;
  } catch {
    return undefined;
  }
}

function readText(path: string): string | undefined {
  try {
    return readFileSync(path, "utf8");
  } catch {
    return undefined;
  }
}

const ENTRY_CANDIDATES = ["src/index.tsx", "src/index.ts", "src/index.jsx", "src/index.js", "src/main.tsx", "src/main.ts", "index.tsx", "index.ts", "index.js"];

/** rollup.config.js `input: "…"` when it is a plain string. */
function rollupInput(root: string): string | undefined {
  for (const name of ["rollup.config.js", "rollup.config.mjs", "rollup.config.ts"]) {
    const text = readText(join(root, name));
    if (!text) continue;
    const m = /\binput\s*:\s*["'`]([^"'`]+)["'`]/.exec(text);
    if (m?.[1]) {
      const p = resolve(root, m[1]);
      if (existsSync(p)) return p;
    }
  }
  return undefined;
}

/**
 * The files of a Decky plugin directory a conversion reads (relative POSIX paths, sorted by
 * directory walk): symlinks and the directories in SKIP_DIRS (dependencies, build outputs, tool
 * caches) are left out.
 */
export function projectFiles(dir: string): string[] {
  const root = resolve(dir);
  const files: string[] = [];
  walk(root, root, files);
  return files;
}

export function readProject(dir: string): DeckyProject {
  const root = resolve(dir);
  if (!existsSync(root) || !statSync(root).isDirectory()) throw new Error(`${dir} is not a directory`);
  const files = projectFiles(root);
  const pluginJson = readJson(join(root, "plugin.json"));
  const packageJson = readJson(join(root, "package.json"));
  let entry = rollupInput(root);
  if (!entry) {
    for (const c of ENTRY_CANDIDATES) {
      const p = join(root, c);
      if (existsSync(p)) {
        entry = p;
        break;
      }
    }
  }
  const deps = { ...(packageJson?.dependencies as JsonObject | undefined), ...(packageJson?.devDependencies as JsonObject | undefined) };
  const hasNew = "@decky/api" in deps || "@decky/ui" in deps;
  const hasOld = "decky-frontend-lib" in deps;
  const api = hasNew && hasOld ? "mixed" : hasNew ? "@decky/api" : hasOld ? "decky-frontend-lib" : "unknown";
  const flags = Array.isArray(pluginJson?.flags) ? (pluginJson!.flags as unknown[]).filter((f): f is string => typeof f === "string") : [];
  const pyModules = files.filter((f) => f.startsWith("py_modules/")).map((f) => f.split("/")[1]!).filter((v, i, a) => a.indexOf(v) === i);
  const pythonFiles = files.filter((f) => extname(f) === ".py" && f !== "main.py" && !f.startsWith("py_modules/") && !f.startsWith("tests/") && !f.startsWith("test/"));
  const extraDirs: Record<string, string[]> = {};
  for (const d of ["defaults", "bin", "backend"]) {
    const list = files.filter((f) => f.startsWith(`${d}/`));
    if (list.length) extraDirs[d] = list;
  }
  const licenseName = files.find((f) => /^(LICEN[CS]E|COPYING)(\.(md|txt))?$/i.test(f));
  const readmeName = files.find((f) => /^README(\.md)?$/i.test(f));
  const changelogName = files.find((f) => /^CHANGELOG(\.md)?$/i.test(f));
  return {
    root,
    pluginJson,
    packageJson,
    entry,
    files,
    mainPy: readText(join(root, "main.py")),
    pythonFiles,
    pyModules,
    assets: files.filter((f) => f.startsWith("assets/")),
    extraDirs,
    license: licenseName ? readText(join(root, licenseName)) : undefined,
    readme: readmeName ? readText(join(root, readmeName)) : undefined,
    changelog: changelogName ? readText(join(root, changelogName)) : undefined,
    api,
    flags,
  };
}

export const SOURCE_EXTENSIONS = [".tsx", ".ts", ".jsx", ".js", ".mjs", ".cjs"];

/** Resolves a relative import from `fromFile` to a file, the way rollup/TypeScript would. */
export function resolveImport(fromFile: string, spec: string): string | undefined {
  const base = resolve(dirname(fromFile), spec);
  const isFile = (p: string): boolean => {
    try {
      return statSync(p).isFile();
    } catch {
      return false;
    }
  };
  if (isFile(base)) return base;
  // TypeScript lets "./x.js" name x.ts.
  const ext = extname(base);
  if ([".js", ".jsx", ".mjs", ".cjs"].includes(ext)) {
    for (const e of [".ts", ".tsx", ".mts", ".cts"]) {
      const p = base.slice(0, -ext.length) + e;
      if (isFile(p)) return p;
    }
  }
  for (const e of [...SOURCE_EXTENSIONS, ".json", ".d.ts"]) {
    if (isFile(base + e)) return base + e;
  }
  for (const e of SOURCE_EXTENSIONS) {
    const p = join(base, `index${e}`);
    if (isFile(p)) return p;
  }
  return undefined;
}

export function toPosix(p: string): string {
  return p.split(sep).join("/");
}
