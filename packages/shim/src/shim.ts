// SPDX-License-Identifier: GPL-2.0-or-later
// The L2 shim (SPEC §7): one instance per injection, reached by hostd through the handler object
// the bundle evaluates to (`Runtime.callFunctionOn` with `function(m){this.receive(m)}`), talking
// back through the per-injection CDP binding kept in this closure.
//
// Shim → host (one JSON object per binding call, ≤ 1 MiB): `{nonce, id?, op, p}` with op
//   hello {steamBuild, bundler, contract}              (id; answered {hostVersion, api})
//   shim.result {id, ok, v|e}                           (answers shim.call, shim.store, shim.internal,
//                                                        shim.register, shim.unregister)
//   shim.event {name, payload}                          (app.started, app.stopped, gamePage.opened,
//                                                        gamePage.closed, steam.suspend, steam.resume)
//   shim.callback {handles, args}                       a callback of plugin registrations (Phase D)
// Host → shim: responses `{id, ok, v|e}` and pushes `{ev, p}`; the L2 pushes are
//   shim.call {id, method, args}     plugin steam.call, embedded plugin-callable allowlist checked again
//   shim.store {id, store, path}     plugin steam.store.get, same
//   shim.internal {id, op, appid, text?}  launchOptions.get / launchOptions.set / app.name / library.read / app.artworkChanged (§7.2 host-internal)
//   shim.register {id, handle, method, args}  a plugin registration (Phase D), shared per method and
//                                    args with the shim's own (registry.ts); shim.unregister {id, handle}
// Everything else goes to shim-l3 through its port (l3port.ts).
//
// The handler hostd holds (its objectId from the evaluation that created it) is the only way in:
//   receive(m)   one host message (a JSON text)
//   l3port()     shim-l3's port, handed out once per injection (null on every later call): hostd
//                starts shim-l3 with Runtime.callFunctionOn on this handler,
//                `function(start, boot){return start(this.l3port(), boot)}`
//   l3State()    "none" (no port handed out yet), "attached" (shim-l3 has it), "stopped"
//   stop()       stop this instance for good (hostd, before it ends or replaces the injection)
// Neither shim listens on window: page code in SharedJSContext cannot stop the shim, take the
// shim-l3 port or learn anything about the injection from page events.
//
// Re-injection: hostd stops the previous injection's instance through its handler, then injects
// again with a new binding name and nonce. A stopped instance unregisters every Steam callback,
// stops the route watch, closes the shim-l3 port and answers nothing more. When the binding is
// already gone (the bundle evaluated again with the same binding and nonce, or page code took the
// binding first), the evaluation is inert and the instance of that injection, if any, keeps
// running. A live instance never hands its handler to anyone, so page code cannot reach
// `receive` (forge host messages), `l3port` or `stop`, or stand in for the shim.
import { createAdapter, type Adapter } from "./adapter";
import { CONTRACT } from "./contract.generated";
import { appName, artworkChanged, libraryRead, RunningApps } from "./apps";
import { ShimError, toShimError } from "./errors";
import { readLaunchOptions, writeLaunchOptions } from "./launch-options";
import {
  argsAllowed,
  hasStoreEntries,
  isForbiddenSegment,
  isPluginCallable,
  NEVER,
  neverKey,
  neverWord,
  STORE_PATH,
  storeEntriesFor,
} from "./lists";
import { PortState, type L3Port } from "./l3port";
import { PowerWatch } from "./power";
import { isBag } from "./probe";
import { Registry } from "./registry";
import { RouteWatch } from "./route";
import { isMobxObservable, readOwn, serialize } from "./serialize";
import {
  encodeOwn,
  hasOnly,
  isAppId,
  isId,
  isObject,
  jsonString,
  MAX_MEDIA_RESPONSE_BYTES,
  MAX_MESSAGE_BYTES,
  MAX_TREE_PUSH_BYTES,
  utf8Length,
  type JsonObject,
} from "./wire";

