// SPDX-License-Identifier: MIT
/**
 * Shared data types: manifest (SPEC §3.2), permissions (§3.3), layers, surfaces and ctx (§5.2),
 * events (§5.2), broker results (§5.3) and the hardware surface (§11, Phase H), for host API 1.2.0.
 */

/** Any JSON value. */
export type Json = null | boolean | number | string | Json[] | { [key: string]: Json };
export type JsonObject = { [key: string]: Json };

// ---------------------------------------------------------------------------------------------
// Manifest (§3.2)

/** Permission names (§3.3), in table order. Unknown names make a manifest invalid. */
export type Permission =
  | "storage"
  | "secrets"
  | "files.plugin"
  | "notifications"
  | "network"
  | "steam.apps.read"
  | "steam.apps.launch"
  | "steam.user.read"
  | "steam.artwork"
  | "system.info"
  | "system.performance"
  | "system.battery"
  | "display.looks"
  | "clipboard.write"
  | "steam.shim"
  | "steam.apps.launchOptions"
  | "steam.gamefiles.read"
  | "steam.shortcuts.read"
  | "fs.home.read"
  | "session.env.read"
  | "systemd.user.read"
  | "system.sensors"
  | "ui.openUrl"
  | "system.power.advanced"
  | "system.fan"
  | "system.profiles"
  | "fs.system.read"
  | "steam.storage"
  | "steam.movies"
  | "system.bluetooth"
  | "steam.home";

export const PERMISSIONS: readonly Permission[] = [
  "storage",
  "secrets",
  "files.plugin",
  "notifications",
  "network",
  "steam.apps.read",
  "steam.apps.launch",
  "steam.user.read",
  "steam.artwork",
  "system.info",
  "system.performance",
  "system.battery",
  "display.looks",
  "clipboard.write",
  "steam.shim",
  "steam.apps.launchOptions",
  "steam.gamefiles.read",
  "steam.shortcuts.read",
  "fs.home.read",
  "session.env.read",
  "systemd.user.read",
  "system.sensors",
  "ui.openUrl",
  "system.power.advanced",
  "system.fan",
  "system.profiles",
  "fs.system.read",
  "steam.storage",
  "steam.movies",
  "system.bluetooth",
  "steam.home",
];

export interface PanelContribution {
  id: string;
  title: string;
  icon?: string;
}

export interface GamePageSectionContribution {
  id: string;
  title: string;
}

/** Where on a game's store page a section sits (default `bottomCenter`). */
export type StorePosition = "topLeft" | "topCenter" | "topRight" | "bottomLeft" | "bottomCenter" | "bottomRight";

/** `contributes.storePageSections[]` (host API 1.2): a section on a game's page in Steam's store (L3). */
export interface StorePageSectionContribution {
  id: string;
  title: string;
  position?: StorePosition;
}

export interface QuickAccessTabContribution {
  id: string;
  title: string;
  icon?: string;
}

export interface LibraryContextMenuContribution {
  id: string;
  label: string;
}

export interface CommandContribution {
  id: string;
  title: string;
}

export interface LookContribution {
  id: string;
  title: string;
  /** Package path of a 3D LUT (`.cube`) under `assets/`, e.g. `assets/warm.cube`. */
  lut: string;
}

/** One step of a "Run this yourself" instruction (§3.2 `contributes.instructions`). */
export interface InstructionStep {
  /** 1–500 chars, no control characters. */
  text: string;
  /** 1 B–1 KiB of printable ASCII, shown byte for byte with a Copy button. Never run by the host. */
  command?: string;
  /** An `https://` URL ≤ 512 chars of printable ASCII. */
  url?: string;
  /** 64 lowercase hex, only together with `url`. */
  sha256?: string;
}

/** A command the user runs themselves; the host shows it as a "Run this yourself" card (§8.3). */
export interface InstructionContribution {
  id: string;
  title: string;
  /** Must be true when a command needs administrator rights (hostd checks the shell words). */
  admin: boolean;
  /** 1–12 steps. */
  steps: InstructionStep[];
}

/** A full page in Steam (Phase D, §7.3) that `host.ui.navigate(path)` opens. */
export interface RouteContribution {
  id: string;
  title: string;
  /** `^/[A-Za-z0-9/:._-]{1,127}$` */
  path: string;
}

