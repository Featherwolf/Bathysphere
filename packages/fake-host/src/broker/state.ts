// SPDX-License-Identifier: MIT
/** The fake host's world: plugin data, the Steam library, the device. Built from fixtures. */
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import type { Json } from "@bathysphere/sdk";
import type { PluginCallable } from "../callable.js";
import {
  DEFAULT_APPS,
  DEFAULT_KNOBS,
  PROVIDER_KNOBS,
  type AppFixture,
  type DeviceFixtures,
  type FileFixture,
  type Fixtures,
  type KnobFixtures,
  type NetFixtures,
} from "../fixtures.js";
import { relPathProblem, utf8 } from "../rules.js";
import { PROTO_TABLES } from "../tables.js";

/** A file in an in-memory tree. */
export type MemNode = { kind: "file"; bytes: Uint8Array; mode: number; modifiedMs: number } | { kind: "dir"; modifiedMs: number } | { kind: "symlink"; target: string };

/** An in-memory file tree (home, system files, game files) keyed by `/`-separated path. */
export class MemTree {
  readonly nodes = new Map<string, MemNode>();

  constructor(files: Record<string, FileFixture> | undefined, now: number) {
    for (const [p, f] of Object.entries(files ?? {})) this.put(p, f, now);
  }

  put(path: string, f: FileFixture, now: number): void {
    const clean = path.replace(/^\/+/, "").replace(/\/+$/, "");
    let node: MemNode;
    if (typeof f === "string") node = { kind: "file", bytes: utf8(f), mode: 0o644, modifiedMs: now };
    else if (f instanceof Uint8Array) node = { kind: "file", bytes: f, mode: 0o644, modifiedMs: now };
    else if ("dir" in f) node = { kind: "dir", modifiedMs: now };
    else if ("symlink" in f) node = { kind: "symlink", target: f.symlink };
    else node = { kind: "file", bytes: typeof f.content === "string" ? utf8(f.content) : f.content, mode: f.mode ?? 0o644, modifiedMs: f.modifiedMs ?? now };
    this.nodes.set(clean, node);
    // Parents are directories.
    const segs = clean.split("/");
    for (let i = 1; i < segs.length; i++) {
      const parent = segs.slice(0, i).join("/");
      if (!this.nodes.has(parent)) this.nodes.set(parent, { kind: "dir", modifiedMs: now });
    }
  }

  /**
   * Looks a path up like `openat2(RESOLVE_NO_SYMLINKS)`: a symlink anywhere on the path is
   * `symlink`, a missing component `missing`.
   */
  resolve(path: string): MemNode | "missing" | "symlink" {
    const clean = path.replace(/^\/+/, "").replace(/\/+$/, "");
    const segs = clean.split("/");
    for (let i = 1; i <= segs.length; i++) {
      const p = segs.slice(0, i).join("/");
      const n = this.nodes.get(p);
      if (!n) return "missing";
      if (n.kind === "symlink") return "symlink";
      if (i < segs.length && n.kind !== "dir") return "missing";
    }
    return this.nodes.get(clean)!;
  }

  /** Direct children of `dir` ("" = the root). */
  children(dir: string): Array<[string, MemNode]> {
    const prefix = dir === "" ? "" : `${dir}/`;
    const out: Array<[string, MemNode]> = [];
    for (const [p, n] of this.nodes) {
      if (p.startsWith(prefix) && p.length > prefix.length && !p.slice(prefix.length).includes("/")) out.push([p.slice(prefix.length), n]);
    }
    return out.sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0));
  }
}

export type KnobState = { [K in keyof KnobFixtures]: NonNullable<KnobFixtures[K]> | null };

export interface AppState extends AppFixture {
  installed: boolean;
  isShortcut: boolean;
  launchOptions: string;
  tree: { install: MemTree; prefix: MemTree };
}

