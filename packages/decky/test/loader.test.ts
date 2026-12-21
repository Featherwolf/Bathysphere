// SPDX-License-Identifier: MIT
// The lifecycle of SPEC §5.6 through the invokes a host sends (§5.2): activate, render (the first tree
// answers it, later commits are pushed), ui.event, the modal, routes, game-page sections, surface.closed, backend.event,
// steam.callback, deactivate, errors React does not catch and trees the runtime refuses. The tests run in order and share
// one plugin.
import { host, timers, turn, valid } from "./helpers.js";
import assert from "node:assert/strict";
import { test } from "node:test";
import { createElement as h, useEffect, useRef, useState } from "react";
import * as decky from "../src/index.js";
import { start } from "../src/loader.js";

const invoke = async (method: string, params: object = {}): Promise<any> => host.invoke(method, params);
const qam = { surface: "quickAccessTab", id: "main", inst: 1 };
const route = { surface: "route", id: "page", inst: 2 };
const find = (tree: any, pred: (n: any) => boolean): any => (pred(tree) ? tree : (tree.children ?? []).map((c: any) => find(c, pred)).find(Boolean));
const lastPush = (inst: number) => host.pushes.filter((p) => p.inst === inst).at(-1)?.tree;

let api: any;
let dismounted = 0;
let cleanups = 0;
let crash = false;
const got: unknown[] = [];

let effectSaw: unknown;
function Content() {
  const [on, setOn] = useState(false);
  const [status, setStatus] = useState("loading");
  useEffect(() => {
    void decky.call("get_status").then(setStatus);
    return () => void cleanups++;
  }, []);
  useEffect(() => void (effectSaw = on), [on]);
  return h(
    decky.PanelSection,
    { title: `Status: ${status}` },
    h(decky.ToggleField, { label: "On", checked: on, onChange: setOn }),
    h(decky.ButtonItem, { onClick: () => decky.showModal(h(Confirm)) }, "Ask"),
  );
}

function Confirm({ closeModal }: { closeModal?: () => void }) {
  const [n, setN] = useState(0);
  return h(decky.ConfirmModal, { strTitle: `Sure? ${n}`, closeModal, onOK: () => got.push("ok"), onCancel: () => got.push("cancel") }, h(decky.DialogButton, { onClick: () => setN(n + 1) }, "More"));
}

/** A log over 1 MiB, whose tree the runtime refuses (§5.2). */
function Log() {
  const [log, setLog] = useState("");
  return h(decky.PanelSectionRow, null, h(decky.ButtonItem, { onClick: () => setLog("x".repeat(1_200_000)) }, "Log"), h("pre", null, log));
}

function Page() {
  const [boom, setBoom] = useState(false);
  if (boom || crash) throw new Error("boom");
  const params = JSON.stringify(decky.useParams());
  return h(decky.PanelSection, { title: "Page" }, h(decky.Field, { label: "Tab open" }, `${decky.useQuickAccessVisible()}`), h(decky.Field, { label: "Params" }, params), h(decky.ButtonItem, { onClick: () => setBoom(true) }, "Break"), h(Log));
}

/** A game-page section: what a fork's game-page patch added, drawn from the section's ctx. */
const Store = ({ appid, name }: { appid: number; name: string }) => h(decky.PanelSection, { title: `${name} (${appid})` });

start((serverAPI) => {
  api = serverAPI;
  decky.routerHook.addRoute("/decky-test/page", Page);
  decky.addEventListener("progress", (...args: unknown[]) => got.push(args));
  return { name: "Decky Test", libraryContextMenu: { art: (ctx: unknown) => void got.push(ctx) }, content: h(Content), gamePageSections: { store: Store }, storePageSections: { badge: Store }, onDismount: () => void dismounted++ };
});

test("activate runs the definePlugin callback with a ServerAPI", async () => {
  host.answers["backend.call"] = async () => "ready";
  assert.deepEqual(await invoke("activate", { settings: {} }), {});
  assert.equal(typeof api.callPluginMethod, "function");
});

test("render mounts content: the first tree answers render, later commits are pushed", async () => {
  const first = valid(await invoke("render", { ...qam, ctx: {} }));
  assert.equal(first.children[0].title, "Status: loading");
  await turn();
  assert.equal(valid(lastPush(1)).children[0].title, "Status: ready");
  assert.deepEqual(host.pushes.at(-1)!.surface, "quickAccessTab");
  assert.deepEqual(valid(await invoke("render", { ...qam, ctx: { appid: 570 } })), lastPush(1), "a render of an open instance answers its tree");
});

