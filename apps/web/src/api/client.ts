// SPDX-License-Identifier: GPL-2.0-or-later
/**
 * The web UI's connection to hostd (SPEC §8.1, §8.2): one WebSocket at `/api/ws`, `hello {client:
 * "web"}`, requests matched to responses by id, pushes to listeners, and reconnects.
 *
 * Authentication (§8.1, D-WEB-AUTH): there are no cookies. Browsers cannot put a header on a
 * WebSocket upgrade, so the socket offers the token as the subprotocol `bathysphere.token.<token>`
 * next to `bathysphere.v1` (which hostd selects); the token never goes into the WebSocket URL. When
 * a socket fails before it opened, the client asks hostd whether it still accepts the token:
 * `GET /` with `Authorization: Bearer <token>` (no credentials mode, so nothing else rides along).
 * A 401/403 there means the token is no longer valid (hostd restarted and drew a new one, or the
 * device token was revoked or expired): the client stops and reports `unauthorized`. Anything else
 * (hostd down or starting, network gone) is retried with backoff. A loopback page with no token at
 * all (opened without the link from Home) is `unauthorized` at once.
 */
import { denial, type ClientClass } from "./access.js";
import { WS_PATH, type HelloResult, type Push, type Response } from "./protocol.js";
import { wsProtocols } from "./token.js";

/** Codes the client produces itself (hostd's are the §5.2 set). */
export const CLIENT_CODES = { disconnected: "EDISCONNECTED", timeout: "ETIMEDOUT", denied: "EPERM" } as const;

export class HostError extends Error {
  constructor(
    readonly code: string,
    message: string,
    /** True when the client refused the op itself, without sending it. */
    readonly local = false,
  ) {
    super(message);
    this.name = "HostError";
  }
}

export type ConnState =
  | { kind: "connecting"; attempt: number }
  | { kind: "open"; hello: HelloResult; session: number; cls: ClientClass }
  | { kind: "pairing" }
  | { kind: "waiting"; attempt: number; retryAt: number; reason: string }
  /** `noToken`: the page has no token at all (not a token hostd stopped accepting). */
  | { kind: "unauthorized"; reason: string; noToken?: boolean }
  | { kind: "stopped" };

/** The parts of the WebSocket API the client uses (a fake in unit tests). */
export interface SocketLike {
  readonly readyState: number;
  onopen: ((ev: unknown) => void) | null;
  onclose: ((ev: { code: number; reason: string }) => void) | null;
  onerror: ((ev: unknown) => void) | null;
  onmessage: ((ev: { data: unknown }) => void) | null;
  send(data: string): void;
  close(code?: number, reason?: string): void;
}

export interface ClientDeps {
  wsUrl: string;
  /** `new WebSocket(url, protocols)`. */
  openSocket: (url: string, protocols: string[]) => SocketLike;
  /**
   * `GET /` with `Authorization: Bearer <token>`: resolves to the HTTP status (403 when hostd does
   * not accept the token), rejects on network errors.
   */
  checkToken: (bearer: string) => Promise<number>;
  bearer: () => string | null;
  cls: () => ClientClass;
  version: string;
  setTimeout: (fn: () => void, ms: number) => unknown;
  clearTimeout: (t: unknown) => void;
  now: () => number;
  random: () => number;
}

/** Reconnect delays (ms); the last repeats. Each gets ±20% jitter. */
export const BACKOFF_MS = [500, 1000, 2000, 4000, 8000, 15000] as const;
export const DEFAULT_TIMEOUT_MS = 30_000;
/** Ops that may legitimately take long (TUF download, verification, a sandbox start). */
const SLOW_OPS = new Set(["install.start", "update.apply", "update.check", "store.catalog", "surface.open"]);
const SLOW_TIMEOUT_MS = 120_000;
/** Largest request id (§8.2: 0..2^53−1). */
const MAX_ID = Number.MAX_SAFE_INTEGER;
/** Pushes the web UI never acts on: they go to trusted clients only (§8.2). */
const TRUSTED_ONLY_PUSHES = new Set(["consent.request", "doctor.progress"]);

