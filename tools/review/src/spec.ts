// SPDX-License-Identifier: GPL-2.0-or-later
// Facts from docs/spec/SPEC.md (v1.2, host API 1.2.0, Phase A/B UI, Phase H hardware, Phase D) the
// review needs: permissions (§3.3), broker methods (§5.3), layers (§3.3/§3.4), package layout (§3.1),
// events (§5.2), the runtime bridge (§5.2), UI node types (§6.1) and the host lists of §3.2.
//
// The tables mirror bathys-proto (crates/bathys-proto/src: caps.rs METHODS/EVENTS, manifest/
// permission.rs, ui/mod.rs node_types!, manifest/allowlists.rs). test/spec-tables.test.ts compares
// them with schemas/gen/proto-tables.json (generated from bathys-proto), so they cannot drift
// silently again. They are compiled in (not read at run time) because the review also runs from a
// scratch copy of this directory (crates/bathys-store/tests/archive.rs).

import type { SourceKind } from "./types.js";

export const HOST_API_VERSION = "1.2.0";

/** The id Bathysphere's own dialogs carry; it and the ids under it are reserved (§3.2, bathys-proto api::HOST_PLUGIN_ID). */
export const HOST_PLUGIN_ID = "io.github.featherwolf.bathysphere";

/**
 * Every broker method of §5.3 in spec order (= bathys-proto caps.rs METHODS) and the permission it
 * needs; `null` = always allowed (§3.3 first row).
 */
