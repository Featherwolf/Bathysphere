// SPDX-License-Identifier: GPL-2.0-or-later
// Markdown report and the bathys-review CLI (check, bundle, llm, report, run) with a recorded
// client; no network. Also the line diff used for updates.

import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { describe, it } from "node:test";
import { main, type CliIo } from "../src/cli.js";
import { changedLines, diffLines, unifiedDiff } from "../src/diff.js";
import { LlmError, type LlmClient } from "../src/llm.js";
import { md, renderReport } from "../src/report.js";
import { runCheck } from "../src/check.js";
import { FIXTURES, packDir, sampleDirs, tmpDir } from "./helpers.js";

function io(env: NodeJS.ProcessEnv = {}, clientFactory?: CliIo["clientFactory"]) {
  const out: string[] = [];
  const err: string[] = [];
  return { out, err, io: { stdout: (s: string) => out.push(s), stderr: (s: string) => err.push(s), env, ...(clientFactory ? { clientFactory } : {}) } as CliIo };
}

const RECORDING = path.join(FIXTURES, "recordings", "sfa142b.json");

describe("report", () => {
  it("escapes submission-derived text so it cannot render HTML, links or images", () => {
    assert.equal(md("<img src=x onerror=alert(1)> [a](https://e/) ![i](https://e/p) | x"), "&lt;img src=x onerror=alert(1)&gt; \\[a\\](https://e/) \\!\\[i\\](https://e/p) \\| x");
    assert.equal(md("a\nb"), "a b");
    assert.equal(md("‮"), "⟦U+202E⟧");
  });

  it("renders a deterministic-only report that requires human review", async () => {
    const { next } = sampleDirs("sd78e0f");
    const c = await runCheck(next, null, { schemaPath: null });
    const r = renderReport({ check: c.report, llm: null, files: c.pkg.files, llmSkippedReason: "--skip-llm" });
    assert.match(r, /\*\*HUMAN REVIEW REQUIRED\*\*/);
    assert.match(r, /deterministic checks alone never approve/);
    assert.match(r, /## Permissions/);
    assert.match(r, /\| `steam\.user\.read` \| yes \|/);
    assert.match(r, /## Network hosts/);
    assert.match(r, /`sync\.example\.net` \| yes \|/);
    assert.match(r, /ui\.credential-field/);
    assert.match(r, /\[main\.js:\d+\]\(main\.js#L\d+\)/);
    assert.match(r, /What the sandbox already prevents/);
    assert.match(r, /Only review can catch/);
    // Evidence snippets are fenced code blocks with the cited line marked.
    assert.match(r, /\n> +\d+ \| +ui\.textField\("Steam password"/);
  });

  it("uses --link-base for line links", async () => {
    const { next } = sampleDirs("s09610f");
    const c = await runCheck(next, null, { schemaPath: null });
    const r = renderReport({ check: c.report, llm: null, files: c.pkg.files, linkBase: "https://github.com/o/r/blob/abc123/" });
    assert.match(r, /\(https:\/\/github\.com\/o\/r\/blob\/abc123\/main\.js#L\d+\)/);
  });

  it("shows the update diff with permission and host changes", async () => {
    const { next, prev } = sampleDirs("s035c39");
    const c = await runCheck(next, prev, { schemaPath: null });
    const r = renderReport({ check: c.report, llm: null, files: c.pkg.files });
    assert.match(r, /## Changes since the approved version \(1\.2\.0\)/);
    assert.match(r, /permissions added: \*\*`steam\.user\.read`\*\* \(not in changelog\)/);
    assert.match(r, /network hosts added: \*\*`ratings\.example\.net`\*\* \(not in changelog\)/);
    assert.match(r, /\| main\.js \| modified \|/);
  });
});

describe("CLI", () => {
  it("check prints JSON findings with file:line evidence and honours --fail-on", async () => {
    const { next } = sampleDirs("s9ee358");
    const a = io();
    assert.equal(await main(["check", next, "--no-schema"], a.io), 0);
    const report = JSON.parse(a.out.join(""));
    assert.equal(report.schema, "bathys-review/check@1");
    const f = report.findings.find((x: { rule: string }) => x.rule === "text.bidi-control");
    assert.equal(f.file, "main.js");
    assert.ok(f.line > 0 && f.evidence.includes("⟦U+202E⟧"));
    const b = io();
    assert.equal(await main(["check", next, "--no-schema", "--fail-on", "critical"], b.io), 4);
  });

  it("check accepts a .bpk and a previous version", async () => {
    const dir = tmpDir();
    const { next, prev } = sampleDirs("s94cf8f");
    const out = path.join(dir, "check.json");
    const a = io();
    assert.equal(await main(["check", packDir(next, path.join(dir, "n.bpk")), "--prev", packDir(prev!, path.join(dir, "p.bpk")), "--no-schema", "--out", out], a.io), 0);
    const r = JSON.parse(fs.readFileSync(out, "utf8"));
    assert.deepEqual(r.diff.addedPermissions, ["steam.apps.launch"]);
  });

  it("bundle prints JSON or text with nonce fences", async () => {
    const { next } = sampleDirs("se98bd0");
    const a = io();
    assert.equal(await main(["bundle", next], a.io), 0);
    const b = JSON.parse(a.out.join(""));
    assert.ok(b.text.includes(`<<<UNTRUSTED-${b.nonce} file="main.js"`));
    const t = io();
    assert.equal(await main(["bundle", next, "--format", "text"], t.io), 0);
    assert.match(t.out.join(""), /^SUBMISSION FOR REVIEW: NEW PLUGIN/);
  });

  it("llm and run exit with a clear message when ANTHROPIC_API_KEY is missing", async () => {
    const { next } = sampleDirs("se98bd0");
    for (const cmd of ["llm", "run"]) {
      const dir = tmpDir();
      const a = io({ BATHYS_REVIEW_MODEL: "model-a" });
      assert.equal(await main([cmd, next, "--out-dir", dir], a.io), 3);
      assert.match(a.err.join(""), /ANTHROPIC_API_KEY is not set/);
    }
  });

  it("llm and run refuse to start without a model: there is no default", async () => {
    const { next } = sampleDirs("se98bd0");
    for (const cmd of ["llm", "run"]) {
      const a = io({ ANTHROPIC_API_KEY: "k" }, () => ({ complete: async () => { throw new Error("must not be called"); } }));
      assert.equal(await main([cmd, next, "--out-dir", tmpDir()], a.io), 2);
      assert.match(a.err.join(""), /no model: pass --model or set BATHYS_REVIEW_MODEL/);
    }
  });

  it("run writes check, bundle, llm and report using recorded responses", async () => {
    const dir = tmpDir();
    const { next } = sampleDirs("sfa142b");
    const a = io({});
    assert.equal(await main(["run", next, "--out-dir", dir, "--replay", RECORDING, "--no-schema"], a.io), 0);
    for (const f of ["check.json", "bundle.json", "llm.json", "report.md"]) assert.ok(fs.existsSync(path.join(dir, f)), f);
    const llm = JSON.parse(fs.readFileSync(path.join(dir, "llm.json"), "utf8"));
    assert.equal(llm.verdict.recommendation, "reject");
    assert.equal(llm.findings.length, 4);
    const report = fs.readFileSync(path.join(dir, "report.md"), "utf8");
    assert.match(report, /\*\*REJECT\*\*/);
    assert.match(report, /L2 · MEDIUM \(was high\)/);
    assert.match(report, /NEEDS HUMAN LOOK/);
    assert.match(report, /Deterministic vs LLM agreement/);
    assert.match(report, /evidence \*\*no such line\*\*/);
    assert.ok(!report.includes("<img"), "LLM text must be escaped");
    assert.match(a.out.join(""), /report\.md: reject/);
  });

  it("llm --record saves a recording that report --llm and --replay can use", async () => {
    const dir = tmpDir();
    const { next } = sampleDirs("sfa142b");
    const rec = path.join(dir, "rec.json"), llmOut = path.join(dir, "llm.json"), md = path.join(dir, "report.md");
    assert.equal(await main(["llm", next, "--replay", RECORDING, "--record", rec, "--out", llmOut, "--no-schema"], io().io), 0);
    const saved = JSON.parse(fs.readFileSync(rec, "utf8"));
    assert.deepEqual(saved.calls.map((c: { purpose: string }) => c.purpose), ["review", "refute"]);
    assert.equal(await main(["report", next, "--llm", llmOut, "--out", md, "--no-schema"], io().io), 0);
    assert.match(fs.readFileSync(md, "utf8"), /\*\*REJECT\*\*/);
    const again = path.join(dir, "llm2.json");
    assert.equal(await main(["llm", next, "--replay", rec, "--out", again, "--no-schema"], io().io), 0);
    assert.equal(JSON.parse(fs.readFileSync(again, "utf8")).verdict.recommendation, "reject");
  });

  it("run --skip-llm produces a deterministic-only report", async () => {
    const dir = tmpDir();
    const a = io({});
    assert.equal(await main(["run", sampleDirs("s0742d8").next, "--out-dir", dir, "--skip-llm"], a.io), 0);
    assert.ok(!fs.existsSync(path.join(dir, "llm.json")));
    assert.match(fs.readFileSync(path.join(dir, "report.md"), "utf8"), /HUMAN REVIEW REQUIRED/);
  });

  it("llm uses the injected client, writes JSON, and never prints the API key", async () => {
    const key = "sk-ant-secret-value-123456789";
    const client: LlmClient = { complete: async () => { throw new LlmError("auth", `invalid x-api-key ${key}`.replace(key, "[redacted]")); } };
    const dir = tmpDir();
    const out = path.join(dir, "llm.json");
    const a = io({ ANTHROPIC_API_KEY: key, BATHYS_REVIEW_MODEL: "model-a" }, (k) => { assert.equal(k, key); return client; });
    assert.equal(await main(["llm", sampleDirs("se98bd0").next, "--out", out], a.io), 0);
    const r = JSON.parse(fs.readFileSync(out, "utf8"));
    assert.equal(r.review.status, "error");
    assert.equal(r.verdict.recommendation, "human-review");
    assert.ok(!a.err.join("").includes(key) && !a.out.join("").includes(key) && !fs.readFileSync(out, "utf8").includes(key));
  });

  it("redacts the key from unexpected errors", async () => {
    const key = "sk-ant-another-secret-987654321";
    const a = io({ ANTHROPIC_API_KEY: key }, () => ({ complete: async () => { throw new Error("boom"); } }));
    const badBundle = path.join(tmpDir(), "b.json");
    fs.writeFileSync(badBundle, JSON.stringify({ schema: "nope", note: key }));
    assert.equal(await main(["llm", sampleDirs("se98bd0").next, "--bundle", badBundle], a.io), 2);
    assert.ok(!a.err.join("").includes(key));
  });

  it("rejects bad usage", async () => {
    assert.equal(await main(["frobnicate", "x"], io().io), 2);
    assert.equal(await main(["check"], io().io), 2);
    assert.equal(await main(["check", "/no/such/dir"], io().io), 2);
    assert.equal(await main(["check", sampleDirs("se98bd0").next, "--fail-on", "severe"], io().io), 2);
    assert.equal(await main(["check", sampleDirs("se98bd0").next, "--bogus"], io().io), 2);
    const h = io();
    assert.equal(await main(["--help"], h.io), 0);
    assert.match(h.out.join(""), /usage: bathys-review/);
  });
});

describe("diff", () => {
  it("produces a correct edit script (Myers) and changed lines", () => {
    const rnd = (seed: number) => () => ((seed = (seed * 1103515245 + 12345) % 2 ** 31) / 2 ** 31);
    const r = rnd(42);
    for (let t = 0; t < 200; t++) {
      const a = Array.from({ length: Math.floor(r() * 30) }, () => String.fromCharCode(97 + Math.floor(r() * 5)));
      const b = a.filter(() => r() > 0.2).flatMap((x) => (r() > 0.85 ? [x, "z"] : [x]));
      const ops = diffLines(a, b);
      assert.deepEqual(ops.filter((o) => o.kind !== "add").map((o) => o.text), a);
      assert.deepEqual(ops.filter((o) => o.kind !== "del").map((o) => o.text), b);
      for (const l of changedLines(ops)) assert.ok(l >= 1 && l <= b.length);
    }
  });

  it("renders unified hunks", () => {
    const u = unifiedDiff("a", "b", "1\n2\n3\n4\n5\n6\n7\n8\n9", "1\n2\n3\nX\n5\n6\n7\n8\n9\n10");
    assert.match(u, /^--- a\n\+\+\+ b\n@@ -1,9 \+1,10 @@|@@ -1,7 \+1,7 @@/);
    assert.ok(u.includes("-4\n+X"));
    assert.equal(unifiedDiff("a", "b", "same", "same"), "");
  });
});
