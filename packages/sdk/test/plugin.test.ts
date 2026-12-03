// SPDX-License-Identifier: MIT
import assert from "node:assert/strict";
import { beforeEach, describe, test } from "node:test";
import { currentPlugin, definePlugin, host, HostError, isHostError, refresh, ui, type Element, type Manifest } from "@bathysphere/sdk";
import { resetEvents } from "../dist/events.js";
import { baseManifest, FakeBathys, findByType, hostError, settle } from "./helpers/fake-bathys.js";

let nextInst = 100;
/** A `render` invoke for a new surface instance (the host numbers instances per sandbox run). */
const panel = (surface: string, id: string, ctx: Record<string, unknown> = {}, inst = nextInst++) => ({ surface, id, inst, ctx });
/** A `ui.event` / `surface.closed` for the instance a `render` opened. */
const at = (r: { surface: string; id: string; inst: number }, extra: Record<string, unknown> = {}) => ({ surface: r.surface, id: r.id, inst: r.inst, ...extra });

const eventsManifest: Manifest = {
  ...baseManifest,
  permissions: ["storage", "steam.apps.read", "system.info"],
};

beforeEach(() => {
  resetEvents();
});

describe("lifecycle invokes", () => {
  test("activate gets settings, manifest, layers, locale and steamLanguage; replies {}", async () => {
    const fake = new FakeBathys().install();
    let seen: any;
    definePlugin({
      activate(ctx) {
        seen = ctx;
      },
    });
    assert.equal(fake.onInvokeCount, 1);
    const v = await fake.ok("activate", { settings: { fontSize: 14, mode: "a" } });
    assert.deepEqual(v, {});
    assert.deepEqual(seen.settings, { fontSize: 14, mode: "a" });
    assert.equal(seen.manifest.id, "io.github.test.sample");
    assert.deepEqual(seen.layers, { l0: true, l1: true, l2: false, l3: false });
    assert.equal(seen.locale, "en");
    assert.equal(seen.steamLanguage, "english");
    assert.deepEqual(currentPlugin()!.settings, { fontSize: 14, mode: "a" });
  });

  test("activate without a hook and without settings still succeeds", async () => {
    const fake = new FakeBathys().install();
    definePlugin({});
    assert.deepEqual(await fake.ok("activate", {}), {});
    assert.deepEqual(currentPlugin()!.settings, {});
  });

  test("deactivate runs the hook and closes every open surface", async () => {
    const fake = new FakeBathys().install();
    let deactivated = 0;
    const handle = definePlugin({
      deactivate: async () => {
        deactivated++;
      },
      panels: { main: () => ui.panel({ title: "x" }) },
    });
    await fake.ok("render", panel("panel", "main"));
    assert.equal(handle.openSurfaces().length, 1);
    assert.deepEqual(await fake.ok("deactivate", {}), {});
    assert.equal(deactivated, 1);
    assert.deepEqual(handle.openSurfaces(), []);
    assert.equal(await handle.refresh(), false);
  });

  test("invokes that arrive during an async activate wait for it", async () => {
    const fake = new FakeBathys().install();
    const order: string[] = [];
    let release!: () => void;
    definePlugin({
      activate: () =>
        new Promise<void>((resolve) => {
          release = () => {
            order.push("activated");
            resolve();
          };
        }),
      panels: {
        main: () => {
          order.push("render");
          return ui.panel({});
        },
      },
    });
    const activating = fake.invoke("activate", { settings: {} });
    const rendering = fake.invoke("render", panel("panel", "main"));
    await settle();
    assert.deepEqual(order, []);
    release();
    assert.equal((await activating).ok, true);
    assert.equal((await rendering).ok, true);
    assert.deepEqual(order, ["activated", "render"]);
  });

  test("a failing activate is reported as EPLUGIN and later invokes still work", async () => {
    const fake = new FakeBathys().install();
    definePlugin({
      activate: async () => {
        throw new Error("no config");
      },
      panels: { main: () => ui.panel({ title: "ok" }) },
    });
    const r = await fake.invoke("activate", {});
    assert.deepEqual(r, { ok: false, e: { code: "EPLUGIN", message: "no config" } });
    const tree = await fake.ok("render", panel("panel", "main"));
    assert.equal(tree.title, "ok");
  });
});

