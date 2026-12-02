// SPDX-License-Identifier: MIT
/**
 * tools/review's deterministic stage (`bathys-review check`), when it is available: the catalog's
 * own package, archive and permission-use checks (SPEC §9.3). It is GPL-2.0-or-later, so the CLI
 * never imports it: it runs it as a separate process and reads its JSON report.
 *
 * Found through `BATHYS_REVIEW_CLI` (a path to its `cli.js`), the installed `@bathysphere/review`
 * package, or `tools/review/dist/src/cli.js` in a Bathysphere checkout above the project or above
 * this package. `BATHYS_REVIEW_CLI=off` turns it off.
 */
import { spawn } from "node:child_process";
import { existsSync, readdirSync, statSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import type { Diagnostic } from "./diagnostics.js";
import type { PermissionUse } from "./permcheck.js";

export interface ReviewFinding {
  rule: string;
  severity: "critical" | "high" | "medium" | "low" | "info";
  category: string;
  file: string;
  line: number;
  message: string;
  evidence?: string;
}

export interface ReviewReport {
  schema: string;
  findings: ReviewFinding[];
  permissions: { permission: string; declared: boolean; used: boolean; onlyInDeadCode: boolean; evidence: { file: string; line: number; method: string; kind: string; dead: boolean }[] }[];
  manifest: { valid: boolean; schemaChecked: boolean };
  maxSeverity: string;
}

function walkUp(start: string, rel: string): string | undefined {
  let dir = resolve(start);
  for (;;) {
    const p = join(dir, rel);
    if (existsSync(p)) return p;
    const up = dirname(dir);
    if (up === dir) return undefined;
    dir = up;
  }
}

/** The `cli.js` of tools/review, or undefined when it is not available. */
export function locateReview(projectRoot?: string, env: NodeJS.ProcessEnv = process.env): string | undefined {
  const forced = env.BATHYS_REVIEW_CLI;
  if (forced === "off" || forced === "0") return undefined;
  if (forced) return existsSync(forced) ? forced : undefined;
  try {
    const pkg = createRequire(import.meta.url).resolve("@bathysphere/review/package.json");
    const cli = join(dirname(pkg), "dist", "src", "cli.js");
    if (existsSync(cli)) return cli;
  } catch {
    // not installed
  }
  const rel = join("tools", "review", "dist", "src", "cli.js");
  return (projectRoot ? walkUp(projectRoot, rel) : undefined) ?? walkUp(dirname(fileURLToPath(import.meta.url)), rel);
}

/**
 * tools/review's directory when the checkout has it but it is not built (no dist/src/cli.js), so
 * `validate` can say it fell back to its own source scan instead of doing so silently.
 */
export function unbuiltReview(projectRoot?: string, env: NodeJS.ProcessEnv = process.env): string | undefined {
  if (env.BATHYS_REVIEW_CLI === "off" || env.BATHYS_REVIEW_CLI === "0") return undefined;
  const rel = join("tools", "review", "package.json");
  const pkg = (projectRoot ? walkUp(projectRoot, rel) : undefined) ?? walkUp(dirname(fileURLToPath(import.meta.url)), rel);
  if (!pkg) return undefined;
  const dir = dirname(pkg);
  return existsSync(join(dir, "dist", "src", "cli.js")) ? undefined : dir;
}

/** Newest modification time of the files under `dir` (0 when there is none). */
function newest(dir: string): number {
  let t = 0;
  if (!existsSync(dir)) return t;
  for (const e of readdirSync(dir, { withFileTypes: true })) {
    const p = join(dir, e.name);
    t = Math.max(t, e.isDirectory() ? newest(p) : statSync(p).mtimeMs);
  }
  return t;
}

/**
 * tools/review's directory when `cli` is a checkout's `tools/review/dist/src/cli.js` built before
 * the last change to that checkout's `tools/review/src/`, so `validate` can say it ran older rules
 * instead of doing so silently (an installed package has no `src/` and is used as it is).
 */
export function staleReviewBuild(cli: string): string | undefined {
  const distSrc = dirname(resolve(cli));
  const dir = dirname(dirname(distSrc));
  if (!existsSync(join(dir, "package.json")) || !existsSync(join(dir, "src"))) return undefined;
  return newest(join(dir, "src")) > newest(distSrc) ? dir : undefined;
}

/** This CLI's own bathys-proto.wasm, which the review uses as its oracle (it fails closed without one). */
function ownProtoWasm(): string | undefined {
  const p = join(dirname(fileURLToPath(import.meta.url)), "bathys-proto.wasm");
  return existsSync(p) ? p : undefined;
}

/** Runs `bathys-review check <target>` and parses its report. Rejects when it fails to run. */
export function runReview(cli: string, target: string, timeoutMs = 120_000): Promise<ReviewReport> {
  return new Promise((resolvePromise, reject) => {
    const wasm = process.env.BATHYS_PROTO_WASM ?? ownProtoWasm();
    const env: NodeJS.ProcessEnv = { ...process.env, ANTHROPIC_API_KEY: "", ...(wasm ? { BATHYS_PROTO_WASM: wasm } : {}) };
    const child = spawn(process.execPath, [cli, "check", target], { stdio: ["ignore", "pipe", "pipe"], env });
    const out: Buffer[] = [];
    const err: Buffer[] = [];
    const timer = setTimeout(() => child.kill("SIGKILL"), timeoutMs);
    child.stdout.on("data", (c: Buffer) => out.push(c));
    child.stderr.on("data", (c: Buffer) => err.push(c));
    child.on("error", (e) => {
      clearTimeout(timer);
      reject(e);
    });
    child.on("close", (code) => {
      clearTimeout(timer);
      if (code !== 0) return reject(new Error(`bathys-review check exited with ${code}: ${Buffer.concat(err).toString("utf8").trim().slice(0, 500)}`));
      try {
        resolvePromise(JSON.parse(Buffer.concat(out).toString("utf8")) as ReviewReport);
      } catch (e) {
        reject(new Error(`bathys-review check printed no JSON report: ${e instanceof Error ? e.message : String(e)}`));
      }
    });
  });
}

/** tools/review's permission table in the CLI's shape (evidence only from live code). */
export function reviewPermissionTable(r: ReviewReport): PermissionUse[] {
  return r.permissions.map((p) => ({
    permission: p.permission,
    declared: p.declared,
    used: p.used && !p.onlyInDeadCode,
    evidence: p.evidence.filter((e) => !e.dead).map((e) => ({ method: e.method, via: e.method, file: e.file, line: e.line })),
  }));
}

/** Review rules that depend on the host API version tools/review was written for. */
const VERSIONED = /^(manifest\.|broker\.|permission)|^dynamic\.bridge-unknown-member$/;

/**
 * Why tools/review is older than this CLI's bathys-proto (it names a broker method bathys-proto
 * knows as unknown, or refuses an `api` range bathys-proto accepts), or undefined when it is not.
 * A stale review's manifest, broker and permission results are not used; its package, archive and
 * code findings still are.
 */
export function reviewStaleness(r: ReviewReport, knownMethods: ReadonlySet<string>, apiAccepted: boolean): string | undefined {
  for (const f of r.findings) {
    if (f.rule !== "broker.unknown-method") continue;
    const m = /"([^"]+)"/.exec(f.message)?.[1];
    if (m && knownMethods.has(m)) return `it does not know the broker method ${m}`;
  }
  const api = r.findings.find((f) => f.rule === "manifest.api-unsatisfied");
  if (api && apiAccepted) return `it checks the api range against another host API (${api.message})`;
  return undefined;
}

/**
 * Review findings as diagnostics: archive and package rules (`package.*`) at high or critical are
 * errors (the CLI's own writer should never produce them); everything else at medium and above
 * is a warning; low and info only with `verbose`. Permission findings are left out (the
 * permission table reports them).
 */
export function reviewDiagnostics(r: ReviewReport, verbose = false, stale?: string): Diagnostic[] {
  const out: Diagnostic[] = [];
  if (stale) {
    out.push({ severity: "warning", code: "review.stale", message: `tools/review predates this host API (${stale}); only its package, archive and code findings are used, and permissions are checked by the CLI's source scan` });
  }
  for (const f of r.findings) {
    if (f.rule.startsWith("permission")) continue;
    if (stale && VERSIONED.test(f.rule)) continue;
    const high = f.severity === "high" || f.severity === "critical";
    const medium = f.severity === "medium";
    if (!high && !medium && !verbose) continue;
    out.push({
      severity: high && f.rule.startsWith("package.") ? "error" : high || medium ? "warning" : "info",
      code: `review.${f.rule}`,
      file: f.file || undefined,
      ...(f.line > 0 ? { line: f.line } : {}),
      message: `${f.message} (tools/review, ${f.severity})`,
    } as Diagnostic);
  }
  return out;
}
