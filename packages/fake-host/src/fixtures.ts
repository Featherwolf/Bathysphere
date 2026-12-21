// SPDX-License-Identifier: MIT
/**
 * The fake device and Steam library a plugin runs against. Everything is optional: the defaults
 * describe a handheld with Steam, two games, a logged-in user, a hardware provider (so every
 * §11 knob exists) and empty plugin data. A fixture value of `null` for a knob makes its backend
 * absent (`ENOTSUP`).
 */
import type { Json, SettingValue } from "@bathysphere/sdk";
import type { PluginCallable } from "./callable.js";

/** A file in a fixture tree: text (UTF-8), bytes, or a directory / symlink marker. */
export type FileFixture =
  | string
  | Uint8Array
  | { dir: true }
  | { symlink: string }
  | { content: string | Uint8Array; mode?: number; modifiedMs?: number };

export interface NetRequest {
  url: string;
  method: string;
  /** Headers as the host would send them (plugin headers minus dropped ones, plus the host's). */
  headers: Record<string, string>;
  body: Uint8Array;
}

export interface NetResponse {
  status?: number;
  headers?: Record<string, string | string[]>;
  /** Text (UTF-8), bytes, or any other JSON value (sent as JSON with `content-type: application/json`). */
  body?: string | Uint8Array | Json;
}

export interface NetRoute {
  /** Exact URL, or a pattern matched against the whole URL. */
  url: string | RegExp;
  /** Method to match (default: any). */
  method?: string;
  /** The response, or a function computing it. Throw a `BrokerError` (`ENET`, `ETIMEDOUT`) to fail. */
  response?: NetResponse | ((req: NetRequest) => NetResponse | Promise<NetResponse>);
  /** Fail instead of responding. */
  error?: "ENET" | "ETIMEDOUT";
  /** Delay before responding (host clock). */
  delayMs?: number;
}

export interface NetFixtures {
  /** Mock table, first match wins. Requests no route matches fail with `ENET`. */
  routes?: NetRoute[];
  /**
   * Forward allowed requests to a local server instead (`http://127.0.0.1:<port>`): the §5.4
   * checks run first, then the request goes to `<server><path and query>` with its original
   * `Host` header. Routes are tried first.
   */
  server?: string;
  /** Resolved addresses per host: a non-public one fails the fetch with `ENET`, as hostd's check does. */
  dns?: Record<string, string>;
}

export interface AppFixture {
  appid: number;
  name: string;
  installed?: boolean;
  isShortcut?: boolean;
  sizeOnDisk?: number;
  lastPlayed?: number;
  playtimeMinutes?: number;
  installDir?: string;
  buildId?: number;
  lastUpdated?: number;
  compatTool?: { name: string; perGame: boolean };
  /** Non-Steam shortcuts only. */
  shortcut?: { exe: string; startDir: string; launchOptions: string };
  /** The app's launch options text. */
  launchOptions?: string;
  /** Game files for `steam.gamefiles.*`: paths relative to the root. */
  files?: { install?: Record<string, FileFixture>; prefix?: Record<string, FileFixture> };
  /** `steam.gamefiles.fileVersion` answers per path (else the host parses the PE file). */
  fileVersions?: Record<string, { fileVersion: string; productVersion: string } | null>;
  /** What Steam's client holds of a game (`steam.apps.library`); every other field as the host's defaults. */
  library?: { tags?: number[]; reviewPct?: number; deck?: number; vrOnly?: boolean; shared?: boolean; hidden?: boolean; added?: number; cover?: string };
}

export interface SteamFixtures {
  apps?: AppFixture[];
  /** The running game (`steam.apps.current`, panels' ctx), or `null`. */
  current?: number | null;
  /** The game page on screen (`gamePage.opened`); panels' ctx prefers it over the running game. */
  gamePage?: number | null;
  /** Apps running now (`steam.apps.running`). Defaults to `[current]`. */
  running?: number[];
  user?: { steamid: string; persona: string } | null;
  /** Store tag names by id, in Steam's language (`steam.apps.library`). */
  tagNames?: Record<string, string>;
  /** Whether the Steam client runs (`session.env.read {source: "steam"}`). Default true. */
  clientRunning?: boolean;
  /** The plugin-callable allowlist (§7.2). Default: empty (every `steam.call` is `EPERM`). */
  callable?: PluginCallable;
  /** The L2 contract of the running build: method → arity. Methods missing here are `ENOTSUP`. */
  contract?: Record<string, number>;
  /** `steam.call` answers: a value, or a function of the args (throw to make Steam throw → `EINTERNAL`). */
  calls?: Record<string, unknown>;
  /** `steam.store.get` stores: plain objects read by path. */
  stores?: Record<string, unknown>;
}