export const METHODS: readonly (readonly [string, string | null])[] = [
  ["plugin.info", null],
  ["plugin.asset.read", null],
  ["settings.get", null],
  ["events.subscribe", null],
  ["storage.get", "storage"], ["storage.set", "storage"], ["storage.delete", "storage"], ["storage.keys", "storage"],
  ["secrets.get", "secrets"], ["secrets.set", "secrets"], ["secrets.delete", "secrets"],
  ["fs.read", "files.plugin"], ["fs.write", "files.plugin"], ["fs.list", "files.plugin"], ["fs.delete", "files.plugin"], ["fs.stat", "files.plugin"],
  ["fs.home.read", "fs.home.read"], ["fs.home.stat", "fs.home.read"],
  ["fs.system.read", "fs.system.read"], ["fs.system.stat", "fs.system.read"],
  ["toasts.show", "notifications"],
  ["net.fetch", "network"],
  ["steam.apps.list", "steam.apps.read"], ["steam.apps.library", "steam.apps.read"], ["steam.apps.details", "steam.apps.read"], ["steam.apps.current", "steam.apps.read"],
  ["steam.apps.launch", "steam.apps.launch"],
  ["steam.apps.launchOptions.get", "steam.apps.launchOptions"], ["steam.apps.launchOptions.set", "steam.apps.launchOptions"],
  ["steam.gamefiles.find", "steam.gamefiles.read"], ["steam.gamefiles.stat", "steam.gamefiles.read"],
  ["steam.gamefiles.read", "steam.gamefiles.read"], ["steam.gamefiles.fileVersion", "steam.gamefiles.read"],
  ["steam.user.current", "steam.user.read"], ["steam.texts.get", null],
  ["steam.artwork.set", "steam.artwork"], ["steam.artwork.reset", "steam.artwork"],
  ["steam.storage.usage", "steam.storage"], ["steam.storage.clear", "steam.storage"],
  ["steam.movies.set", "steam.movies"], ["steam.movies.reset", "steam.movies"],
  ["steam.home.suggest", "steam.home"], ["steam.home.clear", "steam.home"],
  ["system.info", "system.info"], ["system.hardware.get", "system.info"],
  ["system.hardware.release", null],
  ["system.sensors.read", "system.sensors"],
  ["system.tdp.get", "system.performance"], ["system.tdp.set", "system.performance"],
  ["system.gpu.get", "system.performance"], ["system.gpu.set", "system.performance"],
  ["system.gpu.powerProfile.get", "system.performance"], ["system.gpu.powerProfile.set", "system.performance"],
  ["system.gpu.range.get", "system.power.advanced"], ["system.gpu.range.set", "system.power.advanced"],
  ["system.profile.get", "system.performance"], ["system.profile.set", "system.performance"],
  ["system.cpuBoost.get", "system.performance"], ["system.cpuBoost.set", "system.performance"],
  ["system.cpuGovernor.get", "system.performance"], ["system.cpuGovernor.set", "system.performance"],
  ["system.energy.get", "system.performance"], ["system.energy.set", "system.performance"],
  ["system.boost.get", "system.performance"], ["system.boost.set", "system.performance"],
  ["system.epp.get", "system.power.advanced"], ["system.epp.set", "system.power.advanced"],
  ["system.cpuLimits.get", "system.power.advanced"], ["system.cpuLimits.set", "system.power.advanced"],
  ["system.socBalance.get", "system.power.advanced"], ["system.socBalance.set", "system.power.advanced"],
  ["system.power.conflicts", "system.performance"],
  ["system.chargeLimit.get", "system.battery"], ["system.chargeLimit.set", "system.battery"],
  ["system.chargeBehaviour.get", "system.battery"], ["system.chargeBehaviour.set", "system.battery"],
  ["system.fan.get", "system.fan"], ["system.fan.set", "system.fan"],
  ["system.profiles.get", "system.profiles"], ["system.profiles.set", "system.profiles"], ["system.profiles.clear", "system.profiles"],
  ["system.bluetooth.get", "system.bluetooth"], ["system.bluetooth.set", "system.bluetooth"],
  ["system.bluetooth.connect", "system.bluetooth"],
  ["display.look.set", "display.looks"], ["display.look.clear", "display.looks"],
  ["session.env.read", "session.env.read"],
  ["systemd.user.units", "systemd.user.read"],
  ["clipboard.write", "clipboard.write"],
  ["steam.call", "steam.shim"], ["steam.store.get", "steam.shim"], ["steam.unregister", "steam.shim"],
  ["ui.refresh", null], ["ui.confirm", null], ["ui.details", null], ["ui.modal.open", null], ["ui.modal.close", null],
  ["ui.openUrl", "ui.openUrl"],
  // Phase D: no permission; `backend.call` needs manifest `backend` and `actions.run` a declared action (§3.3).
  ["ui.navigate", null], ["ui.styles", null], ["ui.ref", null], ["backend.call", null], ["actions.run", null],
];

/** Broker methods that need no permission (§3.3 first row). `ui.openUrl` is not one of them. */
export const ALWAYS_ALLOWED_METHODS: readonly string[] = METHODS.filter(([, p]) => p === null).map(([m]) => m);

/** Runtime protocol messages that are always allowed (§3.3 "log", "timers"; caps.rs ALWAYS_ALLOWED_MESSAGES). */
export const ALWAYS_ALLOWED_MESSAGES = ["log", "timer.set", "timer.clear"] as const;

/**
 * The §3.3 permissions in table order (= bathys-proto `Permission::ALL`) with their base layer (the
 * first layer of the Layer cell) and the Layer cell as the report shows it.
 */