export interface Contributes {
  panels?: PanelContribution[];
  gamePageSections?: GamePageSectionContribution[];
  storePageSections?: StorePageSectionContribution[];
  quickAccessTabs?: QuickAccessTabContribution[];
  libraryContextMenu?: LibraryContextMenuContribution[];
  commands?: CommandContribution[];
  /** Start the sandbox whenever Game Mode starts and keep it running (a consent field). */
  background?: boolean;
  looks?: LookContribution[];
  /** At most 24. */
  instructions?: InstructionContribution[];
  /** Phase D: at most 8. */
  routes?: RouteContribution[];
  /** Reserved: a manifest with `themes` is refused in v1.1. */
  themes?: never;
}

export interface SettingOption {
  value: string;
  label: string;
}

interface SettingBase {
  /** `^[a-zA-Z][a-zA-Z0-9_]{0,31}$` */
  key: string;
  label: string;
}

export interface ToggleSetting extends SettingBase {
  type: "toggle";
  default: boolean;
}

export interface SliderSetting extends SettingBase {
  type: "slider";
  min: number;
  max: number;
  step: number;
  default: number;
}

export interface SelectSetting extends SettingBase {
  type: "select";
  options: SettingOption[];
  default: string;
}

export interface TextSetting extends SettingBase {
  type: "text";
  default: string;
}

export type SettingDefinition = ToggleSetting | SliderSetting | SelectSetting | TextSetting;

export type SettingValue = boolean | number | string;

/** Current settings values by key. */
export type Settings = Record<string, SettingValue>;

/** A `network` entry: an exact lowercase hostname, or one with a reason and a gating toggle. */
export type NetworkEntry =
  | string
  | {
      host: string;
      /** 1–120 chars, shown in the consent prompt. */
      reason?: string;
      /** Key of a `toggle` setting: `net.fetch` to this host is `EPERM` while it is false. */
      when?: string;
    };

/** `media` (§3.2): hosts remote images and videos may come from. `@steam-media` is a host group. */
export interface MediaHosts {
  /** At most 16 unique hostnames or `@steam-media`. */
  images?: string[];
  /** v1.1: only `@steam-media`. */
  video?: string[];
}

/** `launchOptions` (§3.2): the launch-option words the plugin may manage. */
export interface LaunchOptionsDeclaration {
  /** `name` from the host's launch-variable allowlist; `values` an anchored Rust regex. */
  vars?: Array<{ name: string; values: string }>;
  /** `value` matches `^-[A-Za-z0-9_.=-]{1,32}$`. */
  args?: Array<{ value: string }>;
}

/** `manifest.json` v1 (§3.2) with the v1.1 fields. */
export interface Manifest {
  /** Ignored by the host (editor support). */
  $schema?: string;
  manifestVersion: 1;
  /** Reverse-DNS id, `^[a-z0-9]+(\.[a-z0-9-]+){2,}$`, at most 128 chars. */
  id: string;
  /** 1–64 chars. */
  name: string;
  /** Semver 2.0. */
  version: string;
  /** 1–300 chars. */
  description: string;
  authors?: string[];
  /** SPDX licence expression. */
  license?: string;
  /** Source repository `https://` URL. */
  source?: string;
  /** Semver range of the host API that includes 1.2.0, e.g. `"^1.2"`. */
  api: string;
  /** Default `main.js`. */
  main?: string;
  icon?: string;
  categories?: string[];
  contributes?: Contributes;
  permissions?: Permission[];
  /** Hosts `net.fetch` may reach (requires permission `network`); at most 16 with `media` hostnames. */
  network?: NetworkEntry[];
  media?: MediaHosts;
  /** Events that start a stopped sandbox (each needs its permission). */
  events?: EventName[];
  launchOptions?: LaunchOptionsDeclaration;
  /** Exact paths under `$HOME` for `fs.home.*` (requires `fs.home.read`). */
  homeRead?: string[];
  /** Environment variable names for `session.env.read` (requires `session.env.read`). */
  envRead?: string[];
  /** systemd user units for `systemd.user.units` (requires `systemd.user.read`). */
  userUnits?: string[];
  /** Phase H: exact absolute paths for `fs.system.*` (requires `fs.system.read`), e.g. `/proc/cmdline`. */
  systemRead?: string[];
  /**
   * Phase D: reviewed Steam writes `host.steam.call` may make (requires `steam.shim`, §7.2): each after a user action
   * or from an open surface, or with `background` at any time. Consent shows each by its reviewed reason.
   */
  steamWrites?: { method: string; background?: boolean }[];
  settings?: SettingDefinition[];
  /** Reserved; absent or `"sandboxed"`. */
  tier?: "sandboxed";
}