export interface KnobFixtures {
  tdp?: { watts: number; min: number; max: number; effective?: number; capped?: "battery" } | null;
  gpu?: { level: string; levels: string[]; clockMhz?: number; min?: number; max?: number } | null;
  gpuPowerProfile?: { profile: string; available: string[] } | null;
  profile?: { profile: string; available: string[] } | null;
  cpuBoost?: { enabled: boolean } | null;
  chargeLimit?: { percent: number; min: number; max: number } | null;
  governor?: { governor: string; available: string[] } | null;
  energy?: { profile: string; available: string[]; held?: boolean; degraded?: string } | null;
  boost?: { mode: string; modes: string[]; watts: number; offsetW: number; min: number; max: number; offsetMax: number; effective: number } | null;
  epp?: { byType: Record<string, string>; types: string[]; available: string[] } | null;
  cpuLimits?: {
    maxPerfPct: number;
    minPerfPct: number;
    maxPerfPctMin: number;
    coreTypeMaxMhz: Record<string, number>;
    coreTypeRange: Record<string, [number, number]>;
  } | null;
  socBalance?: { balance: number; offset: number; balanceMin: number; balanceMax: number; offsetMax: number; active: boolean } | null;
  gpuRange?: { minMhz: number; maxMhz: number; floorMhz: number; ceilMhz: number } | null;
  fan?: { mode: string; modes: string[]; reverted?: string } | null;
  chargeBehaviour?: { value: string; available: string[] } | null;
}

export interface DeviceFixtures {
  vendor?: string;
  product?: string;
  board?: string;
  os?: { id: string; name: string; version: string };
  kernel?: string;
  /** The kernel's boot UUID; `system.info` `bootId` is derived from it per plugin. */
  bootUuid?: string;
  battery?: { percent: number; charging: boolean; ac: boolean } | null;
  sensors?: {
    cpuTempC?: number;
    gpu?: { busyPct?: number; curMhz?: number; actMhz?: number; reasons?: string[] };
    throttle?: { cpuMs?: number };
    fanRpm?: number;
    battery?: { drawW?: number; timeLeftMin?: number; timeToFullMin?: number };
    packageW?: number;
  };
  /** The Hw1 provider, or `null` (then `boost`, `epp`, `cpuLimits`, `socBalance`, `gpuRange`, `chargeBehaviour` and `packagePower` are absent unless set in `knobs`). */
  provider?: { name: string; version: string; device: string; api: string; state: "ok" | "unrecognised" | "revoked" | "disabled" | "grants-missing" } | null;
  knobs?: KnobFixtures;
  /** Leases held by other plugins: knob → that plugin's name (`EBUSY` naming it). */
  leases?: Record<string, string>;
  /** Make the next write of a knob read back wrong: knob → the owner to name (`EBUSY`). */
  readBack?: Record<string, string>;
  /** power-profiles-daemon or tuned runs (then `epp` is `ENOTSUP`). Default false. */
  ppdRunning?: boolean;
  conflicts?: Array<{ id: string; name: string; kind: "blocks" | "cpu"; unit?: string; active: boolean; how: string }>;
}

export interface DialogScript {
  /** `ui.confirm` answers in order (true = OK). */
  confirm?: boolean[];
  /** Whether the user presses the open button of each `ui.openUrl` sheet, in order. */
  openUrl?: boolean[];
  /** Hardware confirms (first fan mode, charge behaviour, charge limit below 80), in order. */
  hardware?: boolean[];
}

/**
 * Overrides of method implementations: a value (returned as the result) or a function of the
 * params (return the result; throw a `BrokerError` to fail with its code). They replace the
 * in-memory fake, including its state checks (activation, open surface, quotas, allowlists);
 * the method, permission, layer, params and rate-limit checks still run first.
 */