export const PERMISSIONS: readonly { name: string; layer: "L0" | "L1" | "L2" | "L3"; layerText: string }[] = [
  { name: "storage", layer: "L1", layerText: "L1" },
  { name: "secrets", layer: "L1", layerText: "L1" },
  { name: "files.plugin", layer: "L1", layerText: "L1" },
  { name: "notifications", layer: "L1", layerText: "L1" },
  { name: "network", layer: "L1", layerText: "L1" },
  { name: "steam.apps.read", layer: "L0", layerText: "L0 (L2 when healthy)" },
  { name: "steam.apps.launch", layer: "L0", layerText: "L0" },
  { name: "steam.user.read", layer: "L0", layerText: "L0" },
  { name: "steam.artwork", layer: "L0", layerText: "L0" },
  { name: "system.info", layer: "L0", layerText: "L0" },
  { name: "system.performance", layer: "L0", layerText: "L0" },
  { name: "system.battery", layer: "L0", layerText: "L0" },
  { name: "display.looks", layer: "L0", layerText: "L0" },
  { name: "clipboard.write", layer: "L1", layerText: "L1" },
  { name: "steam.shim", layer: "L2", layerText: "L2" },
  // v1.1
  { name: "steam.apps.launchOptions", layer: "L2", layerText: "L2 (get falls back to L0)" },
  { name: "steam.gamefiles.read", layer: "L0", layerText: "L0" },
  { name: "steam.shortcuts.read", layer: "L0", layerText: "L0" },
  { name: "fs.home.read", layer: "L0", layerText: "L0" },
  { name: "session.env.read", layer: "L0", layerText: "L0" },
  { name: "systemd.user.read", layer: "L0", layerText: "L0" },
  { name: "system.sensors", layer: "L0", layerText: "L0" },
  { name: "ui.openUrl", layer: "L1", layerText: "L1" },
  // Phase H (§11)
  { name: "system.power.advanced", layer: "L0", layerText: "L0" },
  { name: "system.fan", layer: "L0", layerText: "L0" },
  { name: "system.profiles", layer: "L0", layerText: "L0" },
  { name: "fs.system.read", layer: "L0", layerText: "L0" },
  // host API 1.2.0
  { name: "steam.storage", layer: "L0", layerText: "L0" },
  { name: "steam.movies", layer: "L0", layerText: "L0" },
  { name: "system.bluetooth", layer: "L0", layerText: "L0" },
  { name: "steam.home", layer: "L3", layerText: "L3 (the `homeSuggestion` point, §7.3)" },
];

/** Permission -> broker methods it allows (§3.3 / §5.3). `steam.shortcuts.read` has none of its own. */
/**
 * Permissions that widen other methods' results instead of adding methods (§3.3; bathys-proto
 * caps::WIDENS, exported as `widens` in schemas/gen/proto-tables.json, which test/spec-tables.test.ts
 * compares). A call to one of `methods` keeps a declared widening permission from looking unused, but
 * never makes an undeclared one look needed.
 */
export const WIDENS: readonly { permission: string; methods: readonly string[]; adds: string }[] = [
  { permission: "steam.shortcuts.read", methods: ["steam.apps.list", "steam.apps.details"], adds: "the shortcut field to steam.apps.details results and shortcuts to steam.apps.list" },
  { permission: "system.power.advanced", methods: ["system.sensors.read"], adds: "the packageW field to system.sensors.read results" },
];

export const PERMISSION_METHODS: Readonly<Record<string, readonly string[]>> = Object.fromEntries(
  PERMISSIONS.map((p) => [p.name, METHODS.filter(([, perm]) => perm === p.name).map(([m]) => m)]),
);

/** Permission -> base layer (L0/L1/L2). */
export const PERMISSION_BASE_LAYER: Readonly<Record<string, string>> = Object.fromEntries(PERMISSIONS.map((p) => [p.name, p.layer]));

/** Permission -> the §3.3 Layer cell, for display. */
export const PERMISSION_LAYER: Readonly<Record<string, string>> = Object.fromEntries(PERMISSIONS.map((p) => [p.name, p.layerText]));

export const KNOWN_PERMISSIONS: readonly string[] = PERMISSIONS.map((p) => p.name);

/** Permission names §3.3 lists as "Not in v1.1" (proto-tables `notInV1_1`): still unknown permissions. */
export const NOT_IN_V1_1: readonly string[] = ["system.reboot", "steam.apps.compatTool.set", "steam.compattools.read", "system.which"];

