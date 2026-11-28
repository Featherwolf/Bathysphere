// SPDX-License-Identifier: MIT
/**
 * The fake host's clock. Everything time-based on the host side goes through it: plugin timers
 * (the runtime asks the host for them, §5.2), invoke timeouts, rate limits, user-activation
 * windows and the log limit. A {@link ManualClock} makes all of them deterministic: time moves
 * only when the test calls `advance`.
 */

export interface TimerHandle {
  readonly due: number;
}

export interface Clock {
  /** Milliseconds (Unix epoch for the real clock; starts at `start` for the manual clock). */
  now(): number;
  /** Run `fn` once after `ms`. */
  set(ms: number, fn: () => void): TimerHandle;
  clear(h: TimerHandle): void;
  /** `manual` or `real`. */
  readonly kind: "manual" | "real";
}

class RealHandle implements TimerHandle {
  constructor(
    readonly due: number,
    readonly t: NodeJS.Timeout,
  ) {}
}

export class RealClock implements Clock {
  readonly kind = "real" as const;
  now(): number {
    return Date.now();
  }
  set(ms: number, fn: () => void): TimerHandle {
    const t = setTimeout(fn, Math.min(ms, 2 ** 31 - 1));
    t.unref();
    return new RealHandle(Date.now() + ms, t);
  }
  clear(h: TimerHandle): void {
    if (h instanceof RealHandle) clearTimeout(h.t);
  }
}

interface ManualTimer extends TimerHandle {
  readonly seq: number;
  fn: () => void;
  cancelled: boolean;
}

/** A clock that moves only on {@link ManualClock.advance}. */
export class ManualClock implements Clock {
  readonly kind = "manual" as const;
  private t: number;
  private seq = 0;
  private timers: ManualTimer[] = [];
  /** Called between firings so the host can let the sandbox process each one. */
  settle: () => Promise<void> = () => new Promise((r) => setImmediate(r));

  constructor(start = Date.UTC(2026, 10, 27, 12, 0, 0)) {
    this.t = start;
  }

  now(): number {
    return this.t;
  }

  set(ms: number, fn: () => void): TimerHandle {
    const h: ManualTimer = { due: this.t + Math.max(0, ms), seq: ++this.seq, fn, cancelled: false };
    this.timers.push(h);
    return h;
  }

  clear(h: TimerHandle): void {
    const m = h as ManualTimer;
    m.cancelled = true;
    this.timers = this.timers.filter((x) => x !== m);
  }

  /** Timers not yet fired. */
  get pending(): number {
    return this.timers.length;
  }

  /**
   * Moves time forward by `ms`, firing every timer that falls due in order (earliest first, then
   * in the order they were set), and waits for the host and sandbox to settle after each one, so
   * timers the plugin sets from a callback fire within the same advance when they fall due.
   */
  async advance(ms: number): Promise<void> {
    if (!(ms >= 0)) throw new RangeError("advance(ms): ms must be ≥ 0");
    const end = this.t + ms;
    for (;;) {
      await this.settle();
      const next = this.timers
        .filter((x) => x.due <= end)
        .sort((a, b) => a.due - b.due || a.seq - b.seq)[0];
      if (!next) break;
      this.timers = this.timers.filter((x) => x !== next);
      this.t = Math.max(this.t, next.due);
      if (!next.cancelled) next.fn();
    }
    this.t = end;
    await this.settle();
  }
}
