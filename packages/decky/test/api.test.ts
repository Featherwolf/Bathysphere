// SPDX-License-Identifier: MIT
// The Decky APIs as SPEC §5.6 maps them, against a stub broker.
import assert from "node:assert/strict";
import { beforeEach, test } from "node:test";
import { createElement } from "react";
import * as decky from "../src/index.js";
import { UNSUPPORTED } from "../src/unsupported.js";
import { mount } from "../src/renderer.js";
import { host } from "./helpers.js";

beforeEach(() => host.reset());
const enotsup = { code: "ENOTSUP" };

test("call, callable and callPluginMethod are backend.call", async () => {
  host.answers["backend.call"] = (p) => (p.method === "fails" ? Promise.reject(Object.assign(new Error("ValueError: no"), { code: "EPLUGIN" })) : { sum: 3 });
  assert.deepEqual(await decky.call("add", 1, 2), { sum: 3 });
  assert.deepEqual(await decky.callable("add")(1, 2), { sum: 3 });
  assert.deepEqual(await decky.serverAPI.callPluginMethod("add", { a: 1 }), { success: true, result: { sum: 3 } });
  assert.deepEqual(await decky.serverAPI.callPluginMethod("fails", {}), { success: false, result: "ValueError: no" });
  await assert.rejects(decky.call("fails"), { code: "EPLUGIN" });
  assert.deepEqual(host.calls.map((c) => c.params), [
    { method: "add", args: [1, 2] },
    { method: "add", args: [1, 2] },
    { method: "add", kwargs: { a: 1 } },
    { method: "fails", kwargs: {} },
    { method: "fails", args: [] },
  ]);
});

test("toaster.toast is toasts.show", async () => {
  host.answers["toasts.show"] = () => ({});
  decky.toaster.toast({ title: "Saved", body: "All done", duration: 20_000 });
  decky.toaster.toast({ body: "x".repeat(400) });
  await new Promise((done) => setImmediate(done));
  assert.deepEqual(host.calls, [
    { method: "toasts.show", params: { title: "Saved", body: "All done", durationMs: 10_000 } },
    { method: "toasts.show", params: { title: "Decky Test", body: "x".repeat(300) } },
  ]);
});

test("fetchNoCors is net.fetch with a Response; ServerAPI's answers {success, result}", async () => {
  host.answers["net.fetch"] = (p) => ({ status: 200, headers: { "content-type": "application/json" }, body: p.method === "POST" ? btoa('{"ok":1}') : '{"ok":2}', bodyEncoding: p.method === "POST" ? "base64" : "utf8" });
  const r = await decky.fetchNoCors("https://api.example.com/x", { method: "POST", headers: { "X-A": "1" }, body: "q" });
  assert.deepEqual(host.calls[0]!.params, { url: "https://api.example.com/x", method: "POST", headers: { "X-A": "1" }, body: "q" });
  assert.equal(r.ok, true);
  assert.equal(r.status, 200);
  assert.equal(r.headers.get("Content-Type"), "application/json");
  assert.deepEqual(await r.json(), { ok: 1 });
  assert.deepEqual(new Uint8Array(await r.arrayBuffer()), new TextEncoder().encode('{"ok":1}'));
  assert.deepEqual(await decky.serverAPI.fetchNoCors("https://api.example.com/y"), { success: true, result: { status: 200, body: '{"ok":2}' } });
});

test("a URL with spaces or other letters is encoded as a browser does, what is encoded already stays", async () => {
  host.answers["net.fetch"] = () => ({ status: 200, headers: {}, body: "", bodyEncoding: "utf8" });
  host.answers["ui.openUrl"] = () => ({ opened: true });
  host.reset();
  await decky.fetchNoCors("https://a.example/Portal 2?order=Last Updated&q=é%20x");
  decky.Navigation.NavigateToExternalWeb!("https://a.example/a b");
  assert.deepEqual(host.calls.map((c) => c.params.url), ["https://a.example/Portal%202?order=Last%20Updated&q=%C3%A9%20x", "https://a.example/a%20b"]);
});