/** Permissions that grant hardware writes or automation (proto-tables `hardwareConsentPermissions`). */
export const HARDWARE_CONSENT_PERMISSIONS: readonly string[] = ["system.performance", "system.power.advanced", "system.battery", "system.fan", "system.profiles"];

/**
 * Permissions whose addition in an update deserves extra attention: identity, hardware writes and
 * automation, launches, L2, and the v1.1 reads whose consent text warns about secrets (launch
 * options "may contain passwords or addresses", shortcut command lines, home/system files,
 * environment). An update adding one of these goes to deep review.
 */
export const SENSITIVE_PERMISSIONS = new Set([
  "secrets", "steam.user.read", "steam.apps.launch", "steam.artwork", "system.performance", "system.battery",
  "steam.shim", "network", "clipboard.write",
  "system.power.advanced", "system.fan", "system.profiles", "steam.apps.launchOptions", "steam.shortcuts.read",
  "steam.gamefiles.read", "fs.home.read", "fs.system.read", "session.env.read", "ui.openUrl", "steam.storage", "steam.movies", "system.bluetooth",
]);

/** Every broker method name (§5.3) -> permission ("" = always allowed). */
export const METHOD_PERMISSION: ReadonlyMap<string, string> = new Map(METHODS.map(([m, p]) => [m, p ?? ""]));

export const ALL_METHODS: readonly string[] = METHODS.map(([m]) => m);

/** The `system.*.set` methods (caps.rs SYSTEM_SET_METHODS). All but `system.profiles.set` need an open surface. */
export const SYSTEM_SET_METHODS: readonly string[] = [
  "system.tdp.set", "system.gpu.set", "system.gpu.powerProfile.set", "system.gpu.range.set", "system.profile.set",
  "system.cpuBoost.set", "system.cpuGovernor.set", "system.energy.set", "system.boost.set", "system.epp.set",
  "system.cpuLimits.set", "system.socBalance.set", "system.chargeLimit.set", "system.chargeBehaviour.set",
  "system.fan.set", "system.profiles.set",
];

/**
 * `system.profiles.set` rule knobs (`rules[].set` keys, §5.3) -> the permission each needs (bathys-proto
 * hardware.rs `Knob::permission`); a rule naming a knob without it is refused with EPERM.
 */
export const PROFILE_RULE_KNOBS: Readonly<Record<string, string>> = {
  boost: "system.performance", energy: "system.performance", epp: "system.power.advanced", cpuLimits: "system.power.advanced",
  socBalance: "system.power.advanced", gpuRange: "system.power.advanced", fan: "system.fan", chargeBehaviour: "system.battery",
};

/**
 * Methods that consume a user activation and its window in ms (caps.rs ACTIVATION_WINDOWS, §5.3).
 * Any `ui.event` counts except a slider/textField `onChange` and `onIndexChange`; for
 * `steam.apps.launch` a command or menu entry counts too. `ui.navigate` needs one when it opens a
 * route or a Steam page (§5.6).
 */
export const ACTIVATION_WINDOWS: Readonly<Record<string, number>> = {
  "steam.apps.launch": 5000,
  "clipboard.write": 2000,
  "ui.openUrl": 2000,
  "ui.navigate": 2000,
  "steam.storage.clear": 5000,
};

