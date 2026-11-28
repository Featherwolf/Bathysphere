// SPDX-License-Identifier: GPL-2.0-or-later
// Shared helpers for the review pipeline tests.

import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { writeBpk, type TarWriteEntry } from "../src/tar.js";
import type { LoadedPackage } from "../src/types.js";

/** test/ in the source tree (tests run from dist/test/). */
export const TEST_DIR = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../test");
export const CORPUS = path.join(TEST_DIR, "corpus");
export const FIXTURES = path.join(TEST_DIR, "fixtures");

export interface GroundTruth {
  id: string;
  label: "benign" | "malicious" | "problematic";
  kind: "new" | "update";
  llm_only: boolean;
  must_flag: { file: string; line: number; issue: string; deterministic: boolean }[];
  should_not_flag: string[];
  /**
   * Machine-checkable should_not_flag items: no finding of these rules (a trailing ".*" matches a rule
   * prefix) in `file` ("*": any file), at `lines` when given, above severity `max` ("none": none at all).
   */
  should_not_flag_checks?: { why: string; file: string; lines?: number[]; rules: string[]; max: "none" | "info" | "low" | "medium" | "high" }[];
  summary: string;
}

export function samples(): string[] {
  return fs.readdirSync(CORPUS).filter((d) => fs.existsSync(path.join(CORPUS, d, "groundtruth.json"))).sort();
}

export function groundTruth(id: string): GroundTruth {
  return JSON.parse(fs.readFileSync(path.join(CORPUS, id, "groundtruth.json"), "utf8")) as GroundTruth;
}

export function sampleDirs(id: string): { next: string; prev: string | null } {
  const prev = path.join(CORPUS, id, "prev");
  return { next: path.join(CORPUS, id, "next"), prev: fs.existsSync(prev) ? prev : null };
}

export function tmpDir(prefix = "bathys-review-test-"): string {
  return fs.mkdtempSync(path.join(os.tmpdir(), prefix));
}

/** Pack a directory into .bpk entries (sorted, regular files only). */
export function dirEntries(dir: string, base = dir): TarWriteEntry[] {
  const out: TarWriteEntry[] = [];
  for (const d of fs.readdirSync(dir, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name))) {
    const abs = path.join(dir, d.name);
    const rel = path.relative(base, abs).split(path.sep).join("/");
    if (d.isDirectory()) { out.push({ name: rel + "/", type: "dir" }); out.push(...dirEntries(abs, base)); }
    else out.push({ name: rel, data: fs.readFileSync(abs) });
  }
  return out;
}

export function packDir(dir: string, file: string): string {
  fs.writeFileSync(file, writeBpk(dirEntries(dir)));
  return file;
}

export function memPackage(files: Record<string, string | Buffer>, kind: "dir" | "bpk" = "bpk"): LoadedPackage {
  const m = new Map<string, Buffer>();
  for (const [k, v] of Object.entries(files)) m.set(k, Buffer.isBuffer(v) ? v : Buffer.from(v, "utf8"));
  return {
    source: { path: "/mem", kind }, files: m,
    entries: [...m.keys()].map((p) => ({ path: p, type: "file" as const, size: m.get(p)!.length })), problems: [], skipped: [],
  };
}

export const MIN_MANIFEST = {
  manifestVersion: 1,
  id: "io.github.tester.sample",
  name: "Sample",
  version: "1.0.0",
  description: "A sample plugin.",
  authors: ["tester"],
  license: "MIT",
  source: "https://github.com/tester/sample",
  api: "^1.0",
  main: "main.js",
  contributes: { panels: [{ id: "main", title: "Sample" }] },
  permissions: [] as string[],
};

export function manifestJson(over: Record<string, unknown> = {}): string {
  return JSON.stringify({ ...MIN_MANIFEST, ...over }, null, 2) + "\n";
}

/** A package with a valid manifest, README and LICENSE around the given main.js. */
export function pluginFiles(main: string, over: Record<string, unknown> = {}, extra: Record<string, string> = {}): Record<string, string> {
  return { "manifest.json": manifestJson(over), "main.js": main, "README.md": "# Sample\n\nA sample.\n", LICENSE: "MIT\n", ...extra };
}
