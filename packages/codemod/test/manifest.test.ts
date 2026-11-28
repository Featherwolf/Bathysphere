// SPDX-License-Identifier: MIT
// planManifest: every field from plugin.json/package.json, permissions and hosts from what the
// conversion found, and the result accepted by bathys-proto's own validator (the wasm build in
// @bathysphere/plugin-cli).
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { Collector, planManifest, readProject, repositoryUrl } from "@bathysphere/codemod";
import { protoValidateManifest } from "@bathysphere/plugin-cli";

function project(files: Record<string, string | Buffer>): ReturnType<typeof readProject> {
  const dir = mkdtempSync(join(tmpdir(), "bathys-codemod-manifest-"));
  for (const [p, c] of Object.entries(files)) {
    mkdirSync(join(dir, p, ".."), { recursive: true });
    writeFileSync(join(dir, p), c);
  }
  return readProject(dir);
}

function valid(m: Record<string, unknown>): void {
  const r = protoValidateManifest(JSON.stringify(m));
  assert.equal(r.ok, true, JSON.stringify(r));
}

const PNG = Buffer.from("89504e470d0a1a0a0000000d49484452", "hex");

test("fields come from plugin.json and package.json, with their sources", () => {
  const p = project({
    "plugin.json": JSON.stringify({ name: "Battery Pal", author: "Alice <a@example.com>", flags: ["root"], publish: { tags: ["root", "Battery", "power tools", "battery"], description: "Tracks\u0007 the battery." } }),
    "package.json": JSON.stringify({ name: "battery-pal", version: "2.3.4", license: "GPL-3.0-or-later", repository: "git+ssh://git@github.com/Alice/Battery_Pal.git" }),
    "assets/logo.png": PNG,
    "src/index.tsx": "export default 1;",
  });
  const c = new Collector();
  c.permit("notifications", "toaster.toast");
  c.host(c.network, "api.example.com", { file: "src/a.ts", line: 1 });
  c.host(c.media, "@steam-media", { file: "src/a.ts", line: 2 });
  c.routes.push({ path: "/battery-pal/:tab?", component: "Page", exact: false, site: { file: "src/index.tsx", line: 3 } });
  const plan = planManifest(p, c);
  const m = plan.manifest;
  assert.equal(m.id, "io.github.alice.battery-pal");
  assert.equal(m.name, "Battery Pal");
  assert.equal(m.version, "2.3.4");
  assert.equal(m.description, "Tracks the battery.");
  assert.deepEqual(m.authors, ["Alice"]);
  assert.equal(m.license, "GPL-3.0-or-later");
  assert.equal(m.source, "https://github.com/Alice/Battery_Pal");
  assert.deepEqual(m.categories, ["battery", "power-tools"]);
  assert.equal(m.icon, "assets/logo.png");
  assert.deepEqual(m.permissions, ["network", "notifications"]);
  assert.deepEqual(m.network, ["api.example.com"]);
  assert.deepEqual(m.media, { images: ["@steam-media"] });
  assert.deepEqual((m.contributes as { panels: Array<{ id: string }> }).panels.map((x) => x.id), ["main", "battery-pal"]);
  assert.equal(plan.notes.find((n) => n.field === "id")?.confidence, "medium");
  valid(m);
});

test("defaults and refusals: reserved names, bad versions, unknown licences, no icon", () => {
  const p = project({
    "plugin.json": JSON.stringify({ name: "Steam", author: "" }),
    "package.json": JSON.stringify({ version: "v1", license: "GNU" }),
    "assets/screenshot.png": PNG,
    "assets/notes.md": "# no",
  });
  const plan = planManifest(p, new Collector());
  const m = plan.manifest;
  assert.equal(m.name, "Ported plugin");
  assert.equal(m.version, "0.1.0");
  assert.equal(m.license, "GNU");
  assert.equal(plan.licenseKnown, false);
  assert.equal(m.icon, undefined);
  assert.ok(plan.notes.some((n) => n.field === "name" && n.todo));
  assert.ok(plan.notes.some((n) => n.field === "license" && n.confidence === "low"));
  assert.deepEqual(plan.skippedAssets.map((s) => s.path), ["assets/notes.md"]);
  valid(m);
});

test("--id, --name and --qam", () => {
  const p = project({ "plugin.json": JSON.stringify({ name: "X", author: "Y" }) });
  const plan = planManifest(p, new Collector(), { id: "org.example.chosen", name: "Chosen", qam: true });
  assert.equal(plan.manifest.id, "org.example.chosen");
  assert.equal(plan.manifest.name, "Chosen");
  assert.deepEqual((plan.manifest.contributes as { quickAccessTabs: unknown[] }).quickAccessTabs, [{ id: "qam", title: "Chosen" }]);
  valid(plan.manifest);
});

test("repository URL forms", () => {
  assert.deepEqual(repositoryUrl({ repository: { url: "git+https://github.com/o/r.git" } }), { url: "https://github.com/o/r", owner: "o", repo: "r" });
  assert.deepEqual(repositoryUrl({ repository: "github:o/r" }), { url: "https://github.com/o/r", owner: "o", repo: "r" });
  assert.deepEqual(repositoryUrl({ repository: "o/r" }), { url: "https://github.com/o/r", owner: "o", repo: "r" });
  assert.equal(repositoryUrl({}), undefined);
});