/** Everything the in-memory fakes keep. Tests may read and change it (`host.state`). */
export class BrokerState {
  readonly storage = new Map<string, Json>();
  readonly secrets = new Map<string, string>();
  /** The plugin's `files/` directory (a temp dir on disk). */
  readonly filesDir: string;
  /** The package directory (`plugin.asset.read`, `asset:` artwork). */
  readonly pluginDir: string;
  readonly home: MemTree;
  readonly systemFiles: MemTree;
  readonly apps = new Map<number, AppState>();
  current: number | null;
  gamePage: number | null;
  running: number[];
  user: { steamid: string; persona: string } | null;
  clientRunning: boolean;
  tagNames: Record<string, string>;
  /** The home suggestion (`steam.home.suggest`): the game and its line. */
  homeSuggestion: { appid: number; text: string } | null = null;
  callable: PluginCallable;
  contract: Record<string, number>;
  steamCalls: Record<string, unknown>;
  stores: Record<string, unknown>;
  /** Live registrations (`steam.call` of a `register` entry) by handle; `FakeHost.steamCallback` calls them back. */
  readonly registrations = new Map<number, { method: string; args: unknown[] }>();
  lastRegistration = 0;
  readonly device: Required<Omit<DeviceFixtures, "knobs" | "leases" | "readBack" | "provider" | "battery">> & {
    provider: DeviceFixtures["provider"];
    battery: DeviceFixtures["battery"];
  };
  readonly knobs: KnobState;
  /** Leases: knob → holder (`self` = this plugin, else the other plugin's name). */
  readonly leases = new Map<string, string>();
  /** Knob values recorded before this plugin's first write (restored on release). */
  readonly restore = new Map<string, unknown>();
  readonly readBack: Map<string, string>;
  /** Hardware confirms the user accepted, per knob. */
  readonly confirmed = new Set<string>();
  profiles: { rules: unknown[]; active: { rule: string | null; failed: unknown[] } } = { rules: [], active: { rule: null, failed: [] } };
  readonly env: { session: Record<string, string>; steam: Record<string, string> | null };
  readonly units: Record<string, { load: string; active: string; file: string }>;
  readonly net: NetFixtures;
  /** Artwork set by the plugin: `${appid}:${kind}` → bytes. */
  readonly artwork = new Map<string, { source: string; bytes: Uint8Array }>();
  /** `steam.storage.*`: each kind's apps and bytes. */
  steamStorage: Record<"shaderCache" | "compatData", { appid: number; bytes: number }[]> = { shaderCache: [], compatData: [] };
  /** `steam.movies.set`: movie → its path. */
  readonly movies = new Map<string, string>();
  /** `system.bluetooth.*`: the adapter and the paired devices. */
  bluetooth: {
    available: boolean;
    powered: boolean;
    devices: { address: string; name: string; icon: string; connected: boolean; battery?: number }[];
  } = { available: true, powered: true, devices: [{ address: "A0:AB:51:00:00:01", name: "Wireless Controller", icon: "input-gaming", connected: false, battery: 80 }] };
  /** Steam launches the plugin asked for. */
  readonly launched: number[] = [];
  look: string | null = null;
  /** The plugin's stylesheets from its last `ui.styles` (§6.9). */
  styles: string[] = [];
  clipboard: string | null = null;
  /** Host clock time of the last host Copy button press (`clipboard.write` lock-out). */
  lastHostCopy = -Infinity;
  /** Hosts whose `ui.openUrl` confirm the user accepted. */
  readonly openUrlApproved = new Set<string>();
  readonly openedUrls: string[] = [];
  readonly toasts: Array<{ title: string; body?: string; durationMs: number; at: number }> = [];
  readonly fetches: Array<{ url: string; method: string; headers: Record<string, string>; status?: number; error?: string }> = [];

