// SPDX-License-Identifier: MIT
/**
 * The checks behind `validate`, `build` and `pack`, in one pipeline:
 *
 * 1. the manifest: JSON syntax and duplicate keys, bathys-proto's validator (wasm, every §3.2
 *    rule) and `schemas/manifest.schema.json`;
 * 2. the package files (with a `backend`, also its `plugin.json`, `package.json`, `.py` files and `py_modules/`):
 *    names, symlinks, asset types and magic bytes, i18n tables, the 20 MiB asset limit, case
 *    clashes, and every package path the manifest names (`main`, icons, LUTs, `backend`) against
 *    the files the package will hold (bathys-proto's `check_package_paths`);
 * 3. the bundle (in memory): one ES2023 module, no imports, no `import()`, no Node built-ins,
 *    unavailable globals;
 * 4. permissions vs the broker calls the code makes: tools/review's permission table when
 *    tools/review is available (it also reports its package findings), else this CLI's own source
 *    scan (`usage.ts`).
 */
import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { bundle, type BundleResult } from "./bundle.js";
import type { Diagnostic } from "./diagnostics.js";
import { jsonLocations, positionOf, type JsonLocations } from "./jsonloc.js";
import { permissionDiagnostics, permissionTable, type PermissionUse } from "./permcheck.js";
import { caseClashes, checkStaticFiles, collectStaticFiles, MAX_ENTRIES, MAX_UNCOMPRESSED_BYTES, type Project } from "./project.js";
import { protoCheckPackage, protoTables, protoValidateManifest, type ProtoSummary } from "./proto.js";
import { locateReview, unbuiltReview, reviewDiagnostics, reviewPermissionTable, reviewStaleness, runReview, staleReviewBuild } from "./review.js";
import { schemaValidate } from "./schema.js";
import { scanUses, sourceFiles } from "./usage.js";
import { SOURCE_PLACEHOLDER } from "./create.js";

export interface AnalyzeOptions {
  /** Run tools/review's deterministic checks when available (default true). */
  review?: boolean;
  /** Also report low/info review findings and skipped hidden files. */
  verbose?: boolean;
  /** Bundle the entry (default true). Without it, the package path check counts `main` as present. */
  bundle?: boolean;
}

export interface Analysis {
  project: Project;
  diagnostics: Diagnostic[];
  manifestText: string;
  /** bathys-proto's summary of a valid manifest. */
  summary?: ProtoSummary;
  /** The package's files (path → bytes), when the bundle succeeded. */
  files?: Map<string, Uint8Array>;
  bundle?: BundleResult;
  permissions?: PermissionUse[];
  /** Where the permission table came from. */
  permissionSource?: "tools/review" | "source scan";
  /** The tools/review CLI that ran, if any. */
  reviewCli?: string;
}

function manifestMain(text: string): string {
  try {
    const m = JSON.parse(text) as { main?: unknown };
    return typeof m.main === "string" ? m.main : "main.js";
  } catch {
    return "main.js";
  }
}

/** Does the manifest name a `backend` (a Decky fork's Python backend, SPEC §3.2)? */
export function hasBackend(text: string): boolean {
  try {
    return typeof (JSON.parse(text) as { backend?: unknown }).backend === "string";
  } catch {
    return false;
  }
}

function at(locs: JsonLocations | undefined, pointer: string): { line?: number; column?: number } {
  const p = locs ? positionOf(locs, pointer) : undefined;
  return p ? { line: p.line, column: p.column } : {};
}

/**
 * The archive limits of SPEC §3.1 and bathys-store for these files: at most 2,000 entries
 * (directories included) and 50 MiB of tar.
 */
export function archiveLimits(files: ReadonlyMap<string, Uint8Array>): Diagnostic[] {
  const dirs = new Set<string>();
  let tarBytes = 1024;
  for (const [p, data] of files) {
    const segs = p.split("/");
    for (let i = 1; i < segs.length; i++) dirs.add(segs.slice(0, i).join("/"));
    tarBytes += 512 + Math.ceil(data.byteLength / 512) * 512 + (p.length > 100 ? 1024 : 0);
  }
  tarBytes += dirs.size * 512;
  const out: Diagnostic[] = [];
  if (files.size + dirs.size > MAX_ENTRIES) out.push({ severity: "error", code: "package.too-many-entries", message: `${files.size} files and ${dirs.size} directories; a package holds at most ${MAX_ENTRIES} entries (SPEC §3.1)` });
  if (tarBytes > MAX_UNCOMPRESSED_BYTES) out.push({ severity: "error", code: "package.too-large", message: `the package is about ${tarBytes} bytes uncompressed; at most 50 MiB (SPEC §3.1)` });
  return out;
}