export const BINDING_RE = /^b[0-9a-f]{32}$/;
export const NONCE_RE = /^[0-9a-f]{64}$/;
/** steam.call gives Steam 5 s (§5.3); the shim stops waiting at the same time. */
export const CALL_TIMEOUT_MS = 5000;
/** At most this many arguments to steam.call (§5.3). */
export const MAX_ARGS = 16;

const L2_PUSHES = ["shim.call", "shim.store", "shim.internal", "shim.register", "shim.unregister"];
const STORES: readonly string[] = CONTRACT.STORES;

/** Where shim-l3 stands in this injection (`l3State()`). */
export type L3State = "none" | "attached" | "stopped";

export interface Handler {
  receive(m: unknown): void;
  /** shim-l3's port: the first call in an injection gets it, every later call null. */
  l3port(): L3Port | null;
  l3State(): L3State;
  /** Stop for good (hostd, before it ends or replaces the injection). */
  stop(): void;
}

export interface ShimEnv {
  /** The global object (Steam's window). */
  root: object;
  setTimeout(fn: () => void, ms: number): unknown;
  clearTimeout(h: unknown): void;
  setInterval(fn: () => void, ms: number): unknown;
  clearInterval(h: unknown): void;
  now(): number;
  /** A macrotask that background timer throttling does not slow (MessageChannel when present). */
  yieldNow?(): Promise<void>;
}

export function defaultEnv(): ShimEnv {
  const g = globalThis;
  return {
    root: g,
    setTimeout: (fn, ms) => g.setTimeout(fn, ms),
    clearTimeout: (h) => g.clearTimeout(h as ReturnType<typeof setTimeout>),
    setInterval: (fn, ms) => g.setInterval(fn, ms),
    clearInterval: (h) => g.clearInterval(h as ReturnType<typeof setInterval>),
    now: () => (typeof performance === "object" && performance !== null ? performance.now() : Date.now()),
  };
}

export const INERT: Handler = Object.freeze({
  receive(_m: unknown): void {},
  l3port(): L3Port | null {
    return null;
  },
  l3State(): L3State {
    return "stopped";
  },
  stop(): void {},
});

function makeYield(env: ShimEnv): { yieldNow(): Promise<void>; close(): void } {
  if (env.yieldNow !== undefined) return { yieldNow: env.yieldNow, close: () => {} };
  if (typeof MessageChannel === "function") {
    const ch = new MessageChannel();
    const waiting: (() => void)[] = [];
    ch.port1.onmessage = () => waiting.shift()?.();
    (ch.port1 as { unref?: () => void }).unref?.();
    return {
      yieldNow: () =>
        new Promise<void>((resolve) => {
          waiting.push(resolve);
          ch.port2.postMessage(0);
        }),
      close: () => {
        ch.port1.close();
        ch.port2.close();
        for (const w of waiting.splice(0)) w();
      },
    };
  }
  return { yieldNow: () => new Promise<void>((r) => void env.setTimeout(r, 0)), close: () => {} };
}

/**
 * Start the shim for one injection. Returns the handler object the bundle evaluates to: the new
 * instance's, or an inert one when the values are not a binding name and nonce or there is no
 * binding to take (it was taken already: the same injection evaluated again, or page code took
 * it). The binding is taken off `window` first.
 */
export function startShim(binding: string, nonce: string, env: ShimEnv = defaultEnv()): Handler {
  if (typeof binding !== "string" || typeof nonce !== "string" || !BINDING_RE.test(binding) || !NONCE_RE.test(nonce)) {
    return INERT;
  }
  const adapter = createAdapter(env.root);
  const send = adapter.takeBinding(binding);
  if (send === null) return INERT;
  const shim = new Shim(adapter, env, nonce, send);
  shim.start();
  return shim.handler;
}

export class Shim {
  readonly handler: Handler;
  private dead = false;
  private nextId = 1;
  private helloId = -1;
  host: { hostVersion: string; api: string } | null = null;
  private readonly running: RunningApps;
  private readonly route: RouteWatch;
  private readonly power: PowerWatch;
  private readonly registry: Registry;
  /** Plugin callbacks go out in order, one serialised at a time. */
  private callbacks: Promise<void> = Promise.resolve();
  private port: PortState | null = null;
  private portGiven = false;
  private readonly cancels = new Set<() => void>();
  private readonly yielder: { yieldNow(): Promise<void>; close(): void };

