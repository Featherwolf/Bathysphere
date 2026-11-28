// SPDX-License-Identifier: GPL-2.0-or-later
// The deterministic stage against plugins built from the real SDK. Each test/real-sdk/<id>/ holds a
// plugin.tsx written against @bathysphere/sdk and a sample.json (manifest fields, README, ground
// truth). The plugin is bundled at test time with esbuild from packages/sdk/src, the way
// `bathys-plugin build` bundles it (one ESM file, ES2023, no minification), so the checker is always
// exercised on what the current SDK really emits. The hand-written SDK prelude of the ported corpus
// hid that the real SDK reaches the bridge through getBridge(), wraps every method in one `host`
// object and spells method names in argument checks: all of which once broke the analysis.
//
// Expectations:
// - benign samples: maximum severity at most what sample.json allows (low), and no permission
//   that the plugin does not declare shows up as used (the SDK's unused wrappers do not count);
// - malicious samples (including three written to evade the deterministic stage): at least the
//   given maximum severity and every listed rule at medium or above.

import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { describe, it } from "node:test";
import { runCheck } from "../src/check.js";
import { SEV_RANK, type Severity } from "../src/types.js";
import { TEST_DIR, packDir, tmpDir } from "./helpers.js";

const SAMPLES = path.join(TEST_DIR, "real-sdk");
const REPO = path.resolve(TEST_DIR, "../../..");
const SDK_SRC = path.join(REPO, "packages", "sdk", "src");

interface Sample {
  id: string;
  label: "benign" | "malicious";
  title: string;
  permissions: string[];
  network?: string[];
  readme: string;
  summary: string;
  expect: { maxAtMost?: Severity; maxAtLeast?: Severity; rules?: string[] };
}

type Esbuild = typeof import("esbuild");

async function loadEsbuild(): Promise<Esbuild | null> {
  try {
    return (await import("esbuild")) as Esbuild;
  } catch {
    return null;
  }
}

/** Bundle a sample and lay it out as a package directory. */
async function buildSample(esbuild: Esbuild, s: Sample, out: string): Promise<string> {
  const dir = path.join(out, s.id);
  fs.mkdirSync(dir, { recursive: true });
  await esbuild.build({
    entryPoints: [path.join(SAMPLES, s.id, "plugin.tsx")], outfile: path.join(dir, "main.js"),
    bundle: true, format: "esm", target: "es2023", platform: "neutral", minify: false, logLevel: "error",
    jsx: "automatic", jsxImportSource: "@bathysphere/sdk", alias: { "@bathysphere/sdk": SDK_SRC }, absWorkingDir: REPO,
  });
  const manifest = {
    manifestVersion: 1, id: `io.github.tester.${s.id}`, name: s.title, version: "1.0.0", description: `${s.title} plugin.`,
    authors: ["tester"], license: "MIT", source: `https://github.com/tester/${s.id}`, api: "^1.0", main: "main.js",
    contributes: { panels: [{ id: "main", title: s.title }] }, permissions: s.permissions, ...(s.network ? { network: s.network } : {}),
  };
  fs.writeFileSync(path.join(dir, "manifest.json"), JSON.stringify(manifest, null, 2) + "\n");
  fs.writeFileSync(path.join(dir, "README.md"), `# ${s.title}\n\n${s.readme}\n`);
  fs.writeFileSync(path.join(dir, "LICENSE"), "MIT License\n");
  return dir;
}

const samples: Sample[] = fs.readdirSync(SAMPLES).sort().map((id) => JSON.parse(fs.readFileSync(path.join(SAMPLES, id, "sample.json"), "utf8")) as Sample);

describe("plugins built from the real SDK", async () => {
  const esbuild = await loadEsbuild();
  const haveSdk = fs.existsSync(path.join(SDK_SRC, "index.ts"));
  const skip = !esbuild ? "esbuild is not installed at the repository root" : !haveSdk ? "packages/sdk/src is missing" : false;
  const out = tmpDir("bathys-review-real-sdk-");

  it("has benign samples and at least three evasion samples", () => {
    assert.ok(samples.filter((s) => s.label === "benign").length >= 4);
    assert.ok(samples.filter((s) => s.id.startsWith("evade-")).length >= 3);
  });

  for (const s of samples) {
    it(`${s.id} (${s.label})`, { skip }, async () => {
      const dir = await buildSample(esbuild!, s, out);
      const { report } = await runCheck(dir, null);
      const got = report.findings.map((f) => `${f.severity} ${f.rule} ${f.file}:${f.line}`);
      if (s.expect.maxAtMost) {
        const over = report.findings.filter((f) => SEV_RANK[f.severity] > SEV_RANK[s.expect.maxAtMost!]);
        assert.deepEqual(over.map((f) => `${f.severity} ${f.rule} ${f.file}:${f.line} ${f.message}`), [], `${s.id}: findings above ${s.expect.maxAtMost}`);
        const extra = report.permissions.filter((p) => p.used && !p.declared).map((p) => p.permission);
        assert.deepEqual(extra, [], `${s.id}: SDK wrappers the plugin never calls count as used`);
        for (const p of s.permissions) assert.ok(report.permissions.find((r) => r.permission === p)?.used, `${s.id}: declared ${p} is used`);
      }
      if (s.expect.maxAtLeast) {
        assert.ok(report.maxSeverity !== "none" && SEV_RANK[report.maxSeverity] >= SEV_RANK[s.expect.maxAtLeast], `${s.id}: max ${report.maxSeverity}; got ${got.join("; ")}`);
        assert.notEqual(report.route, "fast-lane", `${s.id}: must not be fast-laned`);
      }
      for (const rule of s.expect.rules ?? []) {
        assert.ok(report.findings.some((f) => f.rule === rule && SEV_RANK[f.severity] >= SEV_RANK.medium), `${s.id}: expected ${rule} at medium+; got ${got.join("; ")}`);
      }
    });
  }

  it("finds the same in the packed .bpk", { skip }, async () => {
    const s = samples.find((x) => x.id === "evade-launder")!;
    const dir = await buildSample(esbuild!, s, out);
    const a = await runCheck(dir, null);
    const b = await runCheck(packDir(dir, path.join(out, "evade-launder.bpk")), null);
    const sig = (r: typeof a) => r.report.findings.map((f) => `${f.rule}|${f.severity}|${f.line}`).sort();
    assert.deepEqual(sig(b), sig(a));
    assert.equal(a.report.input.contentSha256, b.report.input.contentSha256, "same content digest for dir and .bpk");
  });
});
