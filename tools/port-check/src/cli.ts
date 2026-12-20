// SPDX-License-Identifier: GPL-2.0-or-later
/**
 * `bathys-port-check <fork-dir>`: what a Decky fork meets in Bathysphere (docs/porting-decky.md). It builds the fork
 * with `bathys-plugin build --decky`, scans its source, runs it in fake-host with each contribution drawn as element
 * trees (SPEC §6.8), checks the trees and its CSS as hostd does (bathys-proto, through plugin-cli's wasm), names what
 * shim-l3 draws as a `div` or leaves as written, and measures the trees under shim-l3's paint budget in Chromium.
 */
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { parseArgs } from "node:util";
import { buildProject, formatDiagnostics, loadProject, protoTables } from "@bathysphere/plugin-cli";
import { paint } from "./paint";
import { run } from "./run";
import { scan, type Finding } from "./scan";

const USAGE = `usage: bathys-port-check <fork-dir> [--no-build] [--json]

  --no-build   check dist/ as it is (default: build it with bathys-plugin build --decky first)
  --json       print the report as JSON

exit codes: 0 nothing found, 1 something to look at, 2 usage or a failed build`;

export interface Report {
  plugin: string;
  version: string;
  /** What the run could not cover. */
  notes: string[];
  sections: Record<string, Finding[] | string>;
}

/** Check the fork in `dir`. */
export async function check(dir: string, opts: { build?: boolean } = {}): Promise<Report> {
  const project = loadProject(dir, { decky: true });
  if (opts.build !== false) {
    const b = await buildProject(project);
    if (!b.written) throw new Error(`the build failed:\n${formatDiagnostics(b.diagnostics.filter((d) => d.severity === "error"))}`);
  }
  const manifest = JSON.parse(readFileSync(join(project.outDir, "manifest.json"), "utf8"));
  const writes = new Set<string>((manifest.steamWrites ?? []).map((w: { method: string }) => w.method));
  const found = scan(project.root, protoTables().pluginCallable?.methods ?? {}, writes, manifest.permissions);
  const r = await run(project.outDir, manifest);
  // what it threw while drawing, unless the source names that API already (its uses in dependencies, say)
  const api = (f: Finding) => f.what.replace(/^(?:document|routerHook|serverAPI|window)\./, "").replace(/(?:\(\)| =)$/, "").replace(/^Intl\..*/, "Intl");
  const named = new Set(found.map(api));
  const unsupported = [...found, ...r.unsupported.filter((f) => !named.has(api(f)))];
  return {
    plugin: manifest.name,
    version: manifest.version,
    notes: [
      ...((manifest.look ?? (manifest.upstream ? "elements" : "bathysphere")) === "elements" ? [] : ["Its manifest gives it the bathysphere look (no `upstream` or `look: \"elements\"`): Steam draws it as §6 trees, not as checked here."]),
      ...(r.backend ? ["It drew without its Python backend (the check runs none), so what draws from the backend's answers was not checked."] : []),
    ],
    sections: {
      ...(r.failed.length ? { "Fails to draw": r.failed } : {}),
      Unsupported: unsupported,
      "Falls back in Steam": r.fallbacks,
      "Dropped by hostd's checks": r.dropped,
      "Turned off by the paint budget": await paint(r.painted, r.sheets, manifest.id),
    },
  };
}

/** The report as people read it. */
export function format(r: Report): string {
  const n = Object.values(r.sections).reduce((s, x) => s + (typeof x === "string" ? 0 : x.length), 0);
  const out = [`${r.plugin} ${r.version}: ${n ? `${n} to look at (docs/porting-decky.md says what each means)` : "nothing to look at"}`, ...r.notes];
  for (const [title, x] of Object.entries(r.sections)) {
    out.push("", typeof x === "string" ? `${title}: ${x}` : x.length ? title : `${title}: none`);
    if (typeof x !== "string") for (const f of x) out.push(`  ${f.what}${f.at ? ` (${f.at})` : ""}: ${f.why}`);
  }
  return out.join("\n");
}

export async function main(argv: string[]): Promise<number> {
  let a;
  try {
    a = parseArgs({ args: argv, allowPositionals: true, options: { "no-build": { type: "boolean" }, json: { type: "boolean" }, help: { type: "boolean", short: "h" } } });
  } catch (e) {
    console.error(`${(e as Error).message}\n\n${USAGE}`);
    return 2;
  }
  if (a.values.help || a.positionals.length !== 1) {
    console.error(USAGE);
    return a.values.help ? 0 : 2;
  }
  let r: Report;
  try {
    r = await check(a.positionals[0]!, { build: !a.values["no-build"] });
  } catch (e) {
    console.error((e as Error).message);
    return 2;
  }
  console.log(a.values.json ? JSON.stringify(r, null, 2) : format(r));
  return Object.values(r.sections).some((x) => typeof x !== "string" && x.length) ? 1 : 0;
}