interface Pending {
  op: string;
  resolve: (v: unknown) => void;
  reject: (e: HostError) => void;
  timer: unknown;
}

type PushListener = (p: Record<string, unknown>) => void;

export class HostClient {
  private ws: SocketLike | null = null;
  private state: ConnState = { kind: "stopped" };
  private nextId = 1;
  private readonly pending = new Map<number, Pending>();
  private readonly pushListeners = new Map<string, Set<PushListener>>();
  private readonly stateListeners = new Set<(s: ConnState) => void>();
  private attempt = 0;
  private session = 0;
  private retryTimer: unknown = null;
  private stopped = true;
  /** Messages sent, for tests and the debug view (op names only, never params). */
  readonly sentOps: string[] = [];

  constructor(private readonly deps: ClientDeps) {}

  get current(): ConnState {
    return this.state;
  }

  /** The class of the open connection (`unpaired` until a paired hello). */
  get cls(): ClientClass {
    return this.state.kind === "open" ? this.state.cls : this.deps.cls();
  }

  start(): void {
    if (!this.stopped) return;
    this.stopped = false;
    this.connect();
  }

  stop(): void {
    this.stopped = true;
    this.clearRetry();
    const ws = this.ws;
    this.ws = null;
    if (ws) {
      ws.onclose = null;
      ws.onmessage = null;
      ws.onerror = null;
      ws.onopen = null;
      try {
        ws.close(1000, "bye");
      } catch {
        /* already closed */
      }
    }
    this.failPending("stopped");
    this.setState({ kind: "stopped" });
  }

  /** Reconnect now (a "Try again" button, `online`, the page becoming visible). */
  retryNow(): void {
    if (this.stopped) {
      this.start();
      return;
    }
    if (this.state.kind === "waiting" || this.state.kind === "unauthorized") {
      this.clearRetry();
      this.connect();
    }
  }

  /** Drop the connection and connect again (the class may have changed, e.g. after pairing). */
  restart(): void {
    this.stop();
    this.attempt = 0;
    this.start();
  }

  onState(fn: (s: ConnState) => void): () => void {
    this.stateListeners.add(fn);
    return () => this.stateListeners.delete(fn);
  }

  on(ev: string, fn: PushListener): () => void {
    let set = this.pushListeners.get(ev);
    if (!set) this.pushListeners.set(ev, (set = new Set()));
    set.add(fn);
    return () => set.delete(fn);
  }

  /**
   * Send `op`. Rejects with a {@link HostError}: hostd's error, `EPERM` (local) for an op this
   * client may not use (never sent), `EDISCONNECTED`, or `ETIMEDOUT`.
   */
  call<T = unknown>(op: string, p: Record<string, unknown> = {}, opts: { timeoutMs?: number } = {}): Promise<T> {
    const why = denial(op, this.cls, p);
    if (why !== null) return Promise.reject(new HostError(CLIENT_CODES.denied, why, true));
    const ready = this.state.kind === "open" || (this.state.kind === "pairing" && op === "remote.pair.complete");
    const ws = this.ws;
    if (!ready || !ws) return Promise.reject(new HostError(CLIENT_CODES.disconnected, "Not connected to Bathysphere"));
    return this.send<T>(ws, op, p, opts.timeoutMs ?? (SLOW_OPS.has(op) ? SLOW_TIMEOUT_MS : DEFAULT_TIMEOUT_MS));
  }

  /** A cheap request that proves the socket is alive; a timeout drops it (reconnect follows). */
  async probe(timeoutMs = 5000): Promise<boolean> {
    if (this.state.kind !== "open") return false;
    try {
      await this.call("settings.get", {}, { timeoutMs });
      return true;
    } catch (e) {
      if (e instanceof HostError && e.code === CLIENT_CODES.timeout) this.ws?.close(4000, "probe timed out");
      return false;
    }
  }

  // --- internals ----------------------------------------------------------------------------

