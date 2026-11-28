// SPDX-License-Identifier: MIT
/**
 * The fake broker (§4 "Broker", §5.3): every runtime `call` is checked like hostd checks it,
 * then answered by an in-memory fake (or a responder). Order of checks:
 *
 * 1. the broker's token bucket (50/s, burst 200) → `ERATE`;
 * 2. unknown method → `EINVAL`;
 * 3. permission not granted, or its base layer not declared → `EPERM`;
 * 4. params (`./params.ts`) → `EINVAL` / `EQUOTA`;
 * 5. for the methods of `ACTIVATION_WINDOWS`, their own pre-checks (the `clipboard.write` lockout,
 *    `ui.openUrl`'s URL and open surface), then the user activation is peeked, not consumed
 *    → `EPERM` (such a refusal counts towards no rate limit);
 * 6. per-method rate and in-flight limits → `ERATE` (a call refused here keeps its activation);
 * 7. the activation is consumed;
 * 8. the method: a responder if one is set for it (it stands in for the method's state rules,
 *    the activation of 5 and 7 included), else the in-memory fake with its state rules (open
 *    surface, quotas, allowlists, layer health, ...).
 *
 * This is hostd's order (crates/bathys-hostd/src/broker/mod.rs, SPEC §5.3).
 */
import type { Layers, Manifest, SettingValue } from "@bathysphere/sdk";
import type { Clock } from "../clock.js";
import { BrokerError, isErrorCode, type ErrorCode } from "../errors.js";
import type { Fixtures } from "../fixtures.js";
import { parseWebUrl, wire } from "../rules.js";
import { PROTO_TABLES } from "../tables.js";
import { ACTIVATION_WINDOWS, Limiter } from "./limits.js";
import { normalizeParams } from "./params.js";
import type { BrokerState } from "./state.js";

/** A host dialog the plugin asked for (§5.3 "Host dialogs", §4 hardware confirms). */
export type DialogRequest =
  | { kind: "confirm"; title: string; body: string; lines?: string[]; ok: string; cancel?: string; destructive?: boolean }
  | { kind: "details"; title: string; body: string; lines?: string[] }
  | { kind: "openUrl"; url: string; confirm: boolean }
  | { kind: "hardware"; knob: string; value: unknown; text: string };

/** What the broker needs from the rest of the host. */
export interface HostServices {
  readonly clock: Clock;
  readonly manifest: Manifest;
  /** Declared layers (§3.3). */
  readonly declared: Layers;
  /** Layers on now (declared, enabled, healthy): `init.layers`, `plugin.info`. */
  readonly layersOn: Layers;
  readonly granted: ReadonlySet<string>;
  settings(): Record<string, SettingValue>;
  /** Any surface instance or modal of the plugin open? */
  anySurfaceOpen(): boolean;
  /** A surface the user can confirm hardware writes on (Home or the overlay, not Steam). */
  homeSurfaceOpen(): boolean;
  instanceOpen(surface: string, id: string, inst: number): boolean;
  /** `ui.refresh`: render the instance again and deliver the tree. */
  refreshInstance(surface: string, id: string, inst: number): Promise<void>;
  /** `ui.modal.open`; throws `BrokerError`. */
  openModal(surface: string, id: string, inst: number, tree: unknown): string;
  /** `ui.modal.close`; throws `BrokerError`. */
  closeModal(modalId: string): void;
  /** Shows a host dialog and resolves with the user's answer (throws `BrokerError` `EBUSY`/`EINVAL`). */
  openDialog(d: DialogRequest): Promise<unknown>;
  /** Is there a user activation for `method` newer than `windowMs`? (Peeks; does not consume it.) */
  hasActivation(method: string, windowMs: number): boolean;
  /** Consumes a user activation for `method` newer than `windowMs`; false when there is none. */
  consumeActivation(method: string, windowMs: number): boolean;
  /** `events.subscribe`: replace the runtime subscription set. */
  setSubscription(names: string[]): void;
  /** `hardware.changed` to the plugin (when subscribed). */
  hardwareChanged(knob: string, reason: string): void;
}

export interface MethodContext {
  readonly method: string;
  readonly host: HostServices;
  readonly state: BrokerState;
  /** Fail with a code. */
  fail(code: ErrorCode, message: string): never;
}

export type MethodImpl = (p: Record<string, unknown>, ctx: MethodContext) => unknown;

/** One recorded broker call. */
export interface CallRecord {
  /** The runtime's call id. */
  id: number;
  method: string;
  /** `p` as the runtime sent it. */
  params: unknown;
  /** Host clock when it arrived. */
  at: number;
  /** Set when answered. */
  ok?: boolean;
  result?: unknown;
  error?: { code: ErrorCode; message: string };
}

const METHOD_PERMISSION = new Map<string, string | null>(PROTO_TABLES.methods.map(([m, p]) => [m, p]));
const PERMISSION_LAYER = new Map<string, string>(PROTO_TABLES.permissions.map(([p, l]) => [p, l]));

