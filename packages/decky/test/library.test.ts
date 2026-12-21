// SPDX-License-Identifier: MIT
// Steam's library as plugins read it (SPEC §5.6; this test runs in a process of its own: it replaces globals).
import assert from "node:assert/strict";
import { test } from "node:test";
import { host, turn } from "./helpers.js";
import "./library-answers.js";
import "../src/globals.js";
import { SteamClient } from "../src/index.js";
import { know, loadLibrary } from "../src/library.js";

const g = globalThis as any;
const atModuleScope = g.appStore.GetAppOverviewByAppID(570)?.display_name;

test("appStore has the host's library before the plugin's modules run, by app id and by game id", () => {
  assert.equal(atModuleScope, "Dota 2");
  const { BIsShortcut, BIsModOrShortcut, ...dota } = g.appStore.GetAppOverviewByGameID("570");
  assert.deepEqual(dota, { appid: 570, display_name: "Dota 2", app_type: 1, installed: true, local_per_client_data: { installed: true }, size_on_disk: "9", rt_last_time_played: 5, minutes_playtime_forever: 7 });
  assert.equal(BIsShortcut() || BIsModOrShortcut(), false);
  const shortcut = g.appStore.GetAppOverviewByGameID(`${(3000000000n << 32n) | 0x02000000n}`);
  assert.deepEqual([shortcut.display_name, shortcut.app_type, shortcut.BIsShortcut()], ["My Game", 1073741824, true]);
  assert.equal(g.appStore.allApps.length, 2);
  for (const id of [440, NaN, undefined]) assert.equal(g.appStore.GetAppOverviewByGameID(id), undefined);
});

test("read again at most once a minute: an overview stays the same object, an app that left is not installed", async (t) => {
  const dota = g.appStore.GetAppOverviewByAppID(570);
  host.answers["steam.apps.list"] = () => [{ appid: 440, name: "Team Fortress 2", installed: true }];
  host.reset();
  await loadLibrary();
  assert.deepEqual(host.calls, []);
  t.mock.method(Date, "now", () => 1e15);
  await loadLibrary();
  assert.equal(g.appStore.GetAppOverviewByAppID(440).display_name, "Team Fortress 2");
  assert.equal(g.appStore.GetAppOverviewByAppID(570), dota);
  assert.equal(dota.installed, false);
  assert.equal(g.appStore.GetAppOverviewByAppID(3000000000).installed, true, "a list without steam.shortcuts.read says nothing of non-Steam games");
  know({ appid: 570, name: "", installed: false });
  assert.equal(dota.display_name, "Dota 2", "a game page's empty name leaves the known one");
  know({ appid: 620, name: "", installed: false });
  assert.deepEqual([g.appStore.GetAppOverviewByAppID(620).installed, g.appStore.GetAppOverviewByAppID(620).display_name], [false, ""]);
});

test("steam.apps.library: every page, as Steam's overviews and its hidden collection; without it, the list alone", async (t) => {
  const game = { name: "Stardew Valley", installed: false, tags: [597, 3964], reviewPct: 98, deck: 3, vrOnly: false, shared: true, added: 1600000000, cover: "https://shared.steamstatic.com/c.jpg" };
  host.answers["steam.apps.library"] = ({ after }) =>
    after === undefined
      ? { games: [{ ...game, appid: 413150, hidden: false }], tagNames: { 597: "Casual" }, next: 413150 }
      : { games: [{ ...game, appid: 620, name: "Portal 2", tags: [], hidden: true, shared: false }], tagNames: { 3964: "Pixel Graphics" } };
  t.mock.method(Date, "now", () => 2e15);
  host.reset();
  await loadLibrary();
  assert.deepEqual(host.calls.map((c: any) => [c.method, c.params]), [["steam.apps.list", {}], ["steam.apps.library", {}], ["steam.apps.library", { after: 413150 }]]);
  const s = g.appStore.GetAppOverviewByAppID(413150);
  assert.deepEqual(
    [s.display_name, s.store_tag, s.review_percentage_with_bombs, s.steam_deck_compat_category, s.rt_purchased_time, s.BIsBorrowed(), s.local_per_client_data.installed],
    ["Stardew Valley", [597, 3964], 98, 3, 1600000000, true, false],
  );
  assert.deepEqual([g.appStore.GetLocalizationForStoreTag(597), g.appStore.GetLocalizationForStoreTag(3964), g.appStore.GetLocalizationForStoreTag(1)], ["Casual", "Pixel Graphics", undefined]);
  assert.equal(g.appStore.GetVerticalCapsuleURLForApp(s), "https://shared.steamstatic.com/c.jpg");
  assert.deepEqual(g.collectionStore.GetCollection("hidden").allApps.map((a: any) => a.appid), [620]);
  assert.deepEqual([g.collectionStore.BIsHidden(620), g.collectionStore.BIsHidden(413150), g.collectionStore.GetCollection("favorite")], [true, false, undefined]);
  assert.deepEqual([...g.collectionStore.GetCollection("hidden").apps], [620], "a set of app ids, as Steam's");
  host.answers["steam.apps.library"] = () => {
    throw Object.assign(new Error("off"), { code: "ENOTSUP" });
  };
  t.mock.method(Date, "now", () => 3e15);
  await loadLibrary();
  assert.equal(g.collectionStore.BIsHidden(620), true, "what Steam gave last stays when it cannot be asked");
  let asked = 0;
  host.answers["steam.apps.library"] = () => ({ games: [], tagNames: {}, next: ++asked > 1000 ? undefined : 5 });
  t.mock.method(Date, "now", () => 4e15);
  await loadLibrary();
  assert.equal(asked, 2, "a next page that is not after the last ends the read");
});

test("an app the library does not list: Steam's name is asked once, for the next look", async () => {
  host.answers["steam.apps.details"] = ({ appid }) => ({ appid, name: "Portal 2", installed: false, isShortcut: false });
  host.reset();
  assert.equal(g.appStore.GetAppOverviewByAppID(400), undefined);
  assert.equal(g.appStore.GetAppOverviewByAppID(400), undefined);
  await turn();
  assert.deepEqual([g.appStore.GetAppOverviewByAppID(400).display_name, g.appStore.GetAppOverviewByAppID(400).installed], ["Portal 2", false]);
  assert.deepEqual(host.calls.map((c: any) => [c.method, c.params]), [["steam.apps.details", { appid: 400 }]]);
});

test("SteamClient.Apps.RegisterForAppDetails: one callback from steam.apps.details, none once unregistered or for an unknown app", async () => {
  host.answers["steam.apps.details"] = ({ appid }) => {
    if (appid === 1) throw Object.assign(new Error("unknown"), { code: "ENOENT" });
    return { appid, name: "Dota 2", installed: true, isShortcut: false, compatTool: { name: "proton_9", perGame: true } };
  };
  const got: any[] = [];
  const { unregister } = SteamClient.Apps!.RegisterForAppDetails!(570, (d: any) => got.push(d));
  assert.deepEqual(got, [], "not before it returns");
  SteamClient.Apps!.RegisterForAppDetails!(570, () => assert.fail("unregistered")).unregister();
  SteamClient.Apps!.RegisterForAppDetails!(1, () => assert.fail("unknown"));
  await turn();
  unregister();
  assert.deepEqual(got, [{ unAppID: 570, strDisplayName: "Dota 2", iInstallFolder: 0, strCompatToolName: "proton_9" }]);
});