test("Navigation: NavigateToExternalWeb is ui.openUrl, Navigate, NavigateBack and CloseSideMenus ask the host, the rest do nothing", async () => {
  host.answers["ui.openUrl"] = () => ({ opened: true });
  host.answers["ui.navigate"] = () => ({});
  const [Navigation, Router]: any[] = [decky.Navigation, decky.Router];
  Navigation.NavigateToExternalWeb("https://example.com/");
  Navigation.Navigate("/library/app/570");
  Navigation.CloseSideMenus();
  Router.Navigate("/decky-test/page");
  Navigation.NavigateBack();
  Navigation.OpenQuickAccessMenu();
  await new Promise((done) => setImmediate(done));
  assert.deepEqual(host.calls, [
    { method: "ui.openUrl", params: { url: "https://example.com/" } },
    { method: "ui.navigate", params: { path: "/library/app/570" } },
    { method: "ui.navigate", params: { path: "/decky-test/page" } },
    { method: "ui.navigate", params: { back: true } },
    { method: "ui.navigate", params: { closeSideMenus: true } },
  ]);
});

test("CloseSideMenus waits for an openUrl sheet asked for in the same moment, which Quick Access would take along", async () => {
  let answer!: (v: unknown) => void;
  host.answers["ui.openUrl"] = () => new Promise((done) => (answer = done));
  host.answers["ui.navigate"] = () => ({});
  const flush = () => new Promise((done) => setImmediate(done));
  // SteamGridDB's social buttons, and its reverse
  for (const first of ["CloseSideMenus", "NavigateToExternalWeb"]) {
    host.reset();
    if (first === "CloseSideMenus") decky.Navigation.CloseSideMenus!();
    decky.Navigation.NavigateToExternalWeb!("https://www.steamgriddb.com/");
    if (first !== "CloseSideMenus") decky.Navigation.CloseSideMenus!();
    await flush();
    assert.deepEqual(host.calls.map((c) => c.method), ["ui.openUrl"]);
    answer({ opened: false });
    await flush();
    assert.deepEqual(host.calls.map((c) => c.params), [{ url: "https://www.steamgriddb.com/" }, { closeSideMenus: true }]);
  }
  // a second press refused at once (EBUSY: the first sheet is open) waits for the first sheet too
  host.reset();
  decky.Navigation.CloseSideMenus!();
  decky.Navigation.NavigateToExternalWeb!("https://www.steamgriddb.com/");
  await flush();
  host.answers["ui.openUrl"] = () => Promise.reject(Object.assign(new Error("busy"), { code: "EBUSY" }));
  decky.Navigation.CloseSideMenus!();
  decky.Navigation.NavigateToExternalWeb!("https://www.steamgriddb.com/");
  await flush();
  assert.deepEqual(host.calls.map((c) => c.method), ["ui.openUrl", "ui.openUrl"]);
  answer({ opened: true });
  await flush();
  assert.deepEqual(host.calls.map((c) => c.method), ["ui.openUrl", "ui.openUrl", "ui.navigate", "ui.navigate"]);
  host.answers["ui.openUrl"] = () => ({ opened: true });
});

test("Router's data reads as no game running", () => {
  const Router: any = decky.Router;
  assert.deepEqual(Router.RunningApps.map((a: any) => a.appid), []);
  for (const app of Router.RunningApps) assert.fail(app);
  assert.equal(Router.MainRunningApp, undefined);
  assert.equal(Router.WindowStore?.GamepadUIMainWindowInstance, undefined);
});

test("SteamClient is steam.call; the host's EPERM for a name off the plugin-callable list reaches the plugin", async () => {
  host.answers["steam.call"] = (p) => (p.method === "Apps.GetName" ? "Dota 2" : Promise.reject(Object.assign(new Error("not on the list"), { code: "EPERM" })));
  const SteamClient: any = decky.SteamClient;
  assert.equal(await SteamClient.Apps.GetName(570), "Dota 2");
  await assert.rejects(SteamClient.System.RebootToDesktop(), { code: "EPERM" });
  assert.deepEqual(host.calls[0], { method: "steam.call", params: { method: "Apps.GetName", args: [570] } });
});

