#!/usr/bin/env node
// SPDX-License-Identifier: GPL-2.0-or-later
// bathys-review: catalog review pipeline for Bathysphere plugins.
//
//   bathys-review check  <package dir|.bpk> [--prev <dir|.bpk>]   deterministic checks -> JSON
//   bathys-review bundle <package> [--prev ...]                    nonce-fenced LLM input -> JSON/text
//   bathys-review llm    <package> [--prev ...]                    Claude review + refuter -> JSON
//   bathys-review report <package> [--prev ...] [--llm llm.json]   Markdown report for the approver
//   bathys-review run    <package> [--prev ...] [--out-dir dir]    all of the above

import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { parseArgs } from "node:util";
import { AnthropicLlmClient } from "./anthropic-client.js";
import { buildBundle, type Bundle } from "./bundle.js";
import { runCheck } from "./check.js";
import { type Effort, type LlmClient, type LlmResult, runLlmStage } from "./llm.js";
import { RecordingLlmClient, ReplayLlmClient } from "./recorded-client.js";
import { renderReport } from "./report.js";
import { SEV_RANK, isSeverity, type Severity } from "./types.js";

export interface CliIo {
  stdout: (s: string) => void;
  stderr: (s: string) => void;
  env: NodeJS.ProcessEnv;
  /** Tests inject a client; otherwise the Claude API client is built from ANTHROPIC_API_KEY. */
  clientFactory?: (apiKey: string | undefined) => LlmClient | null;
}

const USAGE = `usage: bathys-review <command> <package dir|.bpk> [options]

commands:
  check    deterministic checks; prints JSON findings with file:line evidence
  bundle   build the nonce-fenced LLM input (JSON; --format text for the text only)
  llm      run the Claude review and refuter passes (needs ANTHROPIC_API_KEY)
  report   render the Markdown report (uses --llm result if given)
  run      check + bundle + llm + report into --out-dir

options:
  --prev <dir|.bpk>        previously approved version (update review)
  --out <file>             write output to a file instead of stdout (check, bundle, llm, report)
  --out-dir <dir>          run: where to write check.json, bundle.json, llm.json, report.md (default ./review-out)
  --schema <file>          manifest JSON Schema (default: schemas/manifest.schema.json if present)
  --no-schema              do not use a JSON Schema, only the built-in §3.2 rules
  --fail-on <severity>     check/run: exit 4 if a deterministic finding has at least this severity
  --format json|text       bundle: output format (default json)
  --max-chars <n>          bundle: size budget in characters (default 600000)
  --no-deterministic       bundle/llm: do not include deterministic findings as leads
  --model <id>             llm/run: the model to review with (required without --replay; env BATHYS_REVIEW_MODEL)
  --effort <level>         llm/run: low|medium|high|xhigh|max (default high)
  --max-tokens <n>         llm/run: output budget per pass (default 64000)
  --no-fallback            llm/run: do not let the API retry a refusal on its fallback model
  --no-refute              llm/run: skip the refuter pass
  --replay <file>          llm/run: use recorded responses instead of the API (no network)
  --record <file>          llm/run: save the API responses for later --replay
  --llm <file>             report: LLM result JSON from "llm"
  --bundle <file>          report/llm: bundle JSON from "bundle"
  --link-base <url>        report: prefix for line links (e.g. https://github.com/o/r/blob/<commit>/package)
  --skip-llm               run: deterministic only; the report then says human review is required
  -h, --help               show this help

exit codes: 0 ok, 1 error, 2 usage, 3 ANTHROPIC_API_KEY missing, 4 --fail-on threshold reached`;

class UsageError extends Error {}