// ---------------------------------------------------------------------------------------------
// Runtime

export type LayerName = "l0" | "l1" | "l2" | "l3";

/** Which layers are available to this plugin on this device right now. */
export interface Layers {
  l0: boolean;
  l1: boolean;
  l2: boolean;
  l3: boolean;
}

/** Surfaces a plugin contributes and renders into (§5.2). */
export type SurfaceKind = "panel" | "gamePageSection" | "storePageSection" | "quickAccessTab" | "route";

export const SURFACE_KINDS: readonly SurfaceKind[] = ["panel", "gamePageSection", "storePageSection", "quickAccessTab", "route"];

/** `surface` of invokes and tree pushes: a contributed surface or a modal (§5.2). */
export type InvokeSurface = SurfaceKind | "modal";

/**
 * Game the user is looking at, for game-page sections and library context menus (§5.2):
 * `{appid, name, isShortcut, installed}`.
 */
export interface GameCtx {
  appid: number;
  name: string;
  /** True for a non-Steam shortcut. */
  isShortcut: boolean;
  installed: boolean;
}

/**
 * Ctx of panels, quick access tabs and commands (§5.2): the game page on screen, else the running
 * game, else no `appid`. Never Bathysphere Home's own shortcut.
 */
export interface AppCtx {
  appid?: number;
}

// ---------------------------------------------------------------------------------------------
// Events (§5.2)

export type EmptyPayload = Record<string, never>;

/** Event names and payloads a plugin can listen for with `host.events.on`. */
export interface EventMap {
  "app.started": { appid: number };
  "app.stopped": { appid: number };
  "gamePage.opened": { appid: number };
  "session.resume": EmptyPayload;
  "session.suspend": EmptyPayload;
  "overlay.shown": EmptyPayload;
  "overlay.hidden": EmptyPayload;
  "battery.changed": { percent: number; charging: boolean; ac: boolean };
  "power.ac": { online: boolean };
  "steam.apps.running": { appids: number[] };
  /** Phase H: a hardware knob changed (lease ended, rule applied, read-back mismatch, provider report). */
  "hardware.changed": { knob: HardwareKnob; reason: HardwareChangeReason };
}

export type EventName = keyof EventMap;

export const EVENT_NAMES: readonly EventName[] = [
  "app.started",
  "app.stopped",
  "gamePage.opened",
  "session.resume",
  "session.suspend",
  "overlay.shown",
  "overlay.hidden",
  "battery.changed",
  "power.ac",
  "steam.apps.running",
  "hardware.changed",
];

/** The permission each event needs (§5.2 table); `null` = none. */
export const EVENT_PERMISSIONS: Readonly<Record<EventName, Permission | null>> = {
  "app.started": "steam.apps.read",
  "app.stopped": "steam.apps.read",
  "gamePage.opened": "steam.apps.read",
  "session.resume": null,
  "session.suspend": null,
  "overlay.shown": null,
  "overlay.hidden": null,
  "battery.changed": "system.info",
  "power.ac": "system.info",
  "steam.apps.running": "steam.apps.read",
  "hardware.changed": "system.info",
};

// ---------------------------------------------------------------------------------------------
// Broker results (§5.3)

export interface PluginInfo {
  id: string;
  version: string;
  /** Always `"(virtual)"`: plugins never see host paths. */
  dataDir: string;
  /** Layers on for this plugin now (declared, enabled, healthy). */
  layers: Layers;
}