/** Checks the manifest text: syntax, duplicate keys, bathys-proto, the JSON schema. */
export function checkManifest(text: string): { diagnostics: Diagnostic[]; summary?: ProtoSummary; locations?: JsonLocations } {
  const diags: Diagnostic[] = [];
  let doc: unknown;
  let locs: JsonLocations | undefined;
  try {
    doc = JSON.parse(text);
    locs = jsonLocations(text);
    for (const d of locs.duplicates) {
      diags.push({ severity: "error", code: "manifest.duplicate-key", file: "manifest.json", pointer: d.pointer, line: d.pos.line, column: d.pos.column, message: "this key appears more than once; JSON readers silently keep only the last one" });
    }
  } catch {
    // bathys-proto reports the syntax error below.
  }
  const proto = protoValidateManifest(text);
  for (const i of proto.issues) {
    diags.push({ severity: "error", code: `manifest.${i.kind}`, file: "manifest.json", pointer: i.pointer, ...at(locs, i.pointer), message: i.message });
  }
  if (doc !== undefined) {
    try {
      const s = schemaValidate(doc);
      if (!s.ok && proto.ok) {
        // The schema is never stricter than bathys-proto (schemas/README.md); fail closed anyway.
        const seen = new Set<string>();
        for (const e of s.errors) {
          if (seen.has(e.pointer)) continue;
          seen.add(e.pointer);
          diags.push({ severity: "error", code: "manifest.schema", file: "manifest.json", pointer: e.pointer, ...at(locs, e.pointer), message: `${e.message} (schemas/manifest.schema.json refuses what bathys-proto accepts; please report this)` });
        }
      } else if (s.ok && !proto.ok) {
        diags.push({ severity: "info", code: "manifest.schema-passes", file: "manifest.json", message: "the JSON schema accepts this manifest; the errors above are rules only bathys-proto checks (x-rust-only)" });
      }
    } catch (e) {
      diags.push({ severity: "warning", code: "manifest.schema-unavailable", file: "manifest.json", message: `the JSON schema check did not run: ${e instanceof Error ? e.message : String(e)}` });
    }
  }
  return { diagnostics: diags, ...(proto.summary ? { summary: proto.summary } : {}), ...(locs ? { locations: locs } : {}) };
}

/**
 * The index of `"network"` in `permissions` when the manifest gives it nothing to reach: no
 * `network` entry and no `media` hostname (a media group such as `@steam-media` needs no
 * permission). bathys-proto accepts such a manifest; tools/review reports the same
 * `permission.network-unused`.
 */
export function networkUnused(raw: { permissions?: unknown; network?: unknown; media?: unknown }): number | undefined {
  const perms = Array.isArray(raw.permissions) ? raw.permissions : [];
  const at = perms.indexOf("network");
  if (at < 0) return undefined;
  if (Array.isArray(raw.network) && raw.network.length > 0) return undefined;
  return mediaHostnames(raw).length === 0 ? at : undefined;
}

/** The `media` entries that are hostnames (not groups such as `@steam-media`): they need `network`. */
function mediaHostnames(raw: { media?: unknown }): string[] {
  const media = raw.media !== null && typeof raw.media === "object" ? (raw.media as Record<string, unknown>) : {};
  return ["images", "video"].flatMap((k) => (Array.isArray(media[k]) ? (media[k] as unknown[]) : [])).filter((h): h is string => typeof h === "string" && !h.startsWith("@"));
}

