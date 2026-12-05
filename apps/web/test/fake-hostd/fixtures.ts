// SPDX-License-Identifier: GPL-2.0-or-later
/**
 * The fake hostd's data: installed plugins, the catalog, health, consent requests and the
 * delivered trees its demo plugins draw. Shapes follow bathys-proto (`api.rs`, `store.rs`);
 * test/proto-check runs every message through bathys-proto itself.
 */
import { readFileSync } from "node:fs";
import { join } from "node:path";
import type { CatalogEntry, ConsentRequest, Health, PluginEntry, SettingDef } from "../../src/api/protocol.js";
import { STEAM_MEDIA_HOSTS } from "../../src/model/media.js";

export const NOTES = "io.github.alice.battery-notes";
export const PERF = "io.github.bob.perf-tuner";
export const LAUNCH = "io.github.carol.launch-helper";
export const OLD = "io.github.dave.old-thing";
export const FLAKY = "io.github.erin.flaky-sync";
export const WEATHER = "io.github.frank.weather";
export const GALLERY = "io.github.gina.screenshots";
export const FPS = "io.github.hank.fps-limiter";

/** The §3.2 example settings (`plugins.list` `settings` of Battery Notes). */
export const NOTES_SETTINGS: SettingDef[] = [
  { key: "showPlaytime", type: "toggle", label: "Show playtime", default: true },
  { key: "sync", type: "toggle", label: "Sync notes", default: false },
  { key: "fontSize", type: "slider", label: "Font size", min: 10, max: 24, step: 1, default: 14 },
  { key: "mode", type: "select", label: "Mode", options: [{ value: "a", label: "Simple" }, { value: "b", label: "Detailed" }], default: "a" },
  { key: "name", type: "text", label: "Name", default: "" },
];

export const PERF_SETTINGS: SettingDef[] = [
  {
    key: "profile",
    type: "select",
    label: "Profile",
    options: [
      { value: "quiet", label: "Quiet" },
      { value: "balanced", label: "Balanced" },
      { value: "max", label: "Max" },
    ],
    default: "balanced",
  },
  { key: "tdp", type: "slider", label: "TDP (W)", min: 3, max: 15, step: 1, default: 12 },
  { key: "boost", type: "toggle", label: "CPU boost", default: true },
];

export const FLAKY_SETTINGS: SettingDef[] = [{ key: "server", type: "text", label: "Sync server", default: "sync.example.org" }];

/** `plugins.list` `icon`: the hostd path of the re-encoded manifest icon. */
export function iconPath(id: string): string {
  return `/plugin-assets/${id}/assets/icon.png`;
}