  constructor(
    readonly adapter: Adapter,
    private readonly env: ShimEnv,
    private readonly nonce: string,
    private readonly sendRaw: (payload: string) => void,
  ) {
    const self = this;
    this.handler = Object.freeze({
      receive(m: unknown): void {
        self.receive(m);
      },
      l3port(): L3Port | null {
        return self.takePort();
      },
      l3State(): L3State {
        return self.dead ? "stopped" : self.portGiven ? "attached" : "none";
      },
      stop(): void {
        self.stop();
      },
    });
    this.yielder = makeYield(env);
    this.registry = new Registry(
      adapter,
      (fn) => this.guard(fn),
      () => env.now(),
      (fn, ms) => void env.setTimeout(fn, ms),
      (handles, args) => this.callback(handles, args),
    );
    this.running = new RunningApps(adapter, env, {
      started: (appid) => this.event("app.started", { appid }),
      stopped: (appid) => this.event("app.stopped", { appid }),
    });
    this.route = new RouteWatch(
      adapter,
      env.root,
      env,
      (appid) => this.event("gamePage.opened", { appid }),
      (appid) => this.event("gamePage.closed", { appid }),
      (fn) => this.guard(fn),
    );
    this.power = new PowerWatch((name) => this.event(name, {}));
  }

  get stopped(): boolean {
    return this.dead;
  }

  /** Wrap a callback Steam (or a timer) calls: nothing after stop, nothing thrown into Steam. */
  guard<A extends unknown[]>(fn: (...a: A) => void): (...a: A) => void {
    return (...a: A) => {
      if (this.dead) return;
      try {
        fn(...a);
      } catch {
        // A bug or an odd Steam value must never surface in Steam's event loop.
      }
    };
  }

  start(): void {
    this.hello();
    this.running.start(this.registry);
    this.route.start();
    this.power.start(this.registry);
  }

  /** Stop for good: unregister from Steam, stop watching, close the shim-l3 port. */
  stop(): void {
    if (this.dead) return;
    this.dead = true;
    for (const fn of [() => this.running.stop(), () => this.route.stop(), () => this.power.stop(), () => this.registry.stop()]) {
      try {
        fn();
      } catch {
        // keep tearing down
      }
    }
    for (const c of [...this.cancels]) c();
    this.cancels.clear();
    this.port?.close();
    this.port = null;
    this.yielder.close();
  }

  // ------------------------------------------------------------------ outbound

  private id(): number {
    const id = this.nextId;
    this.nextId = id >= Number.MAX_SAFE_INTEGER ? 1 : id + 1;
    return id;
  }

  /** Send one payload through the binding; false when stopped, too large or the binding threw. */
  private out(text: string): boolean {
    if (this.dead || utf8Length(text) > MAX_MESSAGE_BYTES) return false;
    try {
      this.sendRaw(text);
      return true;
    } catch {
      return false;
    }
  }

  private op(op: string, p: unknown, id?: number): boolean {
    const msg: Record<string, unknown> = { nonce: this.nonce };
    if (id !== undefined) msg.id = id;
    msg.op = op;
    msg.p = p;
    return this.out(encodeOwn(msg));
  }

  private hello(): void {
    let contract;
    try {
      contract = this.adapter.probe();
    } catch {
      contract = { ok: false, missing: Object.keys(CONTRACT.METHODS), arity: [] };
    }
    const { steamBuild, bundler } = this.adapter.build();
    this.helloId = this.id();
    this.op("hello", { steamBuild, bundler, contract }, this.helloId);
  }

  event(name: string, payload: Record<string, unknown>): void {
    this.op("shim.event", { name, payload });
  }

  /** `shim.callback` (§7.2): Steam's arguments serialised as a steam.store.get result, once for every handle. */
  private callback(handles: number[], args: unknown[]): void {
    this.callbacks = this.callbacks.then(async () => {
      const text = await serialize(args, this.serializeOpts()).catch(() => null);
      if (text !== null) this.out(`{"nonce":${jsonString(this.nonce)},"op":"shim.callback","p":{"handles":${JSON.stringify(handles)},"args":${text}}}`);
    });
  }

