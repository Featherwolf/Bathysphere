// SPDX-License-Identifier: GPL-2.0-or-later
// shim-l3's own runtime pieces without a browser: the L3 tree preprocessing checked against the
// headless renderer's stop ids, health reporting, the media cache, and the port to hostd through
// the real L2 shim (packages/shim's unit-test rig: binding, nonce, the port from the handler).
import assert from "node:assert/strict";
import { test } from "node:test";
import { createHeadlessRenderer } from "@bathysphere/renderer/headless";
import { rig, until } from "../../shim/test/harness";
import { Health } from "../src/health";
import { Host, type Port } from "../src/host";
import { parseBoot, startL3 } from "../src/l3";
import { isSteamMedia, Media, type BlobApi } from "../src/media";
import { historyOf, pagePath } from "../src/points/route";
import { parseMounts, Surfaces } from "../src/surfaces";
import { Log } from "../src/util";
import { HOST_LINE_SECRET, HOST_LINE_SETTING, placeholderTree, preprocess } from "../src/render/preprocess";

test("preprocess: secret fields and settings become host lines, code loses Copy, text fields are indexed by the renderer's stop ids", () => {
  const tree = {
    type: "panel",
    children: [
      { type: "text", text: "Notes", variant: "heading" },
      { type: "textField", key: "title", label: "Title", value: "Hi", onChange: "h:1", placeholder: "Name it" },
      { type: "row", children: [{ type: "textField", label: "Unkeyed", value: "", onSubmit: "h:2" }] },
      { type: "textField", key: "token", label: "API token", secret: true, value: "" },
      { type: "setting", key: "theme" },
      { type: "code", text: "x = 1" },
      { type: "button", key: "go", label: "Go", onClick: "h:3" },
    ],
  };
  const before = JSON.stringify(tree);
  const { tree: out, fields } = preprocess(tree);
  assert.equal(JSON.stringify(tree), before, "the input tree is not modified");
  const kids = (out as { children: Record<string, unknown>[] }).children;
  assert.deepEqual(kids[3], { type: "text", text: HOST_LINE_SECRET, variant: "muted", focusStop: true, wrap: true, key: "token" });
  assert.deepEqual(kids[4], { type: "text", text: HOST_LINE_SETTING, variant: "muted", focusStop: true, wrap: true });
  assert.equal(kids[5]!["copy"], false);
  assert.deepEqual([...fields.keys()].sort(), ["k:title", "p:/children/2/children/0"]);
  assert.deepEqual(fields.get("k:title"), { label: "Title", value: "Hi", placeholder: "Name it", onChange: "h:1" });

  // The ids are the ones the renderer gives those stops (packages/renderer stopId).
  const r = createHeadlessRenderer({ autoFocus: true });
  r.render(out);
  const ids = r.test.stops().map((s) => s.id);
  for (const id of fields.keys()) assert.ok(ids.includes(id), `${id} is a stop of the rendered tree (${ids.join(", ")})`);
  assert.ok(r.test.text().includes(HOST_LINE_SECRET) && r.test.text().includes(HOST_LINE_SETTING));
  assert.ok(!r.test.text().includes("Copy"), "no Copy button");
  // no focusable content disappeared: the secret field and the setting are readable stops
  assert.deepEqual(ids, ["k:title", "p:/children/2/children/0", "k:token", "p:/children/4", "k:go"]);
  r.destroy();
  // the placeholder is a valid tree with one readable stop
  const p = createHeadlessRenderer({ autoFocus: true });
  p.render(placeholderTree("Game notes"));
  assert.equal(p.test.error(), null);
  assert.equal(p.test.stops().length, 1);
  assert.match(p.test.text(), /Loading Game notes/);
  p.destroy();
});

test("health: sent on change only, a failure is final, reasons are clipped", () => {
  const sent: unknown[] = [];
  const h = new Health({ send: (op: string, p: unknown) => (sent.push([op, p]), true) } as unknown as Host);
  h.set("resolver", true);
  h.set("resolver", true);
  h.set("gamePage", true, "degraded: x");
  h.set("gamePage", false, "y".repeat(1000));
  h.set("gamePage", true);
  assert.equal(sent.length, 3);
  assert.deepEqual(sent[0], ["l3.health", { point: "resolver", ok: true }]);
  const last = (sent[2] as [string, { reason: string }])[1];
  assert.ok(last.reason.length <= 300);
  assert.equal(h.failed("gamePage"), true);
  assert.deepEqual(Object.keys(h.snapshot()).sort(), ["gamePage", "resolver"]);
});

