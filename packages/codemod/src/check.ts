// SPDX-License-Identifier: MIT
/**
 * `--check`: builds and validates the converted project with bathys-plugin (@bathysphere/plugin-cli)
 * and renders every panel in @bathysphere/fake-host, so the report says whether the skeleton
 * actually works. Both packages are optional peers: a missing one is reported, not an error.
 */
import { spawnSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join } from "node:path";
import type { CheckResult } from "./report.js";

interface CliDiagnostic {
  severity: string;
  code?: string;
  message: string;
  file?: string;
  line?: number;
}

/**
 * The bathys-plugin CLI script, if installed: its `dist/cli.js`, else its `bin/bathys-plugin.js`
 * launcher (in a fresh checkout the launcher builds the CLI on first use).
 */
export function pluginCliPath(): string | undefined {
  if (process.env.BATHYS_PLUGIN_CLI && existsSync(process.env.BATHYS_PLUGIN_CLI)) return process.env.BATHYS_PLUGIN_CLI;
  try {
    const req = createRequire(import.meta.url);
    const dir = dirname(req.resolve("@bathysphere/plugin-cli/package.json"));
    return [join(dir, "dist", "cli.js"), join(dir, "bin", "bathys-plugin.js")].find((p) => existsSync(p));
  } catch {
    return undefined;
  }
}

export interface CliRun {
  ok: boolean;
  status: number | null;
  errors: CliDiagnostic[];
  warnings: CliDiagnostic[];
  json: Record<string, unknown> | undefined;
  stderr: string;
}

/** Runs `bathys-plugin <command> <dir> --json` and parses its result. */
export function runPluginCli(command: "build" | "validate", dir: string, extra: string[] = []): CliRun {
  const cli = pluginCliPath();
  if (!cli) return { ok: false, status: null, errors: [{ severity: "error", message: "@bathysphere/plugin-cli is not installed" }], warnings: [], json: undefined, stderr: "" };
  const r = spawnSync(process.execPath, [cli, command, dir, "--json", ...extra], { encoding: "utf8", maxBuffer: 64 * 1024 * 1024, timeout: 300_000 });
  let json: Record<string, unknown> | undefined;
  try {
    json = JSON.parse(r.stdout) as Record<string, unknown>;
  } catch {
    json = undefined;
  }
  const diags = (Array.isArray(json?.diagnostics) ? json!.diagnostics : []) as CliDiagnostic[];
  return {
    ok: r.status === 0 && json?.ok !== false,
    status: r.status,
    errors: diags.filter((d) => d.severity === "error"),
    warnings: diags.filter((d) => d.severity === "warning"),
    json,
    stderr: r.stderr ?? "",
  };
}

function summarize(run: CliRun): string {
  if (run.ok) return `ok, ${run.warnings.length} warning${run.warnings.length === 1 ? "" : "s"}${run.warnings.length ? ` (${[...new Set(run.warnings.map((w) => w.code ?? "warning"))].join(", ")})` : ""}`;
  const first = run.errors[0];
  return `${run.errors.length} error${run.errors.length === 1 ? "" : "s"}${first ? `: ${first.file ? `${first.file}${first.line ? `:${first.line}` : ""}: ` : ""}${first.message}` : run.stderr.split("\n")[0] ?? ""}`;
}

export interface RenderOutcome {
  surface: string;
  id: string;
  ok: boolean;
  nodes: number;
  error?: string;
}

/** Renders every panel (and the Quick Access tab, if any) of the built package in fake-host. */
export async function renderPanels(pluginDir: string, mode: "auto" | "vm" | "native" = "vm"): Promise<RenderOutcome[]> {
  let fh: { FakeHost: { start(o: Record<string, unknown>): Promise<any> } };
  try {
    fh = (await import("@bathysphere/fake-host" as string)) as typeof fh;
  } catch {
    return [{ surface: "-", id: "-", ok: false, nodes: 0, error: "@bathysphere/fake-host is not installed" }];
  }
  const manifest = JSON.parse(readFileSync(join(pluginDir, "manifest.json"), "utf8")) as { contributes?: { panels?: Array<{ id: string }>; quickAccessTabs?: Array<{ id: string }> } };
  const surfaces: Array<[string, string]> = [
    ...(manifest.contributes?.panels ?? []).map((p): [string, string] => ["panel", p.id]),
    ...(manifest.contributes?.quickAccessTabs ?? []).map((p): [string, string] => ["quickAccessTab", p.id]),
  ];
  const out: RenderOutcome[] = [];
  for (const [surface, id] of surfaces) {
    let host: any;
    try {
      host = await fh.FakeHost.start({ pluginDir, mode, unscriptedDialogs: "cancel" });
      const s = await host.render(surface, id);
      await host.settle?.();
      const tree = host.surface?.(surface, id)?.tree ?? s.tree;
      const count = (n: any): number => 1 + (Array.isArray(n?.children) ? n.children.reduce((a: number, c: any) => a + count(c), 0) : 0);
      if (s.errorCard) out.push({ surface, id, ok: false, nodes: 0, error: JSON.stringify(s.errorCard) });
      else out.push({ surface, id, ok: tree?.type === "panel", nodes: count(tree) });
    } catch (e) {
      out.push({ surface, id, ok: false, nodes: 0, error: e instanceof Error ? e.message : String(e) });
    } finally {
      try {
        await host?.stop();
      } catch {
        /* already gone */
      }
    }
  }
  return out;
}

/** validate + build with bathys-plugin, then render every surface. */
export async function checkOutput(dir: string, mode: "auto" | "vm" | "native" = "vm"): Promise<{ results: CheckResult[]; validate: CliRun; build: CliRun; render: RenderOutcome[] }> {
  const validate = runPluginCli("validate", dir, ["--no-review"]);
  const build = runPluginCli("build", dir);
  const render = build.ok ? await renderPanels(join(dir, "dist"), mode) : [];
  const results: CheckResult[] = [
    { step: "validate", ok: validate.ok, detail: summarize(validate) },
    { step: "build", ok: build.ok, detail: summarize(build) },
  ];
  if (build.ok) {
    const bad = render.filter((r) => !r.ok);
    results.push({
      step: "render",
      ok: bad.length === 0 && render.length > 0,
      detail: bad.length ? bad.map((r) => `${r.surface} ${r.id}: ${r.error ?? "not a panel"}`).join("; ") : render.map((r) => `${r.surface} ${r.id}: ${r.nodes} nodes`).join(", "),
    });
  }
  return { results, validate, build, render };
}