/** Methods whose results carry user or device data (data-flow sources). */
export const SOURCE_METHODS: Readonly<Record<string, SourceKind>> = {
  "secrets.get": "secrets",
  "steam.user.current": "steam.user",
  "steam.apps.list": "steam.apps.list",
  "steam.apps.library": "steam.apps.list",
  "steam.apps.details": "steam.apps",
  "steam.apps.current": "steam.apps",
  "steam.apps.launchOptions.get": "steam.launchOptions",
  "steam.gamefiles.find": "steam.gamefiles",
  "steam.gamefiles.stat": "steam.gamefiles",
  "steam.gamefiles.read": "steam.gamefiles",
  "steam.gamefiles.fileVersion": "steam.gamefiles",
  "storage.get": "storage",
  "storage.keys": "storage",
  "system.info": "system.info",
  "system.hardware.get": "system",
  "system.bluetooth.get": "system",
  "system.sensors.read": "system",
  "system.tdp.get": "system",
  "system.gpu.get": "system",
  "system.gpu.powerProfile.get": "system",
  "system.gpu.range.get": "system",
  "system.profile.get": "system",
  "system.cpuBoost.get": "system",
  "system.cpuGovernor.get": "system",
  "system.energy.get": "system",
  "system.boost.get": "system",
  "system.epp.get": "system",
  "system.cpuLimits.get": "system",
  "system.socBalance.get": "system",
  "system.chargeLimit.get": "system",
  "system.chargeBehaviour.get": "system",
  "system.fan.get": "system",
  "system.profiles.get": "system",
  "system.power.conflicts": "system.software",
  "systemd.user.units": "system",
  "session.env.read": "env",
  "fs.read": "fs",
  "fs.list": "fs",
  "fs.home.read": "fs.home",
  "fs.home.stat": "fs.home",
  "fs.system.read": "fs.system",
  "fs.system.stat": "fs.system",
  "steam.call": "steam.shim",
  "steam.store.get": "steam.shim",
  "net.fetch": "net",
  "settings.get": "settings",
};

/**
 * Methods that change the device, launch things, persist data or show content to the user: sinks
 * for data from a server (remote control after approval).
 */
export const PRIVILEGED_SINKS = new Set([
  ...SYSTEM_SET_METHODS, "system.profiles.clear", "system.hardware.release", "system.bluetooth.set", "system.bluetooth.connect", "steam.home.suggest",
  "steam.apps.launch", "steam.apps.launchOptions.set", "steam.artwork.set", "display.look.set", "clipboard.write",
  "toasts.show", "steam.call", "ui.openUrl", "ui.confirm", "ui.details", "ui.modal.open", "fs.write",
]);

/** Sinks where data from a server is high on its own: hardware, automation rules and game launch options (§11, §3.2). */
export const HARDWARE_SINKS = new Set([...SYSTEM_SET_METHODS, "system.profiles.clear", "system.hardware.release", "steam.apps.launchOptions.set"]);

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
  // v1.1 SDK helpers (packages/sdk/src/host.ts) that wrap a broker method under another name.
  "plugin.asset.readBytes": "plugin.asset.read", "plugin.asset.json": "plugin.asset.read",
  "asset.readBytes": "plugin.asset.read", "asset.json": "plugin.asset.read",
  "fs.readBytes": "fs.read", "fs.append": "fs.write",
  "fs.home.readBytes": "fs.home.read", "home.readBytes": "fs.home.read",
  "fs.system.readBytes": "fs.system.read",
  "steam.gamefiles.readBytes": "steam.gamefiles.read", "gamefiles.readBytes": "steam.gamefiles.read",
  "events.on": "events.subscribe", "events.once": "events.subscribe",
};

/** Contribution kinds (bathys-proto `ContributionKind::ALL`) and the layer they imply (§3.3). */
export const CONTRIBUTION_LAYER: Readonly<Record<string, string>> = {
  panels: "L1", gamePageSections: "L3", storePageSections: "L3", quickAccessTabs: "L3", libraryContextMenu: "L3", commands: "L1", looks: "L0", instructions: "L1",
  routes: "L3",
};

/** The consent fields besides permissions, by wire name (bathys-proto `ConsentField::ALL`, §3.2). */
export const CONSENT_FIELDS: readonly string[] = [
  "network", "media", "events", "background", "launchOptions", "homeRead", "envRead", "userUnits", "systemRead", "instructions",
  "backend", "programs", "actions", "steamWrites", "routes",
];

export const ROBUSTNESS_LABEL: Readonly<Record<string, string>> = {
  OutsideSteam: "Runs outside Steam",
  StableApi: "Uses Steam's stable API",
  MayPause: "May pause after Steam updates",
};