  private send<T>(ws: SocketLike, op: string, p: Record<string, unknown>, timeoutMs: number): Promise<T> {
    const id = this.nextId;
    this.nextId = this.nextId >= MAX_ID ? 1 : this.nextId + 1;
    return new Promise<T>((resolve, reject) => {
      const timer = this.deps.setTimeout(() => {
        if (this.pending.delete(id)) reject(new HostError(CLIENT_CODES.timeout, `${op} timed out`));
      }, timeoutMs);
      this.pending.set(id, { op, resolve: resolve as (v: unknown) => void, reject, timer });
      try {
        ws.send(JSON.stringify({ id, op, p }));
        this.sentOps.push(op);
      } catch {
        this.deps.clearTimeout(timer);
        this.pending.delete(id);
        reject(new HostError(CLIENT_CODES.disconnected, "Not connected to Bathysphere"));
      }
    });
  }

  private setState(s: ConnState): void {
    this.state = s;
    for (const fn of [...this.stateListeners]) {
      try {
        fn(s);
      } catch (e) {
        console.error(e);
      }
    }
  }

  private clearRetry(): void {
    if (this.retryTimer !== null) this.deps.clearTimeout(this.retryTimer);
    this.retryTimer = null;
  }

  private failPending(why: string): void {
    for (const [id, p] of this.pending) {
      this.deps.clearTimeout(p.timer);
      p.reject(new HostError(CLIENT_CODES.disconnected, `Connection lost (${why})`));
      this.pending.delete(id);
    }
  }

  private connect(): void {
    if (this.stopped) return;
    const bearer = this.deps.bearer();
    if (bearer === null && this.deps.cls() !== "unpaired") {
      // Nothing to sign in with: hostd would refuse every upgrade, and retrying cannot help.
      this.setState({ kind: "unauthorized", reason: "This page has no token", noToken: true });
      return;
    }
    this.attempt += 1;
    this.setState({ kind: "connecting", attempt: this.attempt });
    let ws: SocketLike;
    try {
      ws = this.deps.openSocket(this.deps.wsUrl, wsProtocols(bearer));
    } catch {
      this.scheduleRetry("could not open a connection");
      return;
    }
    this.ws = ws;
    let opened = false;
    ws.onopen = () => {
      if (this.ws !== ws) return;
      opened = true;
      const cls = this.deps.cls();
      if (cls === "unpaired") {
        this.attempt = 0;
        this.setState({ kind: "pairing" });
        return;
      }
      this.send<HelloResult>(ws, "hello", { client: "web", version: this.deps.version }, DEFAULT_TIMEOUT_MS).then(
        (hello) => {
          if (this.ws !== ws) return;
          this.attempt = 0;
          this.session += 1;
          this.setState({ kind: "open", hello, session: this.session, cls });
        },
        (e: HostError) => {
          if (this.ws !== ws) return;
          if (e.code === "EPERM") {
            // A LAN connection whose device token hostd no longer accepts is unpaired (§8.2).
            this.dropSocket(ws);
            this.failPending("refused");
            this.setState({ kind: "unauthorized", reason: e.message });
          } else {
            ws.close(4001, "hello failed");
          }
        },
      );
    };
    ws.onmessage = (ev) => {
      if (this.ws === ws) this.dispatch(ev.data);
    };
    ws.onerror = () => {
      /* onclose follows */
    };
    ws.onclose = () => {
      if (this.ws !== ws) return;
      this.ws = null;
      this.failPending("closed");
      if (this.stopped) return;
      if (opened) {
        this.scheduleRetry("the connection to Bathysphere was lost");
      } else {
        void this.checkAuthThenRetry();
      }
    };
  }

  private dropSocket(ws: SocketLike): void {
    ws.onclose = null;
    ws.onmessage = null;
    if (this.ws === ws) this.ws = null;
    try {
      ws.close(1000, "refused");
    } catch {
      /* already closed */
    }
  }