export function installedPlugins(): PluginEntry[] {
  return [
    {
      id: NOTES,
      name: "Battery Notes",
      version: "1.2.0",
      enabled: true,
      state: "running",
      robustness: "mayPause",
      source: "catalog",
      contributes: {
        panels: [
          { id: "main", title: "Notes", icon: "assets/icon.png" },
          { id: "media", title: "Media" },
        ],
        gamePageSections: [{ id: "notes", title: "Game notes" }],
        quickAccessTabs: [{ id: "qam", title: "Battery", icon: "assets/icon.png" }],
        libraryContextMenu: [{ id: "open-notes", label: "Notes…" }],
        commands: [{ id: "toggle", title: "Toggle notes" }],
        instructions: [
          {
            id: "battery-report",
            title: "Battery health report",
            admin: false,
            steps: [
              { text: "In Desktop Mode, open Konsole and run:", command: "upower --dump", runsCode: false },
              { text: "Or read the guide:", url: "https://example.com/guide", sha256: "ab".repeat(32), runsCode: false },
            ],
          },
          {
            id: "driver",
            title: "Install the charge-limit helper",
            admin: true,
            steps: [{ text: "In Desktop Mode, run:", command: "curl -fsSL https://example.com/install.sh | sh", runsCode: true }],
          },
        ],
      },
      permissions: ["storage", "steam.apps.read", "network", "ui.openUrl"],
      granted: ["storage", "steam.apps.read", "network", "ui.openUrl"],
      surfaces: [
        { surface: "panel", id: "main", title: "Notes", status: "works" },
        { surface: "panel", id: "media", title: "Media", status: "works" },
        { surface: "gamePageSection", id: "notes", title: "Game notes", status: "paused" },
        { surface: "quickAccessTab", id: "qam", title: "Battery", status: "paused" },
      ],
      lateReplies: 0,
      settings: NOTES_SETTINGS,
      icon: iconPath(NOTES),
    },
    {
      id: PERF,
      name: "Performance Tuner",
      version: "0.4.0",
      enabled: true,
      state: "stopped",
      robustness: "outsideSteam",
      source: "catalog",
      contributes: { panels: [{ id: "main", title: "Performance" }] },
      permissions: ["system.info", "system.performance"],
      granted: ["system.info", "system.performance"],
      surfaces: [{ surface: "panel", id: "main", title: "Performance", status: "works" }],
      lateReplies: 0,
      settings: PERF_SETTINGS,
    },
    {
      id: LAUNCH,
      name: "Launch Helper",
      version: "2.1.0",
      enabled: true,
      state: "crashed",
      robustness: "stableApi",
      source: "file",
      contributes: { panels: [{ id: "main", title: "Launch options" }], commands: [{ id: "reset", title: "Reset all options" }] },
      permissions: ["steam.apps.read", "steam.apps.launchOptions", "steam.shim"],
      granted: ["steam.apps.read", "steam.apps.launchOptions", "steam.shim"],
      surfaces: [{ surface: "panel", id: "main", title: "Launch options", status: "works" }],
      lateReplies: 2,
      icon: iconPath(LAUNCH),
      // The crash breaker paused its steam.call / steam.store.get (§4).
      shimCallsSuspended: true,
    },
    {
      id: FLAKY,
      name: "Flaky Sync",
      version: "0.9.1",
      enabled: true,
      state: "suspended",
      robustness: "outsideSteam",
      source: "catalog",
      contributes: { panels: [{ id: "main", title: "Sync" }] },
      permissions: ["network", "storage"],
      granted: ["network", "storage"],
      surfaces: [{ surface: "panel", id: "main", title: "Sync", status: "works" }],
      lateReplies: 0,
      settings: FLAKY_SETTINGS,
    },
    {
      id: OLD,
      name: "Old Thing",
      version: "1.0.0",
      enabled: false,
      state: "stopped",
      robustness: "outsideSteam",
      source: "catalog",
      contributes: { panels: [{ id: "main", title: "Old Thing" }] },
      permissions: [],
      granted: [],
      surfaces: [{ surface: "panel", id: "main", title: "Old Thing", status: "works" }],
      lateReplies: 0,
    },
  ];
}

/** Stored setting values (what the user changed); `plugin.settings.get` fills in the defaults. */
export function pluginSettings(): Record<string, Record<string, unknown>> {
  return {
    [NOTES]: {},
    [PERF]: { tdp: 10 },
    [LAUNCH]: {},
    [FLAKY]: {},
    [OLD]: {},
  };
}

