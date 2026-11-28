// SPDX-License-Identifier: GPL-2.0-or-later
// Synthetic test fixture: a second chunk of the same build.
(self.webpackChunksteamui = self.webpackChunksteamui || []).push([
  [8793],
  {
    23456: (e, t, n) => {
      function k(t) {
        return SteamClient.Apps.RunGame(t, "", -1, 100);
      }
      window.collectionStore = {};
      window["friendStore"] = {};
      globalThis.appAchievementProgressCache = {};
      window.securitystore = {};
      Object.defineProperty(window, "FocusNavController", { value: {} });
      document.addEventListener("vgp_onfocus", k);
    },
  },
]);