describe("render", () => {
  test("serializes the tree for every surface kind; game page sections get appid", async () => {
    const fake = new FakeBathys().install();
    let sectionCtx: any;
    let panelCtx: any;
    definePlugin({
      panels: {
        main: (ctx) => {
          panelCtx = ctx;
          return ui.panel({ title: "Main" }, ui.button({ label: "Go", onClick: () => {} }));
        },
      },
      gamePageSections: {
        notes: (ctx) => {
          sectionCtx = ctx;
          return ui.panel({ title: `Notes for ${ctx.appid}` }, ui.text("none"));
        },
      },
      quickAccessTabs: { qam: () => ui.panel({}, ui.column({ gap: 1 }, ui.toggle({ label: "On", value: true, onChange: () => {} }))) },
      routes: { big: (ctx) => ui.panel({ title: `Big ${ctx.appid}` }) },
    });

    const t1 = await fake.ok("render", panel("panel", "main", { appid: 570 }, 7));
    assert.equal(t1.type, "panel");
    assert.equal(t1.title, "Main");
    assert.match(t1.children[0].onClick, /^h:\d+$/);
    assert.equal(panelCtx.surface, "panel");
    assert.equal(panelCtx.id, "main");
    assert.equal(panelCtx.inst, 7);
    assert.equal(panelCtx.appid, 570);
    assert.equal(typeof panelCtx.refresh, "function");

    const game = { appid: 440, name: "Team Fortress 2", isShortcut: false, installed: true };
    const t2 = await fake.ok("render", panel("gamePageSection", "notes", game));
    assert.deepEqual(t2, { type: "panel", title: "Notes for 440", children: [{ type: "text", text: "none" }] });
    assert.equal(sectionCtx.appid, 440);
    assert.equal(sectionCtx.name, "Team Fortress 2");
    assert.equal(sectionCtx.isShortcut, false);
    assert.equal(sectionCtx.installed, true);
    assert.equal(sectionCtx.surface, "gamePageSection");

    const t3 = await fake.ok("render", panel("quickAccessTab", "qam"));
    assert.equal(t3.type, "panel");
    assert.equal(t3.children[0].type, "column");
    assert.match(t3.children[0].children[0].onChange, /^h:\d+$/);
    assert.deepEqual(await fake.ok("render", panel("route", "big", { appid: 570 })), { type: "panel", title: "Big 570" });

    const open = currentPlugin()!.openSurfaces();
    assert.deepEqual(
      open.map((s) => `${s.surface}/${s.id}`).sort(),
      ["gamePageSection/notes", "panel/main", "quickAccessTab/qam", "route/big"],
    );
    assert.deepEqual(open.find((s) => s.id === "notes")!.ctx, game);
    assert.equal(open.find((s) => s.id === "main")!.inst, 7);
  });

  test("async render functions are awaited", async () => {
    const fake = new FakeBathys().install();
    fake.respond("storage.get", (p) => (p.key === "note" ? "remember the milk" : null));
    definePlugin({
      panels: {
        main: async () => {
          const note = await host.storage.get<string>("note");
          return ui.panel({ title: "Notes" }, ui.text(note ?? "(empty)"));
        },
      },
    });
    const tree = await fake.ok("render", panel("panel", "main"));
    assert.equal(tree.children[0].text, "remember the milk");
  });

  test("unknown surface ids, bad surface kinds and missing params are EINVAL", async () => {
    const fake = new FakeBathys().install();
    definePlugin({ panels: { main: () => ui.panel({}) } });
    const r1 = await fake.invoke("render", panel("panel", "nope"));
    assert.equal(r1.ok, false);
    assert.equal(!r1.ok && r1.e.code, "EINVAL");
    assert.match(!r1.ok ? r1.e.message : "", /no panel "nope"/);
    const r2 = await fake.invoke("render", panel("sidebar", "main"));
    assert.equal(!r2.ok && r2.e.code, "EINVAL");
    const r3 = await fake.invoke("render", { surface: "panel" });
    assert.equal(!r3.ok && r3.e.code, "EINVAL");
    const r4 = await fake.invoke("render", panel("quickAccessTab", "main"));
    assert.equal(!r4.ok && r4.e.code, "EINVAL");
    const r5 = await fake.invoke("render", { surface: "modal", id: "m:1", ctx: {} });
    assert.equal(!r5.ok && r5.e.code, "EINVAL");
    const r6 = await fake.invoke("render", { surface: "panel", id: "main", inst: -1, ctx: {} });
    assert.equal(!r6.ok && r6.e.code, "EINVAL");
    const r7 = await fake.invoke("render", { surface: "panel", id: "main", inst: 1, ctx: null });
    assert.equal(!r7.ok && r7.e.code, "EINVAL");
    assert.deepEqual(currentPlugin()!.openSurfaces(), []);
  });

  test("render errors and invalid trees are EPLUGIN with the message", async () => {
    const fake = new FakeBathys().install();
    definePlugin({
      panels: {
        throws: () => {
          throw new Error("kaboom");
        },
        rejects: async () => {
          throw new TypeError("async kaboom");
        },
        throwsString: () => {
          throw "plain string";
        },
        nothing: () => null as unknown as Element,
        twoRoots: () => ({ type: "#fragment", children: [ui.text("a"), ui.divider()] }) as Element,
        fnProp: () => ui.panel({}, { type: "text", text: "x", variant: (() => "body") as any } as any),
        sectionRoot: () => ui.section({ title: "s" }),
        unknownProp: () => ui.panel({}, { type: "text", text: "x", colour: "red" } as any),
        tooMany: () => ui.panel({}, Array.from({ length: 2001 }, (_, i) => ui.text(String(i)))),
        tooDeep: () => {
          let n: any = ui.text("leaf");
          for (let i = 0; i < 40; i++) n = ui.column({}, n);
          return ui.panel({}, n);
        },
        tooManyHandlers: () =>
          ui.panel({}, Array.from({ length: 501 }, (_, i) => ui.button({ label: String(i), onClick: () => {} }))),
        longString: () => ui.panel({}, ui.text("x".repeat(4097))),
        badImage: () => ui.panel({}, ui.image({ src: "http://example.com/a.png", alt: "a" })),
        nanValue: () => ui.panel({}, ui.progress({ value: NaN })),
      },
    });
    const cases: Array<[string, RegExp]> = [
      ["throws", /^kaboom$/],
      ["rejects", /^async kaboom$/],
      ["throwsString", /^plain string$/],
      ["nothing", /render returned nothing/],
      ["twoRoots", /single node/],
      ["fnProp", /prop "variant" is a function/],
      ["sectionRoot", /root must be a panel/],
      ["unknownProp", /unknown prop `colour`/],
      ["tooMany", /more than 2000 nodes/],
      ["tooDeep", /deeper than 32/],
      ["tooManyHandlers", /more than 500 handlers/],
      ["longString", /longer than 4096 bytes/],
      ["badImage", /invalid `src`/],
      ["nanValue", /NaN is not a valid number/],
    ];
    for (const [id, re] of cases) {
      const r = await fake.invoke("render", panel("panel", id));
      assert.equal(r.ok, false, id);
      assert.equal(!r.ok && r.e.code, "EPLUGIN", id);
      assert.match(!r.ok ? r.e.message : "", re, id);
    }
    assert.ok(fake.logs.some((l) => l.level === "error" && l.text.includes("kaboom")));
    // The dispatcher survived all of that.
    const ok = await fake.invoke("render", panel("panel", "tooMany"));
    assert.equal(ok.ok, false);
  });

  test("a root fragment with one node is unwrapped; data: images within limits pass", async () => {
    const fake = new FakeBathys().install();
    const png = "data:image/png;base64,iVBORw0KGgo=";
    definePlugin({
      panels: {
        main: () => ({ type: "#fragment", children: [ui.panel({}, ui.image({ src: png, alt: "dot" }))] }) as Element,
      },
    });
    const tree = await fake.ok("render", panel("panel", "main"));
    assert.deepEqual(tree, { type: "panel", children: [{ type: "image", src: png, alt: "dot" }] });
  });
});