  constructor(fixtures: Fixtures, dirs: { filesDir: string; pluginDir: string }, now: number) {
    this.filesDir = dirs.filesDir;
    this.pluginDir = dirs.pluginDir;
    for (const [k, v] of Object.entries(fixtures.storage ?? {})) this.storage.set(k, v);
    for (const [k, v] of Object.entries(fixtures.secrets ?? {})) this.secrets.set(k, v);
    for (const [p, f] of Object.entries(fixtures.files ?? {})) this.writeFile(p, f);
    for (const [p, f] of Object.entries(fixtures.assets ?? {})) {
      const bad = relPathProblem(p);
      if (bad) throw new Error(`fixtures.assets: ${p} ${bad}`);
      const to = join(this.pluginDir, p);
      mkdirSync(dirname(to), { recursive: true });
      writeFileSync(to, typeof f === "string" ? f : f);
    }
    this.home = new MemTree(fixtures.home, now);
    this.systemFiles = new MemTree(fixtures.systemFiles, now);

    const s = fixtures.steam ?? {};
    for (const a of s.apps ?? DEFAULT_APPS) {
      this.apps.set(a.appid, {
        ...a,
        installed: a.installed ?? (a.isShortcut ? true : false),
        isShortcut: a.isShortcut ?? false,
        launchOptions: a.launchOptions ?? "",
        tree: { install: new MemTree(a.files?.install, now), prefix: new MemTree(a.files?.prefix, now) },
      });
    }
    this.current = s.current ?? null;
    this.gamePage = s.gamePage ?? null;
    this.running = s.running ?? (this.current !== null ? [this.current] : []);
    this.user = s.user === undefined ? { steamid: "76561197960287930", persona: "alice" } : s.user;
    this.clientRunning = s.clientRunning ?? true;
    this.tagNames = s.tagNames ?? {};
    this.callable = s.callable ?? { methods: {}, stores: {} };
    this.contract = s.contract ?? {};
    this.steamCalls = s.calls ?? {};
    this.stores = s.stores ?? {};

    const d = fixtures.device ?? {};
    this.device = {
      vendor: d.vendor ?? "Valve",
      product: d.product ?? "Jupiter",
      board: d.board ?? "Jupiter",
      os: d.os ?? { id: "steamos", name: "SteamOS", version: "3.7.8" },
      kernel: d.kernel ?? "6.11.11-valve12-1-neptune-611",
      bootUuid: d.bootUuid ?? "6b7f3a52-0d4e-4c55-9a1f-2f8b1e7c9d10",
      battery: d.battery === undefined ? { percent: 80, charging: false, ac: false } : d.battery,
      sensors: d.sensors ?? { cpuTempC: 61.5, gpu: { busyPct: 37 }, fanRpm: 3200, battery: { drawW: 11.4, timeLeftMin: 142 }, packageW: 14.2 },
      provider: d.provider === undefined ? { name: "bathys-fake-hw1", version: "1.0.0", device: "fake", api: "1.0", state: "ok" } : d.provider,
      ppdRunning: d.ppdRunning ?? false,
      conflicts: d.conflicts ?? [],
    };
    const knobs: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(DEFAULT_KNOBS)) {
      const given = (d.knobs as Record<string, unknown> | undefined)?.[k];
      let value = given === undefined ? structuredClone(v) : given;
      if (given === undefined && this.device.provider === null && (PROVIDER_KNOBS as readonly string[]).includes(k)) value = null;
      knobs[k] = value;
    }
    this.knobs = knobs as KnobState;
    checkFanFixture(this.knobs.fan);
    for (const [k, holder] of Object.entries(d.leases ?? {})) this.leases.set(k, holder);
    this.readBack = new Map(Object.entries(d.readBack ?? {}));
    this.env = { session: fixtures.env?.session ?? {}, steam: fixtures.env?.steam === undefined ? {} : fixtures.env.steam };
    this.units = fixtures.units ?? {};
    this.net = fixtures.net ?? {};
  }

  /** Writes a fixture file into `files/`. */
  writeFile(path: string, f: FileFixture): void {
    const bad = relPathProblem(path);
    if (bad) throw new Error(`fixtures.files: ${path} ${bad}`);
    const to = join(this.filesDir, path);
    if (typeof f === "object" && !(f instanceof Uint8Array) && "dir" in f) {
      mkdirSync(to, { recursive: true });
      return;
    }
    mkdirSync(dirname(to), { recursive: true });
    if (typeof f === "string" || f instanceof Uint8Array) writeFileSync(to, f);
    else if ("content" in f) writeFileSync(to, f.content);
    else throw new Error(`fixtures.files: ${path}: symlinks are not supported in files/`);
  }
}

/**
 * `system.fan.get` as a Hw1 provider may report it (bathys_proto `Fan::validate`): `modes` holds
 * only settable modes; `mode` is one of them or a read-only mode (`manual`: another writer's
 * manual duty, which is never offered and never accepted by `system.fan.set`).
 */
function checkFanFixture(fan: KnobState["fan"]): void {
  if (!fan) return;
  const settable = PROTO_TABLES.fanModes as readonly string[];
  const readOnly = PROTO_TABLES.fanReadOnlyModes as readonly string[];
  const bad = fan.modes.find((m) => !settable.includes(m));
  if (bad !== undefined) throw new Error(`fixtures.device.knobs.fan: \`modes\` holds ${JSON.stringify(bad)}, which is not a settable mode (${settable.join(", ")})`);
  if (!settable.includes(fan.mode) && !readOnly.includes(fan.mode)) throw new Error(`fixtures.device.knobs.fan: unknown fan mode ${JSON.stringify(fan.mode)}`);
  if (fan.reverted !== undefined && !(PROTO_TABLES.fanReverts as readonly string[]).includes(fan.reverted)) throw new Error(`fixtures.device.knobs.fan: bad \`reverted\` ${JSON.stringify(fan.reverted)}`);
}
