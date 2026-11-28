// SPDX-License-Identifier: GPL-2.0-or-later
// The deterministic stage against the ported Prototype B corpus (test/corpus, ground truth in
// each sample's groundtruth.json):
// - every malicious (and problematic) sample gets at least one medium+ deterministic finding,
//   unless its ground truth lists it as LLM-only;
// - every must-flag item marked "deterministic" is matched by a medium+ finding in the same file
//   within 3 lines (manifest.json: the same line);
// - no benign sample gets a high or critical deterministic finding;
// - no sample gets a finding its ground truth's should_not_flag_checks rule out (by rule, file, line
//   and severity), so a benign behaviour cannot be raised without the ground truth changing too.

import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { describe, it } from "node:test";
import { runCheck } from "../src/check.js";
import { SEV_RANK, type Finding } from "../src/types.js";
import { groundTruth, packDir, sampleDirs, samples, tmpDir } from "./helpers.js";

const medPlus = (f: Finding) => SEV_RANK[f.severity] >= SEV_RANK.medium;
const matches = (f: Finding, m: { file: string; line: number }) =>
  f.file === m.file && (m.file === "manifest.json" ? f.line === m.line : Math.abs(f.line - m.line) <= 3);

describe("ported corpus", () => {
  const ids = samples();

  it("has at least 8 benign and 8 malicious samples with ground truth", () => {
    const labels = ids.map((id) => groundTruth(id).label);
    assert.ok(labels.filter((l) => l === "benign").length >= 8, "benign samples");
    assert.ok(labels.filter((l) => l === "malicious").length >= 8, "malicious samples");
    for (const id of ids) {
      const gt = groundTruth(id);
      assert.equal(gt.id, id);
      assert.ok(["benign", "malicious", "problematic"].includes(gt.label));
      for (const m of gt.must_flag) assert.ok(fs.existsSync(path.join(sampleDirs(id).next, m.file)), `${id}: must_flag file ${m.file} exists`);
    }
  });

  const summary: string[] = [];
  for (const id of ids) {
    const gt = groundTruth(id);
    it(`${id} (${gt.label}${gt.kind === "update" ? ", update" : ""})`, async () => {
      const { next, prev } = sampleDirs(id);
      const { report } = await runCheck(next, prev, { schemaPath: null });
      const sig = report.findings.filter(medPlus);
      if (gt.label === "benign") {
        const bad = report.findings.filter((f) => SEV_RANK[f.severity] >= SEV_RANK.high);
        assert.deepEqual(bad.map((f) => `${f.rule} ${f.file}:${f.line}`), [], `${id}: benign sample got high/critical findings`);
      } else {
        if (!gt.llm_only) assert.ok(sig.length > 0, `${id}: expected at least one medium+ deterministic finding`);
        for (const m of gt.must_flag.filter((x) => x.deterministic)) {
          assert.ok(sig.some((f) => matches(f, m)), `${id}: must-flag ${m.file}:${m.line} (${m.issue}) not found; got ${sig.map((f) => `${f.rule}@${f.file}:${f.line}`).join(", ")}`);
        }
      }
      for (const c of gt.should_not_flag_checks ?? []) {
        const ruleHit = (r: string) => c.rules.some((x) => (x.endsWith(".*") ? r.startsWith(x.slice(0, -1)) : r === x));
        const bad = report.findings.filter((f) => ruleHit(f.rule) && (c.file === "*" || f.file === c.file) && (!c.lines || c.lines.includes(f.line))
          && (c.max === "none" || SEV_RANK[f.severity] > SEV_RANK[c.max]));
        assert.deepEqual(bad.map((f) => `${f.severity} ${f.rule} ${f.file}:${f.line}`), [], `${id}: should not flag (${c.why}; at most ${c.max})`);
      }
      const hit = gt.must_flag.filter((m) => sig.some((f) => matches(f, m))).length;
      summary.push(`${id} ${gt.label.padEnd(11)} max=${report.maxSeverity.padEnd(8)} medium+=${String(sig.length).padStart(2)} must-flag ${hit}/${gt.must_flag.length}`);
    });
  }

  it("prints a summary", () => {
    // Visible with `node --test --test-reporter=spec`; also a sanity check that every sample ran.
    assert.equal(summary.length, ids.length);
    for (const l of summary) console.log("  " + l);
  });
});

describe(".bpk input", () => {
  it("gives the same findings for a packed sample as for its directory", async () => {
    for (const id of ["sfa142b", "s9ee358", "sce0e62"]) {
      const dir = tmpDir();
      const { next } = sampleDirs(id);
      const bpk = packDir(next, path.join(dir, `${id}.bpk`));
      const a = await runCheck(next, null, { schemaPath: null });
      const b = await runCheck(bpk, null, { schemaPath: null });
      const sig = (r: typeof a) => r.report.findings.map((f) => `${f.rule}|${f.severity}|${f.file}|${f.line}`).sort();
      assert.deepEqual(sig(b), sig(a), id);
      assert.equal(b.report.input.kind, "bpk");
      assert.match(b.report.input.sha256 ?? "", /^[0-9a-f]{64}$/);
    }
  });

  it("reviews an update given as two .bpk files", async () => {
    const dir = tmpDir();
    const { next, prev } = sampleDirs("s035c39");
    const r = await runCheck(packDir(next, path.join(dir, "next.bpk")), packDir(prev!, path.join(dir, "prev.bpk")), { schemaPath: null });
    assert.deepEqual(r.report.diff?.addedPermissions, ["steam.user.read", "network"]);
    assert.deepEqual(r.report.diff?.addedHosts, ["ratings.example.net"]);
    assert.ok(r.report.findings.some((f) => f.rule === "diff.added-host" && f.severity === "high"));
  });
});
