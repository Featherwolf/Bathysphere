// SPDX-License-Identifier: BSD-3-Clause
// Game Notes under @bathysphere/fake-host (`bathys-plugin test`, vm and native mode). FakeHost's
// default library has Dota 2 (570, installed) and Team Fortress 2 (440); nothing runs at start.
import assert from "node:assert/strict";
import { test } from "node:test";
import { FakeHost, textContent, type FakeHostOptions, type SurfaceHandle } from "@bathysphere/fake-host";
import type { Json } from "@bathysphere/sdk";

const pluginDir = process.env.BATHYS_PLUGIN_DIR ?? "dist";
const mode = (process.env.BATHYS_FAKE_HOST_MODE ?? "auto") as NonNullable<FakeHostOptions["mode"]>;

async function withPlugin(opts: Omit<FakeHostOptions, "pluginDir" | "mode">, fn: (host: FakeHost) => Promise<void>): Promise<void> {
  const host = await FakeHost.start({ pluginDir, mode, ...opts });
  try {
    await fn(host);
  } finally {
    await host.stop();
  }
}

const scope = (s: SurfaceHandle) => ({ surface: s.surface, id: s.id, inst: s.inst! });
const labels = (s: SurfaceHandle | undefined) => (s ? s.findAll({ type: "listItem" }).map((n) => n.label) : []);
const stored = (host: FakeHost, appid: number) => host.state.storage.get(`notes:${appid}`) as { name: string; next: number; notes: Array<{ id: number; text: string; at: number }> } | undefined;

test("game-page section: add notes; they are stored per game with their date", async () => {
  await withPlugin({}, async (host) => {
    const section = await host.render("gamePageSection", "notes", { appid: 570 });
    assert.equal(section.errorCard, undefined);
    assert.equal(section.tree.title, "Notes: Dota 2");
    assert.ok(section.find({ text: "No notes for this game yet." }));

    const before = Math.floor(Date.now() / 1000);
    await section.change("Add a note", "Roshan respawns");
    await section.submit("Add a note", "Roshan respawns 8-11 min after");
    await host.settle();
    await section.submit("Add a note", "Buy wards");
    await host.settle();

    assert.deepEqual(labels(section), ["Buy wards", "Roshan respawns 8-11 min after"], "newest first");
    const item = section.find({ label: "Buy wards" })!;
    assert.equal(item.description, "{}");
    assert.ok((item.date as number) >= before);
    assert.equal(section.find({ type: "textField" })?.value, "", "the draft is cleared after a submit");

    const s = stored(host, 570)!;
    assert.equal(s.name, "Dota 2");
    assert.deepEqual(s.notes.map((n) => n.text), ["Roshan respawns 8-11 min after", "Buy wards"]);
    assert.equal(stored(host, 440), undefined, "other games are untouched");
  });
});

test("blank notes are ignored, long ones are cut, and the full text is in the details", async () => {
  await withPlugin({}, async (host) => {
    const section = await host.render("gamePageSection", "notes", { appid: 440 });
    await section.submit("Add a note", "   ");
    await host.settle();
    assert.equal(stored(host, 440), undefined);

    const long = "🦊".repeat(1200); // 1200 characters, 4 bytes each in UTF-8
    await section.submit("Add a note", `line one\nline two ${long}`);
    await host.settle();
    const text = stored(host, 440)!.notes[0]!.text;
    assert.equal([...text].length, 1000);
    assert.ok(text.startsWith("line one line two "), "control characters become spaces");
    const item = section.find({ type: "listItem" })!;
    assert.equal([...(item.label as string)].length, 80);
    assert.equal((item.details as { body: string }).body, text);
  });
});

test("deleting asks first; Cancel keeps the note", async () => {
  const notes = { name: "Dota 2", next: 3, notes: [{ id: 1, text: "keep me", at: 1_700_000_000 }, { id: 2, text: "delete me", at: 1_700_000_100 }] };
  await withPlugin({ fixtures: { storage: { "notes:570": notes } } }, async (host) => {
    const section = await host.render("gamePageSection", "notes", { appid: 570 });
    host.dialogs.confirm(false);
    await host.action({ key: "page-570-1" }, "secondary", scope(section)); // X on the item
    await host.settle();
    assert.deepEqual(labels(section), ["delete me", "keep me"]);

    host.dialogs.confirm(true);
    await host.action({ key: "page-570-2" }, "secondary", scope(section));
    await host.settle();
    assert.deepEqual(labels(section), ["keep me"]);
    assert.deepEqual(stored(host, 570)!.notes.map((n) => n.text), ["keep me"]);
    const asked = host.dialogs.log.map((d) => d.request as { kind: string; body?: string; destructive?: boolean });
    assert.deepEqual(asked.map((r) => [r.kind, r.body, r.destructive]), [
      ["confirm", "keep me", true],
      ["confirm", "delete me", true],
    ]);

    // Deleting the last note removes the storage key.
    host.dialogs.confirm(true);
    await host.action({ key: "page-570-1" }, "secondary", scope(section));
    await host.settle();
    assert.equal(host.state.storage.has("notes:570"), false);
  });
});