function fakeBlobs(): BlobApi & { live: Set<string> } {
  let n = 0;
  const live = new Set<string>();
  return {
    live,
    create: (bytes, mime) => {
      const u = `blob:test/${n++}/${mime}/${bytes.length}`;
      live.add(u);
      return u;
    },
    revoke: (u) => void live.delete(u),
  };
}

test("media: Steam media is used directly; plugin media comes from hostd as blob URLs, checked and revoked", async () => {
  assert.equal(isSteamMedia("https://shared.fastly.steamstatic.com/store_item_assets/steam/apps/570/header.jpg"), true);
  assert.equal(isSteamMedia("https://shared.fastly.steamstatic.com.evil.example/x.jpg"), false);
  assert.equal(isSteamMedia("https://user@shared.fastly.steamstatic.com/x.jpg"), false);
  assert.equal(isSteamMedia("http://shared.fastly.steamstatic.com/x.jpg"), false);
  const asked: { plugin: string; url: string }[] = [];
  const answers = new Map<string, (v: unknown) => void>();
  const host = {
    request: (op: string, p: { plugin: string; url: string }) => {
      assert.equal(op, "media.get");
      asked.push(p);
      return new Promise((res) => answers.set(p.url, res));
    },
    send: () => true,
  } as unknown as Host;
  const ready: string[] = [];
  const blobs = fakeBlobs();
  const m = new Media(host, blobs, (p) => ready.push(p));
  const direct = "https://shared.fastly.steamstatic.com/store_item_assets/steam/apps/570/header.jpg";
  assert.equal(m.resolve("p", direct), direct);
  assert.equal(m.resolve("p", "javascript:alert(1)"), null);
  assert.equal(m.resolve("p", "file:///etc/passwd"), null);
  for (let i = 0; i < 6; i++) assert.equal(m.resolve("p", `asset:img${i}.png`), null);
  assert.equal(asked.length, 4, "at most four requests in flight");
  m.retain("p");
  const png = Buffer.from([0x89, 0x50, 0x4e, 0x47]).toString("base64");
  answers.get("asset:img0.png")!({ mime: "image/png", data: png });
  answers.get("asset:img1.png")!({ mime: "image/svg+xml", data: png });
  answers.get("asset:img2.png")!({ mime: "image/png", data: "not base64!" });
  answers.get("asset:img3.png")!({ mime: "image/webp", data: png });
  await until(() => asked.length === 6);
  assert.equal(asked.length, 6, "the queue drains as answers arrive");
  assert.deepEqual(ready, ["p", "p"]);
  assert.match(m.resolve("p", "asset:img0.png")!, /^blob:test\/0\/image\/png\/4$/);
  assert.equal(m.resolve("p", "asset:img1.png"), null, "SVG is refused");
  assert.equal(m.resolve("p", "asset:img2.png"), null, "bad base64 is refused");
  assert.equal(asked.filter((a) => a.url === "asset:img1.png").length, 1, "a failed ref is not asked again");
  assert.equal(blobs.live.size, 2);
  m.release("p");
  assert.equal(blobs.live.size, 0, "the last surface of the plugin revokes its blob URLs");
  // answers for a dropped plugin are not turned into blob URLs
  answers.get("asset:img4.png")!({ mime: "image/png", data: png });
  await new Promise((r) => setImmediate(r));
  assert.equal(blobs.live.size, 0);
  m.destroy();
});

test("boot: hostd's boot object is checked strictly", () => {
  assert.match(parseBoot("__BATHYS_L3_BOOT__") as string, /missing/);
  assert.match(parseBoot({ clstamp: "1", bundler: "webpack", pack: {}, extra: 1 }) as string, /unknown boot field\(s\) extra/);
  assert.match(parseBoot({ clstamp: "x", bundler: "webpack", pack: {} }) as string, /CLSTAMP/);
  assert.match(parseBoot({ clstamp: "1", bundler: "rollup", pack: {} }) as string, /bundler/);
  assert.match(parseBoot({ clstamp: "1", bundler: "vite", pack: "x" }) as string, /pack/);
  assert.deepEqual(parseBoot({ clstamp: "1", bundler: "vite", pack: [1, 2] }), { clstamp: "1", bundler: "vite", packs: [1, 2] });
});

