// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/** Small async building blocks: sleeping, cooperative yielding, a keyed mutex and a semaphore. */

export function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

/**
 * Lets long parses give the runtime a turn. The sandbox traps after 2 s of wasm time without a read
 * from stdin (SPEC §5.1); `await sleep(0)` sends a timer to the host and blocks on its answer, which
 * resets that watchdog. Call `step(n)` with the work done since the last call.
 */
export class Yielder {
  private done = 0;
  constructor(private readonly every = 64 * 1024) {}

  async step(units: number): Promise<void> {
    this.done += units;
    if (this.done >= this.every) {
      this.done = 0;
      await sleep(0);
    }
  }
}

/** Runs tasks one at a time per key, in call order (a promise chain per key). */
export class KeyedMutex {
  private readonly tails = new Map<string, Promise<unknown>>();

  run<T>(key: string, task: () => Promise<T>): Promise<T> {
    const prev = this.tails.get(key) ?? Promise.resolve();
    const next = prev.then(task, task);
    const tail = next.catch(() => undefined);
    this.tails.set(key, tail);
    void tail.then(() => {
      if (this.tails.get(key) === tail) this.tails.delete(key);
    });
    return next;
  }
}

/** At most `limit` holders at a time; waiters are served first in, first out. */
export class Semaphore {
  private active = 0;
  private readonly queue: Array<() => void> = [];

  constructor(private readonly limit: number) {}

  async use<T>(task: () => Promise<T>): Promise<T> {
    if (this.active >= this.limit) await new Promise<void>((resolve) => this.queue.push(resolve));
    else this.active++;
    try {
      return await task();
    } finally {
      const next = this.queue.shift();
      if (next) next();
      else this.active--;
    }
  }
}
