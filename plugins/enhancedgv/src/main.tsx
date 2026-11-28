// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/**
 * EnhancedGV for Bathysphere: the Steam store page on each game's page. This file only wires the
 * plugin's surfaces and lifecycle to the modules that do the work.
 */
import { definePlugin, host } from "@bathysphere/sdk";
import { flushIndex, initCache } from "./cache/disk.js";
import { forgetGames, forgetResolution, prefetchSoon } from "./model/games.js";
import { applySettings } from "./model/settings.js";
import { refreshPresence } from "./nonsteam/credentials.js";
import { initStoreLocale } from "./steam/language.js";
import { renderGamePanel } from "./ui/gamePanel.js";
import { renderStoreSection } from "./ui/gameSection.js";
import { renderQam } from "./ui/qam.js";

export default definePlugin({
  async activate(ctx) {
    applySettings(ctx.settings);
    initStoreLocale(ctx.locale, ctx.steamLanguage);
    await Promise.all([initCache(), refreshPresence()]);
    // Start a game's store fetch when its page opens in Steam, before the section asks. A runtime
    // subscription never starts a stopped sandbox (SPEC §4), so this costs nothing while idle.
    host.events.on("gamePage.opened", ({ appid }) => prefetchSoon(appid));
  },

  async deactivate() {
    await flushIndex();
  },

  gamePageSections: { store: renderStoreSection },
  panels: { game: renderGamePanel },
  quickAccessTabs: { qam: renderQam },

  onSettingsChanged({ key, settings }) {
    applySettings(settings);
    // Turning non-Steam sources on or off changes what shortcuts resolve to; the rest only re-renders.
    if (key === "nonSteamSources") {
      forgetResolution();
      forgetGames("providers");
    }
  },
});
