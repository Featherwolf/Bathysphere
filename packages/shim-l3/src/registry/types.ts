// SPDX-License-Identifier: GPL-2.0-or-later
// @layer L3
// What the resolver needs from a bundler era's module system (anchors/README.md "Units").
import type { Era } from "../pack";

/** One unit: a webpack module factory or a Vite chunk. */
export interface Unit {
  /** webpack module id, or the chunk's URL. */
  readonly id: string;
  /** The unit's code: `String(factory)` (webpack) or the chunk's text from its own URL (Vite). */
  source(): Promise<string | null>;
  /**
   * The values the unit makes reachable through the module system: its exports object (or
   * namespace) and every exported value, plus the `module.exports` of exported CommonJS
   * wrappers (Vite). Evaluates nothing that has not run already, except webpack's
   * `__webpack_require__(id)` for a module that is not in the cache yet.
   */
  values(): Promise<unknown[]>;
}

export interface ModuleSystem {
  readonly era: Era;
  units(): Promise<Unit[]>;
  /** A short description for health reasons. */
  describe(): string;
}

/** Yields to the event loop every `sliceMs` of work, so a long scan never blocks Steam's UI. */
export class Slicer {
  private last: number;
  constructor(
    private readonly now: () => number,
    private readonly yieldNow: () => Promise<void>,
    private readonly sliceMs = 8,
  ) {
    this.last = now();
  }
  async tick(): Promise<void> {
    if (this.now() - this.last >= this.sliceMs) {
      await this.yieldNow();
      this.last = this.now();
    }
  }
}
