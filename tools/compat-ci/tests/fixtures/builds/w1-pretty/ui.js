// SPDX-License-Identifier: GPL-2.0-or-later
// Synthetic test fixture: a tiny webpack "steamui" build, pretty-printed with trailing
// commas the way SteamTracking's formatter writes it.
(self.webpackChunksteamui = self.webpackChunksteamui || []).push([
  [8792],
  {
    12345: (e, t, n) => {
      "use strict";
      const r = {
        TopCapsule: "_3xkLvtNgoFrIOhDY1bEsXn",
        HeaderLoaded: "_1aBcDeFgHiJkLmNoPqR9s",
      };
      const o = {
        AppDetailsContainer: "_2ZzYyXxWwVvUuTtSs1RrQq",
        AppDetailsRoot: "_9QwErTyUiOpAsDfGhJk2L",
      };
      function a(e) {
        SteamClient.Apps.RunGame(
          e,
          "",
          -1,
          100,
        );
      }
      function s(e) {
        return SteamClient.Downloads.QueueAppUpdate(
          e,
        );
      }
      function l(r) {
        SteamClient.Apps?.ScanForInstalledNonSteamApps().then(r);
      }
      function c(e, t, n) {
        SteamClient.Input.TriggerHapticPulse(e, t, n);
      }
      function u() {
        const t = SteamClient.Apps.SetAppHidden;
        return t;
      }
      function d(e, t) {
        SteamClient.Apps.ContinueGameAction(e, t);
        console.log(
          "SteamClient.Apps.ContinueGameAction( " + e + ", '" + t + "' );",
        );
      }
      function f(...e) {
        return SteamClient.Apps.RaiseWindowForGame(...e);
      }
      function g(x) {
        SteamClient?.Window?.BringToFront?.();
        SteamClient.Window
          .SetWindowIcon(`icon-${x.map((y) => y.id).join(",")}.png`, (z) => z / 2);
      }
      function h(e, t) {
        SteamClient.URL.ExecuteSteamURL(/steam:\/\/(run|open),(\d+)/.exec(e)[0]);
        SteamClient.Apps.SetAppLaunchOptions(e, `-a ${t.join(", ")} -b`);
        SteamClient.Apps.InternalOnly(e, t);
      }
      const F = (function (e) {
        return (
          (e[(e.INVALID = 0)] = "INVALID"),
          (e[(e.OK = 1)] = "OK"),
          (e[(e.CANCEL = 2)] = "CANCEL"),
          (e[(e.SECONDARY = 3)] = "SECONDARY"),
          (e[(e.OPTIONS = 4)] = "OPTIONS"),
          (e[(e.BUMPER_LEFT = 5)] = "BUMPER_LEFT"),
          (e[(e.BUMPER_RIGHT = 6)] = "BUMPER_RIGHT"),
          (e[(e.TRIGGER_LEFT = 7)] = "TRIGGER_LEFT"),
          (e[(e.TRIGGER_RIGHT = 8)] = "TRIGGER_RIGHT"),
          (e[(e.DIR_UP = 9)] = "DIR_UP"),
          (e[(e.DIR_DOWN = 10)] = "DIR_DOWN"),
          e
        );
      })({});
      const G = (function (e) {
        return (
          (e[(e.UNKNOWN = 0)] = "UNKNOWN"),
          (e[(e.GAMEPAD = 1)] = "GAMEPAD"),
          e
        );
      })({});
      function p(el, cb) {
        el.addEventListener("vgp_onbuttondown", cb);
        el.addEventListener("vgp_onok", cb);
        el.addEventListener("vgp_oncancel", cb);
      }
      (window.SteamUIStore = {}),
        (window.App = {}),
        (window.uiStore = {}),
        (window.settingsStore = {}),
        (window.appStore = {}),
        (window.appDetailsStore = {}),
        (window.g_PopupManager = {}),
        (window.LocalizationManager = {});
    },
  },
]);