  private result(id: number, vText: string): void {
    const text = `{"nonce":${jsonString(this.nonce)},"op":"shim.result","p":{"id":${id},"ok":true,"v":${vText}}}`;
    if (utf8Length(text) > MAX_MESSAGE_BYTES) {
      this.fail(id, new ShimError("EQUOTA", "result larger than 1 MiB"));
      return;
    }
    this.out(text);
  }

  private fail(id: number, e: ShimError): void {
    this.op("shim.result", { id, ok: false, e: { code: e.code, message: e.message } });
  }

  // ------------------------------------------------------------------ inbound

  receive(m: unknown): void {
    if (this.dead || typeof m !== "string" || m.length > MAX_MEDIA_RESPONSE_BYTES) return;
    let msg: unknown;
    try {
      msg = JSON.parse(m);
    } catch {
      return;
    }
    if (!isObject(msg)) return;
    try {
      if (Object.prototype.hasOwnProperty.call(msg, "ev")) this.onPush(msg, m);
      else this.onResponse(msg, m);
    } catch {
      // A malformed message is dropped.
    }
  }

  private onResponse(msg: JsonObject, raw: string): void {
    if (!hasOnly(msg, ["id", "ok", "v", "e"], ["id", "ok"]) || !isId(msg.id) || typeof msg.ok !== "boolean") return;
    const hasV = Object.prototype.hasOwnProperty.call(msg, "v");
    const hasE = Object.prototype.hasOwnProperty.call(msg, "e");
    if (msg.ok ? !hasV || hasE : hasV || !hasE) return;
    if (!msg.ok && !(isObject(msg.e) && typeof msg.e.code === "string" && typeof msg.e.message === "string")) return;
    const id = msg.id;
    if (id === this.helloId) {
      if (utf8Length(raw) > MAX_MESSAGE_BYTES) return;
      this.helloId = -1;
      const v = msg.v;
      if (msg.ok && isObject(v) && typeof v.hostVersion === "string" && typeof v.api === "string") {
        this.host = { hostVersion: v.hostVersion, api: v.api };
      }
      return;
    }
    if (this.port?.owns(id) && utf8Length(raw) <= MAX_MEDIA_RESPONSE_BYTES) {
      this.port.answer(id, msg.ok, msg.v, msg.e);
    }
  }

  private onPush(msg: JsonObject, raw: string): void {
    if (!hasOnly(msg, ["ev", "p"], ["ev", "p"]) || typeof msg.ev !== "string" || !isObject(msg.p)) return;
    const ev = msg.ev;
    const p = msg.p;
    if (!L2_PUSHES.includes(ev)) {
      const limit = ev === "surface.tree" || ev === "modal.open" || ev === "styles" ? MAX_TREE_PUSH_BYTES : MAX_MESSAGE_BYTES;
      if (this.port !== null && utf8Length(raw) <= limit) this.port.deliver(msg);
      return;
    }
    if (!isId(p.id)) return;
    const id = p.id;
    if (utf8Length(raw) > MAX_MESSAGE_BYTES) {
      this.fail(id, new ShimError("EINVAL", "message larger than 1 MiB"));
      return;
    }
    const on = { "shim.call": this.onCall, "shim.store": this.onStore, "shim.internal": this.onInternal, "shim.register": this.onRegister, "shim.unregister": this.onUnregister };
    const run = on[ev as keyof typeof on].call(this, p);
    run.then(
      (text) => {
        if (!this.dead) this.result(id, text);
      },
      (e: unknown) => {
        if (!this.dead) this.fail(id, toShimError(e));
      },
    );
  }

  // ------------------------------------------------------------------ L2 pushes

  private serializeOpts() {
    return {
      now: () => this.env.now(),
      yieldNow: () => this.yielder.yieldNow(),
      alive: () => !this.dead,
      dropKey: (k: string) => neverKey(k),
    };
  }