describe("ui.event and handler ids", () => {
  test("calls the handler with the value and pushes the re-rendered tree", async () => {
    const fake = new FakeBathys().install();
    const state = { on: false, level: 5, name: "", submitted: "" };
    definePlugin({
      panels: {
        main: () =>
          ui.panel(
            {},
            ui.toggle({ label: "On", value: state.on, onChange: (v) => void (state.on = v) }),
            ui.slider({ label: "Level", min: 0, max: 10, step: 1, value: state.level, onChange: (v) => void (state.level = v) }),
            ui.textField({
              label: "Name",
              value: state.name,
              onChange: (v) => void (state.name = v),
              onSubmit: async (v) => {
                await Promise.resolve();
                state.submitted = v;
              },
            }),
          ),
      },
    });
    const r = panel("panel", "main");
    const tree = await fake.ok("render", r);
    const toggle = findByType(tree, "toggle");
    assert.deepEqual(await fake.ok("ui.event", at(r, { handler: toggle.onChange, value: true })), {});
    assert.equal(state.on, true);
    assert.equal(fake.pushes.length, 1);
    assert.equal(fake.lastPush()!.surface, "panel");
    assert.equal(fake.lastPush()!.id, "main");
    assert.equal(fake.lastPush()!.inst, r.inst);
    assert.equal(findByType(fake.lastPush()!.tree, "toggle").value, true);

    const t2 = fake.lastPush()!.tree;
    await fake.ok("ui.event", at(r, { handler: findByType(t2, "slider").onChange, value: 7 }));
    assert.equal(state.level, 7);
    const t3 = fake.lastPush()!.tree;
    assert.equal(findByType(t3, "slider").value, 7);
    const field = findByType(t3, "textField");
    await fake.ok("ui.event", at(r, { handler: field.onChange, value: "Al" }));
    await fake.ok("ui.event", at(r, { handler: findByType(fake.lastPush()!.tree, "textField").onSubmit, value: "Alice" }));
    assert.equal(state.name, "Al");
    assert.equal(state.submitted, "Alice");
    assert.equal(fake.pushes.length, 4);
  });

  test("ids are fresh per render; the previous tree's ids still resolve, older ones are EINVAL", async () => {
    const fake = new FakeBathys().install();
    let clicks = 0;
    definePlugin({
      panels: { main: () => ui.panel({}, ui.button({ label: `clicked ${clicks}`, onClick: () => void clicks++ })) },
    });
    const r = panel("panel", "main");
    const t1 = await fake.ok("render", r);
    const id1 = t1.children[0].onClick;
    await fake.ok("ui.event", at(r, { handler: id1 }));
    const id2 = fake.lastPush()!.tree.children[0].onClick;
    assert.notEqual(id2, id1);
    assert.equal(fake.lastPush()!.tree.children[0].label, "clicked 1");

    // A click on the tree before the latest re-render (raced a push) still lands.
    await fake.ok("ui.event", at(r, { handler: id1 }));
    assert.equal(clicks, 2);
    const id3 = fake.lastPush()!.tree.children[0].onClick;
    assert.equal(new Set([id1, id2, id3]).size, 3);

    // id1 is now two renders old.
    const stale = await fake.invoke("ui.event", at(r, { handler: id1 }));
    assert.equal(!stale.ok && stale.e.code, "EINVAL");
    assert.match(!stale.ok ? stale.e.message : "", /unknown or expired handler/);
    assert.equal(clicks, 2);

    const unknown = await fake.invoke("ui.event", at(r, { handler: "h:999999" }));
    assert.equal(!unknown.ok && unknown.e.code, "EINVAL");
  });

  test("one function used twice shares an id; ids are looked up per surface", async () => {
    const fake = new FakeBathys().install();
    let n = 0;
    const inc = () => void n++;
    definePlugin({
      panels: { main: () => ui.panel({}, ui.button({ label: "a", onClick: inc }), ui.button({ label: "b", onClick: inc })) },
      quickAccessTabs: { qam: () => ui.panel({}, ui.button({ label: "c", onClick: () => {} })) },
    });
    const t = await fake.ok("render", panel("panel", "main"));
    assert.equal(t.children[0].onClick, t.children[1].onClick);
    const rq = panel("quickAccessTab", "qam");
    const q = await fake.ok("render", rq);
    const cross = await fake.invoke("ui.event", at(rq, { handler: t.children[0].onClick }));
    assert.equal(!cross.ok && cross.e.code, "EINVAL");
    assert.notEqual(q.children[0].onClick, t.children[0].onClick);
    assert.equal(n, 0);
  });

  test("handler errors are EPLUGIN; a HostError keeps its §5.2 code; no refresh after a failure", async () => {
    const fake = new FakeBathys().install();
    fake.respond("storage.set", () => {
      throw hostError("EQUOTA", "quota exceeded");
    });
    definePlugin({
      panels: {
        main: () =>
          ui.panel(
            {},
            ui.button({ label: "throw", onClick: () => { throw new Error("handler broke"); } }),
            ui.button({ label: "save", onClick: () => host.storage.set("k", "v") }),
          ),
      },
    });
    const r = panel("panel", "main");
    const t = await fake.ok("render", r);
    const r1 = await fake.invoke("ui.event", at(r, { handler: t.children[0].onClick }));
    assert.deepEqual(r1, { ok: false, e: { code: "EPLUGIN", message: "handler broke" } });
    const r2 = await fake.invoke("ui.event", at(r, { handler: t.children[1].onClick }));
    assert.deepEqual(r2, { ok: false, e: { code: "EQUOTA", message: "quota exceeded" } });
    assert.equal(fake.pushes.length, 0);
    assert.ok(fake.logs.some((l) => l.level === "error" && l.text.includes("EQUOTA: quota exceeded")));
  });

  test("events for a surface that is not open are EINVAL", async () => {
    const fake = new FakeBathys().install();
    definePlugin({ panels: { main: () => ui.panel({}) } });
    const r = await fake.invoke("ui.event", { surface: "panel", id: "main", inst: 1, handler: "h:1" });
    assert.equal(!r.ok && r.e.code, "EINVAL");
    assert.match(!r.ok ? r.e.message : "", /not open/);
  });

  test("autoRefresh: false leaves re-rendering to the plugin", async () => {
    const fake = new FakeBathys().install();
    let n = 0;
    definePlugin({
      autoRefresh: false,
      panels: { main: (ctx) => ui.panel({}, ui.button({ label: String(n), onClick: () => void n++ }), ui.button({ label: "r", onClick: () => void ctx.refresh() })) },
      commands: { bump: () => void n++ },
    });
    const r = panel("panel", "main");
    const t = await fake.ok("render", r);
    await fake.ok("ui.event", at(r, { handler: t.children[0].onClick }));
    await fake.ok("command", { id: "bump", ctx: {} });
    await settle();
    assert.equal(n, 2);
    assert.equal(fake.pushes.length, 0);
    await fake.ok("ui.event", at(r, { handler: t.children[1].onClick }));
    await settle();
    assert.equal(fake.pushes.length, 1);
    assert.equal(fake.lastPush()!.tree.children[0].label, "2");
  });
});

