// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
// The Quick Access tab: settings, the sections summary, the L3 warning, troubleshooting and
// diagnostics, patch notes and the store view (S18, S19, C1, C2, C4, T1, T3, T7, U3).
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import type { Manifest } from "@bathysphere/sdk";
import { steamRoutes } from "./fixtures/steam.js";
import { byKey, finish, nodes, PLUGIN_DIR, startHost, until } from "./helpers.js";

const CHANGELOG = "# Changelog\n\n## v0.22.0\n\n- First **Bathysphere** release.\n\n## v0.21.1\n\n- Older notes.\n";

test("every setting is a host-drawn control, and the summary follows the section settings", async () => {
  const host = await startHost({ net: { routes: steamRoutes({ appid: 570 }) } });
  const qam = await host.render("quickAccessTab", "qam", {});
  assert.equal(qam.tree.title, "EnhancedGV");
  assert.deepEqual(
    nodes(qam.tree)
      .filter((n) => n.type === "setting")
      .map((n) => n.key),
    ["uiLanguage", "sectionMedia", "sectionAbout", "sectionFeatures", "sectionDeck", "sectionReviews", "sectionNews", "nonSteamSources"],
  );
  assert.equal(byKey(qam.tree, "sections")!.subtitle, "6 of 6 shown · 1 start expanded");
  // Off by default, and while off nothing else of the non-Steam section is drawn.
  assert.equal(byKey(qam.tree, "artwork-from"), undefined);
  assert.equal(byKey(qam.tree, "igdb"), undefined);

  const s = await host.render("gamePageSection", "store", { appid: 570 });
  await until(host, () => !!byKey(s.tree, "reviews"));
  await host.setSetting("sectionReviews", "hidden");
  await host.setSetting("sectionFeatures", "expanded");
  await until(host, () => !byKey(s.tree, "reviews") && byKey(s.tree, "features")?.defaultOpen === true);
  await until(host, () => byKey(qam.tree, "sections")?.subtitle === "5 of 6 shown · 2 start expanded");
  await finish(host);
});

test("the non-Steam description promises only what a user without keys gets", async () => {
  for (const [locale, steamLanguage, want] of [
    ["en", "english", /^Details and a logo from Hasheous .*; cover art and screenshots need your own IGDB account or a Hasheous key\./],
    ["pt-BR", "brazilian", /^Detalhes e logo do Hasheous .*; capas e capturas de tela precisam da sua própria conta IGDB ou de uma chave do Hasheous\./],
  ] as const) {
    const host = await startHost({}, { locale, steamLanguage });
    const qam = await host.render("quickAccessTab", "qam", {});
    const desc = String(byKey(qam.tree, "non-steam-desc")!.text);
    assert.match(desc, want);
    assert.match(desc, /api\.igdb\.com/);
    await finish(host);
  }
});