test("a ui.event renders again, effects included, in microtasks of its turn, never through Scheduler's timers", async () => {
  const toggle = find(lastPush(1), (n) => n.type === "toggle");
  await new Promise((done) => setTimeout(done, 20)); // whatever an earlier commit scheduled has run
  const before = timers.count;
  host.reset();
  assert.deepEqual(await invoke("ui.event", { ...qam, handler: toggle.onChange, value: true }), {});
  assert.equal(host.pushes.length, 1, "pushed before the reply");
  assert.equal(effectSaw, true);
  assert.equal(timers.count, before);
  assert.equal(find(lastPush(1), (n) => n.type === "toggle").value, true);
});

test("showModal opens a second root on the surface last used; OK runs onOK and closes it; one modal at a time", async () => {
  let n = 0;
  host.answers["ui.modal.open"] = () => ({ modalId: `m:${++n}` });
  host.answers["ui.modal.close"] = () => ({});
  const ask = find(lastPush(1), (x) => x.type === "button" && x.label === "Ask");
  host.reset();
  await invoke("ui.event", { ...qam, handler: ask.onClick });
  await turn();
  const open = host.calls.find((c) => c.method === "ui.modal.open")!.params;
  assert.deepEqual({ ...open, tree: undefined }, { ...qam, tree: undefined });
  assert.equal(valid(open.tree).children[0].title, "Sure? 0");
  const more = find(open.tree, (x) => x.label === "More");
  await invoke("ui.event", { surface: "modal", id: "m:1", handler: more.onClick });
  assert.deepEqual(host.pushes.at(-1)!.surface, "modal");
  assert.equal(host.pushes.at(-1)!.id, "m:1");
  assert.equal(valid(host.pushes.at(-1)!.tree).children[0].title, "Sure? 1");
  const ok = find(host.pushes.at(-1)!.tree, (x) => x.label === "OK");
  await invoke("ui.event", { surface: "modal", id: "m:1", handler: ok.onClick });
  await turn();
  assert.deepEqual(got, ["ok"]);
  assert.deepEqual(host.calls.at(-1), { method: "ui.modal.close", params: { modalId: "m:1" } });

  host.reset();
  decky.showModal(h(Confirm));
  await turn();
  decky.showModal(h(Confirm));
  await turn();
  assert.deepEqual(
    host.calls.map((c) => [c.method, c.params.modalId]),
    [["ui.modal.open", undefined], ["ui.modal.close", "m:2"], ["ui.modal.open", undefined]],
  );
  await invoke("surface.closed", { surface: "modal", id: "m:3" });
  assert.equal(decky.state.modal, undefined, "B on the modal unmounts it");
  assert.deepEqual(got, ["ok", "cancel"], "and runs its onCancel");

  host.reset();
  const shown = decky.showModal(h(decky.ConfirmModal, { strTitle: "First" }));
  await turn();
  shown.Update(h(decky.ConfirmModal, { strTitle: "Second" }));
  assert.equal(valid(host.pushes.at(-1)!.tree).children[0].title, "Second", "Update renders the new element in the modal");
  shown.Close();
  await turn();
  assert.deepEqual(host.calls.at(-1), { method: "ui.modal.close", params: { modalId: "m:4" } });
});

test("showContextMenu opens its Menu as the plugin's one modal; a MenuItem's press runs onSelected and closes it; B runs the Menu's onCancel", async () => {
  let n = 100;
  host.answers["ui.modal.open"] = () => ({ modalId: `m:${++n}` });
  host.answers["ui.modal.close"] = () => ({});
  const picked: string[] = [];
  const menu = () =>
    h(
      decky.Menu,
      { label: "Sort", onCancel: () => picked.push("cancel") },
      h(decky.MenuItem, { onSelected: () => picked.push("name") }, "By name"),
      h(decky.MenuItem, { onSelected: () => picked.push("date") }, "By date"),
    );
  host.reset();
  decky.showContextMenu(menu());
  await turn();
  const open = host.calls.find((c) => c.method === "ui.modal.open")!.params;
  const byDate = find(valid(open.tree), (x) => x.type === "button" && x.label === "By date");
  await invoke("ui.event", { surface: "modal", id: "m:101", handler: byDate.onClick });
  await turn();
  assert.deepEqual(picked, ["date"]);
  assert.deepEqual(host.calls.at(-1), { method: "ui.modal.close", params: { modalId: "m:101" } });
  host.reset();
  decky.showContextMenu(menu());
  await turn();
  await invoke("surface.closed", { surface: "modal", id: "m:102" });
  assert.deepEqual(picked, ["date", "cancel"]);
  assert.equal(decky.state.modal, undefined);
});

