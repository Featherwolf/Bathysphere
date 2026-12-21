// SPDX-License-Identifier: GPL-2.0-or-later
// The shim against a fake SteamClient and fake stores: start-up, hello, every L2 push, events,
// re-injection (hostd stops the old instance through its handler), the handler's shim-l3 port,
// and that no page event reaches either.
import assert from "node:assert/strict";
import { test } from "node:test";
import { INERT } from "../src/shim";
import { flush } from "./clock";
import { binding, makeRoot, nonce, rig, until, type Msg, type Rig } from "./harness";

const errCode = (p: Msg["p"]): string | undefined => (p.ok === false ? p.e?.code : undefined);

function hello(r: Rig): Msg {
  const h = r.msgs().find((m) => m.op === "hello");
  assert.ok(h, "hello sent");
  return h;
}

test("start: takes the binding off the global object and says hello first", () => {
  const r = rig();
  assert.notEqual(r.handler, INERT);
  assert.equal(r.binding in r.root, false, "binding deleted from the global object");
  const m = r.msgs();
  assert.equal(m[0]!.op, "hello");
  const h = hello(r);
  assert.equal(h.nonce, r.nonce);
  assert.equal(typeof h.id, "number");
  assert.deepEqual(Object.keys(h).sort(), ["id", "nonce", "op", "p"]);
  assert.deepEqual(Object.keys(h.p).sort(), ["bundler", "contract", "steamBuild"]);
  assert.equal(h.p.steamBuild, "11272995");
  assert.equal(h.p.bundler, "vite");
  const c = h.p.contract as { ok: boolean; missing: string[]; arity: { method: string; expected: number; actual: number }[] };
  assert.deepEqual(c.missing, []);
  // Apps.GetPlaytime is a JS function declaring 3 parameters where Valve's UI passes 1.
  assert.deepEqual(c.arity, [{ method: "Apps.GetPlaytime", expected: 1, actual: 3 }]);
  assert.equal(c.ok, false);
  for (const s of r.sent) assert.ok(Buffer.byteLength(s) <= 1024 * 1024);
});

test("hello: missing methods, the webpack-era CLSTAMP, and no CLSTAMP at all", () => {
  const r = rig({ missing: ["Apps.GetPlaytime", "UI.GetUIMode"], clstampDeclared: true, clstamp: "11229305" });
  const h = hello(r);
  assert.equal(h.p.steamBuild, "11229305");
  assert.equal(h.p.bundler, "webpack");
  const c = h.p.contract as { ok: boolean; missing: string[]; arity: unknown[] };
  assert.deepEqual(c.missing, ["Apps.GetPlaytime", "UI.GetUIMode"]);
  assert.deepEqual(c.arity, []);
  assert.equal(c.ok, false);
  const none = rig({ clstamp: null });
  assert.equal(hello(none).p.steamBuild, "");
  assert.equal(hello(none).p.bundler, "vite", "falls back to the contract build's bundler");
});

test("hello without SteamClient reports every contract method missing", () => {
  const root = makeRoot();
  const r = rig({ root });
  delete (root as Record<string, unknown>).SteamClient;
  const again = r.inject();
  assert.notEqual(again.handler, INERT);
  const h = r.msgs().filter((m) => m.op === "hello").pop()!;
  const c = h.p.contract as { ok: boolean; missing: string[] };
  assert.equal(c.ok, false);
  assert.ok(c.missing.length > 500, `${c.missing.length}`);
});

test("hello response is accepted only with its id and shape", () => {
  const r = rig();
  const id = hello(r).id!;
  r.handler.receive(JSON.stringify({ id: id + 1, ok: true, v: { hostVersion: "x", api: "1.1.0" } }));
  r.handler.receive(JSON.stringify({ id, ok: true, v: { hostVersion: "0.1.0", api: "1.1.0" }, extra: 1 }));
  r.handler.receive(JSON.stringify({ id, ok: true, v: { hostVersion: "0.1.0", api: "1.1.0" } }));
  // Reach into the instance through a known reply: nothing observable is sent for a response.
  assert.equal(r.msgs().filter((m) => m.op !== "hello" && m.op !== "shim.event").length, 0);
});

test("placeholders not replaced, or no binding: an inert handler, nothing touched", () => {
  const root = makeRoot();
  const r = rig({ root });
  const live = r.handler;
  for (const [b, n] of [
    ["__BATHYS_SHIM_BINDING__", "__BATHYS_SHIM_NONCE__"],
    ["b" + "0".repeat(31), nonce()],
    [binding(), "z".repeat(64)],
  ] as const) {
    const before = r.sent.length;
    const h = r.inject(b, n, { stop: false }).handler;
    assert.equal(h, INERT);
    assert.equal(r.sent.length, before, "no hello");
  }
  // The live shim still answers.
  assert.notEqual(live, INERT);
  const noBinding = rig({ noBinding: true });
  assert.equal(noBinding.handler, INERT);
  assert.equal(noBinding.sent.length, 0);
});

