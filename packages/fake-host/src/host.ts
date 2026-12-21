// SPDX-License-Identifier: MIT
/**
 * `FakeHost`: runs one plugin the way hostd does and lets a test drive it like a user and a
 * device would.
 *
 * ```ts
 * const host = await FakeHost.start({ pluginDir: "dist", fixtures: { storage: { notes: [] } } });
 * const panel = await host.render("panel", "main");
 * await host.click("Save");
 * await host.events.emit("app.started", { appid: 570 });
 * assert.deepEqual(host.calls.map((c) => c.method), [...]);
 * await host.stop();
 * ```
 *
 * The sandbox is the native `bathys-runtime` over §5.2 stdio (mode `native`) or a `node:vm`
 * worker with a JavaScript bridge that behaves the same (mode `vm`). Everything on the host side
 * (broker, surfaces, dialogs, timers, events) is shared, so both modes behave identically except
 * for engine differences (V8 instead of QuickJS: stack traces, error messages of built-ins).
 */
import { cpSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { declaredLayers, treeContextFromManifest, validateWireTree, TreeError, type Layers, type Manifest, type SettingValue, type TreeContext } from "@bathysphere/sdk";
import { Broker, BrokerState, METHOD_IMPLS, type CallRecord, type DialogRequest, type HostServices } from "./broker/index.js";
import { ManualClock, RealClock, type Clock, type TimerHandle } from "./clock.js";
import { BrokerError, FakeHostError, InvokeError, type ErrorCode } from "./errors.js";
import type { Fixtures } from "./fixtures.js";
import { decodeRuntimeLine, encodeHostMessage, invokeTimeoutMs, invokeTimeoutPauses, MAX_ACTIVE_TIMERS, ProtocolViolation, type HostMessage, type LogLevel, type RuntimeMessage } from "./protocol.js";
import { isObject, utf8Length, wire } from "./rules.js";
import { makeScratch, releaseScratch } from "./scratch.js";
import { PROTO_TABLES } from "./tables.js";
import { locateRuntime, nativeTransport, vmTransport } from "./transport/process.js";
import type { Mode, SandboxExit, Transport } from "./transport/types.js";
import { find, findAll, handlersOf, isHandlerId, locateHandler, type NodeQuery, type WireNode } from "./tree.js";

export interface FakeHostOptions {
  /** A built plugin: a directory with `manifest.json` and `main.js` (and `assets/`, `i18n/`). */
  pluginDir?: string;
  /** Or the bundled `main.js` source (one ES module, no imports). */
  bundle?: string;
  /** Or a source entry (`src/main.tsx`) to bundle with esbuild the way `bathys-plugin build` does. */
  entry?: string;
  /** The manifest (object or path). Default: `<pluginDir>/manifest.json`, or the `manifest.json` above `entry`. */
  manifest?: Manifest | string;
  /** `native` (the real runtime), `vm`, or `auto` (native when the binary is found; the default). */
  mode?: Mode | "auto";
  /** Path of `bathys-runtime` (else `BATHYS_RUNTIME_BIN`, else `target/*\/bathys-runtime` above the cwd). */
  runtimeBin?: string;
  fixtures?: Fixtures;
  /** Granted permissions. Default: every permission the manifest requests (the user consented). */
  granted?: string[];
  /** `real` (default), `manual` (time moves on `host.advance(ms)`), or a clock. */
  clock?: "real" | "manual" | Clock;
  /** Send `activate` after `ready` (default true). */
  activate?: boolean;
  locale?: string;
  /** Steam's language name; `null` leaves it out of `init`. Default `english`. */
  steamLanguage?: string | null;
  /** Sandbox memory in MiB (`init.memoryLimitMb`; in vm mode the sandbox process's heap). Default 64. */
  memoryLimitMb?: number;
  /** vm mode: terminate a sandbox busy this long (the sandbox's runaway limit). Default 2000; 0 = off. */
  watchdogMs?: number;
  /** Apply the broker's rate and in-flight limits (default true). */
  rateLimits?: boolean;
  /** Apply hostd's log limits: 50 lines/s, 4 KiB per line (default true). */
  logLimits?: boolean;
  /** A host dialog nobody scripted: `cancel` it (B; the default) or `wait` for `host.dialogs.answer()`. */
  unscriptedDialogs?: "cancel" | "wait";
  /** Where the plugin's surfaces are drawn: `home` (Home or the overlay; the default) or `steam` (L3, no hardware confirms). */
  surfacesIn?: "home" | "steam";
  /** Copy plugin log lines to stderr. Default: env `FAKE_HOST_LOGS=1`. */
  echoLogs?: boolean;
  /** How long `ready` may take (default 10 s). */
  startTimeoutMs?: number;
  /** native mode: quiet period that counts as idle for `settle()` (default 25 ms; on Linux the runtime must also be waiting on stdin). */
  quietMs?: number;
  /**
   * Strict mode (default: env `BATHYS_FAKE_HOST_STRICT=1`, which `bathys-plugin test` sets): an
   * event listener the SDK left out of `events.subscribe` because the manifest lacks its permission
   * (or L2 for `gamePage.opened`) makes the next `settle()` (and so `click`, `change`, `render`
   * and the other drivers) throw a `FakeHostError`, instead of only logging a warning. hostd would
   * never deliver that event, so the listener never runs.
   */
  strict?: boolean;
}

export interface LogRecord {
  level: LogLevel;
  msg: string;
  at: number;
  /** `runtime` for the runtime's own lines (`runtime: …`), else `plugin`. */
  source: "plugin" | "runtime" | "host";
}

export interface TreePush {
  surface: string;
  id: string;
  inst?: number;
  tree: unknown;
  at: number;
  /** Where it went: an open instance or modal, or dropped. */
  delivered: boolean;
}

export interface Problem {
  /** `event-dropped`: the SDK left an event the plugin listens for out of `events.subscribe` (missing permission or layer). */
  kind: "tree" | "protocol" | "late-reply" | "dropped-tree" | "log-dropped" | "event-dropped";
  message: string;
  at: number;
}

export interface ErrorCard {
  code: string;
  pointer: string;
  message: string;
}

export interface DialogRecord {
  id: number;
  request: DialogRequest;
  answer?: unknown;
  /** How it was answered: by the script queue, the default policy, or the test. */
  by?: "script" | "default" | "test" | "closed";
}

type Outcome = { ok: true; v: unknown } | { ok: false; e: { code: string; message: string } };

interface PendingInvoke {
  method: string;
  resolve: (o: Outcome) => void;
  timer?: TimerHandle;
  remaining: number;
  started: number;
}

interface Instance {
  key: string;
  surface: Surface;
  /** `elements` when opened for element trees (§6.8). */
  format?: "elements";
  id: string;
  inst: number;
  ctx: Record<string, unknown>;
  /** The ctx came from the test (not from the focused game). */
  fixedCtx: boolean;
  open: boolean;
  tree: unknown;
  previous: unknown;
  errorCard: ErrorCard | undefined;
  touched: number;
}

interface ModalState {
  modalId: string;
  parentKey: string;
  open: boolean;
  tree: unknown;
  previous: unknown;
  errorCard: ErrorCard | undefined;
}

type Surface = "panel" | "gamePageSection" | "storePageSection" | "quickAccessTab" | "route";
const SURFACE_CONTRIB: Record<Surface, keyof NonNullable<Manifest["contributes"]>> = {
  panel: "panels",
  gamePageSection: "gamePageSections",
  storePageSection: "storePageSections",
  quickAccessTab: "quickAccessTabs",
  route: "routes",
};
const EVENT_PERMISSION = new Map<string, string | null>(PROTO_TABLES.events.map(([n, p]) => [n, p]));

/** A handle on an open surface instance (or the open modal). */
export class SurfaceHandle {
  constructor(
    private readonly host: FakeHost,
    private readonly target: { kind: "instance"; key: string } | { kind: "modal"; modalId: string },
  ) {}
  private get rec(): Instance | ModalState | undefined {
    return this.target.kind === "instance" ? this.host._instance(this.target.key) : this.host._modal(this.target.modalId);
  }
  get surface(): string {
    const r = this.rec;
    return r && "surface" in r ? r.surface : "modal";
  }
  get id(): string {
    const r = this.rec;
    return r ? ("modalId" in r ? r.modalId : r.id) : "";
  }
  /** The instance number (`undefined` for a modal). */
  get inst(): number | undefined {
    const r = this.rec;
    return r && "inst" in r ? r.inst : undefined;
  }
  get ctx(): Record<string, unknown> {
    const r = this.rec;
    return r && "ctx" in r ? { ...r.ctx } : {};
  }
  /** The newest tree the host delivered for it. */
  get tree(): WireNode {
    return this.rec?.tree as WireNode;
  }
  get previousTree(): WireNode | undefined {
    return this.rec?.previous as WireNode | undefined;
  }
  /** Set when the newest tree broke §6 (the host draws an error card instead). */
  get errorCard(): ErrorCard | undefined {
    return this.rec?.errorCard;
  }
  get open(): boolean {
    return this.rec?.open ?? false;
  }
  find(q: NodeQuery): WireNode | undefined {
    return find(this.tree, q);
  }
  findAll(q: NodeQuery): WireNode[] {
    return findAll(this.tree, q);
  }
  click(q: NodeQuery): Promise<unknown> {
    return this.host.click(q, this.scope());
  }
  change(q: NodeQuery, value: unknown): Promise<unknown> {
    return this.host.change(q, value, this.scope());
  }
  submit(q: NodeQuery, value: string): Promise<unknown> {
    return this.host.submit(q, value, this.scope());
  }
  /** B on this surface (closes it). */
  close(): Promise<void> {
    return this.target.kind === "modal" ? this.host.closeModal() : this.host._closeInstance(this.target.key);
  }
  /** Renders it again (the host's own `render` invoke). */
  async rerender(): Promise<WireNode> {
    if (this.target.kind === "modal") throw new FakeHostError("a modal is never rendered by the host (its tree comes with ui.modal.open)");
    await this.host._render(this.target.key);
    return this.tree;
  }
  private scope(): { surface: string; id: string; inst?: number } {
    return this.target.kind === "modal" ? { surface: "modal", id: this.target.modalId } : { surface: this.surface, id: this.id, inst: this.inst! };
  }
}

export class FakeHost {
  readonly mode: Mode;
  readonly manifest: Manifest;
  readonly clock: Clock;
  /** Every broker call, in arrival order, with its outcome once answered. */
  readonly calls: CallRecord[] = [];
  readonly logs: LogRecord[] = [];
  /** Every `tree` message the runtime sent. */
  readonly pushes: TreePush[] = [];
  readonly problems: Problem[] = [];
  /** Every invoke the host sent and its outcome. */
  readonly invokes: Array<{ id: number; method: string; params: unknown; outcome?: Outcome }> = [];
  readonly crashes: SandboxExit[] = [];
  readonly stats = { lateReplies: 0, droppedTrees: 0, droppedLogLines: 0 };
  readonly events: EventsApi;
  readonly dialogs: DialogsApi;
  /** The fake world: storage, files, Steam library, device. Tests may read and change it. */
  state!: BrokerState;
  /** The sandbox's exit, once it ended. */
  exit: SandboxExit | undefined;

  private readonly opts: FakeHostOptions;
  private readonly strict: boolean;
  /** Strict-mode failures not yet thrown by `settle()`. */
  private strictFailures: string[] = [];
  private readonly root: string;
  private readonly pluginDir: string;
  private readonly fixtures: Fixtures;
  private readonly granted: Set<string>;
  private readonly declared: Layers;
  private readonly layersOn: Layers;
  private readonly treeContext: TreeContext;
  private settingsValues: Record<string, SettingValue>;
  private transport!: Transport;
  private broker!: Broker;
  private invokeSeq = 0;
  private instSeq = 0;
  private modalSeq = 0;
  private readonly pending = new Map<number, PendingInvoke>();
  private readonly instances = new Map<string, Instance>();
  private readonly modals = new Map<string, ModalState>();
  private readonly timers = new Map<number, TimerHandle>();
  private hostBusy = 0;
  private activity = 0;
  private readyWaiter: { resolve: () => void; reject: (e: Error) => void } | undefined;
  private ready = false;
  private activation: { at: number; kind: "ui" | "command"; dialogMs: number } | undefined;

  /** Does the pending user activation count for `method` within `windowMs` (time in host dialogs not counted)? */
  private activationFits(method: string, windowMs: number): boolean {
    const a = this.activation;
    if (!a) return false;
    if (a.kind === "command" && method !== "steam.apps.launch" && method !== "ui.navigate") return false;
    return this.clock.now() - a.at - (this.dialogMsNow() - a.dialogMs) <= windowMs;
  }
  private dialogOpenSince: number | undefined;
  private dialogTotalMs = 0;
  private openDialog: { rec: DialogRecord; resolve: (v: unknown) => void } | undefined;
  private dialogSeq = 0;
  private subscription: string[] = [];
  private logWindow = { start: 0, count: 0, dropped: 0 };
  private lineWaiters: Array<() => void> = [];
  private stopped = false;
  private readonly echo: boolean;

  private constructor(opts: FakeHostOptions, setup: { mode: Mode; manifest: Manifest; root: string; pluginDir: string }) {
    this.opts = opts;
    this.strict = opts.strict ?? process.env.BATHYS_FAKE_HOST_STRICT === "1";
    this.mode = setup.mode;
    this.manifest = setup.manifest;
    this.root = setup.root;
    this.pluginDir = setup.pluginDir;
    this.fixtures = opts.fixtures ?? {};
    this.clock = opts.clock === "manual" ? new ManualClock() : opts.clock === "real" || opts.clock === undefined ? new RealClock() : opts.clock;
    if (this.clock instanceof ManualClock) this.clock.settle = () => this.settleQuietly();
    this.granted = new Set(opts.granted ?? setup.manifest.permissions ?? []);
    this.declared = declaredLayers(setup.manifest);
    const health = { l2: this.fixtures.health?.l2 ?? true, l3: this.fixtures.health?.l3 ?? true };
    this.layersOn = { l0: this.declared.l0, l1: this.declared.l1, l2: this.declared.l2 && health.l2, l3: this.declared.l3 && health.l3 && health.l2 };
    this.treeContext = treeContextFromManifest(setup.manifest);
    this.settingsValues = {};
    for (const s of setup.manifest.settings ?? []) this.settingsValues[s.key] = s.default;
    Object.assign(this.settingsValues, this.fixtures.settings ?? {});
    this.echo = opts.echoLogs ?? process.env.FAKE_HOST_LOGS === "1";
    this.events = new EventsApi(this);
    this.dialogs = new DialogsApi(this, this.fixtures.dialogs ?? {});
  }

  /** Starts the plugin: spawns the sandbox, sends `init`, waits for `ready`, then `activate`. */
  static async start(opts: FakeHostOptions): Promise<FakeHost> {
    const root = makeScratch();
    let started: FakeHost | undefined;
    try {
      const { manifest, pluginDir } = await preparePlugin(opts, root);
      let mode: Mode;
      const want = opts.mode ?? "auto";
      const bin = opts.runtimeBin ?? (want === "vm" ? undefined : locateRuntime());
      if (want === "native" && !bin) throw new FakeHostError("mode native: bathys-runtime not found (set BATHYS_RUNTIME_BIN or run `cargo build -p bathys-runtime`)");
      mode = want === "auto" ? (bin ? "native" : "vm") : want;
      const host = new FakeHost(opts, { mode, manifest, root, pluginDir });
      started = host;
      host.boot(bin);
      await host.waitReady();
      if (opts.activate !== false) await host.activate();
      return host;
    } catch (e) {
      // A sandbox that started (activate failed, say) must not outlive the rejected start: its
      // pipes would keep the test process alive.
      if (started) await started.abort("the host did not start");
      releaseScratch(root);
      throw e;
    }
  }

  /** Ends the sandbox at once (no deactivate, no shutdown) and clears the host's timers. */
  private async abort(reason: string): Promise<void> {
    this.stopped = true;
    if (this.transport?.running) {
      this.transport.kill(reason);
      await this.waitExit(2000);
    }
    for (const t of this.timers.values()) this.clock.clear(t);
    this.timers.clear();
  }

  // -------------------------------------------------------------------------------------------
  // Sandbox lifecycle
  // -------------------------------------------------------------------------------------------

  private boot(bin: string | undefined): void {
    const filesDir = join(this.root, "files");
    mkdirSync(filesDir, { recursive: true });
    if (!this.state) this.state = new BrokerState(this.fixtures, { filesDir, pluginDir: this.pluginDir }, this.clock.now());
    this.broker = new Broker(this.services(), this.state, METHOD_IMPLS as Record<string, never>, {
      rateLimits: this.opts.rateLimits !== false,
      responders: this.fixtures.responders,
    });
    this.transport =
      this.mode === "native"
        ? nativeTransport(bin!, this.pluginDir)
        : vmTransport(this.pluginDir, { memoryLimitMb: this.opts.memoryLimitMb ?? 64, watchdogMs: this.opts.watchdogMs ?? 2000 });
    this.ready = false;
    this.exit = undefined;
    this.transport.onLine((line, bytes) => this.onLine(line, bytes));
    this.transport.onFramingError((message) => this.violation(new ProtocolViolation(message, "")));
    this.transport.onExit((e) => this.onExit(e));
    const init: HostMessage = {
      t: "init",
      manifest: this.manifest,
      api: PROTO_TABLES.hostApiVersion,
      locale: this.opts.locale ?? "en",
      layers: { ...this.layersOn },
      settings: { ...this.settingsValues },
      memoryLimitMb: this.opts.memoryLimitMb ?? 64,
    };
    const lang = this.opts.steamLanguage === undefined ? "english" : this.opts.steamLanguage;
    if (lang !== null) init.steamLanguage = lang;
    this.send(init);
  }

  private waitReady(): Promise<void> {
    if (this.ready) return Promise.resolve();
    return new Promise<void>((resolve, reject) => {
      const timeoutMs = this.opts.startTimeoutMs ?? 10_000;
      const t = setTimeout(() => {
        this.readyWaiter = undefined;
        this.transport.kill("no ready in time");
        reject(new FakeHostError(`the plugin did not become ready within ${timeoutMs} ms`));
      }, timeoutMs);
      this.readyWaiter = {
        resolve: () => {
          clearTimeout(t);
          resolve();
        },
        reject: (e) => {
          clearTimeout(t);
          reject(e);
        },
      };
    });
  }

  /** Sends `activate {settings}` (done by `start` unless `activate: false`). */
  async activate(): Promise<void> {
    await this.invoke("activate", { settings: { ...this.settingsValues } });
    if (this.manifest.events?.includes("steam.apps.running")) void this.deliverEvent("steam.apps.running", { appids: [...this.state.running] }, true);
  }

  /**
   * Stops the plugin like hostd: `deactivate` (2 s), `shutdown`, wait for the exit (killing it
   * after 2 s), then removes the fake's temporary directories. Returns how the sandbox ended.
   */
  async stop(): Promise<SandboxExit | undefined> {
    if (this.stopped) return this.exit;
    this.stopped = true;
    if (this.transport.running && this.ready) {
      try {
        await this.invoke("deactivate", {});
      } catch {
        // a failing deactivate does not stop the shutdown
      }
    }
    if (this.transport.running) {
      this.send({ t: "shutdown" });
      const exited = await this.waitExit(2000);
      if (!exited) {
        this.transport.kill("did not exit within 2 s of shutdown");
        await this.waitExit(2000);
      }
    }
    for (const t of this.timers.values()) this.clock.clear(t);
    this.timers.clear();
    releaseScratch(this.root);
    return this.exit;
  }

  /** Starts a new sandbox run after a crash (or now), re-initialises, activates and re-renders open surfaces. */
  async restart(): Promise<void> {
    if (this.stopped) throw new FakeHostError("the host was stopped");
    if (this.transport.running) {
      this.transport.kill("restart");
      await this.waitExit(2000);
    }
    for (const m of this.modals.values()) m.open = false;
    this.boot(this.opts.runtimeBin ?? locateRuntime());
    await this.waitReady();
    await this.activate();
    for (const i of [...this.instances.values()].filter((x) => x.open)) {
      i.inst = ++this.instSeq;
      await this._render(i.key);
    }
  }

  private waitExit(ms: number): Promise<boolean> {
    if (!this.transport.running) return Promise.resolve(true);
    return new Promise((resolve) => {
      const t = setTimeout(() => resolve(false), ms);
      const check = () => {
        if (!this.transport.running) {
          clearTimeout(t);
          resolve(true);
        } else this.lineWaiters.push(check);
      };
      this.lineWaiters.push(check);
    });
  }

  /** Is the sandbox running? */
  get running(): boolean {
    return this.transport.running && this.ready;
  }

  /** The sandbox's process id (the native runtime, or the vm mode's Node process). */
  get pid(): number | undefined {
    return this.transport.pid;
  }

  private onExit(e: SandboxExit): void {
    this.exit = e;
    if (e.kind !== "shutdown" && !(e.kind === "killed" && this.stopped)) this.crashes.push(e);
    if (this.readyWaiter) {
      const w = this.readyWaiter;
      this.readyWaiter = undefined;
      const stderr = e.stderr.filter((l) => l.startsWith("BATHYS-")).join("\n");
      w.reject(new FakeHostError(`the plugin sandbox ended before ready (${e.kind}): ${e.message}${stderr ? `\n${stderr}` : ""}`));
    }
    for (const [id, p] of this.pending) {
      this.pending.delete(id);
      if (p.timer) this.clock.clear(p.timer);
      p.resolve({ ok: false, e: { code: "EINTERNAL", message: `the plugin sandbox ended (${e.kind}): ${e.message}` } });
    }
    for (const t of this.timers.values()) this.clock.clear(t);
    this.timers.clear();
    this.wakeLineWaiters();
  }

  private violation(v: ProtocolViolation): void {
    this.problems.push({ kind: "protocol", message: v.message, at: this.clock.now() });
    this.hostLog("error", `protocol error: ${v.message}`);
    this.transport.kill(v.message);
  }

  private send(msg: HostMessage): void {
    this.transport.send(encodeHostMessage(msg));
  }

  private wakeLineWaiters(): void {
    this.activity++;
    const w = this.lineWaiters.splice(0);
    for (const f of w) f();
    for (const f of this.updateListeners) {
      try {
        f();
      } catch {
        // a listener must not break the host
      }
    }
  }

  private readonly updateListeners = new Set<() => void>();

  /** Calls `cb` after every runtime line, call answer and dialog change (the dev preview listens). Returns an unsubscribe. */
  onUpdate(cb: () => void): () => void {
    this.updateListeners.add(cb);
    return () => this.updateListeners.delete(cb);
  }

  /** The package directory the sandbox runs (assets for the preview). */
  get pluginDirectory(): string {
    return this.pluginDir;
  }

  /** The `init.locale` the plugin got. */
  get locale(): string {
    return this.opts.locale ?? "en";
  }

  // -------------------------------------------------------------------------------------------
  // Runtime → host
  // -------------------------------------------------------------------------------------------

  private onLine(line: string, bytes: number): void {
    let msg: RuntimeMessage;
    try {
      msg = decodeRuntimeLine(line, bytes);
    } catch (e) {
      if (e instanceof ProtocolViolation) this.violation(e);
      else throw e;
      return;
    }
    switch (msg.t) {
      case "ready":
        if (!this.ready) {
          this.ready = true;
          this.readyWaiter?.resolve();
          this.readyWaiter = undefined;
        }
        break;
      case "call":
        void this.onCall(msg.id, msg.m, msg.p);
        break;
      case "reply": {
        const p = this.pending.get(msg.id);
        if (!p) {
          this.stats.lateReplies++;
          this.problems.push({ kind: "late-reply", message: `reply for invoke ${msg.id}, which is not pending`, at: this.clock.now() });
          break;
        }
        this.pending.delete(msg.id);
        if (p.timer) this.clock.clear(p.timer);
        p.resolve(msg.ok ? { ok: true, v: msg.v } : { ok: false, e: msg.e });
        break;
      }
      case "tree":
        this.onTree(msg.surface, msg.id, msg.inst, msg.tree);
        break;
      case "timer.set": {
        if (!this.timers.has(msg.id) && this.timers.size >= MAX_ACTIVE_TIMERS) {
          this.violation(new ProtocolViolation(`more than ${MAX_ACTIVE_TIMERS} active timers`, line));
          return;
        }
        const old = this.timers.get(msg.id);
        if (old) this.clock.clear(old);
        const id = msg.id;
        this.timers.set(
          id,
          this.clock.set(msg.ms, () => {
            this.timers.delete(id);
            if (this.transport.running) this.send({ t: "timer", id });
          }),
        );
        break;
      }
      case "timer.clear": {
        const t = this.timers.get(msg.id);
        if (t) this.clock.clear(t);
        this.timers.delete(msg.id);
        break;
      }
      case "log":
        this.pluginLog(msg.level, msg.msg);
        break;
    }
    this.wakeLineWaiters();
  }

  private async onCall(id: number, method: string, p: unknown): Promise<void> {
    const rec: CallRecord = { id, method, params: p, at: this.clock.now() };
    this.calls.push(rec);
    this.hostBusy++;
    try {
      let outcome: Outcome;
      if (!isObject(p)) outcome = { ok: false, e: { code: "EINVAL", message: `invalid params for \`${method}\`: params must be an object` } };
      else outcome = await this.broker.handle(method, p);
      if (outcome.ok) {
        rec.ok = true;
        rec.result = outcome.v;
        if (this.transport.running) this.send({ t: "result", id, ok: true, v: outcome.v });
      } else {
        rec.ok = false;
        rec.error = { code: outcome.e.code as ErrorCode, message: outcome.e.message };
        if (this.transport.running) this.send({ t: "result", id, ok: false, e: outcome.e });
      }
    } finally {
      this.hostBusy--;
      this.wakeLineWaiters();
    }
  }

  private pluginLog(level: LogLevel, msg: string): void {
    const now = this.clock.now();
    let text = msg;
    if (this.opts.logLimits !== false) {
      if (now - this.logWindow.start >= 1000) {
        if (this.logWindow.dropped > 0) {
          this.logs.push({ level: "warn", msg: `${this.logWindow.dropped} lines dropped`, at: now, source: "host" });
          this.problems.push({ kind: "log-dropped", message: `${this.logWindow.dropped} log lines dropped`, at: now });
        }
        this.logWindow = { start: now, count: 0, dropped: 0 };
      }
      if (this.logWindow.count >= 50) {
        this.logWindow.dropped++;
        this.stats.droppedLogLines++;
        return;
      }
      this.logWindow.count++;
      if (utf8Length(text) > 4096) {
        const b = Buffer.from(text, "utf8").subarray(0, 4096);
        text = new TextDecoder("utf-8", { fatal: false }).decode(b).replace(/�$/, "");
      }
    }
    const source = text.startsWith("runtime: ") ? "runtime" : "plugin";
    this.logs.push({ level, msg: text, at: now, source });
    // The SDK's warning for a listener it leaves out of events.subscribe (sdk events.ts effectiveSet).
    const dropped = /^host\.events: left out of events\.subscribe: (.*)$/.exec(text);
    if (dropped) {
      this.problems.push({ kind: "event-dropped", message: dropped[1]!, at: now });
      if (this.strict) this.strictFailures.push(dropped[1]!);
    }
    if (this.echo) process.stderr.write(`[${this.manifest.id} ${level}] ${text}\n`);
  }

  private hostLog(level: LogLevel, msg: string): void {
    this.logs.push({ level, msg, at: this.clock.now(), source: "host" });
    if (this.echo) process.stderr.write(`[fake-host ${level}] ${msg}\n`);
  }

  // -------------------------------------------------------------------------------------------
  // Invokes
  // -------------------------------------------------------------------------------------------

  /** Sends an invoke and resolves with its outcome (never rejects); `now` gets the outcome first, a reply while its line is read. */
  invokeOutcome(method: string, params: Record<string, unknown>, now?: (o: Outcome) => void): Promise<Outcome> {
    if (!this.transport.running) {
      return Promise.resolve({ ok: false, e: { code: "EINTERNAL", message: `the plugin sandbox is not running${this.exit ? ` (${this.exit.kind}: ${this.exit.message})` : ""}` } });
    }
    const id = ++this.invokeSeq;
    const record: (typeof this.invokes)[number] = { id, method, params: wire(params) };
    this.invokes.push(record);
    return new Promise<Outcome>((resolve) => {
      const p: PendingInvoke = {
        method,
        remaining: invokeTimeoutMs(method),
        started: this.clock.now(),
        resolve: (o) => {
          record.outcome = o;
          now?.(o);
          resolve(o);
        },
      };
      this.pending.set(id, p);
      if (!(invokeTimeoutPauses(method) && this.timeoutsPaused())) this.armInvokeTimer(id, p);
      this.send({ t: "invoke", id, m: method, p: params });
    });
  }

  /** Sends an invoke; resolves with the reply's `v`, rejects with an {@link InvokeError}. */
  async invoke(method: string, params: Record<string, unknown> = {}): Promise<unknown> {
    const o = await this.invokeOutcome(method, params);
    if (!o.ok) throw new InvokeError(method, o.e.code, o.e.message);
    return o.v;
  }

  private armInvokeTimer(id: number, p: PendingInvoke): void {
    p.started = this.clock.now();
    p.timer = this.clock.set(p.remaining, () => {
      if (this.pending.get(id) !== p) return;
      this.pending.delete(id);
      this.hostLog("warn", `invoke ${p.method} (${id}) timed out`);
      p.resolve({ ok: false, e: { code: "ETIMEDOUT", message: `the plugin did not answer ${p.method} within ${invokeTimeoutMs(p.method)} ms` } });
    });
  }

  private timeoutsPaused(): boolean {
    return this.openDialog !== undefined || [...this.modals.values()].some((m) => m.open);
  }

  /** Pauses or resumes the clocks of pausable invokes when a dialog or modal opens or closes. */
  private updateTimeoutPause(): void {
    const paused = this.timeoutsPaused();
    for (const [id, p] of this.pending) {
      if (!invokeTimeoutPauses(p.method)) continue;
      if (paused && p.timer) {
        this.clock.clear(p.timer);
        p.timer = undefined;
        p.remaining = Math.max(0, p.remaining - (this.clock.now() - p.started));
      } else if (!paused && !p.timer) this.armInvokeTimer(id, p);
    }
    const now = this.clock.now();
    if (this.openDialog && this.dialogOpenSince === undefined) this.dialogOpenSince = now;
    if (!this.openDialog && this.dialogOpenSince !== undefined) {
      this.dialogTotalMs += now - this.dialogOpenSince;
      this.dialogOpenSince = undefined;
    }
  }

  private dialogMsNow(): number {
    return this.dialogTotalMs + (this.dialogOpenSince !== undefined ? this.clock.now() - this.dialogOpenSince : 0);
  }

  // -------------------------------------------------------------------------------------------
  // Surfaces
  // -------------------------------------------------------------------------------------------

  /** @internal */
  _instance(key: string): Instance | undefined {
    return this.instances.get(key);
  }
  /** @internal */
  _modal(id: string): ModalState | undefined {
    return this.modals.get(id);
  }

  private focusCtx(): Record<string, unknown> {
    const appid = this.state.gamePage ?? this.state.current;
    return appid === null ? {} : { appid };
  }

  private appCtx(appid: number): Record<string, unknown> {
    const a = this.state.apps.get(appid);
    if (!a) throw new FakeHostError(`no app ${appid} in fixtures.steam.apps (a game-page section needs {appid, name, isShortcut, installed})`);
    return { appid, name: a.name, isShortcut: a.isShortcut, installed: a.isShortcut ? true : a.installed };
  }

  /**
   * Opens a surface instance (if it is not open yet) and renders it: `render {surface, id, inst,
   * ctx, format?}`. `ctx` defaults to the focused game (`{appid?}`) for panels and Quick Access tabs
   * and `{params: {}}` for routes; for a game-page section pass `{appid}` (the rest is filled from
   * the library) or the full ctx. `format: "elements"` opens it for element trees (§6.8), which are
   * kept as the plugin gives them (`bathys-port-check` runs hostd's checks on them). Rejects with an
   * `InvokeError` when the plugin fails the render and with a `TreeError` when the tree breaks §6
   * (the instance stays open, with `errorCard` set).
   */
  async render(surface: Surface, id: string, ctx?: Record<string, unknown>, format?: "elements"): Promise<SurfaceHandle> {
    this.assertRunning();
    const kind = SURFACE_CONTRIB[surface];
    if (!kind) throw new FakeHostError(`unknown surface ${JSON.stringify(surface)}`);
    const list = (this.manifest.contributes?.[kind] ?? []) as Array<{ id: string }>;
    if (!list.some((c) => c.id === id)) throw new FakeHostError(`the manifest contributes no ${surface} ${JSON.stringify(id)}`);
    let c: Record<string, unknown>;
    let fixed = ctx !== undefined || surface === "route";
    const section = surface === "gamePageSection" || surface === "storePageSection";
    if (section) {
      const appid = (ctx?.appid as number | undefined) ?? this.state.gamePage ?? this.state.current;
      if (typeof appid !== "number") throw new FakeHostError(`a ${surface} needs ctx.appid (or fixtures.steam.gamePage)`);
      c = ctx && "name" in ctx ? { ...ctx } : this.appCtx(appid);
      fixed = true;
    } else c = ctx ? { ...ctx } : surface === "route" ? { params: {} } : this.focusCtx();
    const key = section ? `${surface}\u0000${id}\u0000${String(c.appid)}` : `${surface}\u0000${id}`;
    let i = this.instances.get(key);
    if (!i || !i.open) {
      i = { key, surface, id, inst: ++this.instSeq, ctx: c, fixedCtx: fixed, open: true, tree: undefined, previous: undefined, errorCard: undefined, touched: 0, ...(format && { format }) };
      this.instances.set(key, i);
    } else {
      i.ctx = c;
      i.fixedCtx = fixed;
      i.format = format;
    }
    await this._render(key);
    this.throwStrict();
    return new SurfaceHandle(this, { kind: "instance", key });
  }

  /** @internal Sends `render` for an open instance and delivers the tree. */
  async _render(key: string): Promise<void> {
    const i = this.instances.get(key);
    if (!i || !i.open) throw new FakeHostError("that surface is not open");
    // Delivered as the reply is read: a tree the plugin pushed after it, read from the same chunk, is newer.
    let err: TreeError | undefined;
    const o = await this.invokeOutcome("render", { surface: i.surface, id: i.id, inst: i.inst, ctx: i.ctx, ...(i.format && { format: i.format }) }, (r) => {
      if (r.ok) err = this.deliver(i, r.v);
    });
    if (!o.ok) {
      i.errorCard = { code: o.e.code, pointer: "", message: o.e.message };
      throw new InvokeError("render", o.e.code, o.e.message);
    }
    if (err) throw err;
  }

  /** Stores a tree for an instance or modal (newest and previous), validating it (§6.3). */
  private deliver(rec: Instance | ModalState, tree: unknown): TreeError | undefined {
    rec.previous = rec.tree;
    rec.tree = tree;
    if ("touched" in rec) rec.touched = ++this.touchSeq;
    // an element tree of an element-tree instance or its modal is kept as it is (§6.8)
    if ((tree as { type?: unknown } | null)?.type === "elements" && ("surface" in rec ? rec : this.instances.get(rec.parentKey))?.format) return (rec.errorCard = undefined);
    try {
      validateWireTree(tree, this.treeContext);
      rec.errorCard = undefined;
      return undefined;
    } catch (e) {
      if (e instanceof TreeError) {
        rec.errorCard = { code: e.code, pointer: e.pointer ?? "", message: e.message };
        const where = "surface" in rec ? `${rec.surface} "${rec.id}"` : `modal ${rec.modalId}`;
        this.problems.push({ kind: "tree", message: `${where}: ${e.code} at ${e.pointer || "/"}: ${e.message}`, at: this.clock.now() });
        return e;
      }
      throw e;
    }
  }
  private touchSeq = 0;
  private readonly sectionOpen = new Map<string, boolean>();

  private onTree(surface: string, id: string, inst: number | undefined, tree: unknown): void {
    const push: TreePush = { surface, id, tree, at: this.clock.now(), delivered: false };
    if (inst !== undefined) push.inst = inst;
    this.pushes.push(push);
    let rec: Instance | ModalState | undefined;
    if (surface === "modal") {
      const m = this.modals.get(id);
      if (m?.open) rec = m;
    } else {
      rec = [...this.instances.values()].find((i) => i.open && i.inst === inst && i.surface === surface && i.id === id);
    }
    if (!rec) {
      this.stats.droppedTrees++;
      this.problems.push({ kind: "dropped-tree", message: `tree for ${surface} "${id}"${inst !== undefined ? ` instance ${inst}` : ""}, which is not open`, at: this.clock.now() });
      return;
    }
    push.delivered = true;
    this.deliver(rec, tree);
  }

  /** The open instance of a surface (`appid` picks a game-page section's game), or undefined. */
  surface(surface: string, id: string, appid?: number): SurfaceHandle | undefined {
    const i = [...this.instances.values()].find((x) => x.open && x.surface === surface && x.id === id && (appid === undefined || x.ctx.appid === appid));
    return i ? new SurfaceHandle(this, { kind: "instance", key: i.key }) : undefined;
  }

  /** The newest tree of an open surface instance. */
  tree(surface: string, id: string, appid?: number): WireNode | undefined {
    return this.surface(surface, id, appid)?.tree;
  }

  /** Open surface instances. */
  get openSurfaces(): SurfaceHandle[] {
    return [...this.instances.values()].filter((i) => i.open).map((i) => new SurfaceHandle(this, { kind: "instance", key: i.key }));
  }

  /** The open modal, if any. */
  get modal(): SurfaceHandle | undefined {
    const m = [...this.modals.values()].find((x) => x.open);
    return m ? new SurfaceHandle(this, { kind: "modal", modalId: m.modalId }) : undefined;
  }

  /** Closes a surface instance (the last renderer went away): `surface.closed`. Its modal closes first. */
  async close(surface: string, id: string, appid?: number): Promise<void> {
    const i = [...this.instances.values()].find((x) => x.open && x.surface === surface && x.id === id && (appid === undefined || x.ctx.appid === appid));
    if (!i) throw new FakeHostError(`${surface} ${JSON.stringify(id)} is not open`);
    await this._closeInstance(i.key);
  }

  /** @internal */
  async _closeInstance(key: string): Promise<void> {
    const i = this.instances.get(key);
    if (!i || !i.open) return;
    for (const m of this.modals.values()) {
      if (m.open && m.parentKey === key) await this.closeModal();
    }
    if (this.openDialog) this.answerOpenDialog(undefined, "closed");
    i.open = false;
    await this.invoke("surface.closed", { surface: i.surface, id: i.id, inst: i.inst });
  }

  /** B on the open modal: closes it and sends `surface.closed {surface: "modal", id}`. */
  async closeModal(): Promise<void> {
    const m = [...this.modals.values()].find((x) => x.open);
    if (!m) throw new FakeHostError("no modal is open");
    if (this.openDialog) this.answerOpenDialog(undefined, "closed");
    m.open = false;
    this.updateTimeoutPause();
    await this.invoke("surface.closed", { surface: "modal", id: m.modalId });
  }

  /** Re-renders open panels and Quick Access tabs whose `{appid?}` ctx changed (§5.2). */
  private async refocus(): Promise<void> {
    const ctx = this.focusCtx();
    for (const i of [...this.instances.values()]) {
      if (!i.open || i.fixedCtx || i.surface === "gamePageSection") continue;
      if (JSON.stringify(i.ctx) === JSON.stringify(ctx)) continue;
      i.ctx = ctx;
      try {
        await this._render(i.key);
      } catch {
        // recorded on the instance
      }
    }
  }

  // -------------------------------------------------------------------------------------------
  // User actions
  // -------------------------------------------------------------------------------------------

  private trees(scope?: { surface?: string; id?: string; inst?: number }): Array<{ rec: Instance | ModalState; trees: unknown[] }> {
    const out: Array<{ rec: Instance | ModalState; trees: unknown[] }> = [];
    for (const m of this.modals.values()) {
      if (!m.open) continue;
      if (scope?.surface !== undefined && (scope.surface !== "modal" || (scope.id !== undefined && scope.id !== m.modalId))) continue;
      out.push({ rec: m, trees: [m.tree, m.previous] });
    }
    const inst = [...this.instances.values()].filter((i) => i.open).sort((a, b) => b.touched - a.touched);
    for (const i of inst) {
      if (scope?.surface !== undefined && (scope.surface !== i.surface || (scope.id !== undefined && scope.id !== i.id) || (scope.inst !== undefined && scope.inst !== i.inst))) continue;
      out.push({ rec: i, trees: [i.tree, i.previous] });
    }
    return out;
  }

  /** Finds the node a test means and the instance whose tree has it. */
  private target(q: NodeQuery, scope?: { surface?: string; id?: string; inst?: number }, wantProp?: (node: WireNode) => string | undefined) {
    if (typeof q === "string" && isHandlerId(q)) {
      for (const t of this.trees(scope)) {
        for (const tree of t.trees) {
          const hit = locateHandler(tree, q);
          if (hit) return { rec: t.rec, node: hit.node, prop: hit.prop, handler: q };
        }
      }
      throw new FakeHostError(`handler ${q} is in no open surface's newest or previous tree`);
    }
    for (const t of this.trees(scope)) {
      const hits = findAll(t.rec.tree, q).filter((n) => wantProp === undefined || wantProp(n) !== undefined);
      if (hits.length > 1) throw new FakeHostError(`${describe(q)} matches ${hits.length} nodes; use a key or a narrower query`);
      if (hits.length === 1) {
        const node = hits[0]!;
        const prop = wantProp ? wantProp(node)! : (handlersOf(node)[0]?.prop ?? "");
        const handler = handlerAt(node, prop);
        if (!handler) throw new FakeHostError(`${describe(q)} has no ${prop || "handler"}`);
        return { rec: t.rec, node, prop, handler };
      }
    }
    const what = this.trees(scope).length === 0 ? "no surface is open" : "no open surface has it";
    throw new FakeHostError(`${describe(q)}: ${what}`);
  }

  /**
   * Sends `ui.event` for a handler the user triggered, as a renderer does after the host checked
   * the id is in the newest or previous tree. Counts as a user activation except for slider and
   * text-field `onChange` and `onIndexChange` (§5.3). Resolves with the reply (`{}`).
   */
  async event(handler: string, value?: unknown, scope?: { surface?: string; id?: string; inst?: number }): Promise<unknown> {
    const t = this.target(handler, scope);
    return this.sendEvent(t.rec, t.handler, t.node, t.prop, value);
  }

  private async sendEvent(rec: Instance | ModalState, handler: string, node: WireNode, prop: string, value: unknown): Promise<unknown> {
    this.assertRunning();
    const counts = !(prop === "onIndexChange" || (prop === "onChange" && (node.type === "slider" || node.type === "textField")));
    if (counts) this.activation = { at: this.clock.now(), kind: "ui", dialogMs: this.dialogMsNow() };
    const p: Record<string, unknown> = "modalId" in rec ? { surface: "modal", id: rec.modalId, handler } : { surface: rec.surface, id: rec.id, inst: rec.inst, handler };
    if (value !== undefined) p.value = value;
    if ("touched" in rec) rec.touched = ++this.touchSeq;
    const reply = await this.invoke("ui.event", p);
    // The SDK pushes the re-rendered tree after the handler's reply (autoRefresh): resolve once the
    // plugin is idle again, so a test can read the new tree right away.
    await this.settle();
    return reply;
  }

  /**
   * A on a node: a button, list item or card (`onClick`), a toggle (flips it), a collapsible
   * section header (`onToggle`). `q` is a handler id, a label/text/title, a query or a predicate.
   */
  async click(q: NodeQuery, scope?: { surface?: string; id?: string; inst?: number }): Promise<unknown> {
    const t = this.target(q, scope, (n) => (n.onClick !== undefined ? "onClick" : n.type === "toggle" ? "onChange" : n.type === "section" && n.onToggle !== undefined ? "onToggle" : undefined));
    if (t.node.disabled === true) throw new FakeHostError(`${describe(q)} is disabled`);
    if (t.prop === "onChange" && t.node.type === "toggle") return this.sendEvent(t.rec, t.handler, t.node, t.prop, !(t.node.value as boolean));
    if (t.prop === "onToggle") {
      const k = `${"inst" in t.rec ? t.rec.inst : t.rec.modalId}\u0000${String(t.node.key)}`;
      const open = !(this.sectionOpen.get(k) ?? ((t.node.defaultOpen as boolean | undefined) ?? true));
      this.sectionOpen.set(k, open);
      return this.sendEvent(t.rec, t.handler, t.node, t.prop, open);
    }
    return this.sendEvent(t.rec, t.handler, t.node, t.prop, undefined);
  }

  /** Changes a control (`onChange`): toggle, slider, select, text field, tabs or chips, with a value a renderer could send. */
  async change(q: NodeQuery, value: unknown, scope?: { surface?: string; id?: string; inst?: number }): Promise<unknown> {
    const t = this.target(q, scope, (n) => (n.onChange !== undefined ? "onChange" : undefined));
    const n = t.node;
    if (n.disabled === true) throw new FakeHostError(`${describe(q)} is disabled`);
    const bad = (why: string): never => {
      throw new FakeHostError(`${describe(q)}: ${why}`);
    };
    switch (n.type) {
      case "toggle":
        if (typeof value !== "boolean") bad("a toggle sends a boolean");
        break;
      case "slider":
        if (typeof value !== "number" || value < (n.min as number) || value > (n.max as number)) bad(`a slider sends a number in [${String(n.min)}, ${String(n.max)}]`);
        break;
      case "select":
      case "chips":
        if (!(n.options as Array<{ value: string }>).some((o) => o.value === value)) bad("not one of the options");
        break;
      case "tabs":
        if (!(n.tabs as Array<{ id: string }>).some((o) => o.id === value)) bad("not one of the tabs");
        break;
      case "textField":
        if (typeof value !== "string") bad("a text field sends a string");
        break;
    }
    return this.sendEvent(t.rec, t.handler, n, t.prop, value);
  }

  /** Submits a text field (`onSubmit`). */
  async submit(q: NodeQuery, value: string, scope?: { surface?: string; id?: string; inst?: number }): Promise<unknown> {
    const t = this.target(q, scope, (n) => (n.onSubmit !== undefined ? "onSubmit" : undefined));
    return this.sendEvent(t.rec, t.handler, t.node, t.prop, value);
  }

  /** X (`secondary`) or Y (`options`) on a node with `actions`. */
  async action(q: NodeQuery, which: "secondary" | "options", scope?: { surface?: string; id?: string; inst?: number }): Promise<unknown> {
    const prop = `actions.${which}`;
    const t = this.target(q, scope, (n) => (handlerAt(n, prop) ? prop : undefined));
    return this.sendEvent(t.rec, t.handler, t.node, t.prop, undefined);
  }

  /** Runs a contributed command (`command {id, ctx}`); counts as an activation for `steam.apps.launch`. */
  async command(id: string, ctx?: Record<string, unknown>): Promise<unknown> {
    this.assertRunning();
    if (!(this.manifest.contributes?.commands ?? []).some((c) => c.id === id)) throw new FakeHostError(`the manifest contributes no command ${JSON.stringify(id)}`);
    this.activation = { at: this.clock.now(), kind: "command", dialogMs: this.dialogMsNow() };
    return this.invoke("command", { id, ctx: ctx ?? this.focusCtx() });
  }

  /** Runs a library context-menu entry for a game (`menu {id, ctx}`). */
  async menu(id: string, appid: number): Promise<unknown> {
    this.assertRunning();
    if (!(this.manifest.contributes?.libraryContextMenu ?? []).some((c) => c.id === id)) throw new FakeHostError(`the manifest contributes no menu entry ${JSON.stringify(id)}`);
    this.activation = { at: this.clock.now(), kind: "command", dialogMs: this.dialogMsNow() };
    return this.invoke("menu", { id, ctx: this.appCtx(appid) });
  }

  /** The user pressed a host Copy button (instructions card or `code`): `clipboard.write` is refused for 60 s. */
  pressHostCopy(): void {
    this.state.lastHostCopy = this.clock.now();
  }

  // -------------------------------------------------------------------------------------------
  // Settings and the device
  // -------------------------------------------------------------------------------------------

  /** Current setting values (defaults filled in). */
  get settings(): Record<string, SettingValue> {
    return { ...this.settingsValues };
  }

  /** The user changes a setting in Home (`plugin.settings.set` / `ui.setting`): `settings.changed`. */
  async setSetting(key: string, value: SettingValue): Promise<void> {
    const s = (this.manifest.settings ?? []).find((x) => x.key === key);
    if (!s) throw new FakeHostError(`the manifest has no setting ${JSON.stringify(key)}`);
    const ok =
      (s.type === "toggle" && typeof value === "boolean") ||
      (s.type === "slider" && typeof value === "number" && value >= s.min && value <= s.max) ||
      (s.type === "select" && s.options.some((o) => o.value === value)) ||
      (s.type === "text" && typeof value === "string" && [...value].length <= 1024);
    if (!ok) throw new FakeHostError(`${JSON.stringify(value)} is not a valid value of ${s.type} setting ${key}`);
    this.settingsValues[key] = value;
    if (this.running) await this.invoke("settings.changed", { key, value, settings: { ...this.settingsValues } });
  }

  /** A game starts: `current`/`running` change, `app.started` and `steam.apps.running` go out, focused surfaces re-render. */
  async launchGame(appid: number): Promise<void> {
    this.state.current = appid;
    if (!this.state.running.includes(appid)) this.state.running = [...this.state.running, appid];
    await this.events.emit("app.started", { appid });
    await this.deliverEvent("steam.apps.running", { appids: [...this.state.running] });
    await this.refocus();
  }

  /** A game stops. */
  async stopGame(appid: number): Promise<void> {
    this.state.running = this.state.running.filter((a) => a !== appid);
    if (this.state.current === appid) this.state.current = this.state.running[this.state.running.length - 1] ?? null;
    await this.events.emit("app.stopped", { appid });
    await this.deliverEvent("steam.apps.running", { appids: [...this.state.running] });
    await this.refocus();
  }

  /** The user opens a game's page in Steam (`gamePage.opened`); `null` leaves it. */
  async openGamePage(appid: number | null): Promise<void> {
    this.state.gamePage = appid;
    if (appid !== null) await this.events.emit("gamePage.opened", { appid });
    await this.refocus();
  }

  /** The battery changes: `battery.changed` (and `power.ac` when `ac` flips). */
  async setBattery(b: { percent: number; charging: boolean; ac: boolean }): Promise<void> {
    const before = this.state.device.battery;
    this.state.device.battery = { ...b };
    if (!before || before.percent !== b.percent || before.charging !== b.charging || before.ac !== b.ac) await this.events.emit("battery.changed", { ...b });
    if (!before || before.ac !== b.ac) await this.events.emit("power.ac", { online: b.ac });
  }

  /**
   * Steam calls back the plugin's registrations of `method` (§7.2): `steam.callback {method, handle, args}` to each
   * live one, in handle order. Resolves with how many it reached.
   */
  async steamCallback(method: string, ...args: unknown[]): Promise<number> {
    const handles = [...this.state.registrations].filter(([, r]) => r.method === method).map(([h]) => h);
    for (const handle of handles) await this.invoke("steam.callback", { method, handle, args });
    return handles.length;
  }

  // -------------------------------------------------------------------------------------------
  // Events
  // -------------------------------------------------------------------------------------------

  /** @internal Delivers an event invoke if the plugin may receive it; resolves whether it was sent. */
  async deliverEvent(name: string, payload: unknown, force = false): Promise<boolean> {
    if (!this.running) return false;
    const perm = EVENT_PERMISSION.get(name);
    if (perm === undefined) throw new FakeHostError(`unknown event ${JSON.stringify(name)}`);
    if (perm && !this.granted.has(perm)) return false;
    if (!force && !this.effectiveEvents().includes(name)) return false;
    this.events.log.push({ name, payload: wire(payload), at: this.clock.now() });
    const o = await this.invokeOutcome("event", { name, payload });
    if (!o.ok) this.hostLog("warn", `event ${name}: the plugin answered ${o.e.code}: ${o.e.message}`);
    return true;
  }

  /** @internal Manifest `events` ∪ the runtime subscription. */
  effectiveEvents(): string[] {
    return [...new Set([...(this.manifest.events ?? []), ...this.subscription])];
  }

  /** @internal */
  subscriptionSet(): string[] {
    return [...this.subscription];
  }

  // -------------------------------------------------------------------------------------------
  // Waiting
  // -------------------------------------------------------------------------------------------

  /**
   * Resolves when the plugin is idle: every line sent has been handled and its jobs have run (vm:
   * exactly; native: no output for `quietMs`) and no broker call is being answered.
   */
  async settle(): Promise<void> {
    await this.settleQuietly();
    this.throwStrict();
  }

  /** Strict mode: the listeners the SDK dropped since the last check, as one error. */
  private throwStrict(): void {
    if (this.strictFailures.length === 0) return;
    const list = this.strictFailures;
    this.strictFailures = [];
    throw new FakeHostError(`strict mode: ${list.join("; ")} (the SDK left it out of events.subscribe, so the listener never runs; add the permission to manifest.json)`);
  }

  private async settleQuietly(): Promise<void> {
    const quiet = this.opts.quietMs ?? 25;
    for (let rounds = 0; rounds < 10_000; rounds++) {
      const seen = this.activity;
      await new Promise((r) => setImmediate(r));
      await this.transport.whenIdle(quiet);
      await new Promise((r) => setImmediate(r));
      if (this.activity !== seen) continue;
      if (this.hostBusy === 0) return;
      // Broker calls still being answered: wait for progress. When nothing happens for the quiet
      // period they wait for something outside (the manual clock, a network peer): idle.
      await new Promise<void>((r) => {
        const t = setTimeout(r, quiet);
        this.lineWaiters.push(() => {
          clearTimeout(t);
          r();
        });
      });
      if (this.activity === seen) return;
    }
  }

  /** Waits until `pred()` holds (checked after every runtime line), or rejects after `timeoutMs` (real time). */
  async waitFor(pred: () => boolean, timeoutMs = 5000): Promise<void> {
    const end = Date.now() + timeoutMs;
    while (!pred()) {
      if (Date.now() > end) throw new FakeHostError(`waitFor: the condition did not hold within ${timeoutMs} ms`);
      await new Promise<void>((r) => {
        const t = setTimeout(r, 20);
        this.lineWaiters.push(() => {
          clearTimeout(t);
          r();
        });
      });
    }
  }

  /** Manual clock only: moves time forward, firing due timers (the plugin's and the host's) in order. */
  async advance(ms: number): Promise<void> {
    if (!(this.clock instanceof ManualClock)) throw new FakeHostError("advance() needs { clock: \"manual\" }");
    await this.clock.advance(ms);
  }

  private assertRunning(): void {
    if (!this.transport.running || !this.ready) {
      throw new FakeHostError(`the plugin sandbox is not running${this.exit ? ` (${this.exit.kind}: ${this.exit.message})` : ""}`);
    }
  }

  /** Toasts the plugin showed. */
  get toasts(): ReadonlyArray<{ title: string; body?: string; durationMs: number; at: number }> {
    return this.state.toasts;
  }

  /** Broker calls to `method`. */
  callsTo(method: string): CallRecord[] {
    return this.calls.filter((c) => c.method === method);
  }

  /** Plugin log lines (without the runtime's own `runtime: …` lines). */
  pluginLogs(level?: LogLevel): LogRecord[] {
    return this.logs.filter((l) => l.source === "plugin" && (level === undefined || l.level === level));
  }

  /** The transport's stderr (native: the runtime's; vm: trap and crash lines). */
  get stderr(): string[] {
    return this.transport.stderr;
  }

  // -------------------------------------------------------------------------------------------
  // Dialogs
  // -------------------------------------------------------------------------------------------

  /** @internal */
  answerOpenDialog(value: unknown, by: DialogRecord["by"]): void {
    const d = this.openDialog;
    if (!d) return;
    this.openDialog = undefined;
    d.rec.answer = value;
    d.rec.by = by;
    this.updateTimeoutPause();
    d.resolve(value);
    this.wakeLineWaiters();
  }

  /** @internal */
  get pendingDialog(): DialogRecord | undefined {
    return this.openDialog?.rec;
  }

  // -------------------------------------------------------------------------------------------
  // The broker's view of the host
  // -------------------------------------------------------------------------------------------

  private services(): HostServices {
    const self = this;
    return {
      clock: this.clock,
      manifest: this.manifest,
      declared: this.declared,
      layersOn: this.layersOn,
      granted: this.granted,
      settings: () => this.settingsValues,
      anySurfaceOpen: () => [...this.instances.values()].some((i) => i.open) || [...this.modals.values()].some((m) => m.open),
      homeSurfaceOpen() {
        return self.opts.surfacesIn !== "steam" && this.anySurfaceOpen();
      },
      instanceOpen: (surface, id, inst) => [...this.instances.values()].some((i) => i.open && i.surface === surface && i.id === id && i.inst === inst),
      refreshInstance: async (surface, id, inst) => {
        const i = [...this.instances.values()].find((x) => x.open && x.surface === surface && x.id === id && x.inst === inst);
        if (!i) throw new BrokerError("EINVAL", "the surface instance is not open");
        // As in _render: the reply's tree is delivered as its line is read, before a tree pushed after it.
        const o = await this.invokeOutcome("render", { surface: i.surface, id: i.id, inst: i.inst, ctx: i.ctx, ...(i.format && { format: i.format }) }, (r) => r.ok && this.deliver(i, r.v));
        if (!o.ok) i.errorCard = { code: o.e.code, pointer: "", message: o.e.message };
      },
      openModal: (surface, id, inst, tree) => {
        const parent = [...this.instances.values()].find((x) => x.open && x.surface === surface && x.id === id && x.inst === inst);
        if (!parent) throw new BrokerError("EINVAL", `${surface} "${id}" instance ${inst} is not open`);
        if ([...this.modals.values()].some((m) => m.open)) throw new BrokerError("EBUSY", "the plugin already has a modal open");
        const modalId = `m:${++this.modalSeq}`;
        const m: ModalState = { modalId, parentKey: parent.key, open: true, tree: undefined, previous: undefined, errorCard: undefined };
        this.modals.set(modalId, m);
        this.deliver(m, tree);
        this.updateTimeoutPause();
        return modalId;
      },
      closeModal: (modalId) => {
        const m = this.modals.get(modalId);
        if (!m) throw new BrokerError("EINVAL", `modal ${modalId} was never opened`);
        if (m.open) {
          m.open = false;
          this.updateTimeoutPause();
        }
      },
      openDialog: (d) => this.showDialog(d),
      hasActivation: (method, windowMs) => this.activationFits(method, windowMs),
      consumeActivation: (method, windowMs) => {
        if (!this.activationFits(method, windowMs)) return false;
        this.activation = undefined;
        return true;
      },
      setSubscription: (names) => {
        const before = new Set(this.effectiveEvents());
        this.subscription = names;
        if (!before.has("steam.apps.running") && this.effectiveEvents().includes("steam.apps.running")) {
          setImmediate(() => void this.deliverEvent("steam.apps.running", { appids: [...this.state.running] }));
        }
      },
      hardwareChanged: (knob, reason) => {
        setImmediate(() => void this.deliverEvent("hardware.changed", { knob, reason }));
      },
    };
  }

  private showDialog(d: DialogRequest): Promise<unknown> {
    if (this.openDialog) return Promise.reject(new BrokerError("EBUSY", "the plugin already has a dialog open"));
    const anyOpen = [...this.instances.values()].some((i) => i.open) || [...this.modals.values()].some((m) => m.open);
    if (d.kind !== "hardware" && !anyOpen) return Promise.reject(new BrokerError("EINVAL", "host dialogs need an open surface of the plugin"));
    const rec: DialogRecord = { id: ++this.dialogSeq, request: d };
    this.dialogs.log.push(rec);
    return new Promise((resolve) => {
      this.openDialog = { rec, resolve };
      this.updateTimeoutPause();
      const scripted = this.dialogs.takeScripted(d.kind);
      const cancel = d.kind === "details" ? {} : false;
      if (scripted !== undefined) setImmediate(() => this.answerOpenDialog(d.kind === "details" ? {} : scripted, "script"));
      else if ((this.opts.unscriptedDialogs ?? "cancel") === "cancel") setImmediate(() => this.answerOpenDialog(cancel, "default"));
      else {
        this.dialogs.notify();
        this.wakeLineWaiters();
      }
    });
  }
}

function handlerAt(node: WireNode, prop: string): string | undefined {
  if (prop.startsWith("actions.")) {
    const a = node.actions as Record<string, { handler?: unknown }> | undefined;
    const h = a?.[prop.slice("actions.".length)]?.handler;
    return isHandlerId(h) ? h : undefined;
  }
  const v = node[prop];
  return isHandlerId(v) ? v : undefined;
}

function describe(q: NodeQuery): string {
  if (typeof q === "string") return JSON.stringify(q);
  if (q instanceof RegExp) return String(q);
  if (typeof q === "function") return "the predicate";
  return JSON.stringify(q);
}

/** `host.events`: deliver host events to the plugin (§5.2). */
export class EventsApi {
  /** Events delivered to the plugin. */
  readonly log: Array<{ name: string; payload: unknown; at: number }> = [];
  constructor(private readonly host: FakeHost) {}
  /**
   * The device or Steam emits an event: delivered (`event {name, payload}`, awaiting the reply)
   * only while its permission is granted and the name is in manifest `events` or the plugin's
   * subscription. Resolves whether it was delivered.
   */
  emit(name: string, payload: unknown = {}): Promise<boolean> {
    return this.host.deliverEvent(name, payload);
  }
  /** The plugin's runtime subscription (`events.subscribe`). */
  get subscribed(): string[] {
    return this.host.subscriptionSet();
  }
  /** Manifest `events` ∪ the subscription. */
  get effective(): string[] {
    return this.host.effectiveEvents();
  }
}

/** `host.dialogs`: script and answer host dialogs (`ui.confirm`, `ui.details`, the open-URL sheet, hardware confirms). */
export class DialogsApi {
  /** Every dialog the plugin opened, with how it was answered. */
  readonly log: DialogRecord[] = [];
  private readonly queues: { confirm: boolean[]; openUrl: boolean[]; hardware: boolean[] };
  private waiters: Array<(d: DialogRecord) => void> = [];
  constructor(
    private readonly host: FakeHost,
    script: { confirm?: boolean[]; openUrl?: boolean[]; hardware?: boolean[] },
  ) {
    this.queues = { confirm: [...(script.confirm ?? [])], openUrl: [...(script.openUrl ?? [])], hardware: [...(script.hardware ?? [])] };
  }
  /** Queue answers for the next `ui.confirm` dialogs (true = OK). */
  confirm(...answers: boolean[]): this {
    this.queues.confirm.push(...answers);
    return this;
  }
  /** Queue whether the user presses the open button of the next `ui.openUrl` sheets. */
  openUrl(...answers: boolean[]): this {
    this.queues.openUrl.push(...answers);
    return this;
  }
  /** Queue answers for the next hardware confirms. */
  hardware(...answers: boolean[]): this {
    this.queues.hardware.push(...answers);
    return this;
  }
  /** @internal */
  takeScripted(kind: DialogRequest["kind"]): boolean | undefined {
    if (kind === "details") return undefined;
    return this.queues[kind].shift();
  }
  /** @internal */
  notify(): void {
    const d = this.host.pendingDialog;
    if (!d) return;
    for (const w of this.waiters.splice(0)) w(d);
  }
  /** The dialog open now (with `unscriptedDialogs: "wait"`). */
  get open(): DialogRecord | undefined {
    return this.host.pendingDialog;
  }
  /** Resolves with the next dialog that waits for an answer. */
  next(): Promise<DialogRecord> {
    const d = this.host.pendingDialog;
    if (d) return Promise.resolve(d);
    return new Promise((r) => this.waiters.push(r));
  }
  /** Answers the open dialog: `true`/`false` for a confirm, hardware confirm or open-URL sheet; anything for details. */
  answer(value: boolean): void {
    const d = this.host.pendingDialog;
    if (!d) throw new FakeHostError("no dialog is open");
    this.host.answerOpenDialog(d.request.kind === "details" ? {} : value, "test");
  }
}

// ---------------------------------------------------------------------------------------------
// Plugin preparation
// ---------------------------------------------------------------------------------------------

function readManifest(m: Manifest | string | undefined, fallback: string | undefined): Manifest {
  if (m !== undefined && typeof m !== "string") return wire(m);
  const path = typeof m === "string" ? m : fallback;
  if (!path || !existsSync(path)) throw new FakeHostError(`no manifest: pass { manifest } or put manifest.json in the plugin directory${path ? ` (looked for ${path})` : ""}`);
  return JSON.parse(readFileSync(path, "utf8")) as Manifest;
}

function findUp(start: string, name: string): string | undefined {
  let dir = resolve(start);
  for (;;) {
    const p = join(dir, name);
    if (existsSync(p)) return p;
    const up = dirname(dir);
    if (up === dir) return undefined;
    dir = up;
  }
}

async function preparePlugin(opts: FakeHostOptions, root: string): Promise<{ manifest: Manifest; pluginDir: string }> {
  const sources = [opts.pluginDir, opts.bundle, opts.entry].filter((x) => x !== undefined).length;
  if (sources !== 1) throw new FakeHostError("pass exactly one of { pluginDir, bundle, entry }");
  const pluginDir = join(root, "plugin");
  if (opts.pluginDir !== undefined) {
    const manifest = readManifest(opts.manifest, join(opts.pluginDir, "manifest.json"));
    if (opts.fixtures?.assets && Object.keys(opts.fixtures.assets).length > 0) {
      cpSync(opts.pluginDir, pluginDir, { recursive: true });
      return { manifest, pluginDir };
    }
    return { manifest, pluginDir: resolve(opts.pluginDir) };
  }
  let code: string;
  let manifest: Manifest;
  if (opts.entry !== undefined) {
    manifest = readManifest(opts.manifest, findUp(dirname(opts.entry), "manifest.json"));
    const { build } = await import("esbuild");
    const out = await build({
      entryPoints: [opts.entry],
      bundle: true,
      write: false,
      format: "esm",
      platform: "neutral",
      mainFields: ["module", "main"],
      target: "es2022",
      jsx: "automatic",
      jsxImportSource: "@bathysphere/sdk",
      logLevel: "silent",
    });
    code = out.outputFiles[0]!.text;
  } else {
    if (opts.manifest === undefined) throw new FakeHostError("{ bundle } needs { manifest }");
    manifest = readManifest(opts.manifest, undefined);
    code = opts.bundle!;
  }
  mkdirSync(pluginDir, { recursive: true });
  const main = (manifest.main ?? "main.js").replace(/^\.\//, "");
  mkdirSync(dirname(join(pluginDir, main)), { recursive: true });
  writeFileSync(join(pluginDir, main), code);
  writeFileSync(join(pluginDir, "manifest.json"), JSON.stringify(manifest, null, 2));
  return { manifest, pluginDir };
}
