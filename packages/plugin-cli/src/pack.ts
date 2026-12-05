// SPDX-License-Identifier: MIT
/**
 * `bathys-plugin pack`: build (unless `noBuild`), then write `<id>-<version>.bpk`, a
 * deterministic gzip-compressed ustar archive of exactly the package's files (SPEC §3.1; layout in
 * `tar.ts`). The archive is read back with the strict reader and compared file by file, the
 * package paths are checked against its contents with bathys-proto, and tools/review's
 * deterministic checks run on the `.bpk` itself when available. The file appears only when every
 * check passed.
 */
import { createHash } from "node:crypto";
import { existsSync, lstatSync, readdirSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import { archiveLimits, checkManifest, hasBackend } from "./analyze.js";
import { buildProject, type BuildResult } from "./build.js";
import { checkBundle } from "./bundle.js";
import { CliError, hasErrors, type Diagnostic } from "./diagnostics.js";
import { permissionDiagnostics, type PermissionUse } from "./permcheck.js";
import { caseClashes, checkStaticFiles, type Project } from "./project.js";
import { protoCheckPackage, protoTables, type ProtoSummary } from "./proto.js";
import { locateReview, reviewDiagnostics, reviewPermissionTable, reviewStaleness, runReview } from "./review.js";
import { ArchiveError, isArchivePath, packBpk, readBpk } from "./tar.js";

export interface PackOptions {
  /** Output file (default `<project>/<id>-<version>.bpk`). */
  out?: string;
  /** Pack the existing package directory as it is. */
  noBuild?: boolean;
  /** Run tools/review on the archive when available (default true). */
  review?: boolean;
  verbose?: boolean;
}

export interface PackResult {
  diagnostics: Diagnostic[];
  /** Absolute path of the written `.bpk` (only when every check passed). */
  out?: string;
  bytes?: number;
  sha256?: string;
  files?: string[];
  summary?: ProtoSummary;
  build?: BuildResult;
  permissions?: PermissionUse[];
  permissionSource?: string;
}

/** Reads the package directory (regular files only). */
function readPackageDir(dir: string, diags: Diagnostic[]): Map<string, Uint8Array> {
  const files = new Map<string, Uint8Array>();
  const visit = (rel: string) => {
    const abs = rel ? join(dir, rel) : dir;
    for (const name of readdirSync(abs).sort()) {
      const r = rel ? `${rel}/${name}` : name;
      const st = lstatSync(join(dir, r));
      if (st.isSymbolicLink()) diags.push({ severity: "error", code: "package.symlink", file: r, message: "symbolic links cannot be packed (SPEC §3.1)" });
      else if (st.isDirectory()) visit(r);
      else if (st.isFile()) {
        if (!isArchivePath(r)) diags.push({ severity: "error", code: "package.bad-path", file: r, message: "not a valid package path ([A-Za-z0-9._/-], no empty, . or .. segments, ≤ 256 bytes)" });
        else files.set(r, readFileSync(join(dir, r)));
      } else diags.push({ severity: "error", code: "package.special-entry", file: r, message: "devices, fifos and sockets cannot be packed" });
    }
  };
  visit("");
  return files;
}

function sameFiles(a: ReadonlyMap<string, Uint8Array>, b: ReadonlyMap<string, Uint8Array>): boolean {
  if (a.size !== b.size) return false;
  for (const [k, v] of a) {
    const w = b.get(k);
    if (!w || !Buffer.from(v).equals(Buffer.from(w))) return false;
  }
  return true;
}

export async function packProject(project: Project, opts: PackOptions = {}): Promise<PackResult> {
  let diags: Diagnostic[] = [];
  let files: Map<string, Uint8Array>;
  let summary: ProtoSummary | undefined;
  let build: BuildResult | undefined;
  let permissions: PermissionUse[] | undefined;
  let permissionSource: string | undefined;
  if (opts.noBuild) {
    if (!existsSync(project.outDir)) throw new CliError(`${relative(project.root, project.outDir) || project.outDir} does not exist; run bathys-plugin build first (or drop --no-build)`);
    files = readPackageDir(project.outDir, diags);
    const mtext = files.get("manifest.json");
    if (!mtext) throw new CliError(`no manifest.json in ${project.outDir}`);
    const m = checkManifest(Buffer.from(mtext).toString("utf8"));
    diags.push(...m.diagnostics);
    summary = m.summary;
    diags.push(...checkStaticFiles([...files].filter(([p]) => p !== summary?.main).map(([path, data]) => ({ path, data }))));
    for (const [a, b] of caseClashes(files.keys())) diags.push({ severity: "error", code: "package.case-clash", file: b, message: `${a} and ${b} differ only in case` });
    const main = summary ? files.get(summary.main) : undefined;
    if (summary && main) diags.push(...checkBundle(Buffer.from(main).toString("utf8"), summary.main));
    // With a manifest `backend`, the package also holds whatever files the backend uses (SPEC §3.1).
    const backend = hasBackend(Buffer.from(mtext).toString("utf8"));
    for (const p of files.keys()) {
      const ok = backend || p === "manifest.json" || p === summary?.main || p.startsWith("assets/") || /^i18n\/[^/]+\.json$/.test(p) || ["README.md", "LICENSE", "CHANGELOG.md"].includes(p);
      if (!ok) diags.push({ severity: "error", code: "package.unexpected-file", file: p, message: "not part of the package layout (manifest.json, the main module, assets/, i18n/<lang>.json, README.md, LICENSE, CHANGELOG.md; SPEC §3.1)" });
    }
  } else {
    build = await buildProject(project, { review: false, ...(opts.verbose !== undefined ? { verbose: opts.verbose } : {}) });
    diags.push(...build.diagnostics);
    summary = build.summary;
    permissions = build.permissions;
    permissionSource = build.permissionSource;
    if (!build.written || !build.files) return { diagnostics: diags, build, ...(summary ? { summary } : {}) };
    files = build.files;
  }
  if (hasErrors(diags) || !summary) return { diagnostics: diags, ...(summary ? { summary } : {}), ...(build ? { build } : {}) };

  diags.push(...(opts.noBuild ? archiveLimits(files) : []));
  if (hasErrors(diags)) return { diagnostics: diags, summary, ...(build ? { build } : {}) };
  let bpk: Uint8Array;
  try {
    bpk = packBpk(files);
  } catch (e) {
    if (!(e instanceof ArchiveError)) throw e;
    diags.push({ severity: "error", code: "package.archive", message: e.message });
    return { diagnostics: diags, summary, ...(build ? { build } : {}) };
  }
  // Read it back with the strict reader: the same files, nothing else.
  const back = readBpk(bpk);
  if (!sameFiles(back.files, files)) throw new CliError("internal error: the packed archive does not read back identically");
  const manifestText = Buffer.from(back.files.get("manifest.json")!).toString("utf8");
  const pkgCheck = protoCheckPackage(manifestText, back.files.keys());
  for (const i of pkgCheck.issues) diags.push({ severity: "error", code: `manifest.${i.kind}`, file: "manifest.json", pointer: i.pointer, message: i.message });
  if (!isArchivePath(summary.main) || !back.files.has(summary.main)) diags.push({ severity: "error", code: "package.no-main", message: `the archive has no ${summary.main}` });

  const out = resolve(opts.out ?? join(project.root, `${summary.id}-${summary.version}.bpk`));
  const staged = join(dirname(out), `.${summary.id}-${process.pid}-${Date.now()}.bpk.tmp`);
  writeFileSync(staged, bpk);
  try {
    const cli = opts.review === false ? undefined : locateReview(project.root);
    if (cli) {
      try {
        const report = await runReview(cli, staged);
        const stale = reviewStaleness(report, new Set(protoTables().methods.map((x) => x.name)), true);
        diags.push(...reviewDiagnostics(report, opts.verbose, stale));
        if (!stale) {
          permissions = reviewPermissionTable(report);
          permissionSource = "tools/review";
          diags = diags.filter((d) => !d.code.startsWith("permissions."));
          diags.push(...permissionDiagnostics(permissions, "tools/review"));
        }
      } catch (e) {
        diags.push({ severity: "warning", code: "review.failed", message: `tools/review did not run on the archive: ${e instanceof Error ? e.message : String(e)}` });
      }
    }
    if (hasErrors(diags)) {
      rmSync(staged, { force: true });
      return { diagnostics: diags, summary, ...(build ? { build } : {}) };
    }
    renameSync(staged, out);
  } catch (e) {
    rmSync(staged, { force: true });
    throw e;
  }
  return {
    diagnostics: diags,
    out,
    bytes: bpk.length,
    sha256: createHash("sha256").update(bpk).digest("hex"),
    files: [...back.entries.map((e) => (e.type === "dir" ? `${e.path}/` : e.path))],
    summary,
    ...(build ? { build } : {}),
    ...(permissions ? { permissions } : {}),
    ...(permissionSource ? { permissionSource } : {}),
  };
}
