// SPDX-License-Identifier: GPL-2.0-or-later
// Steam registrations of one injection (SPEC §7.2): one Steam registration per method and arguments, shared by
// whoever asked for it, the shim's own watchers (host-internal) and plugin registrations (shim.register, one
// handle each). Each callback reaches every listener of its registration, and once its plugin handles (`toPlugins`,
// at most 10 a second per registration; the rest wait in order, at most 32, the oldest dropped first). A registration
// ends in Steam when its last listener and handle leave, and every one at stop.
import type { Adapter } from "./adapter";
import { register } from "./probe";

type Listener = (...args: unknown[]) => void;

/** At most this many callbacks a second of one registration go to plugins (hostd's per-plugin rate, §7.2) … */
export const PLUGIN_CALLBACKS_PER_SECOND = 10;
/** … and at most this many wait (bathys-proto's STEAM_CALLBACKS_QUEUED). */
export const PLUGIN_CALLBACKS_QUEUED = 32;

interface Shared {
  key: string;
  listeners: Set<Listener>;
  handles: Set<number>;
  sent: number[];
  /** Callbacks over the rate, each with the handles it had. */
  waiting: [number[], unknown[]][];
  waking: boolean;
  dispose(): void;
}

export class Registry {
  private readonly shared = new Map<string, Shared>();
  private readonly byHandle = new Map<number, Shared>();

  constructor(
    private readonly adapter: Adapter,
    private readonly guard: (fn: Listener) => Listener,
    private readonly now: () => number,
    private readonly later: (fn: () => void, ms: number) => void,
    private readonly toPlugins: (handles: number[], args: unknown[]) => void,
  ) {}

  /**
   * Join the registration of `method` with `args` (`join` adds the newcomer), registering it in Steam first, joined
   * before, since Steam may call back inside the registering call; null when Steam refused or lacks it.
   */
  private get(method: string, args: unknown[], join: (s: Shared) => void): Shared | null {
    const key = JSON.stringify([method, args]);
    const found = this.shared.get(key);
    if (found !== undefined) return (join(found), found);
    const s: Shared = { key, listeners: new Set(), handles: new Set(), sent: [], waiting: [], waking: false, dispose: () => {} };
    join(s);
    const dispose = register(
      this.adapter,
      method,
      ...args,
      this.guard((...a: unknown[]) => {
        for (const l of [...s.listeners]) {
          try {
            l(...a);
          } catch {
            // one listener's failure is not another's
          }
        }
        if (s.handles.size === 0) return;
        if (s.waiting.push([[...s.handles], a]) > PLUGIN_CALLBACKS_QUEUED) s.waiting.shift();
        this.send(s);
      }),
    );
    if (dispose === null) return null;
    s.dispose = dispose;
    this.shared.set(key, s);
    return s;
  }

  /** Send the waiting callbacks the rate allows to their handles still here; wake up when the next one may go. */
  private send(s: Shared): void {
    const t = this.now();
    while (s.sent.length > 0 && t - s.sent[0]! >= 1000) s.sent.shift();
    while (s.waiting.length > 0 && s.sent.length < PLUGIN_CALLBACKS_PER_SECOND) {
      const [handles, a] = s.waiting.shift()!;
      const live = handles.filter((h) => s.handles.has(h));
      if (live.length === 0) continue;
      s.sent.push(t);
      this.toPlugins(live, a);
    }
    if (s.waiting.length === 0 || s.waking) return;
    s.waking = true;
    this.later(() => {
      s.waking = false;
      if (this.shared.get(s.key) === s) this.send(s);
    }, s.sent[0]! + 1000 - t);
  }

  private release(s: Shared): void {
    if (s.listeners.size > 0 || s.handles.size > 0 || this.shared.get(s.key) !== s) return;
    this.shared.delete(s.key);
    s.dispose();
  }

  /** A listener of the shim's own (no arguments but the callback); its disposer, or null as `register`. */
  listen(method: string, fn: Listener): (() => void) | null {
    const l: Listener = (...a) => fn(...a);
    const s = this.get(method, [], (s) => s.listeners.add(l));
    if (s === null) return null;
    return () => {
      s.listeners.delete(l);
      this.release(s);
    };
  }

  /** Plugin registration `handle` of `method` with `args`; false when Steam refused or lacks it. */
  add(handle: number, method: string, args: unknown[]): boolean {
    if (this.byHandle.has(handle)) return true;
    const s = this.get(method, args, (s) => s.handles.add(handle));
    if (s !== null) this.byHandle.set(handle, s);
    return s !== null;
  }

  /** End plugin registration `handle` (an unknown one is no error). */
  remove(handle: number): void {
    const s = this.byHandle.get(handle);
    if (s === undefined) return;
    this.byHandle.delete(handle);
    s.handles.delete(handle);
    this.release(s);
  }

  /** Unregister everything from Steam. */
  stop(): void {
    for (const s of this.shared.values()) {
      try {
        s.dispose();
      } catch {
        // keep tearing down
      }
    }
    this.shared.clear();
    this.byHandle.clear();
  }
}