export async function main(argv: string[], io: CliIo): Promise<number> {
  let parsed;
  try {
    parsed = parseArgs({
      args: argv,
      allowPositionals: true,
      strict: true,
      options: {
        prev: { type: "string" }, out: { type: "string" }, "out-dir": { type: "string" }, schema: { type: "string" },
        "no-schema": { type: "boolean" }, "fail-on": { type: "string" }, format: { type: "string" }, "max-chars": { type: "string" },
        "no-deterministic": { type: "boolean" }, model: { type: "string" }, effort: { type: "string" }, "max-tokens": { type: "string" },
        "no-fallback": { type: "boolean" }, "no-refute": { type: "boolean" }, replay: { type: "string" }, record: { type: "string" },
        llm: { type: "string" }, bundle: { type: "string" }, "link-base": { type: "string" }, "skip-llm": { type: "boolean" },
        help: { type: "boolean", short: "h" },
      },
    });
  } catch (e) {
    io.stderr(`bathys-review: ${(e as Error).message}\n\n${USAGE}\n`);
    return 2;
  }
  const { values: v, positionals } = parsed;
  if (v.help || positionals.length === 0) { io.stdout(USAGE + "\n"); return positionals.length === 0 && !v.help ? 2 : 0; }
  const [cmd, target, ...extra] = positionals;
  if (!["check", "bundle", "llm", "report", "run"].includes(cmd!)) { io.stderr(`bathys-review: unknown command "${cmd}"\n\n${USAGE}\n`); return 2; }
  if (!target) { io.stderr(`bathys-review: ${cmd} needs a package directory or .bpk\n`); return 2; }
  if (extra.length) { io.stderr(`bathys-review: unexpected arguments: ${extra.join(" ")}\n`); return 2; }
  try {
    for (const p of [target, v.prev].filter(Boolean) as string[]) if (!fs.existsSync(p)) throw new UsageError(`no such file or directory: ${p}`);
    const failOn = v["fail-on"];
    if (failOn !== undefined && !isSeverity(failOn)) throw new UsageError(`--fail-on must be one of critical, high, medium, low, info`);
    const effort = (v.effort ?? "high") as Effort;
    if (!["low", "medium", "high", "xhigh", "max"].includes(effort)) throw new UsageError("--effort must be low, medium, high, xhigh or max");
    const num = (s: string | undefined, name: string, def: number) => {
      if (s === undefined) return def;
      const n = Number(s);
      if (!Number.isInteger(n) || n <= 0) throw new UsageError(`${name} must be a positive integer`);
      return n;
    };
    const maxChars = num(v["max-chars"], "--max-chars", 600_000);
    const maxTokens = num(v["max-tokens"], "--max-tokens", 64_000);
    const schemaPath = v["no-schema"] ? null : v.schema;
    const check = await runCheck(target, v.prev ?? null, schemaPath === undefined ? {} : { schemaPath });
    const write = (file: string | undefined, content: string) => { if (file) fs.writeFileSync(file, content); else io.stdout(content); };
    const failCode = () => (failOn && check.report.findings.some((f) => SEV_RANK[f.severity] >= SEV_RANK[failOn as Severity]) ? 4 : 0);
    const bundleOpts = { maxChars, includeDeterministic: !v["no-deterministic"] };
    const llmOpts = { model: v.model ?? io.env.BATHYS_REVIEW_MODEL ?? "", effort, maxTokens, fallback: !v["no-fallback"], refute: !v["no-refute"] };

    if (cmd === "check") {
      write(v.out, JSON.stringify(check.report, null, 2) + "\n");
      return failCode();
    }
    if (cmd === "bundle") {
      const b = buildBundle(check, bundleOpts);
      write(v.out, v.format === "text" ? b.text : JSON.stringify(b, null, 2) + "\n");
      return 0;
    }
    const loadBundle = (): Bundle => {
      if (!v.bundle) return buildBundle(check, bundleOpts);
      const b = JSON.parse(fs.readFileSync(v.bundle, "utf8")) as Bundle;
      if (b.schema !== "bathys-review/bundle@1" || typeof b.nonce !== "string" || typeof b.text !== "string") throw new UsageError(`${v.bundle} is not a bundle from "bathys-review bundle"`);
      if (b.contentSha256 !== check.report.input.contentSha256) throw new UsageError(`${v.bundle} was built from a different package than ${target}`);
      return b;
    };
    const makeClient = (): LlmClient | null => {
      if (!v.replay && !llmOpts.model) throw new UsageError("no model: pass --model or set BATHYS_REVIEW_MODEL");
      let client: LlmClient | null;
      if (v.replay) client = ReplayLlmClient.fromFile(v.replay);
      else if (io.clientFactory) client = io.clientFactory(io.env.ANTHROPIC_API_KEY);
      else client = defaultClient(io.env.ANTHROPIC_API_KEY);
      if (client && v.record) client = new RecordingLlmClient(client, v.record);
      return client;
    };
    const noKey = () => {
      io.stderr("bathys-review: ANTHROPIC_API_KEY is not set, so the LLM review cannot run.\n" +
        "Set it to an API key for the Claude API, use --replay <recording> for an offline run,\n" +
        (cmd === "run" ? "or pass --skip-llm for a deterministic-only report (it will say a human review is required).\n" : "or run `bathys-review report` without --llm for a deterministic-only report.\n"));
      return 3;
    };
    if (cmd === "llm") {
      const bundle = loadBundle();
      const client = makeClient();
      if (!client) return noKey();
      const res = await runLlmStage({ check: check.report, bundle, files: check.pkg.files }, client, llmOpts);
      write(v.out, JSON.stringify(res, null, 2) + "\n");
      warnStage(io, res);
      return 0;
    }
    if (cmd === "report") {
      const llm = v.llm ? (JSON.parse(fs.readFileSync(v.llm, "utf8")) as LlmResult) : null;
      if (llm && llm.schema !== "bathys-review/llm@1") throw new UsageError(`${v.llm} is not a result from "bathys-review llm"`);
      if (llm && llm.contentSha256 !== check.report.input.contentSha256) io.stderr(`bathys-review: ${v.llm} was produced for a different package; the report ignores it and requires human review\n`);
      const bundle = v.bundle ? loadBundle() : null;
      const md = renderReport({ check: check.report, llm, bundle, files: check.pkg.files, ...(v["link-base"] ? { linkBase: v["link-base"] } : {}), llmSkippedReason: "no --llm result given" });
      write(v.out, md);
      return 0;
    }
    // run
    const outDir = v["out-dir"] ?? "review-out";
    fs.mkdirSync(outDir, { recursive: true });
    fs.writeFileSync(path.join(outDir, "check.json"), JSON.stringify(check.report, null, 2) + "\n");
    const bundle = buildBundle(check, bundleOpts);
    fs.writeFileSync(path.join(outDir, "bundle.json"), JSON.stringify(bundle, null, 2) + "\n");
    let llm: LlmResult | null = null;
    if (!v["skip-llm"]) {
      const client = makeClient();
      if (!client) return noKey();
      llm = await runLlmStage({ check: check.report, bundle, files: check.pkg.files }, client, llmOpts);
      fs.writeFileSync(path.join(outDir, "llm.json"), JSON.stringify(llm, null, 2) + "\n");
      warnStage(io, llm);
    }
    const md = renderReport({ check: check.report, llm, bundle, files: check.pkg.files, ...(v["link-base"] ? { linkBase: v["link-base"] } : {}), llmSkippedReason: "--skip-llm" });
    fs.writeFileSync(path.join(outDir, "report.md"), md);
    io.stdout(`${path.join(outDir, "report.md")}: ${llm ? llm.verdict.recommendation : "human-review (deterministic only)"}; deterministic max severity ${check.report.maxSeverity}\n`);
    return failCode();
  } catch (e) {
    if (e instanceof UsageError) { io.stderr(`bathys-review: ${e.message}\n`); return 2; }
    const key = io.env.ANTHROPIC_API_KEY;
    let msg = (e as Error).stack ?? String(e);
    if (key) msg = msg.split(key).join("[redacted]");
    io.stderr(`bathys-review: ${msg}\n`);
    return 1;
  }
}

function warnStage(io: CliIo, r: LlmResult): void {
  if (r.review.status !== "ok") io.stderr(`bathys-review: LLM review ${r.review.status}: ${r.review.detail ?? ""} -> routed to human review\n`);
  if (r.refute.status !== "ok" && r.refute.status !== "skipped") io.stderr(`bathys-review: refuter ${r.refute.status}: ${r.refute.detail ?? ""}\n`);
  if (r.review.fallbackUsed) io.stderr(`bathys-review: the requested model declined; a fallback model (${r.review.model}) produced the review\n`);
}

function defaultClient(apiKey: string | undefined): LlmClient | null {
  return apiKey ? new AnthropicLlmClient({ apiKey }) : null;
}

const isMain = (() => {
  try {
    return !!process.argv[1] && import.meta.url === pathToFileURL(fs.realpathSync(process.argv[1])).href;
  } catch {
    return false;
  }
})();

if (isMain) {
  const code = await main(process.argv.slice(2), {
    stdout: (s) => process.stdout.write(s),
    stderr: (s) => process.stderr.write(s),
    env: process.env,
  });
  process.exitCode = code;
}