describe("surface.closed and refresh", () => {
  test("surface.closed forgets the surface", async () => {
    const fake = new FakeBathys().install();
    definePlugin({ panels: { main: () => ui.panel({}, ui.button({ label: "x", onClick: () => {} })) } });
    const rr = panel("panel", "main");
    const t = await fake.ok("render", rr);
    assert.deepEqual(await fake.ok("surface.closed", at(rr)), {});
    assert.deepEqual(currentPlugin()!.openSurfaces(), []);
    assert.equal(await refresh("panel", "main"), false);
    const r = await fake.invoke("ui.event", at(rr, { handler: t.children[0].onClick }));
    assert.equal(!r.ok && r.e.code, "EINVAL");
    // Closing again (or a surface that never opened) is fine.
    assert.deepEqual(await fake.ok("surface.closed", at(rr)), {});
    assert.deepEqual(await fake.ok("surface.closed", { surface: "panel", id: "main", inst: 99999 }), {});
    assert.equal(fake.pushes.length, 0);
  });

  test("refresh(surface, id), refresh(kind), refresh() and ctx.refresh() push trees for open surfaces", async () => {
    const fake = new FakeBathys().install();
    let version = 0;
    const ctxs: Record<string, any> = {};
    definePlugin({
      panels: {
        a: (ctx) => ((ctxs.a = ctx), ui.panel({ title: `a${version}` })),
        b: (ctx) => ((ctxs.b = ctx), ui.panel({ title: `b${version}` })),
      },
      gamePageSections: { g: (ctx) => ((ctxs.g = ctx), ui.panel({ title: `g${ctx.appid}-${version}` })) },
    });
    await fake.ok("render", panel("panel", "a"));
    await fake.ok("render", panel("panel", "b"));
    const rg = panel("gamePageSection", "g", { appid: 7 });
    await fake.ok("render", rg);

    version = 1;
    assert.equal(await refresh("panel", "a"), true);
    assert.deepEqual(fake.pushes.map((p) => `${p.surface}/${p.id}:${p.tree.title}`), ["panel/a:a1"]);

    version = 2;
    assert.equal(await refresh("panel"), true);
    assert.deepEqual(fake.pushes.slice(1).map((p) => p.tree.title).sort(), ["a2", "b2"]);

    version = 3;
    assert.equal(await refresh(), true);
    assert.deepEqual(fake.pushes.slice(3).map((p) => p.tree.title).sort(), ["a3", "b3", "g7-3"]);

    version = 4;
    assert.equal(await ctxs.g.refresh(), true);
    assert.equal(fake.lastPush()!.tree.title, "g7-4");
    assert.equal(fake.lastPush()!.surface, "gamePageSection");

    // The host re-rendering the same instance with a new ctx updates what refresh uses.
    await fake.ok("render", { ...rg, ctx: { appid: 9 } });
    assert.equal(await currentPlugin()!.refresh("gamePageSection", "g"), true);
    assert.equal(fake.lastPush()!.tree.title, "g9-4");
    assert.equal(fake.lastPush()!.inst, rg.inst);

    assert.equal(await refresh("quickAccessTab"), false);
    await assert.rejects(() => refresh("sidebar" as any), TypeError);
  });

  test("refresh calls made before the render starts are coalesced", async () => {
    const fake = new FakeBathys().install();
    let renders = 0;
    definePlugin({ panels: { main: () => (renders++, ui.panel({ title: String(renders) })) } });
    await fake.ok("render", panel("panel", "main"));
    const results = await Promise.all([refresh(), refresh("panel"), refresh("panel", "main")]);
    assert.deepEqual(results, [true, true, true]);
    assert.equal(renders, 2);
    assert.equal(fake.pushes.length, 1);
    await refresh();
    assert.equal(renders, 3);
  });

  test("a slow render finishing after a newer one does not overwrite it", async () => {
    const fake = new FakeBathys().install();
    const gates: Array<() => void> = [];
    let renders = 0;
    definePlugin({
      panels: {
        main: async () => {
          const n = ++renders;
          if (n === 2 || n === 3) await new Promise<void>((r) => gates.push(r));
          return ui.panel({ title: `r${n}` }, ui.button({ label: "x", onClick: () => {} }));
        },
      },
    });
    await fake.ok("render", panel("panel", "main"));
    const slow = refresh();
    await settle();
    const fast = refresh();
    await settle();
    assert.equal(gates.length, 2);
    gates[1]!(); // r3 finishes first
    assert.equal(await fast, true);
    gates[0]!(); // r2 finishes late
    assert.equal(await slow, false);
    assert.equal(fake.pushes.length, 1);
    assert.equal(fake.lastPush()!.tree.title, "r3");
    // Handlers of the newest tree are the live ones.
    const r = await fake.invoke("ui.event", { surface: "panel", id: "main", inst: fake.lastPush()!.inst, handler: fake.lastPush()!.tree.children[0].onClick });
    assert.equal(r.ok, true);
  });

  test("a refresh whose render throws keeps the old tree, logs, and resolves false", async () => {
    const fake = new FakeBathys().install();
    let fail = false;
    definePlugin({
      panels: {
        main: () => {
          if (fail) throw new Error("render exploded");
          return ui.panel({ title: "fine" });
        },
      },
    });
    await fake.ok("render", panel("panel", "main"));
    fail = true;
    assert.equal(await refresh(), false);
    assert.equal(fake.pushes.length, 0);
    assert.ok(fake.logs.some((l) => l.level === "error" && l.text.includes("render exploded")));
    fail = false;
    assert.equal(await refresh(), true);
  });

  test("refresh before definePlugin / with nothing open resolves false", async () => {
    const fake = new FakeBathys().install();
    definePlugin({ panels: { main: () => ui.panel({}) } });
    assert.equal(await refresh(), false);
    assert.equal(fake.pushes.length, 0);
  });
});