test("shim.call: allowlisted methods, sync and promise results, serialised under the rules", async () => {
  const r = rig();
  const os = await r.ask("shim.call", { id: 1, method: "System.GetOSType", args: [] });
  assert.deepEqual(os, { id: 1, ok: true, v: 1 });
  const ach = await r.ask("shim.call", { id: 2, method: "Apps.GetMyAchievementsForApp", args: [570] });
  assert.equal(ach.ok, true);
  assert.deepEqual(ach.v, { appid: 570, nAchieved: 3, nTotal: 10, rgAchievements: [{ strID: "A1", bAchieved: true }] }, "strToken left out");
  const info = await r.ask("shim.call", { id: 3, method: "System.GetSystemInfo" });
  assert.deepEqual(info.v, { sOSName: "SteamOS", sKernelVersion: "6.11", nSteamVersion: 1764000000 }, "sMachineName left out; args default []");
  assert.deepEqual(r.fake.callsOf("Apps.GetMyAchievementsForApp"), [[570]]);
});

test("shim.call: EPERM, ENOTSUP, EINVAL, EINTERNAL, ETIMEDOUT, EQUOTA", async () => {
  const r = rig({ missing: ["UI.GetUIMode"] });
  const cases: [Record<string, unknown>, string][] = [
    [{ method: "Apps.GetLaunchOptionsForApp", args: [570] }, "EPERM"],
    [{ method: "Apps.SetAppLaunchOptions", args: [570, "x"] }, "EPERM"],
    [{ method: "User.GetLoginUsers", args: [] }, "EPERM"],
    [{ method: "Apps.GetFriendAchievementsForApp", args: [570, "1"] }, "EPERM"],
    [{ method: "Nope.Method", args: [] }, "EPERM"],
    [{ method: "UI.GetUIMode", args: [] }, "ENOTSUP"],
    [{ method: "System.GetOSType", args: [1] }, "EINVAL"],
    [{ method: "System.GetOSType", args: "x" }, "EINVAL"],
    [{ method: "System.GetOSType", args: Array(17).fill(0) }, "EINVAL"],
    [{ method: 5, args: [] }, "EINVAL"],
    [{ method: "System.GetOSType", args: [], extra: 1 }, "EINVAL"],
    [{ method: "Apps.GetSoundtrackDetails", args: [13] }, "EINTERNAL"],
    [{ method: "Apps.GetSoundtrackDetails", args: [14] }, "EINTERNAL"],
  ];
  let id = 10;
  for (const [p, want] of cases) {
    const res = await r.ask("shim.call", { id: ++id, ...p });
    assert.equal(errCode(res), want, JSON.stringify(p));
    assert.equal(typeof res.e?.message, "string");
  }
  // A promise Steam never settles: ETIMEDOUT after 5 s.
  const before = r.sent.length;
  r.push("shim.call", { id: 50, method: "Apps.GetSoundtrackDetails", args: [999] });
  await flush();
  assert.equal(r.sent.length, before, "still waiting");
  r.clock.advance(5000);
  await until(() => r.sent.length > before);
  assert.equal(errCode(r.msgs().pop()!.p), "ETIMEDOUT");
  // A result over 256 KiB.
  r.fake.hugeLanguage = true;
  assert.equal(errCode(await r.ask("shim.call", { id: 51, method: "Settings.GetCurrentLanguage", args: [] })), "EQUOTA");
  // A push without a usable id gets no answer at all.
  const n = r.sent.length;
  r.push("shim.call", { method: "System.GetOSType", args: [] });
  r.push("shim.call", { id: -1, method: "System.GetOSType", args: [] });
  await flush();
  assert.equal(r.sent.length, n);
});

test("shim.call of a write: only a listed write, with the arguments its rules allow", async () => {
  const r = rig();
  assert.deepEqual(await r.ask("shim.call", { id: 1, method: "Apps.SetAppResolutionOverride", args: [570, "1280x800"] }), { id: 1, ok: true, v: null });
  assert.deepEqual(r.fake.callsOf("Apps.SetAppResolutionOverride"), [[570, "1280x800"]]);
  assert.equal(errCode(await r.ask("shim.call", { id: 2, method: "Apps.SetAppResolutionOverride", args: [570, "1280x800; rm"] })), "EINVAL");
  assert.equal(errCode(await r.ask("shim.call", { id: 3, method: "Apps.SetAppResolutionOverride", args: ["570", "Native"] })), "EINVAL");
  assert.equal(errCode(await r.ask("shim.call", { id: 4, method: "Apps.SetAppHidden", args: [570, true] })), "EPERM", "not listed");
  assert.equal(errCode(await r.ask("shim.call", { id: 5, method: "Downloads.RegisterForDownloadItems", args: [] })), "EPERM", "a registration is shim.register's");
  assert.equal(r.fake.callsOf("Apps.SetAppResolutionOverride").length, 1);
});