test("troubleshooting: status, the last error and the diagnostics this plugin can see", async () => {
  const host = await startHost({ net: { routes: [{ url: /\/api\/appdetails\?appids=440&/, error: "ENET" }, ...steamRoutes({ appid: 570 })] } });
  const s = await host.render("gamePageSection", "store", { appid: 570 });
  await until(host, () => !!byKey(s.tree, "deck-badge") && byKey(s.tree, "news")?.subtitle === "2");
  let qam = await host.render("quickAccessTab", "qam", { appid: 570 });
  assert.equal(byKey(qam.tree, "status")!.value, "Working");
  assert.equal(byKey(qam.tree, "last-error"), undefined);
  assert.equal(byKey(qam.tree, "diagnostics")!.collapsible, true);
  assert.equal(byKey(qam.tree, "diag-language")!.value, "english / us — auto (en via steamLanguage)");
  assert.equal(byKey(qam.tree, "diag-data")!.value, "✓/✓/✓/✓");
  assert.equal(byKey(qam.tree, "diag-source")!.value, "steam:570");
  assert.equal(byKey(qam.tree, "diag-layers")!.value, "l0 ✓ · l1 ✓ · l2 ✓ · l3 ✓");
  assert.match(String(byKey(qam.tree, "diag-fetch")!.value), /^ok \(steam:570\) in \d+ s$/);
  await qam.close();

  const bad = await host.render("gamePageSection", "store", { appid: 440 });
  await until(host, () => byKey(bad.tree, "status")?.tone === "warn");
  qam = await host.render("quickAccessTab", "qam", { appid: 440 });
  assert.equal(byKey(qam.tree, "status")!.value, "Working · the last game page had an error");
  assert.equal(byKey(qam.tree, "last-error")!.value, "could not reach store.steampowered.com");
  assert.match(String(byKey(qam.tree, "diag-data")!.value), /^✗\//, "details failed; the rest have their own state");
  await finish(host);
});

test("with the Steam-internals layer paused, Quick Access and the panel say where the store panel went", async () => {
  const host = await startHost({ health: { l3: false }, net: { routes: steamRoutes({ appid: 570 }) } });
  const qam = await host.render("quickAccessTab", "qam", {});
  assert.equal(byKey(qam.tree, "l3-paused")!.tone, "warn");
  assert.match(String(byKey(qam.tree, "diag-layers")!.value), /l3 ✗$/);
  const panel = await host.render("panel", "game", { appid: 570 });
  await until(host, () => !!byKey(panel.tree, "l3-paused"));
  await finish(host);

  const healthy = await startHost({});
  const q2 = await healthy.render("quickAccessTab", "qam", {});
  assert.equal(byKey(q2.tree, "l3-paused"), undefined);
  await finish(healthy);
});

test("patch notes: this version's section of the changelog, a pre-release showing its base version's", async () => {
  const manifest = JSON.parse(readFileSync(join(PLUGIN_DIR, "manifest.json"), "utf8")) as Manifest;
  for (const [version, want] of [
    ["0.22.0", "- First **Bathysphere** release."],
    ["0.22.0-beta.1", "- First **Bathysphere** release."],
  ] as const) {
    const host = await startHost({ assets: { "CHANGELOG.md": CHANGELOG } }, { manifest: { ...manifest, version } });
    const qam = await host.render("quickAccessTab", "qam", {});
    await qam.click({ key: "patch-notes" });
    await until(host, () => !!host.modal?.open);
    assert.equal(host.modal!.tree.title, `EnhancedGV v${version} — patch notes`);
    const notes = byKey(host.modal!.tree, "notes")!;
    assert.equal(notes.type, "richText");
    assert.equal(notes.format, "markdown");
    assert.equal(notes.html, want);
    await finish(host);
  }
  const host = await startHost({ assets: { "CHANGELOG.md": CHANGELOG } }, { manifest: { ...manifest, version: "0.30.0" } });
  const qam = await host.render("quickAccessTab", "qam", {});
  await qam.click({ key: "patch-notes" });
  await until(host, () => !!host.modal?.open);
  assert.equal(byKey(host.modal!.tree, "notes")!.text, "No patch notes recorded for this version.");
  await finish(host);
});

test("Open store view: the store panel in the modal; a review opens in place and Back returns", async () => {
  const host = await startHost({ net: { routes: steamRoutes({ appid: 570 }) } });
  const qam = await host.render("quickAccessTab", "qam", { appid: 570 });
  await until(host, () => byKey(qam.tree, "this-game-store-page")?.value === "Dota 2 (2013)");
  await qam.click({ key: "open-store-view" });
  await until(host, () => !!host.modal?.open && !!byKey(host.modal.tree, "review-r1"));
  const m = host.modal!;
  assert.equal(m.tree.title, "Dota 2");
  assert.ok(byKey(m.tree, "media"));
  await m.click({ key: "review-r1" });
  await until(host, () => !!byKey(host.modal!.tree, "detail-back"));
  assert.equal(host.modal!.tree.title, "Recommended");
  assert.equal(host.modal!.open, true, "the same modal, not a second one");
  await host.modal!.click({ key: "detail-back" });
  await until(host, () => !!byKey(host.modal!.tree, "review-r1"));
  assert.equal(host.callsTo("ui.modal.open").length, 1);
  await finish(host);
});