describe("command, menu, event, settings.changed", () => {
  test("command and menu run with their ctx and refresh open surfaces", async () => {
    const fake = new FakeBathys().install();
    const seen: any[] = [];
    let count = 0;
    definePlugin({
      panels: { main: () => ui.panel({ title: String(count) }) },
      commands: {
        toggle: (ctx) => {
          seen.push(["command", ctx]);
          count++;
        },
      },
      menus: {
        "open-notes": async (ctx) => {
          await Promise.resolve();
          seen.push(["menu", ctx.appid]);
          count++;
        },
      },
    });
    await fake.ok("render", panel("panel", "main"));
    assert.deepEqual(await fake.ok("command", { id: "toggle", ctx: {} }), {});
    assert.deepEqual(await fake.ok("command", { id: "toggle" }), {});
    assert.deepEqual(await fake.ok("menu", { id: "open-notes", ctx: { appid: 570, name: "Dota 2", isShortcut: false, installed: true } }), {});
    assert.deepEqual(seen, [["command", {}], ["command", {}], ["menu", 570]]);
    assert.deepEqual(fake.pushes.map((p) => p.tree.title), ["1", "2", "3"]);

    const r1 = await fake.invoke("command", { id: "missing" });
    assert.equal(!r1.ok && r1.e.code, "EINVAL");
    const r2 = await fake.invoke("menu", { id: "toString", ctx: { appid: 1 } });
    assert.equal(!r2.ok && r2.e.code, "EINVAL");
    const r3 = await fake.invoke("command", { id: "toggle", ctx: "bad" });
    assert.equal(!r3.ok && r3.e.code, "EINVAL");
  });

  test("command errors are EPLUGIN", async () => {
    const fake = new FakeBathys().install();
    definePlugin({
      commands: {
        boom: async () => {
          throw new Error("command failed");
        },
        weird: () => {
          throw { message: "object with message" };
        },
        nul: () => {
          throw null;
        },
      },
    });
    assert.deepEqual(await fake.invoke("command", { id: "boom" }), { ok: false, e: { code: "EPLUGIN", message: "command failed" } });
    assert.deepEqual(await fake.invoke("command", { id: "weird" }), { ok: false, e: { code: "EPLUGIN", message: "object with message" } });
    assert.deepEqual(await fake.invoke("command", { id: "nul" }), { ok: false, e: { code: "EPLUGIN", message: "null" } });
  });

  test("event invokes reach host.events.on listeners; subscription is lazy and batched", async () => {
    const fake = new FakeBathys(eventsManifest).install();
    fake.respond("events.subscribe", {});
    definePlugin({});
    const got: unknown[] = [];
    const off = host.events.on("app.started", (p) => void got.push(["started", p.appid]));
    host.events.on("battery.changed", (p) => void got.push(["battery", p.percent, p.charging]));
    assert.equal(fake.callsTo("events.subscribe").length, 0, "subscribes lazily");
    await settle();
    assert.deepEqual(fake.callsTo("events.subscribe").map((c) => c.params), [{ names: ["app.started", "battery.changed"] }]);

    assert.deepEqual(await fake.ok("event", { name: "app.started", payload: { appid: 10 } }), {});
    await fake.ok("event", { name: "battery.changed", payload: { percent: 80, charging: true, ac: true } });
    await fake.ok("event", { name: "overlay.shown", payload: {} }); // nobody listens: fine
    assert.deepEqual(got, [["started", 10], ["battery", 80, true]]);

    off();
    await fake.ok("event", { name: "app.started", payload: { appid: 11 } });
    assert.equal(got.length, 2);
    // The last app.started listener is gone, so is the name (events.subscribe replaces the set).
    await settle();
    assert.deepEqual(fake.callsTo("events.subscribe")[1]!.params, { names: ["battery.changed"] });

    // Another listener for a subscribed name sends nothing; a new name resends the whole set.
    host.events.on("battery.changed", () => {});
    await settle();
    assert.equal(fake.callsTo("events.subscribe").length, 2);
    const resumes: unknown[] = [];
    host.events.once("session.resume", (p) => void resumes.push(p));
    await settle();
    assert.deepEqual(fake.callsTo("events.subscribe")[2]!.params, { names: ["battery.changed", "session.resume"] });
    await fake.ok("event", { name: "session.resume" });
    await fake.ok("event", { name: "session.resume" });
    assert.deepEqual(resumes, [{}]);
    await settle();
    assert.deepEqual(fake.callsTo("events.subscribe")[3]!.params, { names: ["battery.changed"] });
    // A once listener re-added in the same tick it fired keeps the name without a call.
    host.events.once("overlay.shown", function again() {
      host.events.once("overlay.shown", again);
    });
    await settle();
    const count = fake.callsTo("events.subscribe").length;
    await fake.ok("event", { name: "overlay.shown" });
    await settle();
    assert.equal(fake.callsTo("events.subscribe").length, count);
  });

  test("a failing listener is EPLUGIN but the others still run", async () => {
    const fake = new FakeBathys(eventsManifest).install();
    fake.respond("events.subscribe", {});
    definePlugin({});
    let ran = 0;
    host.events.on("app.stopped", () => {
      throw new Error("listener broke");
    });
    host.events.on("app.stopped", async () => void ran++);
    const r = await fake.invoke("event", { name: "app.stopped", payload: { appid: 1 } });
    assert.deepEqual(r, { ok: false, e: { code: "EPLUGIN", message: "listener broke" } });
    assert.equal(ran, 1);
  });

  test("a failed subscription is logged and retried with the next new name", async () => {
    const fake = new FakeBathys().install();
    let fail = true;
    fake.respond("events.subscribe", () => {
      if (fail) throw hostError("EINTERNAL", "subscribe broke");
      return {};
    });
    definePlugin({});
    host.events.on("overlay.shown", () => {});
    await settle();
    assert.ok(fake.logs.some((l) => l.level === "error" && l.text.includes("subscribe broke")));
    fail = false;
    host.events.on("overlay.hidden", () => {});
    await settle();
    assert.deepEqual(fake.callsTo("events.subscribe").at(-1)!.params, { names: ["overlay.hidden", "overlay.shown"] });
  });

  test("host.events.subscribe sends the whole wanted set; unknown names reject before sending", async () => {
    const fake = new FakeBathys({
      ...eventsManifest,
      contributes: { gamePageSections: [{ id: "notes", title: "Notes" }] },
    }).install();
    fake.respond("events.subscribe", (p) => {
      if ((p.names as string[]).includes("power.ac")) throw hostError("EPERM", "not granted");
      return {};
    });
    definePlugin({});
    await host.events.subscribe(["gamePage.opened"]);
    assert.deepEqual(fake.callsTo("events.subscribe")[0]!.params, { names: ["gamePage.opened"] });
    await assert.rejects(host.events.subscribe(["bad"]), (e: unknown) => e instanceof HostError && e.code === "EINVAL");
    assert.equal(fake.callsTo("events.subscribe").length, 1);
    await assert.rejects(host.events.subscribe(["power.ac"]), (e: unknown) => isHostError(e, "EPERM"));
  });

  test("names the host would refuse are left out with one warning each (SPEC §5.2)", async () => {
    // No steam.apps.read, no system.info, and no L2 declared.
    const fake = new FakeBathys({ ...baseManifest, permissions: ["storage"] }).install();
    fake.respond("events.subscribe", {});
    definePlugin({});
    host.events.on("app.started", () => {});
    host.events.on("power.ac", () => {});
    host.events.on("overlay.shown", () => {});
    host.events.on("no.such.event", () => {});
    host.events.on("no.such.event", () => {});
    await settle();
    assert.deepEqual(fake.callsTo("events.subscribe").map((c) => c.params), [{ names: ["overlay.shown"] }]);
    const warnings = fake.logs.filter((l) => l.level === "warn" && l.text.startsWith("host.events")).map((l) => l.text);
    assert.equal(warnings.length, 3, warnings.join("\n"));
    assert.ok(warnings.some((w) => w.includes('"steam.apps.read"')));
    assert.ok(warnings.some((w) => w.includes('"system.info"')));
    assert.ok(warnings.some((w) => w.includes("no.such.event")));

    // gamePage.opened needs L2 declared, even with steam.apps.read.
    resetEvents();
    const fake2 = new FakeBathys({ ...baseManifest, permissions: ["steam.apps.read"] }).install();
    fake2.respond("events.subscribe", {});
    definePlugin({});
    host.events.on("gamePage.opened", () => {});
    host.events.on("steam.apps.running", () => {});
    await settle();
    assert.deepEqual(fake2.callsTo("events.subscribe").map((c) => c.params), [{ names: ["steam.apps.running"] }]);
    assert.ok(fake2.logs.some((l) => l.level === "warn" && l.text.includes("L2")));
  });

  test("settings.changed updates settings, calls onSettingsChanged and refreshes", async () => {
    const fake = new FakeBathys().install();
    const changes: any[] = [];
    const handle = definePlugin({
      activate: () => {},
      onSettingsChanged: (c) => void changes.push(c),
      panels: { main: () => ui.panel({ title: `size ${handle.settings.fontSize}` }) },
    });
    await fake.ok("activate", { settings: { fontSize: 14, showPlaytime: true } });
    await fake.ok("render", panel("panel", "main"));
    await fake.ok("settings.changed", { key: "fontSize", value: 18, settings: { fontSize: 18, showPlaytime: true } });
    assert.deepEqual(changes, [{ key: "fontSize", value: 18, settings: { fontSize: 18, showPlaytime: true } }]);
    assert.equal(fake.lastPush()!.tree.title, "size 18");
    // Without the full settings object, the change is merged into the last known settings.
    await fake.ok("settings.changed", { key: "showPlaytime", value: false });
    assert.deepEqual(handle.settings, { fontSize: 18, showPlaytime: false });
    const r = await fake.invoke("settings.changed", { value: 1 });
    assert.equal(!r.ok && r.e.code, "EINVAL");
  });
});