test("Quick Access tab: the running game's notes, else a list of games that opens a modal", async () => {
  const notes = { name: "Dota 2", next: 2, notes: [{ id: 1, text: "Buy wards", at: 1_700_000_000 }] };
  await withPlugin({ fixtures: { storage: { "notes:570": notes, other: 1 } } }, async (host) => {
    const tab = await host.render("quickAccessTab", "notes");
    assert.deepEqual(tab.ctx, {}, "nothing runs and no game page is open");
    assert.ok(tab.find({ key: "hint" }));
    assert.deepEqual(labels(tab), ["Dota 2"]);

    // A list entry opens a modal with that game's notes; notes added there are stored.
    await tab.click("Dota 2");
    await host.settle();
    const modal = host.modal!;
    assert.equal(modal.tree.title, "Dota 2");
    await modal.submit("Add a note", "Smoke at 10");
    await host.settle();
    assert.deepEqual(labels(host.modal), ["Smoke at 10", "Buy wards"]);
    await host.closeModal();

    // Starting a game: the host renders the tab again with the game in its ctx.
    await host.launchGame(440);
    await host.settle();
    assert.deepEqual(tab.ctx, { appid: 440 });
    assert.equal(tab.tree.title, "Team Fortress 2");
    await tab.submit("Add a note", "Medic first");
    await host.settle();
    assert.equal(stored(host, 440)!.name, "Team Fortress 2");
  });
});

test("an appid Steam does not know still gets notes, under a fallback name", async () => {
  await withPlugin({ fixtures: { steam: { current: 999_999 } } }, async (host) => {
    const tab = await host.render("quickAccessTab", "notes");
    assert.equal(tab.errorCard, undefined);
    assert.equal(tab.tree.title, "App 999999");
  });
});

test("L1 fallback: with L3 paused the panel says so, and the L3 trees still render for Home", async () => {
  const storage = { "notes:570": { name: "Dota 2", next: 2, notes: [{ id: 1, text: "Buy wards", at: 1_700_000_000 }] } };
  await withPlugin({ fixtures: { storage } }, async (host) => {
    const panel = await host.render("panel", "all");
    assert.equal(panel.find({ key: "where" })?.title, "In Steam");
  });
  await withPlugin({ fixtures: { storage, health: { l3: false } } }, async (host) => {
    const panel = await host.render("panel", "all");
    assert.equal(panel.find({ key: "where" })?.title, "Paused in Steam");
    assert.equal(panel.find({ key: "where" })?.tone, "warn");
    assert.equal(panel.find({ key: "game-570" })?.title, "Dota 2");
    // Home draws the same game-page section and Quick Access tab trees while L3 is paused.
    const section = await host.render("gamePageSection", "notes", { appid: 570 });
    const tab = await host.render("quickAccessTab", "notes");
    assert.equal(section.errorCard, undefined);
    assert.equal(tab.errorCard, undefined);
    assert.deepEqual(labels(section), ["Buy wards"]);
  });
});

test("the newest-first setting and damaged stored notes", async () => {
  const storage: Record<string, Json> = {
    "notes:570": { name: "Dota 2", next: 1, notes: [{ id: 2, text: "second", at: 5 }, { id: 1, text: "first", at: 4 }, { id: 1, text: "dup" }, { text: "no id" }, "junk", { id: 3, text: "  ", at: 1 }] },
    "notes:abc": { name: "not a game" },
    "notes:0440": { name: "leading zero" },
  };
  await withPlugin({ fixtures: { storage } }, async (host) => {
    const section = await host.render("gamePageSection", "notes", { appid: 570 });
    assert.deepEqual(labels(section), ["second", "first"]);
    await host.setSetting("newestFirst", false);
    await host.settle();
    assert.deepEqual(labels(section), ["first", "second"]);
    // A new note gets an id past every stored one, even though `next` was wrong.
    await section.submit("Add a note", "third");
    await host.settle();
    assert.deepEqual(stored(host, 570)!.notes.map((n) => n.id), [1, 2, 3]);

    const panel = await host.render("panel", "all");
    assert.deepEqual(panel.findAll({ type: "section" }).map((n) => n.key), ["game-570"], "keys that are not notes are ignored");
  });
});

test("a full storage quota is reported and nothing is lost", async () => {
  // Two values of almost 512 KiB leave 50 bytes of the 1 MiB quota (keys and compact JSON count).
  const fill = "x".repeat((1024 * 1024 - 50 - "fill1fill2".length) / 2 - 2);
  await withPlugin({ fixtures: { storage: { fill1: fill, fill2: fill } } }, async (host) => {
    const section = await host.render("gamePageSection", "notes", { appid: 570 });
    await section.submit("Add a note", "this does not fit");
    await host.settle();
    assert.match(textContent(section.tree), /Storage is full/);
    assert.equal(section.find({ type: "textField" })?.value, "this does not fit", "the draft is kept to try again");
    assert.equal(stored(host, 570), undefined);
    assert.equal(host.callsTo("storage.set").at(-1)?.error?.code, "EQUOTA");
  });
});
