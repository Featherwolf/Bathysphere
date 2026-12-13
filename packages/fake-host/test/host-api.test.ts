// SPDX-License-Identifier: MIT
// The test API on a real SDK plugin (test/fixtures/notes-plugin.tsx), in both modes: render,
// click, change, submit, dialogs, modals, launches, events, focus ctx, timers on the manual
// clock, settings, commands; and the two modes must produce the same trees and calls.
import assert from "node:assert/strict";
import { join } from "node:path";
import { describe, test } from "node:test";
import { FakeHost, FakeHostError, find, textContent, type Mode } from "@bathysphere/fake-host";
import type { Manifest } from "@bathysphere/sdk";
import { call, MODES, NATIVE_SKIP, pkg, startProbe } from "./helpers.js";

const manifest: Manifest = {
  manifestVersion: 1,
  id: "io.github.test.notes",
  name: "Notes",
  version: "1.0.0",
  description: "Notes for the fake host's tests.",
  authors: ["test"],
  license: "MIT",
  api: "^1.1",
  contributes: { panels: [{ id: "main", title: "Notes" }], commands: [{ id: "tick", title: "Tick" }] },
  permissions: ["storage", "steam.apps.read", "steam.apps.launch", "system.performance"],
  settings: [{ key: "showCount", type: "toggle", label: "Show count", default: true }],
};

const texts = (h: FakeHost) => textContent(h.tree("panel", "main"));

async function scenario(mode: Mode): Promise<{ trees: string[]; calls: unknown[]; invokes: string[] }> {
  const host = await FakeHost.start({ entry: join(pkg, "test", "fixtures", "notes-plugin.tsx"), manifest, mode, clock: "manual", fixtures: { storage: { notes: ["a", "b"] } } });
  const trees: string[] = [];
  const snap = () => trees.push(JSON.stringify(host.tree("panel", "main")));
  try {
    const panel = await host.render("panel", "main");
    snap();
    assert.equal(panel.inst, 1);
    assert.deepEqual(panel.ctx, {});
    assert.match(texts(host), /app none/);
    assert.equal(panel.findAll({ type: "listItem" }).length, 2);

    // A text field: typing (onChange) is not a user activation; submitting is.
    await host.change("New note", "c");
    await host.submit("New note", "c");
    snap();
    assert.deepEqual(host.state.storage.get("notes"), ["a", "b", "c"]);
    assert.equal(host.tree("panel", "main")!.children!.find((n) => n.type === "textField")!.value, "");

    await host.click("a");
    assert.deepEqual(host.surface("panel", "main")!.findAll({ type: "listItem" }).map((n) => n.label), ["b", "c"]);

    await host.click("Fan");
    assert.equal(find(host.tree("panel", "main"), "Fan")!.value, true);

    await host.change("TDP", 12);
    snap();
    assert.equal(host.state.knobs.tdp!.watts, 12);
    await assert.rejects(host.change("TDP", 99), FakeHostError);
    await assert.rejects(host.click("No such button"), /no open surface has it/);

    // ui.confirm answered from the script queue.
    host.dialogs.confirm(false);
    await host.click("Clear");
    assert.match(texts(host), /confirmed false/);
    assert.equal(panel.findAll({ type: "listItem" }).length, 2);
    host.dialogs.confirm(true);
    await host.click("Clear");
    snap();
    assert.match(texts(host), /confirmed true/);
    assert.equal(panel.findAll({ type: "listItem" }).length, 0);
    assert.deepEqual(host.dialogs.log.map((d) => [d.request.kind, d.answer, d.by]), [["confirm", false, "script"], ["confirm", true, "script"]]);

    // A modal: opened by the plugin, closed by the plugin's own button, then by B.
    const modal = () => host.modal;
    await host.click("Pick");
    await host.settle();
    assert.equal(modal()?.tree.title, "Pick");
    await host.click("Done");
    await host.settle();
    assert.equal(modal(), undefined);
    await host.click("Pick");
    await host.settle();
    const modalId = modal()!.id;
    await host.closeModal();
    assert.equal(modal(), undefined);
    assert.deepEqual(host.invokes.at(-1)!.params, { surface: "modal", id: modalId });

    // A launch needs the click's user activation.
    await host.click("Play");
    assert.deepEqual(host.state.launched, [570]);

    // The plugin subscribed to app.started lazily; launching a game delivers it and re-renders
    // the panel with the new focus ctx.
    assert.deepEqual(host.events.subscribed, ["app.started"]);
    await host.launchGame(570);
    await host.settle();
    snap();
    assert.match(texts(host), /started 570/);
    assert.match(texts(host), /app 570/);
    assert.deepEqual(panel.ctx, { appid: 570 });
    assert.equal(await host.events.emit("battery.changed", { percent: 50, charging: false, ac: false }), false, "not subscribed (and no permission)");

    // Timers run on the host's clock.
    await host.command("tick");
    await host.advance(2500);
    assert.match(texts(host), /ticks 2/);
    await host.advance(5000);
    snap();
    assert.match(texts(host), /ticks 3/);

    // A setting changed in Home: settings.changed, then the SDK re-renders.
    await host.setSetting("showCount", false);
    snap();
    assert.doesNotMatch(texts(host), /notes$/m);
    await assert.rejects(host.setSetting("showCount", 3 as never), FakeHostError);

    await host.close("panel", "main");
    assert.equal(host.surface("panel", "main"), undefined);
    return {
      trees,
      calls: host.calls.map((c) => [c.method, c.params, c.ok]),
      invokes: host.invokes.map((i) => i.method),
    };
  } finally {
    await host.stop();
  }
}

