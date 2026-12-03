// SPDX-License-Identifier: GPL-2.0-or-later
/**
 * hostd WebSocket API shapes (SPEC §8.2) as the web UI uses them, transcribed from
 * `bathys_proto::api` (and `store`, `manifest`, `layers`). Field names, optionality and enum values
 * follow the Rust types, which are strict (`deny_unknown_fields`). test/proto-check runs every
 * message of the fake hostd through bathys-proto itself.
 */

export type PluginId = string;
export type Robustness = "outsideSteam" | "stableApi" | "mayPause";
export type PluginState = "running" | "stopped" | "crashed" | "suspended" | "revoked";
export type PackageSource = "catalog" | "file";
export type SurfaceKind = "panel" | "gamePageSection" | "quickAccessTab";
export type Surface = SurfaceKind | "modal";
export type SurfaceStatus = "works" | "paused" | "unavailable";
export type LayerState = "ok" | "degraded" | "off" | "unavailable";

/** §8.2 error codes (§5.2 set) plus the client's own transport codes. */
export interface ErrorBody {
  code: string;
  message: string;
}

// --- envelopes ------------------------------------------------------------------------------

export interface Request {
  id: number;
  op: string;
  p: Record<string, unknown>;
}

export type Response = { id: number; ok: true; v: unknown } | { id: number; ok: false; e: ErrorBody };

export interface Push {
  ev: string;
  p: Record<string, unknown>;
}

// --- hello ----------------------------------------------------------------------------------

export interface HelloParams {
  client: "web";
  version: string;
}

export interface HelloResult {
  hostVersion: string;
  api: string;
  trusted: boolean;
}

// --- plugins --------------------------------------------------------------------------------

export interface PanelDef {
  id: string;
  title: string;
  icon?: string;
}
export interface GamePageSectionDef {
  id: string;
  title: string;
}
export interface QuickAccessTabDef {
  id: string;
  title: string;
  icon?: string;
}
export interface MenuEntryDef {
  id: string;
  label: string;
}
export interface CommandDef {
  id: string;
  title: string;
}
export interface LookDef {
  id: string;
  title: string;
  lut: string;
}
export interface StepView {
  text: string;
  command?: string;
  url?: string;
  sha256?: string;
  runsCode: boolean;
}
export interface InstructionView {
  id: string;
  title: string;
  admin: boolean;
  steps: StepView[];
}
/** `contributes` as `plugins.list` shows it (empty lists and `background: false` are omitted). */
export interface ContributesView {
  panels?: PanelDef[];
  gamePageSections?: GamePageSectionDef[];
  quickAccessTabs?: QuickAccessTabDef[];
  libraryContextMenu?: MenuEntryDef[];
  commands?: CommandDef[];
  background?: boolean;
  looks?: LookDef[];
  instructions?: InstructionView[];
}

export interface SurfaceEntry {
  surface: SurfaceKind;
  id: string;
  title: string;
  status: SurfaceStatus;
}

/** A manifest setting (§3.2 `settings`). */
export type SettingDef =
  | { key: string; type: "toggle"; label: string; default: boolean }
  | { key: string; type: "slider"; label: string; min: number; max: number; step: number; default: number }
  | { key: string; type: "select"; label: string; options: { value: string; label: string }[]; default: string }
  | { key: string; type: "text"; label: string; default: string };

export interface PluginEntry {
  id: PluginId;
  name: string;
  version: string;
  enabled: boolean;
  state: PluginState;
  robustness: Robustness;
  source: PackageSource;
  contributes: ContributesView;
  permissions: string[];
  granted: string[];
  surfaces: SurfaceEntry[];
  lateReplies: number;
  /**
   * Not in §8.2 v1.1 (bathys-proto's `PluginEntry` has no such field): the manifest's `settings`.
   * The web UI uses it when a hostd sends it and otherwise builds the form from the values alone.
   */
  settings?: SettingDef[];
}

export interface LogEntry {
  ts: number;
  level: "error" | "warn" | "info" | "debug";
  msg: string;
}

// --- consent --------------------------------------------------------------------------------

export interface ConsentRequest {
  consentId: string;
  plugin: { id: PluginId; name: string; version: string; description: string; authors: string[]; icon?: string };
  source: PackageSource;
  sha256?: string;
  robustness: Robustness;
  permissions: string[];
  network: { host: string; reason?: string; when?: string }[];
  media: { images: string[]; video: string[]; groups: Record<string, string[]> };
  events: string[];
  background: boolean;
  launchOptions: { vars: { name: string; values: string }[]; args: string[] } | null;
  homeRead: string[];
  envRead: string[];
  userUnits: string[];
  systemRead: string[];
  hardware: { permission: string; lines: string[] }[];
  instructions: { id: string; title: string; admin: boolean; runsCode: boolean }[];
  update?: { from: string; addedPermissions: string[]; changed: string[] };
  replacesSource: boolean;
}

