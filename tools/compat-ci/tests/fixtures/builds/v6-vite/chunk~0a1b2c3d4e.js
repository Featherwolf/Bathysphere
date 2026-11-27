// SPDX-License-Identifier: GPL-2.0-or-later
// Synthetic test fixture: a Vite build of the same UI. Class names are used directly
// (no `Key: "hash"` class maps), strings use backticks.
import { t as e } from "./rolldown-runtime.js";
const __vitePreload = (f) => f();
const cTop = `_x8Kd2mQ9pLw-`;
function a(e) {
  SteamClient.Apps.RunGame(e, ``, -1, 100);
}
function s(e) {
  return SteamClient.Downloads.QueueAppUpdate(e, window.remoteClientId);
}
function l(r) {
  SteamClient.Apps?.ScanForInstalledNonSteamApps().then(r);
}
function c(e, t, n) {
  SteamClient.Input.TriggerHapticPulse(e, t, n);
}
function d(e, t) {
  (SteamClient.Apps.ContinueGameAction(e, t),
    console.log(
      `SteamClient.Apps.ContinueGameAction( ` + e + `, '` + t + `' );`,
    ));
}
function f(...e) {
  return SteamClient.Apps.RaiseWindowForGame(...e);
}
function g(x) {
  (SteamClient?.Window?.BringToFront?.(),
    SteamClient.Window.SetWindowIcon(
      `icon-${x.map((y) => y.id).join(`,`)}.png`,
      (z) => z / 2,
    ));
}
function h(e, t) {
  (SteamClient.URL.ExecuteSteamURL(/steam:\/\/(run|open),(\d+)/.exec(e)[0]),
    SteamClient.Apps.SetAppLaunchOptions(e, `-a ${t.join(`, `)} -b`),
    SteamClient.Apps.InternalOnly(e, t));
}
const F = (function (e) {
  return (
    (e[(e.INVALID = 0)] = `INVALID`),
    (e[(e.OK = 1)] = `OK`),
    (e[(e.CANCEL = 2)] = `CANCEL`),
    (e[(e.SECONDARY = 3)] = `SECONDARY`),
    (e[(e.OPTIONS = 4)] = `OPTIONS`),
    (e[(e.BUMPER_LEFT = 5)] = `BUMPER_LEFT`),
    (e[(e.BUMPER_RIGHT = 6)] = `BUMPER_RIGHT`),
    (e[(e.TRIGGER_LEFT = 7)] = `TRIGGER_LEFT`),
    (e[(e.TRIGGER_RIGHT = 8)] = `TRIGGER_RIGHT`),
    (e[(e.DIR_DOWN = 9)] = `DIR_DOWN`),
    (e[(e.DIR_UP = 10)] = `DIR_UP`),
    (e[(e.DIR_LEFT = 11)] = `DIR_LEFT`),
    e
  );
})({});
function p(el, cb) {
  (el.addEventListener(`vgp_onbuttondown`, cb),
    el.addEventListener(`vgp_onok`, cb),
    el.addEventListener(`vgp_oncancel`, cb),
    document.addEventListener(`vgp_onfocus`, cb));
}
((window.SteamUIStore = {}),
  (window.App = {}),
  (window.uiStore = {}),
  (window.settingsStore = {}),
  (window.appStore = {}),
  (window.collectionStore = {}),
  (window.appDetailsStore = {}),
  (window.g_PopupManager = {}),
  (window.LocalizationManager = {}),
  (window.friendStore = {}),
  (window.appAchievementProgressCache = {}),
  (window.securitystore = {}),
  (window.FocusNavController = {}));
export { a, s, l, c, d, f, g, h, F, p, cTop, __vitePreload };