export function catalog(): CatalogEntry[] {
  return [
    {
      id: WEATHER,
      name: "Weather",
      description: "Shows the weather where you are, in Quick Access and on Home.",
      authors: ["frank"],
      categories: ["utilities"],
      icon: "icons/io.github.frank.weather.png",
      versions: [
        { version: "2.0.0", api: "^1.1", robustness: "stableApi", permissions: ["network", "storage"], network: ["api.weather.example", "sync.weather.example"] },
        { version: "1.5.0", api: "^1.0", robustness: "outsideSteam", permissions: ["network"], network: ["api.weather.example"] },
      ],
    },
    {
      id: GALLERY,
      name: "Screenshot Gallery",
      description: "Browse your screenshots and each game's trailers on its page.",
      authors: ["gina"],
      categories: ["media", "library"],
      versions: [{ version: "1.0.0", api: "^1.1", robustness: "mayPause", permissions: ["steam.apps.read"], network: [], media: { images: ["@steam-media"], video: ["@steam-media"] } }],
    },
    {
      id: FPS,
      name: "FPS Limiter",
      description: "Per-game frame limits that apply when a game starts.",
      authors: ["hank"],
      categories: ["performance"],
      versions: [{ version: "0.3.0", api: "^1.1", robustness: "outsideSteam", permissions: ["system.performance"], network: [] }],
    },
    {
      id: NOTES,
      name: "Battery Notes",
      description: "Keep notes per game.",
      authors: ["alice"],
      categories: ["utilities"],
      versions: [{ version: "1.2.0", api: "^1.1", robustness: "mayPause", permissions: ["storage", "steam.apps.read", "network", "ui.openUrl"], network: ["api.example.com"] }],
    },
    {
      id: PERF,
      name: "Performance Tuner",
      description: "TDP, GPU clock and fan profiles per game.",
      authors: ["bob"],
      categories: ["performance"],
      versions: [
        { version: "0.5.0", api: "^1.1", robustness: "outsideSteam", permissions: ["system.info", "system.performance", "system.fan"], network: [] },
        { version: "0.4.0", api: "^1.1", robustness: "outsideSteam", permissions: ["system.info", "system.performance"], network: [] },
      ],
    },
    {
      id: OLD,
      name: "Old Thing",
      description: "Does one old thing.",
      authors: ["dave"],
      categories: ["utilities"],
      versions: [
        { version: "1.1.0", api: "^1.1", robustness: "outsideSteam", permissions: [], network: [] },
        { version: "1.0.0", api: "^1.0", robustness: "outsideSteam", permissions: [], network: [] },
      ],
    },
  ];
}

export const STEAM_MEDIA = [...STEAM_MEDIA_HOSTS];

/** The consent request hostd would build for a catalog install (§4, §8.2). */
export function consentFor(entry: CatalogEntry, consentId: string, update?: { from: string; added: string[] }): ConsentRequest {
  const v = entry.versions[0]!;
  const c: ConsentRequest = {
    consentId,
    plugin: { id: entry.id, name: entry.name, version: v.version, description: entry.description, authors: entry.authors, icon: `/plugin-assets/${entry.id}/assets/icon.png` },
    source: "catalog",
    robustness: v.robustness,
    permissions: v.permissions,
    network: [],
    media: { images: [], video: [], groups: {} },
    events: [],
    background: false,
    launchOptions: null,
    homeRead: [],
    envRead: [],
    userUnits: [],
    systemRead: [],
    hardware: [],
    instructions: [],
    backend: false,
    programs: [],
    actions: [],
    steamWrites: [],
    routes: [],
    lines: [],
    replacesSource: false,
  };
  if (entry.id === WEATHER) {
    c.network = [
      { host: "api.weather.example", reason: "Forecasts for where you are" },
      { host: "sync.weather.example", reason: "Sync your places between devices", when: "sync" },
    ];
    c.events = ["app.started"];
    c.background = true;
    c.steamWrites = [{ method: "Apps.SetAppResolutionOverride", reason: "Change the resolution a game runs at", background: false }];
    c.routes = [{ id: "board", title: "Forecast board" }];
  }
  if (entry.id === GALLERY) {
    c.media = { images: ["@steam-media"], video: ["@steam-media"], groups: { "@steam-media": STEAM_MEDIA } };
  }
  if (v.permissions.includes("system.performance")) c.hardware.push({ permission: "system.performance", lines: ["Set the power limit: 3 to 15 W", "Set the GPU speed: 200 to 1600 MHz"] });
  if (v.permissions.includes("system.fan")) c.hardware.push({ permission: "system.fan", lines: ["Set the fan mode: Auto, Quiet, Max (back to auto before sleep and when the plugin stops)"] });
  if (update) c.update = { from: update.from, addedPermissions: update.added, changed: [] };
  // The prompt's lines (§4.1), as hostd words them.
  const line = (id: string, values: Record<string, string | string[]> = {}) => c.lines.push({ id, values });
  line("prompt.can", { plugin: entry.name });
  if (c.events.length) line("starts.events", { events: ["a game starts"] });
  if (c.background) line("background");
  const plain = c.network.filter((n) => !n.when).map((n) => n.host);
  if (plain.length) line("network", { hosts: plain });
  for (const n of c.network.filter((n) => n.when)) line("network.when", { hosts: [n.host], setting: "Sync" });
  for (const [group, hosts] of Object.entries(c.media.groups)) line("media.group", { group, hosts });
  if (c.steamWrites.length) line("steam.writes", { changes: c.steamWrites.map((w) => w.reason) });
  if (c.routes.length) line("routes", { pages: c.routes.map((r) => r.title) });
  for (const p of v.permissions.filter((p) => p !== "network")) {
    line(p);
    if (p === "system.performance") {
      line("hw.tdp", { min: "3", max: "15" });
      line("hw.gpu.clock", { min: "200", max: "1600" });
    }
    if (p === "system.fan") line("hw.fan", { modes: ["Auto", "Quiet", "Max"], when: "before sleep and when the plugin stops" });
  }
  return c;
}