export type Responders = Record<string, unknown>;

export interface Fixtures {
  /** Initial setting values (missing keys take the manifest default). */
  settings?: Record<string, SettingValue>;
  storage?: Record<string, Json>;
  secrets?: Record<string, string>;
  /** The plugin's `files/` dir. */
  files?: Record<string, FileFixture>;
  /** Package files (merged over the plugin directory's), for `plugin.asset.read` and `asset:` artwork. */
  assets?: Record<string, string | Uint8Array>;
  /** Files under `$HOME` (`fs.home.*`), by path relative to `$HOME`. */
  home?: Record<string, FileFixture>;
  /** Files for `fs.system.*`, by absolute path. `mode` defaults to 0o644 (others may read). */
  systemFiles?: Record<string, FileFixture>;
  net?: NetFixtures;
  steam?: SteamFixtures;
  device?: DeviceFixtures;
  /** `session.env.read` sources; `steam: null` = Steam is not running (`ENOENT`). */
  env?: { session?: Record<string, string>; steam?: Record<string, string> | null };
  /** `systemd.user.units` states by unit name. */
  units?: Record<string, { load: string; active: string; file: string }>;
  /** Health of the optional layers on this device (a declared layer that is unhealthy is off). Default: healthy. */
  health?: { l2?: boolean; l3?: boolean };
  dialogs?: DialogScript;
  responders?: Responders;
}

export const DEFAULT_APPS: AppFixture[] = [
  {
    appid: 570,
    name: "Dota 2",
    installed: true,
    sizeOnDisk: 40_000_000_000,
    lastPlayed: 1_700_000_000,
    playtimeMinutes: 6000,
    installDir: "dota 2 beta",
    buildId: 14_000_000,
    lastUpdated: 1_700_000_000,
    launchOptions: "",
    files: {
      install: {
        "game/dota/gameinfo.gi": '"GameInfo"\n{\n\tgame "Dota 2"\n}\n',
      },
      prefix: {},
    },
  },
  { appid: 440, name: "Team Fortress 2", installed: false, launchOptions: "" },
];

export const DEFAULT_KNOBS: Required<KnobFixtures> = {
  tdp: { watts: 10, min: 3, max: 15 },
  gpu: { level: "auto", levels: ["auto", "low", "high", "manual"], clockMhz: 1200, min: 200, max: 1600 },
  gpuPowerProfile: { profile: "3d_full_screen", available: ["3d_full_screen", "video", "vr", "compute", "custom"] },
  profile: { profile: "balanced", available: ["power-saver", "balanced", "performance"] },
  cpuBoost: { enabled: true },
  chargeLimit: { percent: 100, min: 50, max: 100 },
  governor: { governor: "powersave", available: ["performance", "powersave"] },
  energy: { profile: "balanced", available: ["power-saver", "balanced", "performance"], held: false },
  boost: { mode: "follow", modes: ["off", "follow", "manual"], watts: 30, offsetW: 5, min: 8, max: 52, offsetMax: 20, effective: 25 },
  epp: { byType: { p: "balance_performance", e: "balance_power" }, types: ["p", "e"], available: ["performance", "balance_performance", "balance_power", "power"] },
  cpuLimits: { maxPerfPct: 100, minPerfPct: 0, maxPerfPctMin: 30, coreTypeMaxMhz: { p: 4800, e: 3600 }, coreTypeRange: { p: [400, 4800], e: [400, 3600] } },
  socBalance: { balance: 0.5, offset: 0, balanceMin: 0, balanceMax: 1, offsetMax: 5, active: true },
  gpuRange: { minMhz: 400, maxMhz: 2000, floorMhz: 200, ceilMhz: 2400 },
  fan: { mode: "auto", modes: ["auto", "quiet", "max"] },
  chargeBehaviour: { value: "auto", available: ["auto", "inhibit-charge-awake"] },
};

/** Knobs only a Hw1 provider serves (§11.2). */
export const PROVIDER_KNOBS = ["boost", "epp", "cpuLimits", "socBalance", "gpuRange", "chargeBehaviour"] as const;