test("port: shim-l3 starts with the port the live L2 shim hands out once, reports health through it, and stops with the shim", async () => {
  const r = rig();
  // no port, or not a port: inert, nothing sent
  const before = r.sent.length;
  assert.equal(startL3(null, {}, { root: r.root }).status, "inert: no port");
  assert.equal(startL3({ send() {} }, {}, { root: r.root }).status, "inert: no port");
  assert.equal(startL3(null, {}, { root: r.root }).pack, null);
  assert.equal(r.sent.length, before);
  // what hostd does: start(this.l3port(), boot) on the shim's handler
  const a = startL3(r.handler.l3port(), { clstamp: "1", bundler: "webpack", pack: {} }, { root: r.root });
  assert.match(a.status, /^bathysphere shim-l3 0\.1\.0: started$/);
  assert.equal(a.pack, null, "the pack was refused: none taken");
  assert.equal(r.handler.l3State(), "attached");
  await until(() => r.msgs().slice(before).some((m) => m.op === "l3.health"));
  const health = r.msgs().slice(before).filter((m) => m.op === "l3.health");
  assert.equal(health.length, 1);
  assert.equal(health[0]!.nonce, r.nonce, "the shim adds the injection's nonce");
  assert.equal(health[0]!.p["point"], "resolver");
  assert.equal(health[0]!.p["ok"], false);
  assert.match(String(health[0]!.p["reason"]), /cannot tell Steam's bundler/);
  // a second start in the same injection gets no port: shim-l3 installs once per injection
  const b = startL3(r.handler.l3port(), "__BATHYS_L3_BOOT__", { root: r.root });
  assert.equal(b.status, "inert: no port");
  assert.equal(a.l3!.isStopped, false);
  // hostd stops the shim (re-injection): its port closes and shim-l3 stops
  r.inject();
  await until(() => a.l3!.isStopped);
  assert.equal(a.l3!.isStopped, true);
  assert.equal(r.handler.l3State(), "stopped");
});

test("host: requests resolve with v and reject with HostError; pushes are dispatched by ev", async () => {
  let handler: (m: Record<string, unknown>) => void = () => {};
  let closer: () => void = () => {};
  const port: Port = {
    send: () => true,
    request: async (op) => {
      if (op === "bad") throw { code: "EPERM", message: "no" };
      return { op };
    },
    onMessage: (f) => (handler = f),
    onClose: (f) => (closer = f),
    isClosed: () => false,
  };
  const h = new Host(port);
  assert.deepEqual(await h.request("surface.open", {}), { op: "surface.open" });
  await assert.rejects(h.request("bad", {}), (e: Error & { code?: string }) => e.code === "EPERM" && e.message === "no");
  const got: unknown[] = [];
  h.on("surface.tree", (p) => got.push(p));
  handler({ ev: "surface.tree", p: { inst: 1 } });
  handler({ ev: "surface.tree", p: "not an object" });
  handler({ ev: "other", p: {} });
  assert.deepEqual(got, [{ inst: 1 }]);
  let closed = 0;
  h.onClose(() => closed++);
  closer();
  closer();
  assert.equal(closed, 1);
  assert.equal(h.isClosed(), true);
  assert.equal(h.send("l3.health", {}), false);
  await assert.rejects(h.request("x", {}), /closed/);
});

test("dialogs: one the plugin has no open surface to be drawn on is answered as its Cancel, so hostd finishes it", async () => {
  let handler: (m: Record<string, unknown>) => void = () => {};
  const asked: unknown[] = [];
  const port: Port = {
    send: () => true,
    request: async (op, p) => (asked.push([op, p]), {}),
    onMessage: (f) => (handler = f),
    onClose: () => {},
    isClosed: () => false,
  };
  new Surfaces({ host: new Host(port), media: {} as Media, log: new Log(), tokens: () => ({}) });
  handler({ ev: "dialog.open", p: { dialogId: "d1", plugin: "io.example.p", pluginName: "P", kind: "confirm", title: "Delete?" } });
  handler({ ev: "dialog.open", p: { dialogId: "d2", plugin: "io.example.p", pluginName: "P", kind: "details", title: "About" } });
  assert.deepEqual(asked, [
    ["dialog.answer", { dialogId: "d1", value: false }],
    ["dialog.answer", { dialogId: "d2", value: null }],
  ]);
});

test("route: l3.mounts carry route mounts, a page's path, react-router's history in a context value", () => {
  const m = { plugin: "io.example.a", pluginName: "A", point: "route", id: "board", title: "Board", icon: "asset:icon.png" };
  assert.deepEqual(parseMounts({ points: [m] }), [m]);
  assert.equal(parseMounts({ points: [{ ...m, point: "page" }] }), null);
  assert.equal(pagePath(m), "/bathysphere/io.example.a/board");
  const h = { location: { pathname: "/library/home" }, push() {}, goBack() {}, listen: () => () => {} };
  assert.equal(historyOf({ history: h, location: h.location, match: null }), h);
  assert.equal(historyOf(h), h);
  for (const no of [null, { location: { pathname: "/" } }, { history: { ...h, goBack: undefined } }, { ...h, location: {} }]) assert.equal(historyOf(no), null);
});
