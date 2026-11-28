// SPDX-License-Identifier: MIT
// `pack`: a deterministic .bpk exactly per SPEC §3.1 and the store's rules, read back strictly,
// checked by tools/review and accepted by bathys-store (bathys-catalog) when they are built.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { chmodSync, cpSync, existsSync, readdirSync, readFileSync, utimesSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { describe, test } from "node:test";
import { loadProject, packProject, readBpk, locateReview } from "@bathysphere/plugin-cli";
import { BRIDGE_MAIN, hasCommand, manifest, PKG, PNG, project, REPO, tmp, writeFiles } from "./helpers.js";

/** A project whose bundle depends on nothing installed, so its archive bytes can be snapshotted. */
function fixedProject() {
  return project(
    {
      "src/main.js": BRIDGE_MAIN,
      "assets/icon.png": PNG,
      "assets/luts/warm.cube": "LUT_3D_SIZE 2\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1\n",
      "i18n/de.json": '{"hello":"Hallo"}\n',
      "CHANGELOG.md": "# 1.2.3\n",
    },
    manifest({ icon: "assets/icon.png", contributes: { panels: [{ id: "main", title: "Fixture", icon: "assets/icon.png" }], looks: [{ id: "warm", title: "Warm", lut: "assets/luts/warm.cube" }] } }),
  );
}

describe("pack", () => {
  test("writes <id>-<version>.bpk with exactly the package's entries; byte snapshot", async () => {
    const p = fixedProject();
    try {
      const r = await packProject(loadProject(p.dir), { review: false });
      assert.deepEqual(r.diagnostics.filter((d) => d.severity !== "info"), []);
      assert.equal(r.out, join(p.dir, "io.github.tester.fixture-1.2.3.bpk"));
      assert.deepEqual(r.files, ["CHANGELOG.md", "LICENSE", "README.md", "assets/", "assets/icon.png", "assets/luts/", "assets/luts/warm.cube", "i18n/", "i18n/de.json", "main.js", "manifest.json"]);
      const bytes = readFileSync(r.out!);
      assert.equal(r.sha256, createHash("sha256").update(bytes).digest("hex"));
      const arc = readBpk(bytes);
      assert.equal(Buffer.from(arc.files.get("main.js")!).toString(), readFileSync(join(p.dir, "dist", "main.js"), "utf8"));
      assert.ok(![...arc.files.keys()].some((f) => f.endsWith(".map")), "no source map in the package");
      const snapPath = join(PKG, "test", "snapshots", "pack.json");
      const now = { bytes: bytes.length, sha256: r.sha256 };
      if (process.env.UPDATE_SNAPSHOTS === "1") writeFileSync(snapPath, `${JSON.stringify(now, null, 2)}\n`);
      else assert.deepEqual(now, JSON.parse(readFileSync(snapPath, "utf8")), "the packed bytes changed (UPDATE_SNAPSHOTS=1 to accept a deliberate change)");
    } finally {
      p.cleanup();
    }
  });

  test("the same sources give the same bytes: another directory, other mtimes and modes, another run", async () => {
    const a = fixedProject();
    const b = tmp();
    try {
      cpSync(a.dir, b.dir, { recursive: true });
      utimesSync(join(b.dir, "assets", "icon.png"), new Date(2001, 1, 1), new Date(2001, 1, 1));
      chmodSync(join(b.dir, "README.md"), 0o600);
      chmodSync(join(b.dir, "assets"), 0o700);
      const ra = await packProject(loadProject(a.dir), { review: false });
      const rb = await packProject(loadProject(b.dir), { review: false, out: join(b.dir, "other-name.bpk") });
      assert.equal(rb.out, join(b.dir, "other-name.bpk"));
      assert.equal(ra.sha256, rb.sha256);
      const again = await packProject(loadProject(a.dir), { review: false });
      assert.equal(again.sha256, ra.sha256);
    } finally {
      a.cleanup();
      b.cleanup();
    }
  });

  test("nothing is written when a check fails", async () => {
    const p = project({ "src/main.js": BRIDGE_MAIN }, manifest({ icon: "assets/missing.png" }));
    try {
      const r = await packProject(loadProject(p.dir), { review: false });
      assert.equal(r.out, undefined);
      assert.ok(r.diagnostics.some((d) => d.code === "manifest.missing" && d.pointer === "/icon"));
      assert.deepEqual(readdirSync(p.dir).filter((f) => f.includes(".bpk")), []);
    } finally {
      p.cleanup();
    }
  });

  test("--no-build packs dist/ as it is, after the same checks", async () => {
    const p = fixedProject();
    try {
      const first = await packProject(loadProject(p.dir), { review: false });
      const nb = await packProject(loadProject(p.dir), { review: false, noBuild: true, out: join(p.dir, "nb.bpk") });
      assert.equal(nb.sha256, first.sha256, "the same bytes as packing with a build");
      writeFiles(p.dir, { "dist/extra.txt": "stray" });
      const bad = await packProject(loadProject(p.dir), { review: false, noBuild: true, out: join(p.dir, "bad.bpk") });
      assert.equal(bad.out, undefined);
      assert.ok(bad.diagnostics.some((d) => d.code === "package.unexpected-file" && d.file === "extra.txt"));
      writeFiles(p.dir, { "dist/extra.txt": "" });
      const { rmSync, symlinkSync } = await import("node:fs");
      rmSync(join(p.dir, "dist", "extra.txt"));
      symlinkSync("/etc/hostname", join(p.dir, "dist", "assets", "link.txt"));
      const link = await packProject(loadProject(p.dir), { review: false, noBuild: true, out: join(p.dir, "link.bpk") });
      assert.ok(link.diagnostics.some((d) => d.code === "package.symlink"));
      assert.equal(existsSync(join(p.dir, "link.bpk")), false);
    } finally {
      p.cleanup();
    }
  });
});