export interface AppSummary {
  appid: number;
  name: string;
  /** Non-Steam shortcuts (listed only with `steam.shortcuts.read`) are always `true`. */
  installed: boolean;
  /** Bytes. */
  sizeOnDisk?: number;
  /** Unix seconds. */
  lastPlayed?: number;
  playtimeMinutes?: number;
}

/** A game of the user's library as Steam's client holds it (§5.3 `steam.apps.library`). */
export interface LibraryGame {
  appid: number;
  name: string;
  installed: boolean;
  /** Store tag ids, strongest first. */
  tags: number[];
  /** Percent of positive reviews, when the store has a score. */
  reviewPct?: number;
  /** Steam Deck rating: 0 unknown, 1 unsupported, 2 playable, 3 verified. */
  deck: number;
  vrOnly: boolean;
  /** Shared through Steam Family, not the user's own. */
  shared: boolean;
  /** In the user's hidden collection. */
  hidden: boolean;
  /** When the user got it, Unix seconds. */
  added?: number;
  /** Unix seconds. */
  lastPlayed?: number;
  playtimeMinutes?: number;
  /** The portrait cover on Steam's image server. */
  cover?: string;
}

/** One page of `steam.apps.library`. */
export interface LibraryPage {
  games: LibraryGame[];
  /** Tag names in Steam's language, by tag id. */
  tagNames: Record<string, string>;
  /** Pass as `after` for the next page; absent on the last. */
  next?: number;
}

/** The effective compatibility tool of an app (§5.3 `steam.apps.details`). */
export interface CompatTool {
  /** The tool's internal name, e.g. `proton_9`. */
  name: string;
  /** True when set for this game; false when it is Steam's default (mapping `"0"`). */
  perGame: boolean;
}

/** A non-Steam shortcut's launch fields (only with `steam.shortcuts.read`). */
export interface ShortcutInfo {
  exe: string;
  startDir: string;
  launchOptions: string;
}

export interface AppDetails {
  appid: number;
  name: string;
  installed: boolean;
  /** True for a non-Steam shortcut. */
  isShortcut: boolean;
  /** The directory name under `steamapps/common/`, not a path. */
  installDir?: string;
  sizeOnDisk?: number;
  buildId?: number;
  /** Unix seconds. */
  lastUpdated?: number;
  compatTool?: CompatTool;
  /** Only for shortcuts and only with `steam.shortcuts.read`. */
  shortcut?: ShortcutInfo;
}

export interface RunningApp {
  appid: number;
  name: string;
}

export interface SteamUser {
  /** SteamID64 as a decimal string (it does not fit a JS number exactly). */
  steamid: string;
  persona: string;
}

export type ArtworkKind = "grid" | "hero" | "logo" | "icon" | "wide";

/** What `host.steam.storage` reads and clears: compiled shaders, or Proton prefixes (which may hold saves). */
export type StorageKind = "shaderCache" | "compatData";

/** An app's bytes of a {@link StorageKind}. */
export interface AppStorage {
  appid: number;
  bytes: number;
}

/** A paired Bluetooth device (`host.system.bluetooth.get`). */
export interface BluetoothDevice {
  /** `AA:BB:CC:DD:EE:FF`. */
  address: string;
  name: string;
  /** BlueZ's icon name (`input-gaming`, `audio-headset`, ...), `""` when it has none. */
  icon: string;
  connected: boolean;
  /** Battery percent, when the device reports one. */
  battery?: number;
}

/** `host.system.bluetooth.get`: `available` is false without BlueZ or an adapter. */
export interface BluetoothState {
  available: boolean;
  powered: boolean;
  devices: BluetoothDevice[];
}

/** Steam's animations `host.steam.movies` changes. */
export type SteamMovie = "boot" | "suspend" | "throbber";

/** Warnings of `steam.apps.launchOptions.get` (§5.3). */
export type LaunchOptionsWarning = "unparsed" | "wrapper" | "tail" | "fromFile";

export interface LaunchOptions {
  /** The app's whole launch-options string. */
  text: string;
  /** Declared vars and args present in `text`. */
  managed: { vars: Record<string, string>; args: string[] };
  warnings: LaunchOptionsWarning[];
}