describe("dispatcher robustness and definePlugin", () => {
  test("unknown methods and non-object params", async () => {
    const fake = new FakeBathys().install();
    const handle = definePlugin({ commands: { c: () => {} } });
    const r = await fake.invoke("frobnicate", {});
    assert.deepEqual(r, { ok: false, e: { code: "EINVAL", message: 'unknown invoke method "frobnicate"' } });
    const r2 = await fake.invoke("__proto__", {});
    assert.equal(!r2.ok && r2.e.code, "EINVAL");
    await assert.rejects(handle.dispatch("command", null), (e: any) => e.code === "EINVAL");
    await assert.rejects(handle.dispatch(42 as any, {}), (e: any) => e.code === "EINVAL");
    assert.deepEqual(await handle.dispatch("command", { id: "c" }), {});
  });

  test("definePlugin validates its argument and refuses a second registration on the same bridge", () => {
    new FakeBathys().install();
    assert.throws(() => definePlugin(null as any), TypeError);
    assert.throws(() => definePlugin({ panels: { main: "nope" as any } }), /panels\["main"\] must be a function/);
    assert.throws(() => definePlugin({ routes: { big: "nope" as any } }), /routes\["big"\] must be a function/);
    assert.throws(() => definePlugin({ activate: 1 as any }), TypeError);
    assert.throws(() => definePlugin({ autoRefresh: "yes" as any }), TypeError);
    definePlugin({});
    assert.throws(() => definePlugin({}), /already called/);
  });

  test("a bridge without onInvoke is refused; an unexpected bridge version is logged", () => {
    const broken = new FakeBathys().install() as any;
    broken.onInvoke = undefined;
    assert.throws(() => definePlugin({}), /lacks onInvoke/);
    const v2 = new FakeBathys().install() as any;
    Object.defineProperty(v2, "version", { value: 2 });
    definePlugin({});
    assert.ok(v2.logs.some((l: any) => l.level === "warn" && l.text.includes("bridge version 1")));
  });

  test("definePlugin outside the runtime throws HostError ENOTSUP", () => {
    const saved = (globalThis as any).__bathys;
    delete (globalThis as any).__bathys;
    try {
      assert.throws(() => definePlugin({}), (e: unknown) => e instanceof HostError && e.code === "ENOTSUP");
    } finally {
      (globalThis as any).__bathys = saved;
    }
  });

  test("ids declared in the manifest but not defined (and vice versa) are logged as warnings", () => {
    const fake = new FakeBathys({
      manifestVersion: 1,
      id: "io.github.test.warn",
      name: "Warn",
      version: "1.0.0",
      description: "d",
      api: "^1.0",
      main: "main.js",
      contributes: {
        panels: [{ id: "main", title: "Main" }],
        commands: [{ id: "toggle", title: "Toggle" }],
        libraryContextMenu: [{ id: "open", label: "Open" }],
        routes: [{ id: "big", title: "Big", path: "/big" }],
      },
    }).install();
    definePlugin({ panels: { main: () => ui.panel({}), extra: () => ui.panel({}) }, menus: { open: () => {} } });
    const warnings = fake.logs.filter((l) => l.level === "warn").map((l) => l.text);
    assert.equal(warnings.length, 3, warnings.join("\n"));
    assert.ok(warnings.some((w) => w.includes('"toggle"')));
    assert.ok(warnings.some((w) => w.includes('contributes.routes declares "big"')));
    assert.ok(warnings.some((w) => w.includes('"extra"')));
  });
});