  /** The socket never opened: does hostd still accept our token? */
  private async checkAuthThenRetry(): Promise<void> {
    const bearer = this.deps.bearer();
    if (bearer === null) {
      // An unpaired phone has nothing to check: hostd is not reachable (or busy) for now.
      this.scheduleRetry("Bathysphere is not reachable");
      return;
    }
    let status: number;
    try {
      status = await this.deps.checkToken(bearer);
    } catch {
      this.scheduleRetry("Bathysphere is not reachable");
      return;
    }
    if (this.stopped) return;
    if (status === 401 || status === 403) {
      this.setState({ kind: "unauthorized", reason: "Bathysphere did not accept this page's token" });
      return;
    }
    // 200: the token is good and the upgrade failed for another reason (hostd starting, a full
    // listener); anything else: hostd is unhealthy. Either way the next attempt follows the
    // backoff, so a socket that keeps failing never spins.
    this.scheduleRetry(status === 200 ? "reconnecting" : `Bathysphere answered ${status}`);
  }

  private scheduleRetry(reason: string): void {
    if (this.stopped) return;
    this.clearRetry();
    const base = BACKOFF_MS[Math.min(Math.max(this.attempt - 1, 0), BACKOFF_MS.length - 1)] ?? 15000;
    const delay = Math.round(base * (0.8 + 0.4 * this.deps.random()));
    this.setState({ kind: "waiting", attempt: this.attempt, retryAt: this.deps.now() + delay, reason });
    this.retryTimer = this.deps.setTimeout(() => {
      this.retryTimer = null;
      this.connect();
    }, delay);
  }

  private dispatch(data: unknown): void {
    if (typeof data !== "string") return;
    let msg: unknown;
    try {
      msg = JSON.parse(data);
    } catch {
      return;
    }
    if (!msg || typeof msg !== "object" || Array.isArray(msg)) return;
    const m = msg as Record<string, unknown>;
    if (typeof m["ev"] === "string") {
      const p = m["p"];
      if (!p || typeof p !== "object" || Array.isArray(p)) return;
      this.emit({ ev: m["ev"], p: p as Record<string, unknown> });
      return;
    }
    if (typeof m["id"] !== "number") return;
    const r = m as unknown as Response;
    const pending = this.pending.get(r.id);
    if (!pending) return; // late reply after a timeout, or not ours
    this.pending.delete(r.id);
    this.deps.clearTimeout(pending.timer);
    if (r.ok === true) pending.resolve(r.v);
    else if (r.ok === false && r.e && typeof r.e.code === "string") pending.reject(new HostError(r.e.code, String(r.e.message ?? r.e.code)));
    else pending.reject(new HostError("EINTERNAL", `malformed response to ${pending.op}`));
  }

  private emit(push: Push): void {
    if (TRUSTED_ONLY_PUSHES.has(push.ev)) return;
    for (const fn of [...(this.pushListeners.get(push.ev) ?? [])]) {
      try {
        fn(push.p);
      } catch (e) {
        console.error(e);
      }
    }
    for (const fn of [...(this.pushListeners.get("*") ?? [])]) {
      try {
        fn({ ev: push.ev, ...push.p });
      } catch (e) {
        console.error(e);
      }
    }
  }
}

/** The browser wiring of {@link ClientDeps}. */
export function browserDeps(opts: { bearer: () => string | null; cls: () => ClientClass; version: string }): ClientDeps {
  const loc = window.location;
  const wsUrl = `${loc.protocol === "https:" ? "wss" : "ws"}://${loc.host}${WS_PATH}`;
  return {
    wsUrl,
    openSocket: (url, protocols) => new WebSocket(url, protocols) as unknown as SocketLike,
    checkToken: async (bearer) => {
      const res = await fetch("/", {
        headers: { Authorization: `Bearer ${bearer}` },
        cache: "no-store",
        credentials: "omit",
        redirect: "error",
        referrerPolicy: "no-referrer",
      });
      try {
        await res.body?.cancel();
      } catch {
        /* nothing to drain */
      }
      return res.status;
    },
    bearer: opts.bearer,
    cls: opts.cls,
    version: opts.version,
    setTimeout: (fn, ms) => window.setTimeout(fn, ms),
    clearTimeout: (t) => window.clearTimeout(t as number),
    now: () => Date.now(),
    random: () => Math.random(),
  };
}