/** Changes for `steam.apps.launchOptions.set`: only manifest-declared vars and args. */
export interface LaunchOptionsChange {
  /** New value per declared var, or `null` to remove it. */
  vars?: Record<string, string | null>;
  args?: { add?: string[]; remove?: string[] };
}

/** `root` of `steam.gamefiles.*`: the app's install dir or its Proton prefix (`compatdata/<appid>/pfx`). */
export type GameFilesRoot = "install" | "prefix";

export interface GameFile {
  /** Relative to the root, `/`-separated. */
  path: string;
  size: number;
}

export interface GameFilesFindResult {
  /** Sorted by `path`. */
  files: GameFile[];
  /** True when `max` entries or the 5 s time limit stopped the walk. */
  truncated: boolean;
}

export interface GameFilesReadResult<D = string> {
  data: D;
  encoding: FsEncoding;
  /** Where the returned bytes start. */
  offset: number;
  /** The file's size. */
  size: number;
}

/** PE `VS_FIXEDFILEINFO` versions as `"a.b.c.d"`. */
export interface FileVersion {
  fileVersion: string;
  productVersion: string;
}

export interface BatteryState {
  /** Integer 0–100. */
  percent: number;
  /** Status Charging. */
  charging: boolean;
  /** External power online. */
  ac: boolean;
}

export interface SystemInfo {
  /** DMI strings (`""` when unreadable). */
  vendor: string;
  product: string;
  board: string;
  os: { id: string; name: string; version: string };
  kernel: string;
  /** 32 hex; changes every boot and differs between plugins. */
  bootId: string;
  battery: BatteryState | null;
  steamos: boolean;
}

/** `system.sensors.read` (§5.3); fields the device does not expose are absent. */
export interface SensorReadings {
  /** CPU package temperature. */
  cpuTempC?: number;
  gpu?: {
    busyPct?: number;
    /** Only with `gpuClocks: true` while a surface of the plugin is open. */
    curMhz?: number;
    actMhz?: number;
    reasons?: string[];
  };
  /** Cumulative package throttle time in ms. */
  throttle?: { cpuMs?: number };
  fanRpm?: number;
  battery?: {
    /** W, positive while discharging. */
    drawW?: number;
    timeLeftMin?: number;
    timeToFullMin?: number;
  };
  /** Phase H: CPU package power in W (0.1 W, ≥ 1 s window); only with a Hw1 provider and `system.power.advanced`. */
  packageW?: number;
}

export interface TdpInfo {
  watts: number;
  min: number;
  max: number;
  /** Phase H: the value a provider holds while it caps the target on battery (§11.4). */
  effective?: number;
  capped?: "battery";
}

export interface GpuInfo {
  level: string;
  levels: string[];
  clockMhz?: number;
  min?: number;
  max?: number;
}

export interface PerformanceProfileInfo {
  profile: string;
  available: string[];
}

export interface ChargeLimitInfo {
  percent: number;
  min: number;
  max: number;
}

export interface CpuBoostInfo {
  enabled: boolean;
}

/** One other power manager found on the device (§5.3 `system.power.conflicts`). */
export interface PowerConflict {
  /** Host table id (`thermald`, `power-profiles-daemon`, `hhd`, …, or `som-remote:<bus name>`). */
  id: string;
  name: string;
  /** `"blocks"`: would fight power limits; `"cpu"`: changes CPU energy policy. */
  kind: "blocks" | "cpu";
  /** The systemd unit, if any. */
  unit?: string;
  /** Whether it runs now. */
  active: boolean;
  /** Plain-words guidance (≤ 300 chars). */
  how: string;
}

// ---------------------------------------------------------------------------------------------
// Hardware (§11, Phase H)

/** Knob ids of §11.2. */
export type HardwareKnob =
  | "tdp"
  | "gpu"
  | "gpuPowerProfile"
  | "profile"
  | "cpuBoost"
  | "chargeLimit"
  | "governor"
  | "energy"
  | "boost"
  | "epp"
  | "cpuLimits"
  | "socBalance"
  | "gpuRange"
  | "fan"
  | "chargeBehaviour"
  | "packagePower";