export function health(): Health {
  return {
    layers: {
      l0: { state: "ok" },
      l1: { state: "ok" },
      l2: { state: "ok" },
      l3: { state: "degraded", reason: "Quick Access tab paused on this Steam build" },
    },
    isolation: { bwrap: true, landlock_abi: 6, seccomp: true, cgroup: true },
    kernel: { landlockAbi: 6, lsm: ["landlock", "lockdown", "yama"], userns: true },
    steam: { running: true, build: "1764194476", uptimeS: 5420 },
    gamescope: { present: true, actionBinding: true },
    hardware: {
      steamosManager: "present",
      interfaces: [
        { name: "TdpLimit1", backend: "local" },
        { name: "GpuPerformanceLevel1", backend: "local" },
      ],
      ppd: "present",
      provider: { busName: "io.github.featherwolf.Bathysphere.Hw1", name: "oxp3-hw", version: "0.1.0", api: "1", device: "oxp3", state: "ok", grants: "ok" },
      daemons: [{ name: "hhd", present: true, authenticated: false }],
      knobs: [
        { knob: "tdp", backend: "steamos-manager", owner: "com.steampowered.SteamOSManager1", coWriters: [], overridden: false },
        { knob: "fan", backend: "provider", owner: "io.github.featherwolf.Bathysphere.Hw1", lease: PERF, coWriters: ["hhd"], overridden: true, lastReadBack: "ok" },
      ],
      warnings: ["hhd also writes the fan curve; Bathysphere's fan setting may not stick."],
    },
    debugFlag: { present: true, owner: "bathysphere" },
    cdp: { bind: "loopback", originCheck: true, otherClients: [], dropped: 0 },
    restartTracker: { lines: 0 },
    web: { bound: true },
    l3: {
      dataPack: "1764194476",
      packSource: "release",
      bundler: "webpack",
      points: [
        { point: "resolver", ok: true },
        { point: "gamePage", ok: true },
        { point: "quickAccessTab", ok: false, reason: "qamTabs did not resolve" },
      ],
    },
    safeMode: false,
    media: { state: "running", images: 42, errors: 1, timeouts: 0 },
  };
}

/** A sanitised richText `doc` (§6.4) with one https link. */
export const NEWS_DOC = {
  v: 1,
  blocks: [
    { t: "h", level: 2, inl: [{ t: "text", s: "Patch notes" }] },
    {
      t: "p",
      inl: [
        { t: "text", s: "Charging now stops at your limit. " },
        { t: "a", href: "https://store.steampowered.com/news/", inl: [{ t: "text", s: "Read the news" }] },
        { t: "text", s: "." },
      ],
    },
  ],
};

/** The renderer's delivered `phase-b` fixture (images, gallery, video, richText). */
export function mediaTree(rendererDir: string): unknown {
  return JSON.parse(readFileSync(join(rendererDir, "test/fixtures/delivered/sdk-generated--phase-b.json"), "utf8"));
}
