// SPDX-License-Identifier: GPL-2.0-or-later
// A manual clock for unit tests: timers run only when the test advances time.

interface Timer {
  id: number;
  at: number;
  fn: () => void;
  every: number | null;
}

export class FakeClock {
  t = 0;
  private seq = 1;
  private readonly timers = new Map<number, Timer>();

  now = (): number => this.t;

  setTimeout = (fn: () => void, ms: number): unknown => {
    const id = this.seq++;
    this.timers.set(id, { id, at: this.t + Math.max(0, ms), fn, every: null });
    return id;
  };

  clearTimeout = (h: unknown): void => {
    this.timers.delete(h as number);
  };

  setInterval = (fn: () => void, ms: number): unknown => {
    const id = this.seq++;
    this.timers.set(id, { id, at: this.t + ms, fn, every: Math.max(1, ms) });
    return id;
  };

  clearInterval = (h: unknown): void => {
    this.timers.delete(h as number);
  };

  pending(): number {
    return this.timers.size;
  }

  /** Run every timer due within `ms`, in time order. */
  advance(ms: number): void {
    const end = this.t + ms;
    for (;;) {
      let next: Timer | undefined;
      for (const x of this.timers.values()) if (x.at <= end && (next === undefined || x.at < next.at)) next = x;
      if (next === undefined) break;
      this.t = next.at;
      if (next.every === null) this.timers.delete(next.id);
      else next.at += next.every;
      next.fn();
    }
    this.t = end;
  }
}

/** Let promise callbacks and setImmediate-scheduled work run. */
export async function flush(rounds = 5): Promise<void> {
  for (let i = 0; i < rounds; i++) await new Promise<void>((r) => setImmediate(r));
}