test("shim.register: one Steam registration per method and args, shared with the shim's own; callbacks to every handle; unregistered with the last", async () => {
  const r = rig();
  const callbacks = () => r.msgs().filter((m) => m.op === "shim.callback").map((m) => m.p);
  const lifetime = "GameSessions.RegisterForAppLifetimeNotifications";
  assert.equal(r.fake.lifetime.size, 1, "the shim's own");
  assert.deepEqual(await r.ask("shim.register", { id: 1, handle: 7, method: lifetime, args: [] }), { id: 1, ok: true, v: {} });
  assert.deepEqual(await r.ask("shim.register", { id: 2, handle: 8, method: lifetime, args: [] }), { id: 2, ok: true, v: {} });
  assert.deepEqual(await r.ask("shim.register", { id: 3, handle: 7, method: lifetime, args: [] }), { id: 3, ok: true, v: {} }, "again: no error");
  assert.equal(r.fake.lifetime.size, 1, "still one Steam registration");
  r.fake.notifyLifetime(570, 1, true);
  await until(() => callbacks().length === 1);
  assert.deepEqual(callbacks(), [{ handles: [7, 8], args: [{ unAppID: 570, nInstanceID: 1, bRunning: true }] }]);
  assert.ok(r.events("app.started").length === 1, "the shim's own listener too");
  // A callback inside the registering call reaches the new handle; never-list keys are left out.
  assert.deepEqual(await r.ask("shim.register", { id: 4, handle: 9, method: "Downloads.RegisterForDownloadItems", args: [] }), { id: 4, ok: true, v: {} });
  await until(() => callbacks().length === 2);
  assert.deepEqual(callbacks()[1], { handles: [9], args: [true, [{ appid: 570 }]] });
  for (const [p, want] of [
    [{ id: 5, handle: 10, method: "Apps.RegisterForAppDetails", args: [570] }, "EPERM"],
    [{ id: 6, handle: 10, method: "Downloads.RegisterForDownloadItems", args: [1] }, "EINVAL"],
    [{ id: 7, handle: 10, method: "Apps.SetAppResolutionOverride", args: [570, "Native"] }, "EPERM"],
    [{ id: 8, method: lifetime, args: [] }, "EINVAL"],
  ] as const) {
    assert.equal(errCode(await r.ask("shim.register", p)), want, JSON.stringify(p));
  }
  // At most 10 a second of one registration go to plugins; the rest wait, in order, at most 32 (the oldest dropped).
  const apps = (from: number) => callbacks().slice(from).map((c) => (c.args as { unAppID: number }[])[0]!.unAppID);
  for (let i = 0; i < 12; i++) r.fake.notifyLifetime(600 + i, 1, true);
  await until(() => callbacks().length === 11);
  await flush();
  assert.equal(callbacks().length, 11, "with the first, 10 within the second");
  r.clock.advance(1000);
  await until(() => callbacks().length === 14);
  assert.deepEqual(apps(11), [609, 610, 611]);
  r.clock.advance(1000);
  for (let i = 0; i < 50; i++) r.fake.notifyLifetime(1000 + i, 1, true);
  await until(() => callbacks().length === 24);
  r.clock.advance(4000);
  await until(() => callbacks().length === 56);
  assert.deepEqual(apps(24).slice(0, 2), [1018, 1019], "1010 to 1017 dropped");
  assert.equal(apps(24).at(-1), 1049);
  // The shim's registration stays until its own listener leaves too; the download one ends with its handle.
  for (const [id, handle] of [[11, 7], [12, 8], [13, 9], [14, 99]] as const) {
    assert.deepEqual(await r.ask("shim.unregister", { id, handle }), { id, ok: true, v: {} });
  }
  assert.deepEqual([r.fake.lifetime.size, r.fake.downloadCbs.size], [1, 0]);
  r.fake.notifyLifetime(800, 1, true);
  await flush();
  assert.equal(callbacks().length, 56, "no handle left");
  r.handler.stop();
  assert.equal(r.fake.activeRegistrations(), 0);
});

test("shim.store: allowlisted own members, MobX accessors, the never-list and path rules", async () => {
  const r = rig();
  r.fake.running = [570, 3000000001];
  const ok = await r.ask("shim.store", { id: 1, store: "SteamUIStore", path: "m_runningAppIDs" });
  assert.deepEqual(ok, { id: 1, ok: true, v: [570, 3000000001] });
  assert.deepEqual((await r.ask("shim.store", { id: 2, store: "SteamUIStore", path: "m_mainInstanceUIMode" })).v, 4);
  // Extending an allowlisted path: index into the array.
  assert.deepEqual((await r.ask("shim.store", { id: 3, store: "SteamUIStore", path: "m_runningAppIDs.length" })).v, 2);
  const cases: [Record<string, unknown>, string][] = [
    [{ store: "SteamUIStore", path: "MainRunningAppID" }, "EPERM"],
    [{ store: "SteamUIStore", path: "m_strPassword" }, "EPERM"],
    [{ store: "SteamUIStore", path: "m_runningAppIDs.strToken" }, "EPERM"],
    [{ store: "SteamUIStore", path: "m_plain" }, "EPERM"],
    [{ store: "securitystore", path: "m_strSecret" }, "EPERM"],
    [{ store: "appStore", path: "m_mapApps" }, "EPERM"],
    [{ store: "SteamUIStore", path: "m_runningAppIDs.__proto__" }, "EINVAL"],
    [{ store: "SteamUIStore", path: "constructor" }, "EINVAL"],
    [{ store: "SteamUIStore", path: "a..b" }, "EINVAL"],
    [{ store: "SteamUIStore", path: "a.b.c.d.e.f.g.h.i" }, "EINVAL"],
    [{ store: "NotificationStore", path: "x" }, "EINVAL"],
    [{ store: "SteamUIStore" }, "EINVAL"],
  ];
  let id = 10;
  for (const [p, want] of cases) assert.equal(errCode(await r.ask("shim.store", { id: ++id, ...p })), want, JSON.stringify(p));
  delete (r.root as Record<string, unknown>).SteamUIStore;
  assert.equal(errCode(await r.ask("shim.store", { id: 40, store: "SteamUIStore", path: "m_runningAppIDs" })), "ENOTSUP");
});