  /** Wait for a Steam promise at most CALL_TIMEOUT_MS. */
  private within(p: PromiseLike<unknown>): Promise<unknown> {
    return new Promise((resolve, reject) => {
      let settled = false;
      const timer = this.env.setTimeout(() => {
        if (settled) return;
        settled = true;
        this.cancels.delete(cancel);
        reject(new ShimError("ETIMEDOUT", "Steam did not answer within 5 s"));
      }, CALL_TIMEOUT_MS);
      const cancel = (): void => {
        if (settled) return;
        settled = true;
        this.env.clearTimeout(timer);
        reject(new ShimError("EINTERNAL", "the shim was replaced"));
      };
      this.cancels.add(cancel);
      const done = (fn: () => void) => () => {
        if (settled) return;
        settled = true;
        this.cancels.delete(cancel);
        this.env.clearTimeout(timer);
        fn();
      };
      try {
        p.then(
          (v) => done(() => resolve(v))(),
          (e: unknown) => done(() => reject(toShimError(e)))(),
        );
      } catch (e) {
        done(() => reject(toShimError(e)))();
      }
    });
  }

  private async onCall(p: JsonObject): Promise<string> {
    if (!hasOnly(p, ["id", "method", "args"], ["id", "method"]) || typeof p.method !== "string") {
      throw new ShimError("EINVAL", "shim.call takes {id, method, args}");
    }
    const method = p.method;
    const args = p.args === undefined ? [] : p.args;
    if (!Array.isArray(args) || args.length > MAX_ARGS) throw new ShimError("EINVAL", "args must be an array of at most 16 values");
    if (!isPluginCallable(method, "read") && !isPluginCallable(method, "write")) throw new ShimError("EPERM", "not plugin-callable");
    this.checkArgs(method, args, 0);
    let r = this.adapter.call(method, ...args);
    let then: unknown;
    try {
      then = isBag(r) ? (r as { then?: unknown }).then : undefined;
    } catch {
      then = undefined;
    }
    if (typeof then === "function") r = await this.within(r as PromiseLike<unknown>);
    return serialize(r, this.serializeOpts());
  }

  /** The contract's arity (`callback`: the shim adds one argument) and the entry's argument rules. */
  private checkArgs(method: string, args: unknown[], callback: number): void {
    const arity = this.adapter.arity(method);
    if (arity === undefined) throw new ShimError("ENOTSUP", "not in this Steam build's contract");
    if (arity === null) throw new ShimError("ENOTSUP", "no known arity on this Steam build");
    if (!this.adapter.has(method)) throw new ShimError("ENOTSUP", "missing on this Steam build");
    const [min, max] = [arity.min - callback, arity.max - callback];
    if (args.length < min || args.length > max) throw new ShimError("EINVAL", min === max ? `takes ${min} args` : `takes ${min} to ${max} args`);
    if (!argsAllowed(method, args)) throw new ShimError("EINVAL", "an argument its entry does not allow");
  }

  private async onRegister(p: JsonObject): Promise<string> {
    if (!hasOnly(p, ["id", "handle", "method", "args"], ["id", "handle", "method", "args"]) || !isId(p.handle) || typeof p.method !== "string" || !Array.isArray(p.args)) {
      throw new ShimError("EINVAL", "shim.register takes {id, handle, method, args}");
    }
    if (!isPluginCallable(p.method, "register")) throw new ShimError("EPERM", "not a plugin-callable registration");
    this.checkArgs(p.method, p.args, 1);
    if (!this.registry.add(p.handle, p.method, p.args)) throw new ShimError("EINTERNAL", "Steam refused the registration");
    return "{}";
  }

  private async onUnregister(p: JsonObject): Promise<string> {
    if (!hasOnly(p, ["id", "handle"], ["id", "handle"]) || !isId(p.handle)) throw new ShimError("EINVAL", "shim.unregister takes {id, handle}");
    this.registry.remove(p.handle);
    return "{}";
  }

