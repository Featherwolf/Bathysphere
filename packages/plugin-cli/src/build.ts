// SPDX-License-Identifier: MIT
/**
 * `bathys-plugin build`: every check of `validate`, then the package directory (`dist/` by
 * default) holding exactly the package's files: `manifest.json`, the bundled main module,
 * `assets/`, `i18n/` and the docs. The source map goes to `.bathys/<main>.map`, outside the
 * package. The directory is replaced in one rename, so a running dev host never reads a
 * half-written package.
 */
import { chmodSync, existsSync, mkdirSync, mkdtempSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join, relative } from "node:path";
import { analyze, type Analysis } from "./analyze.js";
import { gzip } from "./deflate.js";
import { hasErrors } from "./diagnostics.js";
import type { Project } from "./project.js";

export interface BuildOptions {
  /** Run tools/review when available (default false for build). */
  review?: boolean;
  verbose?: boolean;
}

export interface SizeReport {
  main: { path: string; bytes: number; gzipBytes: number };
  /** Largest contributors to the main module. */
  inputs: { path: string; bytes: number }[];
  /** Bytes of the main module from the project's own sources, and from dependencies. */
  ownBytes: number;
  dependencyBytes: number;
  assetsBytes: number;
  packageBytes: number;
  files: number;
}

export interface BuildResult extends Analysis {
  /** The package directory was written. */
  written: boolean;
  /** Where the source map was written. */
  sourceMap?: string;
  size?: SizeReport;
}

/** Writes `files` as the contents of `dir`, replacing it in one rename. */
export function writeDirAtomically(dir: string, files: ReadonlyMap<string, Uint8Array>, scratchParent: string): void {
  mkdirSync(scratchParent, { recursive: true });
  const stage = mkdtempSync(join(scratchParent, "out-"));
  try {
    for (const [p, data] of files) {
      const to = join(stage, p);
      mkdirSync(dirname(to), { recursive: true });
      writeFileSync(to, data);
    }
    chmodSync(stage, 0o755); // mkdtemp makes it 0700
    let trash: string | undefined;
    if (existsSync(dir)) {
      trash = `${stage}.old`;
      renameSync(dir, trash);
    }
    mkdirSync(dirname(dir), { recursive: true });
    renameSync(stage, dir);
    if (trash) rmSync(trash, { recursive: true, force: true });
  } catch (e) {
    rmSync(stage, { recursive: true, force: true });
    throw e;
  }
}

/** A bundle input as a reader expects it: `node_modules/` paths from the package name on. */
export function prettyInput(p: string): string {
  const i = p.lastIndexOf("node_modules/");
  if (i >= 0) return p.slice(i + "node_modules/".length);
  const sdk = p.lastIndexOf("packages/sdk/");
  if (p.startsWith("../") && sdk >= 0) return `@bathysphere/sdk/${p.slice(sdk + "packages/sdk/".length)}`;
  return p;
}

export function sizeReport(a: Analysis): SizeReport | undefined {
  if (!a.files || !a.summary || !a.bundle?.code) return undefined;
  const main = a.summary.main;
  let assetsBytes = 0;
  let packageBytes = 0;
  for (const [p, d] of a.files) {
    packageBytes += d.byteLength;
    if (p.startsWith("assets/")) assetsBytes += d.byteLength;
  }
  let ownBytes = 0;
  let dependencyBytes = 0;
  for (const i of a.bundle.inputs) {
    if (i.path.includes("node_modules/") || i.path.startsWith("../")) dependencyBytes += i.bytesInOutput;
    else ownBytes += i.bytesInOutput;
  }
  return {
    main: { path: main, bytes: a.bundle.code.byteLength, gzipBytes: gzip(a.bundle.code).byteLength },
    ownBytes,
    dependencyBytes,
    inputs: a.bundle.inputs.slice(0, 10).map((i) => ({ path: prettyInput(i.path), bytes: i.bytesInOutput })),
    assetsBytes,
    packageBytes,
    files: a.files.size,
  };
}

export async function buildProject(project: Project, opts: BuildOptions = {}): Promise<BuildResult> {
  const a = await analyze(project, { review: opts.review ?? false, ...(opts.verbose !== undefined ? { verbose: opts.verbose } : {}) });
  if (hasErrors(a.diagnostics) || !a.files || !a.summary) return { ...a, written: false };
  writeDirAtomically(project.outDir, a.files, project.workDir);
  let sourceMap: string | undefined;
  if (a.bundle?.map) {
    sourceMap = join(project.workDir, `${a.summary.main}.map`);
    mkdirSync(dirname(sourceMap), { recursive: true });
    writeFileSync(sourceMap, a.bundle.map);
  }
  const size = sizeReport(a);
  return { ...a, written: true, ...(sourceMap ? { sourceMap: relative(project.root, sourceMap) } : {}), ...(size ? { size } : {}) };
}