export interface BrokerOptions {
  /** Apply rate and in-flight limits (default true). */
  rateLimits: boolean;
  responders: Fixtures["responders"];
}

export class Broker {
  readonly limiter: Limiter;
  private readonly impls: Record<string, MethodImpl>;

  constructor(
    readonly host: HostServices,
    readonly state: BrokerState,
    impls: Record<string, MethodImpl>,
    readonly options: BrokerOptions,
  ) {
    this.limiter = new Limiter(host.clock);
    this.impls = impls;
  }

  /** Static gate: unknown method → EINVAL; permission not granted / layer not declared → EPERM. */
  authorize(method: string): void {
    if (!METHOD_PERMISSION.has(method)) throw new BrokerError("EINVAL", `unknown method \`${method}\``);
    const perm = METHOD_PERMISSION.get(method);
    if (perm) {
      if (!this.host.granted.has(perm)) throw new BrokerError("EPERM", `\`${method}\` needs permission \`${perm}\`, which is not granted`);
      const layer = PERMISSION_LAYER.get(perm) as keyof Layers;
      if (!this.host.declared[layer]) throw new BrokerError("EPERM", `\`${method}\` needs layer ${layer.toUpperCase()}, which the plugin does not declare`);
    }
  }

  /** Checks that come before an activation is consumed, so a call refused for another reason does not use up the user's action. */
  private beforeActivation(method: string, params: Record<string, unknown>): void {
    if (method === "clipboard.write" && this.host.clock.now() - this.state.lastHostCopy < 60_000) {
      throw new BrokerError("EPERM", "clipboard.write is refused for 60 s after a host Copy button was used");
    }
    if (method === "ui.openUrl") {
      const u = parseWebUrl(params.url as string, 2048);
      if (typeof u === "string") throw new BrokerError("EINVAL", `\`url\`: ${u}`);
      if (!this.host.anySurfaceOpen()) throw new BrokerError("EINVAL", "ui.openUrl needs an open surface of the plugin");
    }
  }

  /** Handle one call; resolves with the outcome (never rejects). */
  async handle(method: string, p: unknown): Promise<{ ok: true; v: unknown } | { ok: false; e: { code: ErrorCode; message: string } }> {
    let release: (() => void) | undefined;
    try {
      if (this.options.rateLimits && !this.limiter.takeToken()) {
        throw new BrokerError("ERATE", "the broker allows 50 calls per second per plugin (burst 200)");
      }
      this.authorize(method);
      const params = normalizeParams(method, p);
      // The activation is peeked before the rate limits and consumed after them: a call refused
      // for want of one does not count, and one refused by a rate limit keeps it.
      // A responder stands in for the method and its state rules (the activation included).
      const responded = Object.prototype.hasOwnProperty.call(this.options.responders ?? {}, method);
      const window = !responded && Object.prototype.hasOwnProperty.call(ACTIVATION_WINDOWS, method) ? ACTIVATION_WINDOWS[method]! : undefined;
      const noActivation = (w: number) => new BrokerError("EPERM", `\`${method}\` needs a user action of the plugin in the last ${w / 1000} s`);
      if (window !== undefined) {
        this.beforeActivation(method, params);
        if (!this.host.hasActivation(method, window)) throw noActivation(window);
      }
      if (this.options.rateLimits) {
        const inst = method === "ui.refresh" ? `${String(params.surface)}\u0000${String(params.id)}\u0000${String(params.inst)}` : undefined;
        const hit = this.limiter.rate(method, inst);
        if (hit) throw new BrokerError("ERATE", hit);
        const slot = this.limiter.enter(method);
        if (typeof slot === "string") throw new BrokerError("ERATE", slot);
        release = slot;
      }
      if (window !== undefined && !this.host.consumeActivation(method, window)) throw noActivation(window);
      const ctx: MethodContext = {
        method,
        host: this.host,
        state: this.state,
        fail(code, message): never {
          throw new BrokerError(code, message);
        },
      };
      const responders = this.options.responders ?? {};
      let v: unknown;
      if (Object.prototype.hasOwnProperty.call(responders, method)) {
        const r = responders[method];
        v = typeof r === "function" ? await (r as (p: Record<string, unknown>, ctx: MethodContext) => unknown)(wire(params), ctx) : r;
      } else {
        const impl = this.impls[method];
        if (!impl) throw new BrokerError("EINTERNAL", `the fake host has no implementation of \`${method}\``);
        v = await impl(params, ctx);
      }
      return { ok: true, v: v === undefined ? {} : wire(v) };
    } catch (e) {
      if (e instanceof BrokerError) return { ok: false, e: { code: e.code, message: e.message } };
      const code = e !== null && typeof e === "object" && "code" in e && isErrorCode((e as { code: unknown }).code) ? ((e as { code: ErrorCode }).code) : "EINTERNAL";
      return { ok: false, e: { code, message: e instanceof Error ? e.message : String(e) } };
    } finally {
      release?.();
    }
  }
}
