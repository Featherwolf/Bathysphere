// SPDX-License-Identifier: MIT
/**
 * Rate and in-flight limits of §4 and §5.3 (ported from `bathys_proto::caps`): the broker's
 * token bucket (50/s, burst 200, per plugin), per-method windows and in-flight counts, all `ERATE`.
 */
import type { Clock } from "../clock.js";
import { SYSTEM_SET_METHODS } from "./knobs.js";

interface RateLimit {
  methods: readonly string[];
  /** One budget shared by all `methods` (else one per method). */
  shared: boolean;
  max: number;
  perMs: number;
  /** Per surface instance (`ui.refresh`). */
  perInstance?: boolean;
}

export const RATE_LIMITS: readonly RateLimit[] = [
  { methods: ["steam.call", "steam.store.get"], shared: true, max: 10, perMs: 1000 },
  { methods: SYSTEM_SET_METHODS, shared: false, max: 2, perMs: 1000 },
  { methods: ["system.chargeLimit.set", "system.chargeBehaviour.set"], shared: false, max: 1, perMs: 10_000 },
  { methods: ["system.profiles.set"], shared: false, max: 1, perMs: 1000 },
  { methods: ["steam.gamefiles.find"], shared: false, max: 1, perMs: 1000 },
  { methods: ["system.sensors.read"], shared: false, max: 2, perMs: 1000 },
  { methods: ["steam.apps.launch"], shared: false, max: 1, perMs: 30_000 },
  { methods: ["steam.storage.usage"], shared: false, max: 2, perMs: 1000 },
  { methods: ["steam.movies.set"], shared: false, max: 3, perMs: 1000 },
  { methods: ["steam.home.suggest", "steam.home.clear"], shared: false, max: 10, perMs: 60_000 },
  { methods: ["system.bluetooth.get"], shared: false, max: 4, perMs: 1000 },
  { methods: ["system.bluetooth.set", "system.bluetooth.connect"], shared: false, max: 2, perMs: 1000 },
  { methods: ["toasts.show"], shared: false, max: 1, perMs: 1000 },
  { methods: ["toasts.show"], shared: false, max: 10, perMs: 60_000 },
  { methods: ["ui.refresh"], shared: false, max: 4, perMs: 1000, perInstance: true },
];

export const IN_FLIGHT_LIMITS: ReadonlyArray<{ methods: readonly string[]; max: number }> = [
  { methods: ["steam.call", "steam.store.get"], max: 2 },
  { methods: ["net.fetch"], max: 8 },
  { methods: SYSTEM_SET_METHODS, max: 1 },
  { methods: ["steam.gamefiles.find"], max: 1 },
  { methods: ["steam.storage.usage", "steam.storage.clear"], max: 1 },
  { methods: ["system.bluetooth.get"], max: 1 },
  { methods: ["system.bluetooth.set", "system.bluetooth.connect"], max: 1 },
];

/** Methods that consume a user activation, and the window it must fall in (§5.3). */
export const ACTIVATION_WINDOWS: Readonly<Record<string, number>> = {
  "steam.apps.launch": 5000,
  "clipboard.write": 2000,
  "ui.openUrl": 2000,
  "steam.storage.clear": 5000,
};

export const CALLS_PER_SECOND = 50;
export const CALL_BURST = 200;

export class Limiter {
  private tokens = CALL_BURST;
  private refilled: number;
  private windows = new Map<string, number[]>();
  private inFlight = new Map<number, number>();

  constructor(private readonly clock: Clock) {
    this.refilled = clock.now();
  }

  /** The broker's token bucket; `false` when empty. */
  takeToken(): boolean {
    const now = this.clock.now();
    this.tokens = Math.min(CALL_BURST, this.tokens + ((now - this.refilled) * CALLS_PER_SECOND) / 1000);
    this.refilled = now;
    if (this.tokens < 1) return false;
    this.tokens -= 1;
    return true;
  }

  /**
   * Checks and records the per-method windows of `method` (`instance` for per-instance limits).
   * Returns the limit hit, or `undefined` (and records the call) when within every window.
   */
  rate(method: string, instance?: string): string | undefined {
    const now = this.clock.now();
    const keys: Array<{ key: string; l: RateLimit }> = [];
    RATE_LIMITS.forEach((l, idx) => {
      if (!l.methods.includes(method)) return;
      const scope = l.shared ? "*" : method;
      keys.push({ key: `${idx}:${scope}:${l.perInstance ? (instance ?? "") : ""}`, l });
    });
    for (const { key, l } of keys) {
      const w = (this.windows.get(key) ?? []).filter((t) => now - t < l.perMs);
      this.windows.set(key, w);
      if (w.length >= l.max) {
        return `${l.shared ? l.methods.join(" and ") : method} allows ${l.max} call${l.max === 1 ? "" : "s"} per ${l.perMs >= 1000 ? `${l.perMs / 1000} s` : `${l.perMs} ms`}${l.perInstance ? " per surface instance" : ""}`;
      }
    }
    for (const { key } of keys) this.windows.get(key)!.push(now);
    return undefined;
  }

  /** Takes an in-flight slot for `method`; returns a release function, or a message when full. */
  enter(method: string): (() => void) | string {
    const hits = IN_FLIGHT_LIMITS.map((l, i) => ({ l, i })).filter(({ l }) => l.methods.includes(method));
    for (const { l, i } of hits) {
      if ((this.inFlight.get(i) ?? 0) >= l.max) {
        return `at most ${l.max} ${l.methods.length > 2 ? "system.*.set" : l.methods.join(" and ")} call${l.max === 1 ? "" : "s"} in flight`;
      }
    }
    for (const { i } of hits) this.inFlight.set(i, (this.inFlight.get(i) ?? 0) + 1);
    let released = false;
    return () => {
      if (released) return;
      released = true;
      for (const { i } of hits) this.inFlight.set(i, (this.inFlight.get(i) ?? 1) - 1);
    };
  }
}