test("shim.internal launchOptions.get: first details callback, unregistered; 2 s timeout", async () => {
  const r = rig();
  r.push("shim.internal", { id: 1, op: "launchOptions.get", appid: 570 });
  await flush();
  assert.equal(r.fake.activeRegistrations(), 4, "lifetime + suspend + resume + one details registration");
  r.clock.advance(10);
  await until(() => r.msgs().some((m) => m.p.id === 1));
  assert.deepEqual(r.msgs().find((m) => m.op === "shim.result" && m.p.id === 1)!.p, { id: 1, ok: true, v: { text: "-novid %command%" } });
  assert.equal(r.fake.activeRegistrations(), 3, "details unregistered after the first callback");
  // The callback firing inside the register call.
  r.fake.detailsMode = "sync";
  assert.deepEqual((await r.ask("shim.internal", { id: 2, op: "launchOptions.get", appid: 570 })).v, { text: "-novid %command%" });
  assert.equal(r.fake.activeRegistrations(), 3);
  r.fake.detailsMode = "noField";
  assert.equal(errCode(await r.ask("shim.internal", { id: 3, op: "launchOptions.get", appid: 570 })), "EINTERNAL");
  // No callback at all.
  r.fake.detailsMode = "never";
  r.push("shim.internal", { id: 4, op: "launchOptions.get", appid: 620 });
  await flush();
  r.clock.advance(1999);
  await flush();
  assert.ok(!r.msgs().some((m) => m.op === "shim.result" && m.p.id === 4));
  r.clock.advance(1);
  await until(() => r.msgs().some((m) => m.op === "shim.result" && m.p.id === 4));
  assert.equal(errCode(r.msgs().find((m) => m.op === "shim.result" && m.p.id === 4)!.p), "ETIMEDOUT");
  assert.equal(r.fake.activeRegistrations(), 3, "unregistered after 2 s");
  for (const p of [{ op: "launchOptions.get" }, { op: "launchOptions.get", appid: 0 }, { op: "launchOptions.get", appid: 570, text: "x" }]) {
    assert.equal(errCode(await r.ask("shim.internal", { id: 9, ...p })), "EINVAL", JSON.stringify(p));
  }
});

test("shim.internal launchOptions.set: a write, made only on request", async () => {
  const r = rig();
  assert.deepEqual(r.fake.callsOf("Apps.SetAppLaunchOptions"), [], "nothing written at start");
  const res = await r.ask("shim.internal", { id: 1, op: "launchOptions.set", appid: 570, text: "DXVK_ASYNC=1 %command% -novid" });
  assert.deepEqual(res, { id: 1, ok: true, v: {} });
  assert.deepEqual(r.fake.callsOf("Apps.SetAppLaunchOptions"), [[570, "DXVK_ASYNC=1 %command% -novid"]]);
  assert.equal(r.fake.launchOptions.get(570), "DXVK_ASYNC=1 %command% -novid");
  assert.equal(errCode(await r.ask("shim.internal", { id: 2, op: "launchOptions.set", appid: 570, text: "x".repeat(4097) })), "EINVAL");
  assert.equal(errCode(await r.ask("shim.internal", { id: 3, op: "launchOptions.set", appid: 570 })), "EINVAL");
  assert.equal(errCode(await r.ask("shim.internal", { id: 4, op: "launchOptions.delete", appid: 570 })), "EINVAL");
  assert.equal(r.fake.callsOf("Apps.SetAppLaunchOptions").length, 1);
});

test("shim.internal app.artworkChanged: writes the app's logo position as it is, so Steam looks at its images", async () => {
  const r = rig();
  assert.deepEqual((await r.ask("shim.internal", { id: 1, op: "app.artworkChanged", appid: 570 })).v, {});
  assert.deepEqual((await r.ask("shim.internal", { id: 2, op: "app.artworkChanged", appid: 620, text: '{"nVersion":1}' })).v, {});
  assert.deepEqual(r.fake.callsOf("Apps.ClearCustomLogoPositionForApp"), [[570]]);
  assert.deepEqual(r.fake.callsOf("Apps.SetCustomLogoPositionForApp"), [[620, '{"nVersion":1}']]);
  assert.equal(errCode(await r.ask("shim.internal", { id: 3, op: "app.artworkChanged", appid: 570, text: 1 })), "EINVAL");
  assert.equal(errCode(await r.ask("shim.internal", { id: 4, op: "app.artworkChanged" })), "EINVAL");
});