describe("surface instances (SPEC §5.2 inst)", () => {
  test("two game-page section instances of one id render, refresh and close independently", async () => {
    const fake = new FakeBathys().install();
    const notes: Record<number, number> = {};
    definePlugin({
      gamePageSections: {
        notes: (ctx) => ui.panel({ title: `${ctx.name}: ${notes[ctx.appid] ?? 0}` }, ui.button({ label: "+1", onClick: () => void (notes[ctx.appid] = (notes[ctx.appid] ?? 0) + 1) })),
      },
    });
    const a = panel("gamePageSection", "notes", { appid: 570, name: "Dota 2", isShortcut: false, installed: true }, 1);
    const b = panel("gamePageSection", "notes", { appid: 440, name: "TF2", isShortcut: false, installed: false }, 2);
    const ta = await fake.ok("render", a);
    const tb = await fake.ok("render", b);
    assert.equal(ta.title, "Dota 2: 0");
    assert.equal(tb.title, "TF2: 0");
    assert.equal(currentPlugin()!.openSurfaces().length, 2);

    // A press in instance 1 re-renders both instances; each push names its inst.
    await fake.ok("ui.event", at(a, { handler: ta.children[0].onClick }));
    assert.deepEqual(fake.pushes.map((p) => [p.inst, p.tree.title]).sort(), [[1, "Dota 2: 1"], [2, "TF2: 0"]]);
    // Instance 2's handler ids do not resolve in instance 1.
    const cross = await fake.invoke("ui.event", at(a, { handler: tb.children[0].onClick }));
    assert.equal(!cross.ok && cross.e.code, "EINVAL");
    // An inst that names another surface is refused.
    const wrong = await fake.invoke("ui.event", { surface: "panel", id: "notes", inst: 1, handler: ta.children[0].onClick });
    assert.equal(!wrong.ok && wrong.e.code, "EINVAL");

    await fake.ok("surface.closed", at(a));
    assert.deepEqual(currentPlugin()!.openSurfaces().map((s) => s.inst), [2]);
    fake.pushes.length = 0;
    assert.equal(await refresh("gamePageSection", "notes"), true);
    assert.deepEqual(fake.pushes.map((p) => p.inst), [2]);
  });

  test("ctx.refresh() re-renders only its own instance", async () => {
    const fake = new FakeBathys().install();
    const ctxs: any[] = [];
    let n = 0;
    definePlugin({ gamePageSections: { g: (ctx) => (ctxs.push(ctx), ui.panel({ title: `${ctx.appid}:${n}` })) } });
    await fake.ok("render", panel("gamePageSection", "g", { appid: 1, name: "a", isShortcut: false, installed: true }, 10));
    await fake.ok("render", panel("gamePageSection", "g", { appid: 2, name: "b", isShortcut: true, installed: true }, 11));
    n = 1;
    assert.equal(await ctxs[0].refresh(), true);
    assert.deepEqual(fake.pushes.map((p) => [p.inst, p.tree.title]), [[10, "1:1"]]);
  });

  test("a host without inst still works: one instance per (surface, id), pushes without inst", async () => {
    const fake = new FakeBathys().install();
    let n = 0;
    definePlugin({ panels: { main: () => ui.panel({ title: String(n) }, ui.button({ label: "b", onClick: () => void n++ })) } });
    const t = await fake.ok("render", { surface: "panel", id: "main", ctx: {} });
    await fake.ok("ui.event", { surface: "panel", id: "main", handler: t.children[0].onClick });
    assert.equal(fake.lastPush()!.tree.title, "1");
    assert.equal(fake.lastPush()!.inst, undefined);
  });

  test("error codes: a HostError or {code} from render, command or listener keeps its code; others are EPLUGIN", async () => {
    const fake = new FakeBathys(eventsManifest).install();
    fake.respond("events.subscribe", {});
    definePlugin({
      panels: {
        perm: () => {
          throw new HostError("EPERM", "no permission");
        },
        obj: async () => {
          throw { code: "ENOENT", message: "gone" };
        },
        weird: () => {
          throw { code: "EWEIRD", message: "odd" };
        },
      },
      commands: {
        busy: () => {
          throw new HostError("EBUSY", "a game is running");
        },
      },
    });
    host.events.on("app.started", () => {
      throw new HostError("ETIMEDOUT", "slow");
    });
    assert.deepEqual(await fake.invoke("render", panel("panel", "perm")), { ok: false, e: { code: "EPERM", message: "no permission" } });
    assert.deepEqual(await fake.invoke("render", panel("panel", "obj")), { ok: false, e: { code: "ENOENT", message: "gone" } });
    assert.deepEqual(await fake.invoke("render", panel("panel", "weird")), { ok: false, e: { code: "EPLUGIN", message: "odd" } });
    assert.deepEqual(await fake.invoke("command", { id: "busy", ctx: {} }), { ok: false, e: { code: "EBUSY", message: "a game is running" } });
    assert.deepEqual(await fake.invoke("event", { name: "app.started", payload: { appid: 1 } }), { ok: false, e: { code: "ETIMEDOUT", message: "slow" } });
  });
});

