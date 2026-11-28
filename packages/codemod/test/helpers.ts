// SPDX-License-Identifier: MIT
// Shared helpers for the codemod tests: paths, a scratch directory under .test-out/, bathys-plugin
// runs, and a fake-host session around a built plugin.
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, lstatSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";

/** packages/codemod (the tests run from .test-out/). */
export const PKG = resolve(dirname(fileURLToPath(import.meta.url)), "..");
export const REPO = resolve(PKG, "..", "..");
export const FIXTURES = join(PKG, "test", "fixtures");
export const SNAPSHOTS = join(PKG, "test", "snapshots");
export const CLI = join(PKG, "dist", "cli.js");

const require = createRequire(import.meta.url);
export const PLUGIN_CLI = join(dirname(require.resolve("@bathysphere/plugin-cli/package.json")), "dist", "cli.js");

/** A fresh directory under .test-out/work/ (inside the repository, so @bathysphere/sdk resolves). */
export function workDir(name: string): string {
  const d = join(PKG, ".test-out", "work", name);
  rmSync(d, { recursive: true, force: true });
  mkdirSync(dirname(d), { recursive: true });
  return d;
}

export interface Run {
  status: number | null;
  stdout: string;
  stderr: string;
  json?: any;
}

export function run(cmd: string, args: string[], cwd = PKG, env: NodeJS.ProcessEnv = process.env): Run {
  const r = spawnSync(cmd, args, { cwd, encoding: "utf8", maxBuffer: 64 * 1024 * 1024, timeout: 600_000, env });
  let json: unknown;
  try {
    json = JSON.parse(r.stdout);
  } catch {
    json = undefined;
  }
  return { status: r.status, stdout: r.stdout, stderr: r.stderr, ...(json !== undefined ? { json } : {}) };
}

export function codemod(args: string[]): Run {
  return run(process.execPath, [CLI, ...args]);
}

/** `bathys-plugin <command> <dir> --json` (validate without tools/review: it is checked separately). */
export function pluginCli(command: "build" | "validate" | "test", dir: string, extra: string[] = []): Run {
  const json = command === "test" ? [] : ["--json"];
  return run(process.execPath, [PLUGIN_CLI, command, dir, ...json, ...extra], dir);
}

export function errorsOf(r: Run): string[] {
  const diags: Array<{ severity: string; message: string; file?: string; line?: number; code?: string }> = r.json?.diagnostics ?? [];
  return diags.filter((d) => d.severity === "error").map((d) => `${d.file ?? ""}${d.line ? `:${d.line}` : ""} ${d.message} [${d.code ?? ""}]`);
}

/** A digest of every file below `dir` (paths, sizes, mtimes and contents): proof that a directory was not touched. */
export function treeDigest(dir: string): string {
  const h = createHash("sha256");
  const walk = (d: string): void => {
    for (const name of readdirSync(d).sort()) {
      if (name === "node_modules" || name === ".git") continue;
      const p = join(d, name);
      const st = lstatSync(p);
      h.update(`${relative(dir, p).split(sep).join("/")}\0${st.size}\0${st.mtimeMs}\0`);
      if (st.isDirectory()) walk(p);
      else if (st.isFile()) h.update(readFileSync(p));
    }
  };
  walk(dir);
  return h.digest("hex");
}

export function runtimeBuilt(): boolean {
  return existsSync(join(REPO, "target", "release", "bathys-runtime")) || existsSync(join(REPO, "target", "debug", "bathys-runtime"));
}

/** Compares `actual` with test/snapshots/<name>; UPDATE_SNAPSHOTS=1 writes it instead. */
export function snapshot(name: string, actual: string): { ok: boolean; expected?: string; written?: boolean } {
  const file = join(SNAPSHOTS, name);
  if (process.env.UPDATE_SNAPSHOTS === "1" || !existsSync(file)) {
    mkdirSync(SNAPSHOTS, { recursive: true });
    writeFileSync(file, actual);
    return { ok: true, written: true };
  }
  const expected = readFileSync(file, "utf8");
  return { ok: expected === actual, expected };
}

/** A digest of the files' paths and bytes under `dir` (no times; node_modules and .git left out). */
export function contentDigest(dir: string): string {
  const h = createHash("sha256");
  const walk = (d: string): void => {
    for (const name of readdirSync(d).sort()) {
      if (name === "node_modules" || name === ".git") continue;
      const p = join(d, name);
      const st = lstatSync(p);
      if (st.isDirectory()) walk(p);
      else if (st.isFile()) h.update(`${relative(dir, p).split(sep).join("/")}\0${st.size}\0`).update(readFileSync(p));
    }
  };
  walk(dir);
  return h.digest("hex");
}

/**
 * Is `digest` the pinned revision of input `name` (test/snapshots/inputs.json)? UPDATE_SNAPSHOTS=1
 * (or no pin yet) records it.
 */
export function pinnedInput(name: string, digest: string): { ok: true } | { ok: false; why: string } {
  const file = join(SNAPSHOTS, "inputs.json");
  const pins = existsSync(file) ? (JSON.parse(readFileSync(file, "utf8")) as Record<string, string>) : {};
  if (process.env.UPDATE_SNAPSHOTS === "1" || pins[name] === undefined) {
    pins[name] = digest;
    mkdirSync(SNAPSHOTS, { recursive: true });
    writeFileSync(file, `${JSON.stringify(Object.fromEntries(Object.entries(pins).sort(([a], [b]) => a.localeCompare(b))), null, 2)}\n`);
    return { ok: true };
  }
  if (pins[name] === digest) return { ok: true };
  return { ok: false, why: `${name} is not the pinned revision (content ${digest.slice(0, 12)}, pinned ${pins[name]!.slice(0, 12)}); UPDATE_SNAPSHOTS=1 re-pins it` };
}

/** The first differing line of two texts, for assertion messages. */
export function firstDiff(a: string, b: string): string {
  const la = a.split("\n");
  const lb = b.split("\n");
  for (let i = 0; i < Math.max(la.length, lb.length); i++) {
    if (la[i] !== lb[i]) return `line ${i + 1}:\n  expected: ${lb[i] ?? "(end)"}\n  actual:   ${la[i] ?? "(end)"}`;
  }
  return "(identical)";
}
