// SPDX-License-Identifier: GPL-2.0-or-later
/** Entry point of the web UI bundle (`/app/main.js`). */
import { tokenEnv } from "./boot.js";
import { App, type Route, type ScreenFactory } from "./app.js";
import { browserDeps, HostClient } from "./api/client.js";
import { onLanPort, TokenStore } from "./api/token.js";
import { healthScreen } from "./screens/health.js";
import { pairScreen } from "./screens/pair.js";
import { pluginScreen } from "./screens/plugin.js";
import { pluginsScreen } from "./screens/plugins.js";
import { settingsScreen } from "./screens/settings.js";
import { storeScreen } from "./screens/store.js";
import { updatesScreen } from "./screens/updates.js";

declare const __BATHYS_WEB_VERSION__: string;
const VERSION = typeof __BATHYS_WEB_VERSION__ === "string" ? __BATHYS_WEB_VERSION__ : "dev";

function screens(route: Route): ScreenFactory {
  switch (route.name) {
    case "plugin":
      return pluginScreen;
    case "store":
      return storeScreen;
    case "updates":
      return updatesScreen;
    case "settings":
      return settingsScreen;
    case "health":
      return healthScreen;
    case "pair":
      return pairScreen;
    default:
      return pluginsScreen;
  }
}

const tokens = new TokenStore(tokenEnv);
const lan = onLanPort(tokenEnv);
const client = new HostClient(
  browserDeps({
    bearer: () => tokens.bearer(),
    // Loopback: the web UI on the handheld. LAN port: a paired phone, or not paired yet.
    cls: () => (lan ? (tokens.device() ? "remote" : "unpaired") : "local"),
    version: VERSION,
  }),
);

const root = document.getElementById("root");
if (root) new App(root, { client, tokens, lan, version: VERSION, screens }).start();