  private async onStore(p: JsonObject): Promise<string> {
    if (!hasOnly(p, ["id", "store", "path"], ["id", "store", "path"]) || typeof p.store !== "string" || typeof p.path !== "string") {
      throw new ShimError("EINVAL", "shim.store takes {id, store, path}");
    }
    const store = p.store;
    const path = p.path;
    if (!STORE_PATH.test(path)) throw new ShimError("EINVAL", "path must be 1 to 8 dotted identifiers");
    const segs = path.split(".");
    if (segs.some(isForbiddenSegment)) throw new ShimError("EINVAL", "path names __proto__, prototype or constructor");
    if (!STORES.includes(store)) throw new ShimError("EINVAL", "not a Steam store");
    if (store === NEVER.neverStore || neverWord(store) !== undefined) throw new ShimError("EPERM", "never-listed store");
    if (!hasStoreEntries(store)) throw new ShimError("EPERM", "store has no plugin-callable members");
    if (segs.some(neverKey)) throw new ShimError("EPERM", "path segment on the never-list");
    if (storeEntriesFor(store, path).length === 0) throw new ShimError("EPERM", "not a plugin-callable member");
    let cur: unknown = this.adapter.store(store);
    if (cur === undefined || cur === null) throw new ShimError("ENOTSUP", "store missing on this Steam build");
    for (const seg of segs) {
      if (!isBag(cur)) {
        cur = null;
        break;
      }
      const r = readOwn(cur, seg, isMobxObservable(cur));
      cur = r.ok ? r.value : null;
    }
    return serialize(cur === undefined ? null : cur, this.serializeOpts());
  }

  private async onInternal(p: JsonObject): Promise<string> {
    const op = p.op;
    const needAppid = (): number => {
      if (!isAppId(p.appid)) throw new ShimError("EINVAL", "appid must be an integer 1..4294967295");
      return p.appid;
    };
    switch (op) {
      case "launchOptions.get": {
        if (!hasOnly(p, ["id", "op", "appid"], ["appid"])) throw new ShimError("EINVAL", "launchOptions.get takes {id, op, appid}");
        const appid = needAppid();
        const r = await readLaunchOptions(this.adapter, this.env, appid, (cancel) => {
          this.cancels.add(cancel);
          return () => this.cancels.delete(cancel);
        });
        return encodeOwn(r);
      }
      case "launchOptions.set": {
        if (!hasOnly(p, ["id", "op", "appid", "text"], ["appid", "text"]) || typeof p.text !== "string") {
          throw new ShimError("EINVAL", "launchOptions.set takes {id, op, appid, text}");
        }
        return encodeOwn(writeLaunchOptions(this.adapter, needAppid(), p.text));
      }
      case "app.name": {
        if (!hasOnly(p, ["id", "op", "appid"], ["appid"])) throw new ShimError("EINVAL", "app.name takes {id, op, appid}");
        return encodeOwn(appName(this.adapter, needAppid()));
      }
      case "library.read": {
        if (!hasOnly(p, ["id", "op", "appid"], ["appid"])) throw new ShimError("EINVAL", "library.read takes {id, op, appid}");
        return encodeOwn(libraryRead(this.adapter, needAppid()));
      }
      case "app.artworkChanged": {
        if (!hasOnly(p, ["id", "op", "appid", "text"], ["appid"]) || !["undefined", "string"].includes(typeof p["text"])) throw new ShimError("EINVAL", "app.artworkChanged takes {id, op, appid, text?}");
        return encodeOwn(artworkChanged(this.adapter, needAppid(), p["text"] as string | undefined));
      }
      default:
        throw new ShimError("EINVAL", "unknown shim.internal op");
    }
  }

  // ------------------------------------------------------------------ shim-l3

  /** shim-l3's port, once per injection (hostd hands it to shim-l3's start function). */
  private takePort(): L3Port | null {
    if (this.dead || this.portGiven) return null;
    this.portGiven = true;
    const port = new PortState({ send: (op, p, withId) => this.l3Send(op, p, withId) });
    this.port = port;
    return port.port;
  }

  private l3Send(op: string, p: JsonObject, withId: boolean): number | null {
    if (this.dead) throw new ShimError("EINTERNAL", "the shim stopped");
    const id = withId ? this.id() : undefined;
    if (!this.op(op, p, id)) throw new ShimError("EQUOTA", "not sent (larger than 1 MiB or the binding failed)");
    return id ?? null;
  }
}