/** Runs every check on `project`. Never throws for problems in the project (they are diagnostics). */
export async function analyze(project: Project, opts: AnalyzeOptions = {}): Promise<Analysis> {
  const diags: Diagnostic[] = [];
  const manifestText = readFileSync(project.manifestPath, "utf8");
  const m = checkManifest(manifestText);
  diags.push(...m.diagnostics);
  const out: Analysis = { project, diagnostics: diags, manifestText, ...(m.summary ? { summary: m.summary } : {}) };
  // `bathys-plugin create` writes a placeholder source when it knows no repository.
  try {
    const raw = JSON.parse(manifestText) as { source?: unknown; permissions?: unknown; network?: unknown; media?: unknown };
    const src = raw.source;
    const unused = networkUnused(raw);
    if (unused !== undefined) {
      const pointer = `/permissions/${unused}`;
      diags.push({
        severity: "warning",
        code: "permission.network-unused",
        file: "manifest.json",
        pointer,
        ...at(m.locations, pointer),
        message: 'permission "network" is requested, but there is no network entry and no media hostname for it to reach; remove it (the manifest is valid, but the consent prompt asks for network access the plugin cannot use)',
      });
    }
    if (typeof src === "string" && src.startsWith(SOURCE_PLACEHOLDER)) {
      diags.push({
        severity: "warning",
        code: "manifest.source-placeholder",
        file: "manifest.json",
        pointer: "/source",
        ...at(m.locations, "/source"),
        message: `source is still the placeholder ${JSON.stringify(src)}: set it to the https URL of this plugin's source repository (the store builds the package from it, SPEC §9)`,
      });
    }
  } catch {
    /* invalid JSON: checkManifest reported it */
  }

  // Package files.
  const collected = collectStaticFiles(project, hasBackend(manifestText));
  diags.push(...collected.diagnostics.filter((d) => opts.verbose || d.code !== "package.hidden-skipped"));
  const files = new Map<string, Uint8Array>();
  for (const f of collected.files) files.set(f.path, readFileSync(f.abs));
  diags.push(...checkStaticFiles([...files].map(([path, data]) => ({ path, data }))));
  const main = m.summary?.main ?? manifestMain(manifestText);
  if (files.has(main)) diags.push({ severity: "error", code: "package.main-clash", file: main, message: `the manifest's main (${main}) is also a project file; the build writes it` });

  // The bundle.
  let bundled: BundleResult | undefined;
  if (!project.entry) {
    diags.push({ severity: "error", code: "build.no-entry", message: 'no entry module: create src/main.tsx (or src/main.ts, main.jsx, main.js) or set "bathysphere": {"entry": "…"} in package.json' });
  } else if (opts.bundle !== false) {
    bundled = await bundle({ entry: project.entry, root: project.root, main, mapDir: project.workDir, ...(project.decky ? { decky: true } : {}) });
    out.bundle = bundled;
    diags.push(...bundled.diagnostics);
    if (bundled.code) files.set(main, bundled.code);
    for (const [path, abs] of bundled.images ?? []) files.set(path, readFileSync(abs));
  }
  for (const [a, b] of caseClashes(files.keys())) diags.push({ severity: "error", code: "package.case-clash", file: b, message: `${a} and ${b} differ only in case; the store refuses such packages` });
  diags.push(...archiveLimits(files));

  // Package paths named by the manifest, against what the package will hold.
  if (m.summary) {
    const names = new Set(files.keys());
    // Without a bundle (not asked for, or it failed with its own errors above) the main module
    // counts as present: "main.js does not exist" would only repeat the build error.
    if (project.entry && (opts.bundle === false || (bundled && !bundled.code))) names.add(main);
    const pkg = protoCheckPackage(manifestText, names);
    for (const i of pkg.issues) {
      diags.push({ severity: "error", code: `manifest.${i.kind}`, file: "manifest.json", pointer: i.pointer, ...at(m.locations, i.pointer), message: i.message });
    }
    for (const ins of m.summary.instructions) {
      ins.steps.forEach((s, n) => {
        if (s.runsCode) diags.push({ severity: "info", code: "manifest.runs-code", file: "manifest.json", pointer: `/contributes/instructions/${m.summary!.instructions.indexOf(ins)}/steps/${n}`, message: `instruction "${ins.id}" step ${n + 1} will carry the red "Downloads or runs code" banner (SPEC §3.2)` });
      });
    }
  }
  if (bundled?.ok && !diags.some((d) => d.severity === "error")) out.files = files;

  // Permissions vs calls.
  if (m.summary) {
    const declared = m.summary.permissions;
    const cli = opts.review === false ? undefined : locateReview(project.root);
    if (!cli && opts.review !== false) {
      const unbuilt = unbuiltReview(project.root);
      if (unbuilt) {
        diags.push({ severity: "warning", code: "review.unbuilt", message: `tools/review is in this checkout (${unbuilt}) but not built, so permissions were checked with the CLI's own source scan; build it with \`npm run build -w tools/review\` for the review's checks` });
      }
    }
    const staleBuild = cli && bundled?.code ? staleReviewBuild(cli) : undefined;
    if (staleBuild) {
      diags.push({ severity: "warning", code: "review.build-stale", message: `tools/review (${staleBuild}) was built before its last source change, so its checks ran with older rules; rebuild it with \`npm run build -w tools/review\`` });
    }
    let table: PermissionUse[] | undefined;
    let incomplete = false;
    if (cli && bundled?.code) {
      const dir = mkdtempSync(join(tmpdir(), "bathys-plugin-review-"));
      try {
        for (const [p, data] of files) {
          mkdirSync(dirname(join(dir, p)), { recursive: true });
          writeFileSync(join(dir, p), data);
        }
        const report = await runReview(cli, dir);
        const stale = reviewStaleness(report, new Set(protoTables().methods.map((x) => x.name)), true);
        if (!stale) {
          table = reviewPermissionTable(report);
          out.permissionSource = "tools/review";
        }
        out.reviewCli = cli;
        diags.push(...reviewDiagnostics(report, opts.verbose, stale));
      } catch (e) {
        diags.push({ severity: "warning", code: "review.failed", message: `tools/review did not run (${e instanceof Error ? e.message : String(e)}); using the CLI's own source scan` });
      } finally {
        rmSync(dir, { recursive: true, force: true });
      }
    }
    if (!table) {
      const tables = protoTables();
      const methods = new Set(tables.methods.map((x) => x.name));
      const skip = [project.outDir, project.workDir, join(project.root, "node_modules")];
      const srcs = sourceFiles(project.root, ["src"], skip);
      if (project.entry && !srcs.includes(project.entry)) srcs.push(project.entry);
      const scan = await scanUses(project.root, srcs, methods);
      // A file the bundle already reported an error for (a syntax error, say) needs no second warning.
      const buildErrorFiles = new Set((bundled?.diagnostics ?? []).filter((d) => d.severity === "error" && d.file).map((d) => d.file));
      for (const f of scan.failures) {
        if (!buildErrorFiles.has(f.file)) diags.push({ severity: "warning", code: "permissions.scan-failed", file: f.file, message: `could not scan for host.* calls: ${f.message}` });
      }
      table = permissionTable(declared, scan.uses, tables, m.summary.events);
      // A media.images hostname is reached by the host's media path, not by a host.* call: it
      // uses "network" as much as net.fetch does.
      const net = table.find((r) => r.permission === "network");
      let rawManifest: { media?: unknown } = {};
      try {
        rawManifest = JSON.parse(manifestText) as { media?: unknown };
      } catch {
        /* checkManifest reported it */
      }
      const mediaHosts = mediaHostnames(rawManifest);
      if (net && mediaHosts.length > 0) {
        net.used = true;
        const line = at(m.locations, "/media").line ?? 0;
        net.evidence.push({ method: "media", via: `media.images ${mediaHosts.join(", ")}`, file: "manifest.json", line });
      }
      out.permissionSource = "source scan";
      // With a file unscanned, "requested but unused" would be a guess: report only what was found.
      incomplete = scan.failures.length > 0;
    }
    out.permissions = table;
    for (const d of permissionDiagnostics(table, out.permissionSource ?? "source scan")) {
      if (incomplete && d.code === "permissions.unused") continue;
      if (d.code === "permissions.unused") {
        const name = /"([^"]+)"/.exec(d.message)?.[1];
        const idx = name ? declared.indexOf(name) : -1;
        if (idx >= 0) {
          d.pointer = `/permissions/${idx}`;
          Object.assign(d, at(m.locations, d.pointer));
        }
      }
      diags.push(d);
    }
  }
  return out;
}