test("a route draws the component routerHook.addRoute gave its path; useQuickAccessVisible follows the tab", async () => {
  const page = valid(await invoke("render", { ...route, ctx: {} }));
  assert.equal(page.children[0].title, "Page");
  assert.equal(find(page, (n) => n.type === "field").value, "true");
  await invoke("surface.closed", { ...qam });
  await turn();
  assert.equal(cleanups, 1, "closing the tab unmounted its content");
  assert.equal(find(lastPush(2), (n) => n.type === "field").value, "false");
  await assert.rejects(invoke("render", { surface: "panel", id: "main", inst: 3, ctx: {} }), { code: "EINVAL" });
});

test("useParams gives a route the values of its path's :name segments; other params draw it again", async () => {
  const page = { ...route, inst: 7 };
  const params = (t: any) => find(t, (n) => n.type === "field" && n.label === "Params").value;
  assert.equal(params(valid(await invoke("render", { ...page, ctx: { params: { appid: "570" } } }))), JSON.stringify({ appid: "570" }));
  assert.equal(params(valid(await invoke("render", { ...page, ctx: { params: { appid: "440" } } }))), JSON.stringify({ appid: "440" }));
  await turn();
  assert.equal(host.pushes.filter((x) => x.inst === page.inst).length, 0, "the new tree answers the render, it is not pushed as well");
  await invoke("surface.closed", page);
});

test("a library menu entry runs the function of its id with the game's ctx", async () => {
  got.length = 0;
  const ctx = { appid: 570, name: "Dota 2", isShortcut: false, installed: true };
  assert.deepEqual(await invoke("menu", { id: "art", ctx }), {});
  assert.deepEqual(got, [ctx]);
  await assert.rejects(invoke("menu", { id: "none", ctx }), { code: "EINVAL" });
  got.length = 0;
});

test("a game-page section draws the component of its id in definePlugin's gamePageSections, its ctx as props", async () => {
  const section = { surface: "gamePageSection", id: "store", inst: 8 };
  const tree = valid(await invoke("render", { ...section, ctx: { appid: 570, name: "Dota 2", isShortcut: false, installed: true } }));
  assert.equal(tree.children[0].title, "Dota 2 (570)");
  await invoke("surface.closed", section);
  await assert.rejects(invoke("render", { surface: "gamePageSection", id: "notes", inst: 9, ctx: { appid: 570 } }), { code: "EINVAL" });
});

test("a store-page section draws the component of its id in definePlugin's storePageSections, its ctx as props", async () => {
  const section = { surface: "storePageSection", id: "badge", inst: 10 };
  const tree = valid(await invoke("render", { ...section, ctx: { appid: 620, name: "Portal 2", isShortcut: false, installed: false } }));
  assert.equal(tree.children[0].title, "Portal 2 (620)");
  await invoke("surface.closed", section);
  await assert.rejects(invoke("render", { surface: "storePageSection", id: "store", inst: 11, ctx: { appid: 620 } }), { code: "EINVAL" });
});

test("an error React does not catch fails the render with EPLUGIN, or drops the push and the host renders again", async () => {
  crash = true;
  await assert.rejects(invoke("render", { ...route, inst: 4, ctx: {} }), { code: "EPLUGIN", message: "boom" });
  crash = false;
  host.answers["ui.refresh"] = () => ({});
  const brk = find(lastPush(2), (n) => n.label === "Break");
  host.reset();
  await invoke("ui.event", { ...route, handler: brk.onClick });
  await turn();
  assert.equal(host.pushes.length, 0, "the push is dropped");
  assert.deepEqual(host.calls, [{ method: "ui.refresh", params: route }]);
  await assert.rejects(invoke("render", { ...route, ctx: {} }), { code: "EPLUGIN" });
});