test("shim.internal app.name: Steam's name of an app, installed or not", async () => {
  const r = rig();
  const name = async (appid: number) => (await r.ask("shim.internal", { id: 1, op: "app.name", appid })).v;
  assert.deepEqual(await name(620), { name: "Portal 2" }, "not installed in the fake");
  assert.deepEqual(await name(3000000001), { name: "Emulator \ufffd shortcut" });
  assert.deepEqual(await name(999), { name: "" });
  for (const p of [{}, { appid: 0 }, { appid: 620, text: "x" }]) assert.equal(errCode(await r.ask("shim.internal", { id: 2, op: "app.name", ...p })), "EINVAL", JSON.stringify(p));
});

test("shim.internal library.read: the games from an app id on, 500 a page, with their tags' names and covers", async () => {
  const r = rig();
  const a = (id: number) => r.fake.apps.get(id) as unknown as Record<string, unknown>;
  Object.assign(a(413150), {
    store_tag: [597, 3964, -1, 1.5], review_score_with_bombs: 8, review_percentage_with_bombs: 97.6, steam_deck_compat_category: 3, rt_purchased_time: 1600000000,
    BIsBorrowed: () => true,
  });
  Object.assign(a(620), { display_name: "Portal\u0007 \u202e2", steam_deck_compat_category: 9, vr_only: true, review_score_with_bombs: 8, review_percentage_with_bombs: 140 });
  Object.assign(a(570), { review_score_with_bombs: 0, review_percentage_with_bombs: 0 });
  Object.assign(r.fake.stores.appStore as object, {
    GetLocalizationForStoreTag: (t: number) => ({ 597: "Casual", 3964: "Pixel Graphics" })[t],
    GetVerticalCapsuleURLForApp: (o: { appid: number }) =>
      o.appid === 413150 ? ["https://shared.steamstatic.com/store_item_assets/steam/apps/413150/library_600x900.jpg"] : o.appid === 570 ? "https://cdn.steamstatic.com/a\u0001.jpg" : "https://evil.example/x.jpg",
  });
  (r.root as Record<string, unknown>).collectionStore = { GetCollection: (id: string) => (id === "hidden" ? { allApps: [{ appid: 570 }] } : undefined) };
  const read = async (appid: number) => (await r.ask("shim.internal", { id: 1, op: "library.read", appid })).v as { games: Record<string, unknown>[]; tagNames: object; next?: number };
  const all = await read(1);
  assert.deepEqual(all.games.map((g) => g.appid), [570, 620, 413150], "games only, by app id: no shortcut");
  assert.deepEqual(all.games[2], {
    appid: 413150, name: "Stardew Valley", installed: true, tags: [597, 3964], reviewPct: 98, deck: 3, vrOnly: false, shared: true, hidden: false,
    added: 1600000000, playtimeMinutes: 90, cover: "https://shared.steamstatic.com/store_item_assets/steam/apps/413150/library_600x900.jpg",
  });
  assert.deepEqual(all.games[1], { appid: 620, name: "Portal 2", installed: false, tags: [], deck: 0, vrOnly: true, shared: false, hidden: false, playtimeMinutes: 90 }, "out-of-range values left out");
  assert.equal(all.games[0]!.hidden, true);
  assert.deepEqual([all.games[0]!.reviewPct, all.games[0]!.cover], [undefined, undefined], "no score: no percentage; a cover hostd would refuse is left out");
  assert.deepEqual(all.tagNames, { 597: "Casual", 3964: "Pixel Graphics" });
  assert.equal(all.next, undefined);
  assert.deepEqual((await read(621)).games.map((g) => g.appid), [413150]);
  for (let id = 1; id <= 600; id++) r.fake.apps.set(1_000_000 + id, { appid: 1_000_000 + id, display_name: `G${id}`, app_type: 1 });
  const first = await read(1);
  assert.equal(first.games.length, 500);
  assert.equal(first.next, first.games[499]!.appid);
  assert.equal((await read(first.next! + 1)).games.length, 103);
  for (const p of [{}, { appid: 0 }, { appid: 1, text: "x" }]) assert.equal(errCode(await r.ask("shim.internal", { id: 2, op: "library.read", ...p })), "EINVAL", JSON.stringify(p));
  r.fake.apps.clear();
  assert.equal(errCode(await r.ask("shim.internal", { id: 3, op: "library.read", appid: 1 })), "ENOTSUP", "before Steam has the library");
});

test("shim.internal has only the launch-option ops and app.name: the old extension reads are refused and read nothing", async () => {
  const r = rig();
  r.fake.notifyLifetime(570, 1, true);
  for (const [i, p] of [
    { op: "apps.current" },
    { op: "apps.list" },
    { op: "apps.list", installedOnly: true },
    { op: "apps.details", appid: 413150 },
    { op: "user.current" },
  ].entries()) {
    const res = await r.ask("shim.internal", { id: 1 + i, ...p });
    assert.equal(errCode(res), "EINVAL", JSON.stringify(p));
    assert.equal(res.v, undefined);
  }
});

