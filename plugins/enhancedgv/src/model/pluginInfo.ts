// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/** `plugin.info` (version and the layers on for this plugin now), asked at most every 30 s. */
import { host, type PluginInfo } from "@bathysphere/sdk";

const MAX_AGE_MS = 30_000;
let cachedInfo: { info: PluginInfo; at: number } | undefined;

export async function pluginInfo(): Promise<PluginInfo | undefined> {
  if (cachedInfo && Date.now() - cachedInfo.at < MAX_AGE_MS) return cachedInfo.info;
  try {
    cachedInfo = { info: await host.plugin.info(), at: Date.now() };
    return cachedInfo.info;
  } catch {
    return cachedInfo?.info;
  }
}

/** False when the host reports the Steam-internals layer (L3) off: the game-page section is drawn in Home instead. */
export async function l3Healthy(): Promise<boolean> {
  return (await pluginInfo())?.layers.l3 ?? true;
}
