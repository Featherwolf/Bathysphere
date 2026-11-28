// SPDX-License-Identifier: GPL-2.0-or-later
// Facts from docs/spec/SPEC.md (v1) the review needs: permissions (§3.3), broker methods (§5.3),
// layers (§3.3/§3.4), package layout (§3.1), events (§5.2) and UI node types (§6).

export const HOST_API_VERSION = "1.0.0";

/** Broker methods that need no permission (§3.3 first row). */
export const ALWAYS_ALLOWED_METHODS = [
  "plugin.info",
  "settings.get",
  "events.subscribe",
  "ui.refresh",
] as const;

/** Permission -> broker methods it allows (§3.3 / §5.3). */
export const PERMISSION_METHODS: Readonly<Record<string, readonly string[]>> = {
  storage: ["storage.get", "storage.set", "storage.delete", "storage.keys"],
  secrets: ["secrets.get", "secrets.set", "secrets.delete"],
  "files.plugin": ["fs.read", "fs.write", "fs.list", "fs.delete", "fs.stat"],
  notifications: ["toasts.show"],
  network: ["net.fetch"],
  "steam.apps.read": ["steam.apps.list", "steam.apps.details", "steam.apps.current"],
  "steam.apps.launch": ["steam.apps.launch"],
  "steam.user.read": ["steam.user.current"],
  "steam.artwork": ["steam.artwork.set", "steam.artwork.reset"],
  "system.info": ["system.info"],
  "system.performance": [
    "system.tdp.get", "system.tdp.set", "system.gpu.get", "system.gpu.set", "system.profile.get", "system.profile.set",
  ],
  "system.battery": ["system.chargeLimit.get", "system.chargeLimit.set"],
  "display.looks": ["display.look.set", "display.look.clear"],
  "clipboard.write": ["clipboard.write"],
  "steam.shim": ["steam.call", "steam.store.get"],
};

export const PERMISSION_LAYER: Readonly<Record<string, string>> = {
  storage: "L1", secrets: "L1", "files.plugin": "L1", notifications: "L1", network: "L1",
  "steam.apps.read": "L0/L2", "steam.apps.launch": "L0", "steam.user.read": "L0/L2", "steam.artwork": "L0",
  "system.info": "L0", "system.performance": "L0", "system.battery": "L0", "display.looks": "L0",
  "clipboard.write": "L1", "steam.shim": "L2",
};

export const KNOWN_PERMISSIONS: readonly string[] = Object.keys(PERMISSION_METHODS);

/** Permissions whose addition in an update deserves extra attention (identity, hardware, launch, L2). */
export const SENSITIVE_PERMISSIONS = new Set([
  "secrets", "steam.user.read", "steam.apps.launch", "steam.artwork", "system.performance", "system.battery",
  "steam.shim", "network", "clipboard.write",
]);

/** Every broker method name (§5.3) -> permission ("" = always allowed). */
export const METHOD_PERMISSION: ReadonlyMap<string, string> = (() => {
  const m = new Map<string, string>();
  for (const meth of ALWAYS_ALLOWED_METHODS) m.set(meth, "");
  for (const [perm, meths] of Object.entries(PERMISSION_METHODS)) for (const meth of meths) m.set(meth, perm);
  return m;
})();

export const ALL_METHODS: readonly string[] = [...METHOD_PERMISSION.keys()];

/** Methods whose results carry user or device data (data-flow sources). */
export const SOURCE_METHODS: Readonly<Record<string, import("./types.js").SourceKind>> = {
  "secrets.get": "secrets",
  "steam.user.current": "steam.user",
  "steam.apps.list": "steam.apps.list",
  "steam.apps.details": "steam.apps",
  "steam.apps.current": "steam.apps",
  "storage.get": "storage",
  "storage.keys": "storage",
  "system.info": "system.info",
  "system.tdp.get": "system",
  "system.gpu.get": "system",
  "system.profile.get": "system",
  "system.chargeLimit.get": "system",
  "fs.read": "fs",
  "fs.list": "fs",
  "net.fetch": "net",
  "settings.get": "settings",
};

/** Methods that change the device, launch things or show content to the user (sinks for remote data). */
export const PRIVILEGED_SINKS = new Set([
  "system.tdp.set", "system.gpu.set", "system.profile.set", "system.chargeLimit.set", "steam.apps.launch",
  "steam.artwork.set", "display.look.set", "clipboard.write", "toasts.show", "steam.call",
]);