test("app.started / app.stopped: once per app, instances counted, shortcuts via the store", async () => {
  const r = rig();
  r.fake.notifyLifetime(570, 1, true);
  r.fake.notifyLifetime(570, 2, true);
  r.fake.notifyLifetime(570, 1, false);
  assert.deepEqual(r.events().map((m) => [m.p.name, m.p.payload]), [["app.started", { appid: 570 }]]);
  r.fake.notifyLifetime(570, 2, false);
  r.fake.notifyLifetime(570, 2, false);
  assert.deepEqual(r.events().map((m) => [m.p.name, m.p.payload]), [
    ["app.started", { appid: 570 }],
    ["app.stopped", { appid: 570 }],
  ]);
  // A shortcut: unAppID 0; the store says which app it is.
  r.fake.shortcut(3000000001, true);
  assert.equal(r.events().length, 2, "waits for the store");
  r.clock.advance(250);
  assert.deepEqual(r.events().pop()!.p, { name: "app.started", payload: { appid: 3000000001 } });
  r.fake.shortcut(3000000001, false);
  r.clock.advance(2000);
  assert.deepEqual(r.events().pop()!.p, { name: "app.stopped", payload: { appid: 3000000001 } });
  assert.equal(r.events().length, 4, "the 2 s reconcile reports nothing twice");
  // Malformed notifications are ignored.
  for (const cb of r.fake.lifetime) {
    cb(null);
    cb({ unAppID: "570", bRunning: "yes" });
    cb({ unAppID: 4294967296, bRunning: true });
  }
  r.clock.advance(3000);
  assert.equal(r.events().length, 4);
});

test("apps already running at injection are reported", () => {
  const root = makeRoot();
  const first = rig({ root });
  first.fake.running = [413150, 570];
  const second = first.inject();
  assert.notEqual(second.handler, INERT);
  const started = first.msgs().filter((m) => m.nonce === second.nonce && m.op === "shim.event").map((m) => m.p.payload);
  assert.deepEqual(started, [{ appid: 413150 }, { appid: 570 }]);
});

test("gamePage.opened from the main window's route and from SharedJSContext's own route", () => {
  const r = rig();
  const route = (p: string) => {
    r.fake.mainWindow.location.pathname = p;
    r.fake.mainWindow.navigation.dispatchEvent(new Event("currententrychange"));
  };
  route("/routes/library/app/570");
  route("/routes/library/app/570/achievements");
  route("/routes/library/home");
  route("/routes/library/app/570");
  route("/routes/library/app/620");
  assert.deepEqual(r.events("gamePage.opened").map((m) => m.p.payload), [{ appid: 570 }, { appid: 570 }, { appid: 620 }]);
  // gamePage.closed: once per page left, before the next page's gamePage.opened
  const pages = () => r.events().filter((m) => String(m.p.name).startsWith("gamePage.")).map((m) => [m.p.name, m.p.payload]);
  assert.deepEqual(pages(), [
    ["gamePage.opened", { appid: 570 }],
    ["gamePage.closed", { appid: 570 }],
    ["gamePage.opened", { appid: 570 }],
    ["gamePage.closed", { appid: 570 }],
    ["gamePage.opened", { appid: 620 }],
  ]);
  // The popup called "SP Overlay: 570" (a game-page-looking location) is not the main window.
  route("/about:blank");
  assert.deepEqual(r.events("gamePage.closed").pop()!.p.payload, { appid: 620 }, "the route left 620");
  (r.root.location as { pathname: string }).pathname = "/routes/library/app/413150";
  assert.equal(r.events("gamePage.opened").length, 3, "no event before the poll or a navigation event");
  r.clock.advance(250);
  assert.deepEqual(r.events("gamePage.opened").pop()!.p.payload, { appid: 413150 });
  assert.equal(r.events("gamePage.closed").length, 3);
  (r.root.location as { pathname: string }).pathname = "/routes/library/app/0";
  (r.root.navigation as EventTarget).dispatchEvent(new Event("currententrychange"));
  (r.root.location as { pathname: string }).pathname = "/routes/library/app/99999999999";
  r.clock.advance(250);
  assert.equal(r.events("gamePage.opened").length, 4, "appid 0 and out-of-range appids are not game pages");
});

test("steam.suspend / steam.resume: one event per transition", () => {
  const r = rig();
  r.fake.suspend();
  r.fake.suspend();
  r.fake.resume();
  r.fake.resume();
  r.fake.suspend();
  assert.deepEqual(r.events().map((m) => [m.p.name, m.p.payload]), [
    ["steam.suspend", {}],
    ["steam.resume", {}],
    ["steam.suspend", {}],
  ]);
});