describe("pack interoperability", () => {
  test("GNU tar extracts the files byte for byte", async (t) => {
    if (!hasCommand("tar")) return t.skip("tar is not installed");
    const p = fixedProject();
    const x = tmp();
    try {
      const r = await packProject(loadProject(p.dir), { review: false });
      const res = spawnSync("tar", ["-xzf", r.out!, "-C", x.dir], { encoding: "utf8" });
      assert.equal(res.status, 0, res.stderr);
      for (const f of ["manifest.json", "main.js", "assets/icon.png", "assets/luts/warm.cube", "i18n/de.json"]) {
        assert.deepEqual(readFileSync(join(x.dir, f)), readFileSync(join(p.dir, "dist", f)), f);
      }
    } finally {
      p.cleanup();
      x.cleanup();
    }
  });

  test("tools/review's archive checker finds no package problem in the .bpk", async (t) => {
    const cli = locateReview();
    if (!cli) return t.skip("tools/review is not built");
    const p = fixedProject();
    try {
      const r = await packProject(loadProject(p.dir), { review: true });
      assert.ok(r.out, JSON.stringify(r.diagnostics));
      const res = spawnSync(process.execPath, [cli, "check", r.out!], { encoding: "utf8" });
      assert.equal(res.status, 0, res.stderr);
      const report = JSON.parse(res.stdout) as { findings: { rule: string; severity: string; message: string }[]; input: { kind: string } };
      assert.equal(report.input.kind, "bpk");
      assert.deepEqual(report.findings.filter((f) => f.rule.startsWith("package.")), []);
    } finally {
      p.cleanup();
    }
  });

  test("bathys-store accepts it: bathys-catalog publishes and verifies the package", async (t) => {
    const bin = ["debug", "release"].map((d) => join(REPO, "target", d, "bathys-catalog")).find((b) => existsSync(b));
    const cli = locateReview();
    if (!bin || !cli) return t.skip("bathys-catalog or tools/review is not built");
    const p = fixedProject();
    const w = tmp();
    try {
      const r = await packProject(loadProject(p.dir), { review: false });
      const run = (...args: string[]) => spawnSync(bin, args, { encoding: "utf8", timeout: 120_000 });
      const init = run("init", join(w.dir, "repo"), "--generate-keys", join(w.dir, "keys"));
      assert.equal(init.status, 0, init.stderr);
      const check = spawnSync(process.execPath, [cli, "check", r.out!, "--out", join(w.dir, "check.json")], { encoding: "utf8" });
      assert.equal(check.status, 0, check.stderr);
      const add = run("add-package", join(w.dir, "repo"), r.out!, "--review", join(w.dir, "check.json"), "--approved-by", "tester", "--source-commit", "0123456789abcdef0123456789abcdef01234567", "--keys", join(w.dir, "keys"), "--allow-findings");
      assert.equal(add.status, 0, add.stderr);
      assert.match(add.stdout, /published io\.github\.tester\.fixture 1\.2\.3/);
      const verify = run("verify", join(w.dir, "repo"));
      assert.equal(verify.status, 0, verify.stderr);
      // The store keeps the package byte for byte.
      const stored = readFileSync(join(w.dir, "repo", "targets", "packages", "io.github.tester.fixture", "io.github.tester.fixture-1.2.3.bpk"));
      assert.deepEqual(stored, readFileSync(r.out!));
    } finally {
      p.cleanup();
      w.cleanup();
    }
  });
});
