// SPDX-License-Identifier: MIT
// Authoring-tool fidelity and test hygiene: click resolves with the re-rendered tree, strict mode
// for event listeners the SDK drops, scratch directories never outlive their process, and the
// string rules come from bathys-proto (wasm) where JavaScript's differ.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, rmSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, test } from "node:test";
import { FakeHost, FakeHostError, textContent, valueAllowed } from "@bathysphere/fake-host";
import type { Manifest } from "@bathysphere/sdk";
import { pkg } from "./helpers.js";

const manifest: Manifest = {
  manifestVersion: 1,
  id: "io.github.test.strict",
  name: "Strict",
  version: "1.0.0",
  description: "Strict mode tests.",
  authors: ["test"],
  license: "MIT",
  api: "^1.1",
  contributes: { panels: [{ id: "main", title: "Strict" }] },
  permissions: ["storage"],
};
const entry = join(pkg, "test", "fixtures", "strict-plugin.tsx");

describe("click and strict mode", () => {
  test("click resolves after the handler's tree push: the new tree is there without settle()", async () => {
    const host = await FakeHost.start({ entry, manifest, mode: "vm", strict: false });
    try {
      await host.render("panel", "main");
      await host.click("Add");
      assert.match(textContent(host.tree("panel", "main")), /count 1/);
      await host.click("Add");
      assert.match(textContent(host.tree("panel", "main")), /count 2/);
    } finally {
      await host.stop();
    }
  });

  test("a listener the SDK dropped for a missing permission is a problem, and an error in strict mode", async () => {
    const lax = await FakeHost.start({ entry, manifest, mode: "vm", strict: false });
    try {
      await lax.render("panel", "main");
      assert.deepEqual(lax.problems.filter((p) => p.kind === "event-dropped").map((p) => p.message), ['event "battery.changed" needs permission "system.info", which the manifest does not request']);
    } finally {
      await lax.stop();
    }
    const strict = await FakeHost.start({ entry, manifest, mode: "vm", strict: true });
    try {
      await assert.rejects(strict.render("panel", "main"), (e: unknown) => e instanceof FakeHostError && /strict mode: event "battery\.changed" needs permission "system\.info"/.test(e.message));
      // Thrown once; the host keeps working.
      await strict.render("panel", "main");
    } finally {
      await strict.stop();
    }
    // With the permission the listener is subscribed: nothing to report.
    const ok = await FakeHost.start({ entry, manifest: { ...manifest, permissions: ["storage", "system.info"] }, mode: "vm", strict: true });
    try {
      await ok.render("panel", "main");
      assert.deepEqual(ok.problems.filter((p) => p.kind === "event-dropped"), []);
    } finally {
      await ok.stop();
    }
  });
});

describe("scratch directories", () => {
  test("a host that is never stopped leaves nothing behind when its process exits", () => {
    const script = `import { FakeHost } from "@bathysphere/fake-host";
const h = await FakeHost.start({ entry: ${JSON.stringify(entry)}, manifest: ${JSON.stringify(manifest)}, mode: "vm" });
process.stdout.write(h["root"]);
process.exit(0);
`;
    const dir = mkdtempSync(join(pkg, ".test-out", "scratch-"));
    try {
      writeFileSync(join(dir, "run.mjs"), script);
      const r = spawnSync(process.execPath, [join(dir, "run.mjs")], { encoding: "utf8", cwd: pkg, timeout: 60_000 });
      assert.equal(r.status, 0, r.stderr);
      assert.match(r.stdout, /bathys-fake-/);
      assert.equal(existsSync(r.stdout), false, `${r.stdout} was removed at exit`);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  test("a directory whose owner process is gone is swept at the next start", async () => {
    const base = existsSync("/tmp") ? "/tmp" : tmpdir();
    // A pid that is not running: one above the kernel's limit.
    const dead = join(base, "bathys-fake-test-dead");
    mkdirSync(dead, { recursive: true });
    writeFileSync(join(dead, ".owner"), "4194305\n");
    const mine = join(base, "bathys-fake-test-alive");
    mkdirSync(mine, { recursive: true });
    writeFileSync(join(mine, ".owner"), `${process.pid}\n`);
    const old = join(base, "bathys-fake-test-old");
    mkdirSync(old, { recursive: true });
    const t = new Date(Date.now() - 7 * 3600_000);
    utimesSync(old, t, t);
    try {
      const { sweepStale } = await import("../src/scratch.js");
      const removed = sweepStale(base);
      assert.ok(removed.includes(dead), removed.join());
      assert.ok(removed.includes(old), removed.join());
      assert.ok(existsSync(mine), "a live owner's directory is kept");
      assert.ok(!readdirSync(base).includes("bathys-fake-test-dead"));
    } finally {
      for (const d of [dead, mine, old]) rmSync(d, { recursive: true, force: true });
    }
  });
});

describe("string rules from bathys-proto (wasm)", () => {
  test("launch-option patterns are Rust regex, not JavaScript RegExp", () => {
    const allow = { X: { reason: "test" } };
    // `(?i)` is Rust syntax that JavaScript's RegExp refuses; hostd compiles it.
    assert.equal(valueAllowed("X", "^(?i)on$", "ON", allow), true);
    assert.equal(valueAllowed("X", "^(?i)on$", "off", allow), false);
    // Look-around compiles in JavaScript but not in Rust's regex: refused, as hostd refuses it.
    assert.equal(valueAllowed("X", "^(?=o)on$", "on", allow), false);
  });
});