test("re-injection: the old instance stops completely, the new one takes over", async () => {
  const r = rig();
  const regs = r.fake.activeRegistrations();
  assert.equal(regs, 3);
  r.push("shim.internal", { id: 7, op: "launchOptions.get", appid: 570 });
  await flush();
  assert.equal(r.fake.activeRegistrations(), 4);
  const next = r.inject();
  assert.notEqual(next.handler, r.handler);
  assert.equal(r.fake.activeRegistrations(), 3, "old registrations (and its pending details read) are gone, the new ones are in");
  const timersBefore = r.clock.pending();
  // The old handler answers nothing; the new one does.
  const n = r.sent.length;
  r.handler.receive(JSON.stringify({ ev: "shim.call", p: { id: 1, method: "System.GetOSType", args: [] } }));
  await flush();
  assert.equal(r.sent.length, n);
  next.handler.receive(JSON.stringify({ ev: "shim.call", p: { id: 2, method: "System.GetOSType", args: [] } }));
  await until(() => r.sent.length > n);
  const res = r.msgs().pop()!;
  assert.equal(res.nonce, next.nonce);
  assert.deepEqual(res.p, { id: 2, ok: true, v: 1 });
  // Events come from the new instance only.
  r.fake.notifyLifetime(620, 1, true);
  r.fake.mainWindow.location.pathname = "/routes/library/app/620";
  r.clock.advance(250);
  const evs = r.msgs().slice(n).filter((m) => m.op === "shim.event");
  assert.deepEqual(evs.map((m) => [m.nonce === next.nonce, m.p.name]), [
    [true, "app.started"],
    [true, "gamePage.opened"],
  ]);
  assert.ok(timersBefore >= 1);
});

test("the same injection evaluated twice is inert and the live instance keeps running", () => {
  const r = rig();
  const hellos = r.msgs().filter((m) => m.op === "hello").length;
  const again = r.inject(r.binding, r.nonce, { addBinding: false });
  assert.equal(again.handler, INERT, "the live handler is never handed out");
  assert.equal(r.msgs().filter((m) => m.op === "hello").length, hellos, "no second hello");
  assert.equal(r.fake.activeRegistrations(), 3, "nothing registered twice, nothing stopped");
  assert.equal(r.handler.l3State(), "none");
  // hostd stopping the instance and adding the same binding again: a new instance takes over.
  const third = r.inject(r.binding, r.nonce);
  assert.notEqual(third.handler, r.handler);
  assert.equal(r.handler.l3State(), "stopped");
  assert.equal(r.msgs().filter((m) => m.op === "hello").length, hellos + 1);
  assert.equal(r.fake.activeRegistrations(), 3, "still one live instance");
  // Page code taking the next binding before the evaluation: the evaluation is inert.
  third.handler.stop();
  r.root["b" + "e".repeat(32)] = () => {};
  const taken = "b" + "e".repeat(32);
  delete r.root[taken];
  assert.equal(r.inject(taken, nonce("f"), { addBinding: false }).handler, INERT);
  assert.equal(r.fake.activeRegistrations(), 0);
  // stop() on a stopped or inert handler is harmless.
  third.handler.stop();
  INERT.stop();
  assert.equal(INERT.l3port(), null);
  assert.equal(INERT.l3State(), "stopped");
});

test("neither shim listens on window: page events stop nothing and hand nothing out", () => {
  const root = makeRoot();
  const listening: string[] = [];
  const add = root.addEventListener.bind(root);
  root.addEventListener = (type: string, ...rest: unknown[]) => {
    listening.push(type);
    return (add as (...a: unknown[]) => void)(type, ...rest);
  };
  const r = rig({ root });
  assert.deepEqual(listening, ["popstate"], "only the route watch's navigation observation");
  const handed: unknown[] = [];
  const grab = (h: unknown): void => void handed.push(h);
  for (const detail of [
    null,
    { v: 1, kind: "replace", fresh: true },
    { v: 1, kind: "replace", fresh: false, tag: "00000000", existing: grab },
    { v: 1, kind: "attach", tag: "00000000", accept: grab },
    { v: 1, kind: "attach", nonce: r.nonce, accept: grab },
  ]) {
    r.root.dispatchEvent(new CustomEvent("bathysphere-shim", { detail }));
  }
  assert.deepEqual(handed, [], "no handler or port handed to the event's sender");
  assert.equal(r.fake.activeRegistrations(), 3, "and it keeps running");
  assert.equal(r.handler.l3State(), "none");
  // A second injection says nothing on window either.
  const seen: string[] = [];
  root.addEventListener("bathysphere-shim", (ev) => seen.push(JSON.stringify((ev as CustomEvent).detail)));
  r.inject();
  assert.deepEqual(seen, []);
});