describe("modals (ui.modal.open)", () => {
  function modalFake(): FakeBathys {
    const fake = new FakeBathys().install();
    let n = 0;
    fake.respond("ui.modal.open", () => ({ modalId: `m:${++n}` }));
    fake.respond("ui.modal.close", {});
    return fake;
  }

  test("opens with the rendered tree, routes ui.event to the modal's handlers and re-renders it", async () => {
    const fake = modalFake();
    let picked = "";
    let parentCtx: any;
    let modal: any;
    definePlugin({
      panels: {
        main: (ctx) => {
          parentCtx = ctx;
          return ui.panel(
            { title: `picked ${picked || "nothing"}` },
            ui.button({
              label: "Pick",
              onClick: async () => {
                modal = await host.ui.modal.open(ctx, (m) =>
                  ui.panel(
                    { title: `Pick (${m.modalId ?? "opening"})` },
                    ui.button({ label: "A", onClick: () => void (picked = "A") }),
                    ui.button({ label: "Close", onClick: () => m.close() }),
                  ),
                );
              },
            }),
          );
        },
      },
    });
    const r = panel("panel", "main");
    const t = await fake.ok("render", r);
    await fake.ok("ui.event", at(r, { handler: t.children[0].onClick }));
    const open = fake.callsTo("ui.modal.open");
    assert.equal(open.length, 1);
    assert.equal(open[0]!.params.surface, "panel");
    assert.equal(open[0]!.params.id, "main");
    assert.equal(open[0]!.params.inst, r.inst);
    const first = open[0]!.params.tree as any;
    assert.equal(first.type, "panel");
    assert.equal(first.title, "Pick (opening)");
    assert.equal(modal.id, "m:1");
    assert.equal(modal.isOpen, true);
    assert.equal(parentCtx.inst, r.inst);
    // autoRefresh after the parent's handler also re-rendered the open modal, with its id.
    const modalPush = fake.pushes.find((p) => p.surface === "modal");
    assert.ok(modalPush, "modal tree pushed");
    assert.equal(modalPush!.id, "m:1");
    assert.equal(modalPush!.inst, undefined);
    assert.equal(modalPush!.tree.title, "Pick (m:1)");

    // A press in the modal: surface "modal", id = modal id, no inst.
    fake.pushes.length = 0;
    await fake.ok("ui.event", { surface: "modal", id: "m:1", handler: modalPush!.tree.children[0].onClick });
    assert.equal(picked, "A");
    assert.equal(fake.pushes.find((p) => p.surface === "panel")!.tree.title, "picked A");
    const latest = fake.pushes.find((p) => p.surface === "modal")!.tree;
    // The modal's own close button calls ui.modal.close.
    await fake.ok("ui.event", { surface: "modal", id: "m:1", handler: latest.children[1].onClick });
    assert.deepEqual(fake.callsTo("ui.modal.close").map((c) => c.params), [{ modalId: "m:1" }]);
    assert.equal(modal.isOpen, false);
    await modal.closed;
    const stale = await fake.invoke("ui.event", { surface: "modal", id: "m:1", handler: latest.children[0].onClick });
    assert.equal(!stale.ok && stale.e.code, "EINVAL");
  });

  test("surface.closed for the modal (B, or the parent closing) resolves closed and stops refreshes", async () => {
    const fake = modalFake();
    let ctxRef: any;
    definePlugin({ panels: { main: (ctx) => ((ctxRef = ctx), ui.panel({})) } });
    const r = panel("panel", "main");
    await fake.ok("render", r);
    const modal = await host.ui.modal.open(ctxRef, ui.panel({ title: "static" }, ui.text("hi")));
    assert.equal((fake.callsTo("ui.modal.open")[0]!.params.tree as any).title, "static");
    assert.ok(currentPlugin()!.openSurfaces().some((s) => s.surface === "modal" && s.id === modal.id));
    await fake.ok("surface.closed", { surface: "modal", id: modal.id });
    await modal.closed;
    assert.equal(modal.isOpen, false);
    assert.equal(await modal.refresh(), false);
    await modal.close(); // already closed: nothing sent
    assert.equal(fake.callsTo("ui.modal.close").length, 0);
  });

  test("errors: an invalid parent or tree rejects without a call; host refusals keep their code", async () => {
    const fake = modalFake();
    let ctxRef: any;
    definePlugin({ panels: { main: (ctx) => ((ctxRef = ctx), ui.panel({})) } });
    await fake.ok("render", panel("panel", "main"));
    await assert.rejects(host.ui.modal.open({ surface: "modal", id: "m:1", inst: 1 } as any, ui.panel({})), (e: unknown) => isHostError(e, "EINVAL"));
    await assert.rejects(host.ui.modal.open({ surface: "panel", id: "main" } as any, ui.panel({})), (e: unknown) => isHostError(e, "EINVAL"));
    await assert.rejects(host.ui.modal.open(ctxRef, () => ui.section({})), (e: unknown) => isHostError(e, "EPLUGIN") && /root must be a panel/.test((e as Error).message));
    await assert.rejects(
      host.ui.modal.open(ctxRef, () => {
        throw new Error("modal render broke");
      }),
      (e: unknown) => isHostError(e, "EPLUGIN") && (e as Error).message === "modal render broke",
    );
    assert.equal(fake.callsTo("ui.modal.open").length, 0);
    fake.respond("ui.modal.open", () => {
      throw hostError("EBUSY", "a modal is already open");
    });
    await assert.rejects(host.ui.modal.open(ctxRef, ui.panel({})), (e: unknown) => isHostError(e, "EBUSY"));
    fake.respond("ui.modal.open", { modal: "m:1" });
    await assert.rejects(host.ui.modal.open(ctxRef, ui.panel({})), (e: unknown) => isHostError(e, "EINTERNAL"));
  });

  test("deactivate closes open modals", async () => {
    const fake = modalFake();
    let ctxRef: any;
    definePlugin({ panels: { main: (ctx) => ((ctxRef = ctx), ui.panel({})) } });
    await fake.ok("render", panel("panel", "main"));
    const modal = await host.ui.modal.open(ctxRef, ui.panel({}));
    await fake.ok("deactivate", {});
    await modal.closed;
    assert.equal(modal.isOpen, false);
  });
});

describe("manifest-dependent nodes", () => {
  test("instructions and setting nodes are checked against the plugin's own manifest", async () => {
    const fake = new FakeBathys({
      ...baseManifest,
      contributes: {
        panels: [{ id: "ok", title: "OK" }],
        instructions: [{ id: "report", title: "Battery report", admin: false, steps: [{ text: "Run:", command: "upower --dump" }, { text: "Then" }] }],
      },
      settings: [{ key: "sync", type: "toggle", label: "Sync", default: false }],
    }).install();
    definePlugin({
      panels: {
        ok: () => ui.panel({}, ui.instructions({ id: "report", steps: [1] }), ui.setting("sync")),
        badInstruction: () => ui.panel({}, ui.instructions({ id: "other" })),
        badStep: () => ui.panel({}, ui.instructions({ id: "report", steps: [2] })),
        badSetting: () => ui.panel({}, ui.setting("nope")),
      },
    });
    const tree = await fake.ok("render", panel("panel", "ok"));
    assert.deepEqual(tree.children, [{ type: "instructions", id: "report", steps: [1] }, { type: "setting", key: "sync" }]);
    for (const id of ["badInstruction", "badStep", "badSetting"]) {
      const r = await fake.invoke("render", panel("panel", id));
      assert.equal(!r.ok && r.e.code, "EPLUGIN", id);
    }
  });
});