const cache = new Map<Mode, ReturnType<typeof scenario>>();
const get = (m: Mode) => {
  if (!cache.has(m)) cache.set(m, scenario(m));
  return cache.get(m)!;
};

for (const mode of MODES) {
  describe(`test API on an SDK plugin, ${mode} mode`, () => {
    test("render, click, change, submit, dialogs, modals, launches, events, timers, settings, close", async () => {
      const r = await get(mode);
      assert.ok(r.trees.length >= 6);
      assert.deepEqual(
        [...new Set((r.calls as Array<[string]>).map((c) => c[0]))],
        ["storage.get", "events.subscribe", "storage.set", "system.tdp.set", "ui.confirm", "ui.modal.open", "ui.modal.close", "steam.apps.launch"],
      );
    });
  });
}

describe("test API: native and vm modes produce the same trees, calls and invokes", { skip: NATIVE_SKIP }, () => {
  test("the whole scenario", async () => {
    const [vm, native] = await Promise.all([get("vm"), get("native")]);
    assert.deepEqual(native, vm);
  });
});

describe("test API details (vm mode)", () => {
  test("routes and element trees: format and params reach render, the tree and ui.styles are kept as given", async () => {
    const host = await startProbe("vm", { api: "^1.2", contributes: { quickAccessTabs: [{ id: "qam", title: "Probe" }], routes: [{ id: "page", title: "Page", path: "/probe/:x" }] } });
    try {
      const page = await host.render("route", "page", { params: { x: "1" } }, "elements");
      assert.deepEqual(page.tree, { type: "elements", children: [{ key: "a", tag: "Foo", children: [{ key: "b", text: "route" }] }] });
      assert.equal(page.errorCard, undefined);
      // ui.refresh renders it again in its format
      assert.deepEqual(await call(host, "ui.refresh", { surface: "route", id: "page", inst: 1 }), { ok: true, v: {} });
      const route = { surface: "route", id: "page", inst: 1, ctx: { params: { x: "1" } }, format: "elements" };
      assert.deepEqual(await host.invoke("test.surfaces", {}), [route, route]);
      assert.deepEqual(await call(host, "ui.styles", { sheets: [".a { color: red }"] }), { ok: true, v: {} });
      assert.deepEqual(host.state.styles, [".a { color: red }"]);
      // a quick access tab opened without the format still gets a §6 tree
      assert.equal((await host.render("quickAccessTab", "qam")).tree?.type, "panel");
    } finally {
      await host.stop();
    }
  });

  test("dialogs left unscripted are cancelled, or wait for the test", async () => {
    const host = await FakeHost.start({ entry: join(pkg, "test", "fixtures", "notes-plugin.tsx"), manifest, mode: "vm", unscriptedDialogs: "wait" });
    try {
      await host.render("panel", "main");
      const click = host.click("Clear");
      const d = await host.dialogs.next();
      assert.equal(d.request.kind, "confirm");
      assert.deepEqual({ ...d.request }, { kind: "confirm", title: "Clear?", body: "Remove every note.", ok: "Clear", destructive: true });
      host.dialogs.answer(true);
      await click;
      assert.match(texts(host), /confirmed true/);
    } finally {
      await host.stop();
    }
  });

  test("a stale handler from two renders ago is refused before it reaches the plugin", async () => {
    const host = await FakeHost.start({ entry: join(pkg, "test", "fixtures", "notes-plugin.tsx"), manifest, mode: "vm" });
    try {
      const s = await host.render("panel", "main");
      const old = find(s.tree, "Fan")!.onChange as string;
      await host.click("Fan");
      await host.event(old, true);
      await host.click("Fan");
      await host.click("Fan");
      await assert.rejects(host.event(old, true), /newest or previous tree/);
    } finally {
      await host.stop();
    }
  });

  test("render() refuses surfaces the manifest does not contribute", async () => {
    const host = await FakeHost.start({ entry: join(pkg, "test", "fixtures", "notes-plugin.tsx"), manifest, mode: "vm" });
    try {
      await assert.rejects(host.render("quickAccessTab", "main"), /contributes no quickAccessTab/);
      await assert.rejects(host.command("nope"), /no command/);
    } finally {
      await host.stop();
    }
  });
});