test("a tree the runtime refuses fails that root like an error React does not catch; other roots and modals go on", async () => {
  const page = { ...route, inst: 5 };
  const tab = { ...qam, inst: 6 };
  const log = find(valid(await invoke("render", { ...page, ctx: {} })), (n) => n.label === "Log");
  const toggle = find(valid(await invoke("render", { ...tab, ctx: {} })), (n) => n.type === "toggle");
  await turn();
  host.reset();
  await invoke("ui.event", { ...page, handler: log.onClick });
  await turn();
  assert.deepEqual(host.calls, [{ method: "ui.refresh", params: page }], "the push is dropped and the host renders again");
  await assert.rejects(invoke("render", { ...page, ctx: {} }), { code: "EPLUGIN", message: /over 1 MiB/ });
  await invoke("ui.event", { ...tab, handler: toggle.onChange, value: true });
  assert.equal(find(lastPush(6), (n) => n.type === "toggle").value, true, "another root still renders");

  host.reset();
  decky.showModal(h(Log));
  await turn();
  const open: any = host.calls.find((c) => c.method === "ui.modal.open")!.params; // host.calls' type was narrowed above
  const id = decky.state.modal!.id;
  await invoke("ui.event", { surface: "modal", id, handler: find(valid(open.tree), (n) => n.label === "Log").onClick });
  await turn();
  assert.equal(decky.state.modal, undefined, "a modal whose tree is refused closes");
  assert.deepEqual(host.calls.at(-1), { method: "ui.modal.close", params: { modalId: id } });
});

test("B on a modal runs the Escape handler of its ModalRoot or ConfirmModal (onEscKeypress, else onCancel) before it unmounts", async () => {
  const ran: string[] = [];
  function Pin() {
    useEffect(() => () => void ran.push("unmounted"), []);
    return h(decky.ModalRoot, { onCancel: () => ran.push("cancel") }, h(decky.TextField, { label: "PIN" }));
  }
  for (const modal of [h(Pin), h(decky.ConfirmModal, { onEscKeypress: () => ran.push("escape"), onCancel: () => ran.push("cancel") })]) {
    decky.showModal(modal);
    await turn();
    await invoke("surface.closed", { surface: "modal", id: decky.state.modal!.id });
  }
  assert.deepEqual(ran, ["cancel", "unmounted", "escape"]);
  assert.equal(decky.state.modal, undefined);
});

test("backend.event reaches the listeners of addEventListener until removeEventListener", async () => {
  got.length = 0;
  const listener = (...args: unknown[]) => void got.push(["second", ...args]);
  decky.addEventListener("progress", listener);
  await invoke("backend.event", { event: "progress", args: [50, "copying"] });
  await invoke("backend.event", { event: "other", args: [] });
  decky.removeEventListener("progress", listener);
  await invoke("backend.event", { event: "progress", args: [100] });
  assert.deepEqual(got, [[50, "copying"], ["second", 50, "copying"], [100]]);
});

test("SteamClient's Register* methods: {unregister()} at once, steam.callback to the callback, an early one kept for its handle", async () => {
  host.reset();
  const SteamClient: any = decky.SteamClient;
  let next = 7;
  host.answers["steam.call"] = async (p) => {
    if (p.method === "Apps.RegisterForGameActionStart") return Promise.reject(Object.assign(new Error("not on the list"), { code: "EPERM" }));
    const handle = next++;
    // Steam calls some callbacks at once, so one can reach the plugin before the reply that gives its handle.
    if (handle === 8) await invoke("steam.callback", { method: p.method, handle, args: ["first"] });
    return { handle };
  };
  host.answers["steam.unregister"] = () => ({});
  const seen: unknown[] = [];
  const errors: unknown[] = [];
  const log = console.error;
  console.error = (e: unknown) => void errors.push(e);
  const a = SteamClient.GameSessions.RegisterForAppLifetimeNotifications((n: unknown) => void seen.push(["a", n]));
  const b = SteamClient.Downloads.RegisterForDownloadItems((...args: unknown[]) => void seen.push(["b", ...args]));
  const refused = SteamClient.Apps.RegisterForGameActionStart(() => seen.push("never"));
  assert.equal(typeof a.unregister, "function", "the handle object comes back at once, as Steam's does");
  await turn();
  console.error = log;
  assert.deepEqual(errors.map((e: any) => e.code), ["EPERM"], "a name off the list is refused, and the refusal logged");
  refused.unregister();
  assert.deepEqual(host.calls.slice(0, 3).map((c) => c.params), [
    { method: "GameSessions.RegisterForAppLifetimeNotifications", args: [] },
    { method: "Downloads.RegisterForDownloadItems", args: [] },
    { method: "Apps.RegisterForGameActionStart", args: [] },
  ], "the callback stays in the plugin");
  await invoke("steam.callback", { method: "GameSessions.RegisterForAppLifetimeNotifications", handle: 7, args: [{ unAppID: 570, bRunning: true }] });
  await invoke("steam.callback", { method: "Downloads.RegisterForDownloadItems", handle: 8, args: [true, []] });
  await invoke("steam.callback", { method: "Downloads.RegisterForDownloadItems", handle: 99, args: [] });
  assert.deepEqual(seen, [["b", "first"], ["a", { unAppID: 570, bRunning: true }], ["b", true, []]]);
  a.unregister();
  a.unregister();
  await invoke("steam.callback", { method: "GameSessions.RegisterForAppLifetimeNotifications", handle: 7, args: [{}] });
  assert.equal(seen.length, 3, "nothing after unregister");
  assert.deepEqual(host.calls.filter((c) => c.method === "steam.unregister").map((c) => c.params), [{ handle: 7 }], "unregistered once");
  b.unregister();
});

