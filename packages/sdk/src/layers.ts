// SPDX-License-Identifier: MIT
/**
 * Declared layers and the robustness label of a manifest (SPEC §3.3, §3.4), computed the way the
 * host computes them (`bathys_proto::layers`).
 */
import { isRecord } from "./internal/json.js";
import type { LayerName, Layers, Manifest, Permission } from "./types.js";

/** The base layer of each permission: the first layer in its §3.3 Layer cell. */
export const PERMISSION_BASE_LAYER: Readonly<Record<Permission, LayerName>> = {
  storage: "l1",
  secrets: "l1",
  "files.plugin": "l1",
  notifications: "l1",
  network: "l1",
  "steam.apps.read": "l0",
  "steam.apps.launch": "l0",
  "steam.user.read": "l0",
  "steam.artwork": "l0",
  "system.info": "l0",
  "system.performance": "l0",
  "system.battery": "l0",
  "display.looks": "l0",
  "clipboard.write": "l1",
  "steam.shim": "l2",
  "steam.apps.launchOptions": "l2",
  "steam.gamefiles.read": "l0",
  "steam.shortcuts.read": "l0",
  "fs.home.read": "l0",
  "session.env.read": "l0",
  "systemd.user.read": "l0",
  "system.sensors": "l0",
  "ui.openUrl": "l1",
  "system.power.advanced": "l0",
  "system.fan": "l0",
  "system.profiles": "l0",
  "fs.system.read": "l0",
  "steam.storage": "l0",
  "steam.movies": "l0",
  "system.bluetooth": "l0",
  "steam.home": "l3",
};

/** The store label (§3.4): `"outsideSteam"` (L0/L1), `"stableApi"` (L2), `"mayPause"` (L3). */
export type Robustness = "outsideSteam" | "stableApi" | "mayPause";

function nonEmpty(v: unknown): boolean {
  return Array.isArray(v) && v.length > 0;
}

/**
 * Layers a plugin declares (§3.3): the base layer of each requested permission, plus the layers
 * its contributions imply (`panels`, `commands`, `settings`, `instructions` → L1; `looks` → L0;
 * `quickAccessTabs`, `gamePageSections`, `storePageSections`, `libraryContextMenu`, `routes` → L3), plus L2 when `events` lists
 * `gamePage.opened` and whenever L3 is declared (the L3 points need the shim).
 */
export function declaredLayers(manifest: Manifest): Layers {
  const out: Layers = { l0: false, l1: false, l2: false, l3: false };
  if (!isRecord(manifest)) return out;
  const perms = Array.isArray(manifest.permissions) ? manifest.permissions : [];
  for (const p of perms) {
    const layer = Object.prototype.hasOwnProperty.call(PERMISSION_BASE_LAYER, p) ? PERMISSION_BASE_LAYER[p] : undefined;
    if (layer) out[layer] = true;
  }
  const c = isRecord(manifest.contributes) ? manifest.contributes : {};
  if (nonEmpty(c.panels) || nonEmpty(c.commands) || nonEmpty(manifest.settings) || nonEmpty(c.instructions)) out.l1 = true;
  if (nonEmpty(c.looks)) out.l0 = true;
  const inSteam = [c.quickAccessTabs, c.gamePageSections, c.storePageSections, c.libraryContextMenu, c.routes];
  if (inSteam.some(nonEmpty)) out.l3 = true;
  if (Array.isArray(manifest.events) && manifest.events.includes("gamePage.opened")) out.l2 = true;
  if (out.l3) out.l2 = true;
  return out;
}

/** The robustness label (§3.4) from the highest declared layer. */
export function robustness(manifest: Manifest): Robustness {
  const l = declaredLayers(manifest);
  if (l.l3) return "mayPause";
  if (l.l2) return "stableApi";
  return "outsideSteam";
}