/** `update.apply` / `plugin.rollback` result. */
export interface MaybeConsent {
  consent?: ConsentRequest;
}

export interface UpdateInfo {
  id: PluginId;
  from: string;
  to: string;
  needsConsent: boolean;
}

// --- store ----------------------------------------------------------------------------------

export interface CatalogVersion {
  version: string;
  api: string;
  robustness: Robustness;
  permissions: string[];
  network: string[];
  media?: { images?: string[]; video?: string[] };
}

export interface CatalogEntry {
  id: PluginId;
  name: string;
  description: string;
  authors: string[];
  categories: string[];
  icon?: string;
  /** Newest first. */
  versions: CatalogVersion[];
}

export interface StoreCatalogResult {
  plugins: CatalogEntry[];
  fetchedAt: number | null;
}

// --- surfaces -------------------------------------------------------------------------------

export interface SurfaceOpenResult {
  inst: number;
  tree: unknown;
}

export interface SurfaceTreePush {
  plugin: PluginId;
  surface: Surface;
  id: string;
  inst?: number;
  tree: unknown;
}

export interface ToastPush {
  plugin: PluginId;
  pluginName: string;
  title: string;
  body?: string;
}

export interface DialogOpenPush {
  dialogId: string;
  plugin: PluginId;
  pluginName: string;
  kind: "confirm" | "details" | "openUrl" | "hardware";
  over?: string;
  title: string;
  body?: string;
  lines?: string[];
  ok?: string;
  cancel?: string;
  destructive?: boolean;
  url?: string;
  domain?: string;
  knob?: string;
  confirm?: boolean;
}

export interface ModalOpenPush {
  plugin: PluginId;
  pluginName: string;
  modalId: string;
  surface: SurfaceKind;
  id: string;
  inst: number;
  tree: unknown;
}

export interface ModalClosedPush {
  plugin: PluginId;
  modalId: string;
}

// --- health ---------------------------------------------------------------------------------

export interface LayerHealth {
  state: LayerState;
  reason?: string;
}

export interface HostKnob {
  knob: string;
  backend: string;
  owner: string;
  lease?: string;
  coWriters: string[];
  overridden: boolean;
  lastReadBack?: "ok" | "mismatch";
}

export interface Health {
  layers: { l0: LayerHealth; l1: LayerHealth; l2: LayerHealth; l3: LayerHealth };
  isolation: { bwrap: boolean; landlock_abi?: number | null; seccomp: boolean; cgroup: boolean; reason?: string } | null;
  kernel: { landlockAbi: number | null; lsm: string[]; userns: boolean };
  steam: { running: boolean; build?: string; uptimeS?: number };
  gamescope: { present: boolean; actionBinding: boolean };
  hardware: {
    steamosManager: "present" | "absent";
    interfaces: { name: string; backend: "local" | "remote"; owner?: string }[];
    ppd: "present" | "absent" | "unauthorized";
    provider: {
      busName: string;
      name: string;
      version: string;
      api: string;
      device: string;
      state: string;
      grants: "ok" | "partial" | "missing";
    } | null;
    daemons: { name: string; present: boolean; authenticated: boolean }[];
    knobs: HostKnob[];
  };
  debugFlag: { present: boolean; owner: "bathysphere" | "decky" | "user" | "none" };
  cdp: { bind: "loopback" | "any" | "foreign" | "closed" | "unknown"; originCheck: boolean | null; otherClients: string[]; dropped: number };
  restartTracker: { lines: number };
  web: { bound: boolean };
  l3: {
    dataPack: string | null;
    packSource?: "release" | "developer";
    bundler?: "webpack" | "vite";
    points: { point: string; ok: boolean; reason?: string }[];
  };
  safeMode: boolean;
}

// --- remote ---------------------------------------------------------------------------------

export interface RemotePairComplete {
  deviceId: string;
  token: string;
}

export interface RemoteDevice {
  deviceId: string;
  name: string;
  pairedAt: number;
  lastSeen?: number;
}

/** `settings.get`: dotted keys (§4) → values. */
export type HostSettingsView = Record<string, unknown>;

/** Push names of §8.2. */
export const PUSHES = [
  "surface.tree",
  "toast",
  "plugins.changed",
  "health.changed",
  "consent.request",
  "overlay.visibility",
  "dialog.open",
  "dialog.closed",
  "modal.open",
  "modal.closed",
  "doctor.progress",
  "hardware.changed",
  "consent.resolved",
] as const;
export type PushName = (typeof PUSHES)[number];