test("System.RegisterForOnSuspendRequest and OnResumeFromSuspend: the listed User.* entries, once a sleep or wake", async () => {
  host.reset();
  const SteamClient: any = decky.SteamClient;
  let next = 20;
  host.answers["steam.call"] = () => ({ handle: next++ });
  const seen: unknown[] = [];
  SteamClient.System.RegisterForOnSuspendRequest((...a: unknown[]) => void seen.push(["sleep", ...a]));
  SteamClient.System.RegisterForOnResumeFromSuspend((...a: unknown[]) => void seen.push(["wake", ...a]));
  await turn();
  assert.deepEqual(host.calls.map((c) => c.params), [
    { method: "User.RegisterForPrepareForSystemSuspendProgress", args: [] },
    { method: "User.RegisterForResumeSuspendedGamesProgress", args: [] },
  ]);
  const progress = (handle: number, state: number) => invoke("steam.callback", { method: "m", handle, args: [{ state }] });
  for (const s of [5, 2, 1]) await progress(20, s);
  for (const s of [5, 3, 4, 1]) await progress(21, s);
  await progress(20, 5);
  assert.deepEqual(seen, [["sleep"], ["wake"], ["sleep"]]);
});

test("a render with format elements draws an element tree, and so does its modal; layout reaches the instance and the modal", async () => {
  host.reset();
  const tab = { ...qam, inst: 11 };
  const tree = await invoke("render", { ...tab, ctx: {}, format: "elements" });
  assert.equal(tree.type, "elements");
  assert.equal(tree.children[0].tag, "PanelSection");
  const ask = find(tree, (n) => n.tag === "ButtonItem" && n.children?.[0]?.text === "Ask");
  host.answers["ui.modal.open"] = () => ({ modalId: "m:9" });
  await invoke("ui.event", { ...tab, handler: ask.props.onClick, value: { type: "click" } });
  await turn();
  const open = host.calls.find((c) => c.method === "ui.modal.open")!.params;
  assert.deepEqual({ ...open, tree: undefined }, { ...tab, tree: undefined }, "the format is not a param of ui.modal.open");
  assert.equal(open.tree.type, "elements");
  assert.equal(open.tree.children[0].tag, "ConfirmModal");
  const g = globalThis as any;
  await invoke("layout", { ...tab, view: { w: 1000, h: 700 }, boxes: {}, layer: null });
  assert.equal(g.innerWidth, 1000);
  await invoke("layout", { surface: "modal", id: "m:9", view: { w: 900, h: 600 }, boxes: {}, layer: null });
  assert.equal(g.innerWidth, 900);
  // A ref in the modal: its ui.ref names the modal, once shim-l3 reported its box.
  host.answers["ui.ref"] = () => ({});
  function Focused() {
    const box = useRef(null);
    useEffect(() => box.current.focus(), []);
    return h("div", { ref: box }, "focus me");
  }
  host.answers["ui.modal.open"] = () => ({ modalId: "m:10" });
  decky.showModal(h(Focused));
  await turn();
  const key = host.calls.filter((c) => c.method === "ui.modal.open").at(-1)!.params.tree.children[0].key;
  await invoke("layout", { surface: "modal", id: "m:10", view: { w: 900, h: 600 }, boxes: { [key]: [0, 0, 100, 20, 0, 0, 100, 20] }, layer: null });
  await turn();
  assert.deepEqual(host.calls.filter((c) => c.method === "ui.ref").map((c) => c.params), [{ surface: "modal", id: "m:10", key, op: "focus" }]);
  await invoke("surface.closed", { surface: "modal", id: "m:10" });
  await invoke("surface.closed", tab);
});

test("deactivate unmounts everything and calls onDismount; an unknown invoke is EINVAL", async () => {
  assert.deepEqual(await invoke("deactivate"), {});
  assert.equal(dismounted, 1);
  await assert.rejects(invoke("command", { id: "x", ctx: {} }), { code: "EINVAL" });
});