/** Knobs with at most one owning plugin (§4 hardware leases); `system.hardware.release` takes these. */
export type LeasedKnob = "governor" | "energy" | "boost" | "epp" | "cpuLimits" | "socBalance" | "gpuRange" | "fan" | "chargeBehaviour";

export const LEASED_KNOBS: readonly LeasedKnob[] = ["governor", "energy", "boost", "epp", "cpuLimits", "socBalance", "gpuRange", "fan", "chargeBehaviour"];

/** `hardware.changed` reasons (§5.2). */
export type HardwareChangeReason =
  | "lease-ended"
  | "rule"
  | "not-applied"
  | "changed"
  | "available"
  | "unavailable"
  | "reasserted-ac"
  | "reasserted-resume"
  | "overridden"
  | "capped-battery"
  | "raised-with-sustained"
  | "reverted-temperature"
  | "reverted-sensor"
  | "reverted-sleep"
  | "reverted-disconnect"
  | "reverted-stop";

/** The Hw1 provider hostd uses, if any (`system.hardware.get`). */
export interface HardwareProvider {
  name: string;
  version: string;
  device: string;
  api: string;
  state: "ok" | "unrecognised" | "revoked" | "disabled" | "grants-missing";
}

/** One knob in `system.hardware.get`. */
export interface KnobStatus {
  knob: HardwareKnob;
  /** `steamos-manager`, `steamos-manager-remote:<bus name>`, `ppd`, `tuned-ppd`, `provider` or `none`. */
  backend: string;
  available: boolean;
  /** `self`: this plugin holds the lease. */
  owner: "steam" | "self" | "other" | "none";
  /** The lease holder's plugin name (leased knobs with a holder only). */
  lease?: string;
  overridden: boolean;
  lastReadBack?: "ok" | "mismatch";
  /** Why the knob is unavailable. */
  reason?: string;
}

export interface HardwareState {
  provider: HardwareProvider | null;
  knobs: KnobStatus[];
}

export interface GpuPowerProfileInfo {
  profile: string;
  available: string[];
}

/** The GPU clock range used while the GPU level is `auto`: `floorMhz ≤ minMhz ≤ maxMhz ≤ ceilMhz`. */
export interface GpuRangeInfo {
  minMhz: number;
  maxMhz: number;
  floorMhz: number;
  ceilMhz: number;
}

export interface GpuRangeSettings {
  minMhz: number;
  maxMhz: number;
}

export interface GovernorInfo {
  governor: string;
  available: string[];
}

/** power-profiles-daemon (or tuned-ppd) profile holds. */
export interface EnergyInfo {
  profile: string;
  available: string[];
  /** True while this plugin holds a profile. */
  held: boolean;
  /** The daemon's `PerformanceDegraded` reason. */
  degraded?: string;
}

/** PL2 boost (Hw1 `PowerLimits1`). */
export interface BoostInfo {
  mode: string;
  modes: string[];
  watts: number;
  offsetW: number;
  min: number;
  max: number;
  offsetMax: number;
  /** The PL2 the provider holds now. */
  effective: number;
}

/** `system.boost.set`: `watts` only with `manual` (in `[min, max]`), `offsetW` only with `follow` (in `[0, offsetMax]`). */
export interface BoostSettings {
  mode: string;
  watts?: number;
  offsetW?: number;
}

/** Energy performance preference per core type (Hw1 `CpuEnergy1`). */
export interface EppInfo {
  byType: Record<string, string>;
  types: string[];
  available: string[];
}

export interface CpuLimitsInfo {
  maxPerfPct: number;
  minPerfPct: number;
  maxPerfPctMin: number;
  coreTypeMaxMhz: Record<string, number>;
  coreTypeRange: Record<string, [number, number]>;
}

/** `system.cpuLimits.set`: at least one field. */
export interface CpuLimitsChange {
  maxPerfPct?: number;
  /** Only on AC (else `EBUSY`), at most min(50, `maxPerfPct`). */
  minPerfPct?: number;
  coreTypeMaxMhz?: Record<string, number>;
}

export interface SocBalanceInfo {
  balance: number;
  offset: number;
  balanceMin: number;
  balanceMax: number;
  offsetMax: number;
  /** False while the platform profile is not `balanced` (the value is held and applied when it is). */
  active: boolean;
}