test("shim-l3 port: once per injection from the handler, L3 ops out, L3 pushes and responses in, closed on stop", async () => {
  const r = rig();
  interface Port {
    send(op: string, p: unknown): boolean;
    request(op: string, p: unknown): Promise<unknown>;
    onMessage(fn: (m: unknown) => void): void;
    onClose(fn: () => void): void;
    isClosed(): boolean;
  }
  assert.equal(r.handler.l3State(), "none");
  const port = r.handler.l3port() as Port | null;
  assert.ok(port, "port handed over");
  assert.equal(r.handler.l3State(), "attached");
  assert.equal(r.handler.l3port(), null, "only once per injection");
  assert.equal(r.handler.l3port(), null);
  const got: unknown[] = [];
  port.onMessage((m: unknown) => got.push(m));
  assert.equal(port.send("l3.health", { point: "resolver", ok: true }), true);
  assert.equal(port.send("hello", {}), false, "only L3 ops");
  assert.equal(port.send("shim.event", { name: "app.started", payload: { appid: 1 } }), false);
  assert.equal(port.send("l3.health", "x"), false);
  const health = r.msgs().pop()!;
  assert.deepEqual(health, { nonce: r.nonce, op: "l3.health", p: { point: "resolver", ok: true } });
  // what the user typed is well-formed on the wire: a lone surrogate goes as U+FFFD (hostd refuses one), a pair stays
  const typed = { plugin: "io.github.a.b", surface: "quickAccessTab", id: "q", inst: 1, handler: "h:1", value: { type: "input", key: "\udc00", target: { value: "a\ud800b😀" } } };
  void port.request("ui.event", typed).catch(() => undefined);
  assert.deepEqual(r.msgs().pop()!.p, { ...typed, value: { type: "input", key: "\ufffd", target: { value: "a\ufffdb😀" } } });
  const pending = port.request("plugin.instructions", { plugin: "io.github.a.b" });
  const req = r.msgs().pop()!;
  assert.equal(req.op, "plugin.instructions");
  assert.equal(typeof req.id, "number");
  r.handler.receive(JSON.stringify({ id: req.id, ok: true, v: [] }));
  assert.deepEqual(await pending, []);
  const failing = port.request("media.get", { plugin: "io.github.a.b", url: "asset:assets/x.png" });
  const req2 = r.msgs().pop()!;
  r.handler.receive(JSON.stringify({ id: req2.id, ok: false, e: { code: "EPERM", message: "no" } }));
  await assert.rejects(failing, (e: unknown) => (e as { code: string }).code === "EPERM");
  r.push("l3.mounts", { points: [] });
  r.push("surface.tree", { plugin: "io.github.a.b", surface: "quickAccessTab", id: "q", inst: 1, tree: { type: "panel" } });
  assert.deepEqual(got, [{ ev: "l3.mounts", p: { points: [] } }, { ev: "surface.tree", p: { plugin: "io.github.a.b", surface: "quickAccessTab", id: "q", inst: 1, tree: { type: "panel" } } }]);
  // L2 pushes never reach the port.
  await r.ask("shim.call", { id: 99, method: "System.GetOSType", args: [] });
  assert.equal(got.length, 2);
  // §7.1: trees, modals and (Phase D) stylesheets up to 4 MiB reach shim-l3, any other push up to 1 MiB.
  const big = "a".repeat(2 * 1024 * 1024);
  r.push("styles", { plugin: "io.github.a.b", sheets: [big] });
  r.push("ref", { plugin: "io.github.a.b", surface: "quickAccessTab", id: "q", inst: 1, key: big, op: "focus" });
  r.push("styles", { plugin: "io.github.a.b", sheets: [big, big] });
  assert.deepEqual(got.slice(2).map((m) => (m as { ev: string }).ev), ["styles"]);
  got.length = 2;
  let closed = false;
  port.onClose(() => (closed = true));
  const open = port.request("surface.open", { plugin: "io.github.a.b", surface: "quickAccessTab", id: "q", ctx: {} });
  // hostd re-injecting stops this instance through its handler: the port closes.
  const next = r.inject();
  assert.equal(closed, true);
  assert.equal(port.isClosed(), true);
  assert.equal(r.handler.l3State(), "stopped");
  assert.equal(r.handler.l3port(), null, "a stopped shim hands out nothing");
  await assert.rejects(open, (e: unknown) => (e as { code: string }).code === "EINTERNAL");
  assert.equal(port.send("l3.health", { point: "resolver", ok: true }), false);
  // The new injection has its own port.
  assert.equal(next.handler.l3State(), "none");
  assert.ok(next.handler.l3port());
});

test("malformed host messages are dropped", async () => {
  const r = rig();
  const n = r.sent.length;
  for (const m of [
    "not json",
    "[]",
    "null",
    JSON.stringify({ ev: "shim.call" }),
    JSON.stringify({ ev: "shim.call", p: [] }),
    JSON.stringify({ ev: "shim.call", p: { id: 1, method: "System.GetOSType", args: [] }, x: 1 }),
    JSON.stringify({ id: 1, ok: true }),
    JSON.stringify({ id: 1, ok: false, v: 1 }),
    "x".repeat(9 * 1024 * 1024),
  ]) {
    r.handler.receive(m);
  }
  r.handler.receive({ ev: "shim.call", p: { id: 1, method: "System.GetOSType", args: [] } });
  r.handler.receive(undefined);
  await flush();
  assert.equal(r.sent.length, n);
  // An L2 push over 1 MiB answers EINVAL.
  const res = await r.ask("shim.call", { id: 5, method: "System.GetOSType", args: ["x".repeat(1024 * 1024)] });
  assert.equal(errCode(res), "EINVAL");
});

test("a Steam callback that throws inside the shim never escapes", () => {
  const r = rig();
  // A notification whose getters throw.
  const evil = {};
  Object.defineProperty(evil, "bRunning", { get: () => { throw new Error("boom"); } });
  for (const cb of r.fake.lifetime) assert.doesNotThrow(() => cb(evil));
  for (const cb of r.fake.suspendCbs) assert.doesNotThrow(() => cb());
});