test("routerHook: addRoute and removeRoute keep the route; the game page's patch is accepted; other patches throw ENOTSUP", () => {
  const Page = () => null;
  decky.routerHook.addRoute("/decky-test/page", Page);
  assert.equal(decky.routes.get("/decky-test/page"), Page);
  decky.routerHook.removeRoute("/decky-test/page");
  assert.equal(decky.routes.size, 0);
  const patch = () => {};
  assert.equal(decky.routerHook.addPatch("/library/app/:appid", patch), patch);
  assert.throws(() => decky.routerHook.addPatch("/library/home", patch), enotsup);
  assert.throws(() => decky.routerHook.addGlobalComponent("x", Page), enotsup);
});

test("helpers work as their names say; exports not provided yet throw ENOTSUP", async () => {
  assert.equal(decky.definePlugin(decky.joinClassNames), decky.joinClassNames);
  assert.equal(decky.joinClassNames("a", false, undefined, "b"), "a b");
  const t0 = Date.now();
  await decky.sleep(20);
  assert.ok(Date.now() - t0 >= 15);
  for (const f of [...UNSUPPORTED.map((n) => decky[n]), decky.serverAPI.executeInTab]) assert.throws(() => f!(), enotsup);
  assert.equal(mount(createElement(decky.Tabs), () => {}).children[0]!.type, "Tabs", "a component the map does not know is a host type of its own name");
});

test("DialogButton.render({}).type is the plain button; IconsModule's icons draw nothing", () => {
  const Plain = (decky.DialogButton as any).render({}).type;
  assert.equal((decky.DialogButton as any).render({}).type, Plain);
  const r = mount(createElement(Plain, { onClick: () => {} }, createElement(decky.IconsModule!.Search), "Go"), () => {}, undefined, "elements");
  assert.equal(r.error, undefined);
  assert.equal((r.tree as any).children[0].tag, "Button");
});

test("Decky's class maps give class tokens (§6.8 rule 8); GamepadButton numbers Steam's buttons", () => {
  assert.equal(decky.staticClasses!.Title, "bs-staticClasses-Title");
  assert.equal(decky.gamepadDialogClasses!.FieldLabel, "bs-gamepadDialogClasses-FieldLabel");
  assert.equal((decky.appDetailsClasses as any)["a-b"], undefined, "only keys of [A-Za-z0-9_]");
  assert.deepEqual([decky.GamepadButton.OK, decky.GamepadButton.DIR_LEFT, decky.GamepadButton.STEAM_QUICK_MENU, decky.GamepadButton[11]], [1, 11, 28, "DIR_LEFT"]);
});

test("SteamClient's artwork methods are steam.artwork.set, from a file the stand-in writes and deletes, and steam.artwork.reset", async () => {
  for (const m of ["fs.write", "fs.delete", "steam.artwork.set", "steam.artwork.reset"]) host.answers[m] = () => ({});
  host.reset();
  const image = "A".repeat((768 << 10) + 4);
  await decky.SteamClient.Apps!.SetCustomArtworkForApp!(620, image, "png", 3);
  await decky.SteamClient.Apps!.ClearCustomArtworkForApp!(620, 0);
  const path = host.calls[0]!.params.path;
  assert.match(path, /^artwork\/\d+\.png$/, "steam.artwork.set takes a png or jpg path");
  assert.deepEqual(host.calls.map((c) => [c.method, c.params.append, c.params.data?.length ?? c.params]), [
    ["fs.write", false, 768 << 10],
    ["fs.write", true, 4],
    ["steam.artwork.set", undefined, { appid: 620, kind: "wide", path }],
    ["fs.delete", undefined, { path }],
    ["steam.artwork.reset", undefined, { appid: 620, kind: "grid" }],
  ]);
  host.reset();
  await Promise.all([0, 1].map((type) => decky.SteamClient.Apps!.SetCustomArtworkForApp!(620, "AAAA", "png", type)));
  assert.deepEqual(host.calls.map((c) => c.method), ["fs.write", "steam.artwork.set", "fs.delete", "fs.write", "steam.artwork.set", "fs.delete"], "one after another");
  host.reset();
  host.answers["steam.artwork.set"] = () => Promise.reject(Object.assign(new Error("no"), { code: "EPERM" }));
  await assert.rejects(decky.SteamClient.Apps!.SetCustomArtworkForApp!(620, "AAAA", "png", 0), { code: "EPERM" });
  assert.equal(host.calls.at(-1)!.method, "fs.delete", "the file goes when the host refuses too");
});