export interface SocBalanceSettings {
  balance: number;
  offset: number;
}

export interface ChargeBehaviourInfo {
  value: string;
  available: string[];
}

export interface FanInfo {
  /** The current mode, as read back: one of `modes`, or `"manual"` (read-only, never in `modes`). */
  mode: string;
  /** The modes `system.fan.set` accepts on this device. */
  modes: string[];
  /** Set after a provider revert. */
  reverted?: "temperature" | "sensor" | "sleep" | "disconnect" | "stop";
}

/** When a `system.profiles` rule applies; no two rules share a `when`. */
export interface HardwareRuleWhen {
  app?: number;
  power?: "ac" | "battery";
  /** 5–50. */
  batteryBelow?: number;
}

/** The knobs a rule sets (at least one), shaped as the params of their set methods. */
export interface HardwareRuleSet {
  boost?: BoostSettings;
  energy?: string;
  epp?: Record<string, string>;
  cpuLimits?: CpuLimitsChange;
  socBalance?: SocBalanceSettings;
  gpuRange?: GpuRangeSettings;
  fan?: string;
  chargeBehaviour?: string;
}

/** A hardware rule hostd applies on app, power-source, battery-level and resume changes (§11.8). */
export interface HardwareRule {
  /** `^[a-z0-9][a-z0-9-]{0,47}$`, unique. */
  id: string;
  when: HardwareRuleWhen;
  set: HardwareRuleSet;
}

export interface HardwareProfiles {
  rules: HardwareRule[];
  active: {
    /** The rule that won last. */
    rule: string | null;
    /** Refusals at apply time. */
    failed: Array<{ knob: HardwareKnob; code: string; message: string }>;
  };
}

/** `source` of `session.env.read`. */
export type EnvSource = "session" | "steam";

/** An action of `host.ui.ref` on a node of an element tree (Phase D, §6.8 rule 11). */
export type RefOp =
  | "focus"
  | "blur"
  | "scrollIntoView"
  | "scrollTo"
  | "scrollBy"
  | "play"
  | "pause"
  | "showPopover"
  | "hidePopover"
  | "requestFullscreen"
  | "exitFullscreen";

/** `host.ui.ref`'s arguments: `block`, `inline` and `behavior` for `scrollIntoView`, `left`, `top` and `behavior` for `scrollTo` and `scrollBy`. */
export interface RefArgs {
  block?: "start" | "center" | "end" | "nearest";
  inline?: "start" | "center" | "end" | "nearest";
  behavior?: "auto" | "instant" | "smooth";
  left?: number;
  top?: number;
}

/** One declared unit of `systemd.user.units`, as systemd reports it. */
export interface UserUnit {
  unit: string;
  /** LoadState. */
  load: string;
  /** ActiveState. */
  active: string;
  /** UnitFileState, `""` when none. */
  file: string;
}

/** `actions.run` (Phase D, §12): the action's exit code and output. */
export interface ActionResult {
  code: number;
  /** At most 64 KiB. */
  stdout: string;
  /** At most 64 KiB. */
  stderr: string;
  /** stdout or stderr was cut. */
  truncated: boolean;
}

export type FsEncoding = "utf8" | "base64";

/** One entry of `fs.list` (`bathys_proto::rpc::broker::FsEntry`). */
export interface FsEntry {
  /** File or directory name (not a path). */
  name: string;
  /** True for a directory. */
  dir: boolean;
  /** Size in bytes (0 for directories). */
  size: number;
}

/** Result of `fs.stat`, `fs.home.stat` and `steam.gamefiles.stat`. */
export interface FsStat {
  /** True for a directory. */
  dir: boolean;
  /** Size in bytes. */
  size: number;
  /** Last modification, Unix milliseconds. */
  modifiedMs: number;
}

/** Raw `net.fetch` result as the broker returns it; `host.net.fetch` wraps it in a `FetchResponse`. */
export interface RawFetchResult {
  status: number;
  headers?: Record<string, string | string[]> | Array<[string, string]>;
  body?: string;
  bodyEncoding?: FsEncoding;
  /** With `saveTo`: where the body went (then `body` is `""`). */
  saved?: { path: string; size: number };
}
