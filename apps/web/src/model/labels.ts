// SPDX-License-Identifier: GPL-2.0-or-later
/** User-facing words for protocol values (SPEC §0, §3.3, §3.4, §4, §8.2). */
import type { LayerState, PluginState, Robustness, SurfaceKind, SurfaceStatus } from "../api/protocol.js";

export type Tone = "neutral" | "good" | "warn" | "bad";

/** §0 / §3.4: the three plain-word robustness labels. */
export const ROBUSTNESS: Record<Robustness, { label: string; tone: Tone; hint: string }> = {
  outsideSteam: { label: "Runs outside Steam", tone: "good", hint: "Uses only Bathysphere's own windows and files Steam reads." },
  stableApi: { label: "Uses Steam's stable API", tone: "neutral", hint: "Talks to Steam through methods that rarely change." },
  mayPause: { label: "May pause after Steam updates", tone: "warn", hint: "Adds parts inside Steam's own screens; they pause when a Steam update breaks them." },
};

export const PLUGIN_STATE: Record<PluginState, { label: string; tone: Tone }> = {
  running: { label: "Running", tone: "good" },
  stopped: { label: "Idle", tone: "neutral" },
  crashed: { label: "Crashed, restarting", tone: "warn" },
  suspended: { label: "Suspended after repeated crashes", tone: "bad" },
  revoked: { label: "Revoked by the catalog", tone: "bad" },
};

/** §3.4 live status per surface on this device. */
export const SURFACE_STATUS: Record<SurfaceStatus, { label: string; tone: Tone }> = {
  works: { label: "Works", tone: "good" },
  paused: { label: "Paused on this Steam build", tone: "warn" },
  unavailable: { label: "Not on this device", tone: "neutral" },
};

export const SURFACE_KIND: Record<SurfaceKind, string> = {
  panel: "Panel",
  gamePageSection: "Game page",
  quickAccessTab: "Quick Access",
};

export const LAYER_STATE: Record<LayerState, { label: string; tone: Tone }> = {
  ok: { label: "OK", tone: "good" },
  degraded: { label: "Degraded", tone: "warn" },
  off: { label: "Off", tone: "neutral" },
  unavailable: { label: "Unavailable", tone: "bad" },
};

export const LAYER_NAME: Record<"l0" | "l1" | "l2" | "l3", string> = {
  l0: "L0 · Below Steam (hardware, files, steam:// links)",
  l1: "L1 · Bathysphere's own windows (Home, overlay, web UI)",
  l2: "L2 · Steam's stable API (shim)",
  l3: "L3 · Inside Steam's screens (Quick Access, game page)",
};

/**
 * §3.3 permissions in plain words, as the consent prompt shows them
 * (`bathys_proto::manifest::Permission::plain`; a unit test keeps the two in step).
 */
export const PERMISSION_WORDS: Readonly<Record<string, string>> = {
  storage: "Store its own settings and data",
  secrets: "Store secrets (encrypted on this device)",
  "files.plugin": "Read and write files in its own folder",
  notifications: "Show notifications",
  network: "Connect to the servers it lists",
  "steam.apps.read": "See your Steam library and the running game",
  "steam.apps.launch": "Launch games when you press its buttons",
  "steam.user.read": "See your Steam account name and ID",
  "steam.artwork": "Change library artwork",
  "system.info": "Read the device model, OS, battery level and hardware status",
  "system.performance": "Change TDP, GPU clock, CPU boost, governor and the performance profile",
  "system.battery": "Change the battery charge limit and charging behaviour",
  "display.looks": "Apply its own display looks (color filters)",
  "clipboard.write": "Copy text to the clipboard when you press its buttons",
  "steam.shim": "Use Steam's stable API (needs Steam's debug port)",
  "steam.apps.launchOptions": "Can read the launch options of all your games (they may contain passwords or addresses)",
  "steam.gamefiles.read": "Read the files of installed games and their Proton prefixes",
  "steam.shortcuts.read": "Can read the program, folder and launch options of all your non-Steam shortcuts",
  "fs.home.read": "Read the files in your home folder it lists",
  "session.env.read": "Read the environment variables it lists",
  "systemd.user.read": "See the state of the user services it lists",
  "system.sensors": "Read temperatures, clocks, fan speed and power draw",
  "ui.openUrl": "Offer to open web pages, which you confirm",
  "system.power.advanced": "Change CPU energy preference, CPU limits and SoC power balance",
  "system.fan": "Change the fan mode",
  "system.profiles":
    "Can change boost, energy mode, CPU limits, SoC balance, GPU range, fan and charging pause automatically when a game starts or stops, the charger is plugged or unplugged, the battery falls below a level, or the device wakes",
  "fs.system.read": "Read the system files it lists",
  "steam.storage": "Clear Steam's shader cache and game data, which you confirm",
  "steam.movies": "Change Steam's startup and suspend animations",
  "system.bluetooth": "Turn Bluetooth on or off and connect your paired devices",
  "steam.home": "Suggest a game on Steam's home screen",
};

export function permissionWords(p: string): string {
  return PERMISSION_WORDS[p] ?? p;
}

/** What each host setting is (§4), for the read-only rows. */
export const HOST_SETTING_LABEL: Record<string, string> = {
  catalogUrl: "Catalog",
  autoUpdate: "Install updates automatically",
  "layers.l2": "Steam's stable API (L2)",
  "layers.l3": "Parts inside Steam's screens (L3)",
  "web.enabled": "Web UI on this device",
  "remote.enabled": "Phone access",
  developerMode: "Developer mode",
  "overlay.chord": "Overlay shortcut",
};

/** "3 minutes ago" style relative time (no locale data needed). */
export function ago(ms: number, now = Date.now()): string {
  const s = Math.max(0, Math.round((now - ms) / 1000));
  if (s < 45) return "just now";
  const m = Math.round(s / 60);
  if (m < 60) return `${m} minute${m === 1 ? "" : "s"} ago`;
  const h = Math.round(m / 60);
  if (h < 36) return `${h} hour${h === 1 ? "" : "s"} ago`;
  const d = Math.round(h / 24);
  return `${d} day${d === 1 ? "" : "s"} ago`;
}

export function duration(seconds: number): string {
  const h = Math.floor(seconds / 3600);
  const m = Math.floor((seconds % 3600) / 60);
  if (h > 0) return `${h} h ${m} min`;
  if (m > 0) return `${m} min`;
  return `${Math.floor(seconds)} s`;
}