/**
 * SDK spellings that are not the broker method name verbatim. The SDK (packages/sdk) is bundled into
 * main.js, so calls may appear as `host.system.setTDP(...)` style wrappers; these map them back.
 */
export const SDK_ALIASES: Readonly<Record<string, string>> = {
  "system.setTDP": "system.tdp.set", "system.getTDP": "system.tdp.get", "system.setTdp": "system.tdp.set",
  "system.getTdp": "system.tdp.get", "system.setGpuClock": "system.gpu.set", "system.setGpu": "system.gpu.set",
  "system.getGpu": "system.gpu.get", "system.setProfile": "system.profile.set", "system.getProfile": "system.profile.get",
  "system.setChargeLimit": "system.chargeLimit.set", "system.getChargeLimit": "system.chargeLimit.get",
  "toasts.toast": "toasts.show", "toast.show": "toasts.show", "notifications.show": "toasts.show",
  "steam.launch": "steam.apps.launch", "apps.launch": "steam.apps.launch", "apps.list": "steam.apps.list",
  "apps.details": "steam.apps.details", "apps.current": "steam.apps.current", "user.current": "steam.user.current",
  "artwork.set": "steam.artwork.set", "artwork.reset": "steam.artwork.reset", "looks.set": "display.look.set",
  "looks.clear": "display.look.clear",
};

/** Contribution kinds and the layer they imply (§3.3). */
export const CONTRIBUTION_LAYER: Readonly<Record<string, string>> = {
  panels: "L1", commands: "L1", gamePageSections: "L3", quickAccessTabs: "L3", libraryContextMenu: "L3",
  themes: "L3", looks: "L0",
};

export const ROBUSTNESS_LABEL: Readonly<Record<string, string>> = {
  OutsideSteam: "Runs outside Steam",
  StableApi: "Uses Steam's stable API",
  MayPause: "May pause after Steam updates",
};

export const KNOWN_EVENTS = new Set([
  "app.started", "app.stopped", "gamePage.opened", "session.resume", "session.suspend", "overlay.shown",
  "overlay.hidden", "battery.changed",
]);

/** Bridge members installed by the runtime (§5.2). */
export const BRIDGE_MEMBERS = new Set(["version", "manifest", "layers", "locale", "call", "onInvoke", "pushTree", "log"]);

export const UI_NODE_TYPES = new Set([
  "panel", "section", "row", "column", "text", "image", "divider", "spacer", "progress", "badge", "button", "toggle",
  "slider", "select", "textField", "list", "listItem", "tabs",
]);

/** §3.1 package rules. */
export const PACKAGE_LIMITS = {
  maxEntries: 2000,
  maxUncompressedBytes: 50 * 1024 * 1024,
  maxAssetsBytes: 20 * 1024 * 1024,
  /** Not in the spec: above this the bundle is too large for a meaningful human or LLM read. */
  reviewableMainBytes: 4 * 1024 * 1024,
  nameRe: /^[A-Za-z0-9._/-]+$/,
};

export const ASSET_EXTENSIONS = new Set(["png", "jpg", "jpeg", "webp", "json", "cube", "fx", "txt"]);

/** Root-level files a v1 package may contain (§3.1). */
export const ROOT_FILES = new Set(["manifest.json", "main.js", "README.md", "LICENSE", "CHANGELOG.md"]);
export const ROOT_DIRS = new Set(["assets", "i18n"]);

export function permissionsForLayers(perms: readonly string[], contributes: Record<string, unknown>): string[] {
  const layers = new Set<string>(["L1"]);
  for (const [kind, v] of Object.entries(contributes)) {
    if (kind === "background" || kind === "settings") continue;
    if (Array.isArray(v) && v.length && CONTRIBUTION_LAYER[kind]) layers.add(CONTRIBUTION_LAYER[kind]!);
  }
  for (const p of perms) {
    if (p === "steam.shim") layers.add("L2");
    else if (PERMISSION_LAYER[p]?.startsWith("L0")) layers.add("L0");
  }
  return ["L0", "L1", "L2", "L3"].filter((l) => layers.has(l));
}

/** §3.4: label from the highest declared layer. */
export function robustness(layers: readonly string[]): "OutsideSteam" | "StableApi" | "MayPause" {
  if (layers.includes("L3")) return "MayPause";
  if (layers.includes("L2")) return "StableApi";
  return "OutsideSteam";
}