/** The §5.2 events (caps.rs EVENTS): permission needed to receive each (null = none), and whether it needs L2. */
export const EVENTS: readonly { name: string; permission: string | null; needsL2: boolean }[] = [
  { name: "app.started", permission: "steam.apps.read", needsL2: false },
  { name: "app.stopped", permission: "steam.apps.read", needsL2: false },
  { name: "gamePage.opened", permission: "steam.apps.read", needsL2: true },
  { name: "session.resume", permission: null, needsL2: false },
  { name: "session.suspend", permission: null, needsL2: false },
  { name: "overlay.shown", permission: null, needsL2: false },
  { name: "overlay.hidden", permission: null, needsL2: false },
  { name: "battery.changed", permission: "system.info", needsL2: false },
  { name: "power.ac", permission: "system.info", needsL2: false },
  { name: "steam.apps.running", permission: "steam.apps.read", needsL2: false },
  { name: "hardware.changed", permission: "system.info", needsL2: false },
];

export const KNOWN_EVENTS: ReadonlySet<string> = new Set(EVENTS.map((e) => e.name));
export const EVENT_PERMISSION: ReadonlyMap<string, string | null> = new Map(EVENTS.map((e) => [e.name, e.permission]));
export const EVENT_NEEDS_L2: ReadonlySet<string> = new Set(EVENTS.filter((e) => e.needsL2).map((e) => e.name));
/** Shim events that never reach plugins (caps.rs HOST_INTERNAL_EVENTS). */
export const HOST_INTERNAL_EVENTS: ReadonlySet<string> = new Set(["gamePage.closed", "steam.suspend", "steam.resume"]);

/**
 * Members of the frozen `__bathys` bridge: exactly what the runtime prelude installs
 * (crates/bathys-runtime/src/js/prelude.js: version, api, manifest, layers, locale, call, onInvoke,
 * pushTree, log, plus steamLanguage, utcOffsetMin and utcOffsets when init carries them). SPEC §5.2 and
 * the SDK's BathysBridge type do not list `api`; the runtime provides it, so using it is not probing.
 */
export const BRIDGE_MEMBERS = new Set(["version", "api", "manifest", "layers", "locale", "steamLanguage", "utcOffsetMin", "utcOffsets", "call", "onInvoke", "pushTree", "log"]);

/** §6.1 node types (bathys-proto ui/mod.rs node_types!): v1, then Phase A, then Phase B. */
export const UI_NODE_TYPES = new Set([
  "panel", "section", "row", "column", "text", "image", "divider", "spacer", "progress", "badge", "button", "toggle",
  "slider", "select", "textField", "list", "listItem", "tabs",
  "code", "callout", "instructions", "setting",
  "video", "richText", "mediaGallery", "card", "chips", "skeleton", "tags", "field",
]);

/** Handler props of UI nodes (bathys-proto ui/mod.rs HANDLER_PROPS); `actions.{secondary,options}.handler` count too. */
export const UI_HANDLER_PROPS: readonly string[] = ["onClick", "onChange", "onSubmit", "onToggle", "onIndexChange"];

/** Host media groups of §3.2 (allowlists.rs MediaGroups::builtin). */
export const MEDIA_GROUPS: Readonly<Record<string, readonly string[]>> = {
  "@steam-media": [
    ...["shared", "cdn", "video", "clan", "store"].flatMap((p) => ["akamai.", "fastly.", "cloudflare.", "edgecast.", ""].map((cdn) => `${p}.${cdn}steamstatic.com`)),
    "steamcdn-a.akamaihd.net", "steamstore-a.akamaihd.net",
  ],
};

/** Launch variables v1.1 allows (allowlists.rs V1_1_LAUNCH_VARS), compared exactly. */
export const LAUNCH_VARS: readonly string[] = ["XESS", "XESS_FG", "XESS_LOG", "MESA", "force_vk_vendor", "FSR", "FSR_FG", "WINEDLLOVERRIDES", "DXVK_CONFIG"];

/** The reviewed root action types (crates/bathys-helper/action-types.json, §12): description and parameter rules. */
export type ActionRule = { enum: string[] } | { range: [number, number] } | { regex: string };
export const ACTION_TYPES: Readonly<Record<string, { description: string; params: Record<string, ActionRule> }>> = {
  "time.ntp-on": { description: "Set the clock automatically from the internet", params: {} },
  "time.ntp-off": { description: "Stop setting the clock automatically", params: {} },
};

/** Broker error codes (rpc ErrorCode::ALL, §5.2). */
export const ERROR_CODES: readonly string[] = ["EPERM", "EINVAL", "ENOTSUP", "ERATE", "EQUOTA", "ENET", "ETIMEDOUT", "EINTERNAL", "EPLUGIN", "ENOENT", "EBUSY"];

/** §3.1 package rules and the store's archive limits (crates/bathys-store/src/package/mod.rs). */
export const PACKAGE_LIMITS = {
  maxEntries: 2000,
  maxUncompressedBytes: 50 * 1024 * 1024,
  maxAssetsBytes: 20 * 1024 * 1024,
  /** The store refuses a .bpk larger than this before reading it. */
  maxCompressedBytes: 51 * 1024 * 1024,
  /** Longest entry path the store accepts (bytes). */
  maxPathBytes: 256,
  /** The store refuses a manifest.json file larger than this before parsing it. */
  maxManifestFileBytes: 1024 * 1024,
  /** bathys-proto MAX_MANIFEST_BYTES: the manifest as compact JSON. */
  maxManifestBytes: 256 * 1024,
  /** Not in the spec: above this the bundle is too large for a meaningful human or LLM read. */
  reviewableMainBytes: 4 * 1024 * 1024,
  nameRe: /^[A-Za-z0-9._/-]+$/,
};

/** §3.1 asset types (v1.1 dropped ReShade `fx`); `.jpeg` is accepted wherever images are (§3.2, §6.2). */
export const ASSET_EXTENSIONS = new Set(["png", "jpg", "jpeg", "webp", "json", "cube", "txt"]);

/** Root-level files a package may contain (§3.1). */
export const ROOT_FILES = new Set(["manifest.json", "main.js", "README.md", "LICENSE", "CHANGELOG.md"]);
export const ROOT_DIRS = new Set(["assets", "i18n"]);

/**
 * Layers a manifest declares (§3.3, bathys-proto `Manifest::declared_layers`): the base layer of each
 * permission ∪ the layers its contributions imply (panels, commands, instructions and a non-empty
 * settings list → L1; looks → L0; Quick Access tabs, game-page sections and the library menu → L3),
 * plus L2 when `events` lists `gamePage.opened` and whenever L3 is declared (shim-l3 needs the shim).
 */
export function permissionsForLayers(
  perms: readonly string[], contributes: Readonly<Record<string, unknown>>, settings: readonly unknown[] = [], events: readonly string[] = [],
): string[] {
  const layers = new Set<string>();
  for (const p of perms) { const l = PERMISSION_BASE_LAYER[p]; if (l) layers.add(l); }
  for (const [kind, v] of Object.entries(contributes)) {
    const l = CONTRIBUTION_LAYER[kind];
    if (l && Array.isArray(v) && v.length) layers.add(l);
  }
  if (settings.length) layers.add("L1");
  if (events.some((e) => EVENT_NEEDS_L2.has(e)) || layers.has("L3")) layers.add("L2");
  return ["L0", "L1", "L2", "L3"].filter((l) => layers.has(l));
}

/** §3.4: label from the highest declared layer. */
export function robustness(layers: readonly string[]): "OutsideSteam" | "StableApi" | "MayPause" {
  if (layers.includes("L3")) return "MayPause";
  if (layers.includes("L2")) return "StableApi";
  return "OutsideSteam";
}
