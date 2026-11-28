// SPDX-License-Identifier: GPL-2.0-or-later
// The port shim-l3 uses to reach hostd (SPEC §7.1, §7.3).
//
// hostd draws one binding name and nonce per injection and evaluates shim.js, then shim-l3.js,
// with both embedded. shim.js copies the binding into its closure and deletes the global, so
// shim-l3 cannot call it directly: it asks the live shim for a port by dispatching
//   window.dispatchEvent(new CustomEvent("bathysphere-shim", { detail: {
//     v: 1, kind: "attach", tag, accept(port) { ... } } }))
// (`tag` = injectionTag(nonce), never the nonce: every listener on `window` sees the event) and
// the shim whose tag matches calls `accept(port)` synchronously. A later attach replaces
// the earlier port (closing it), and every port closes when the shim stops or is replaced.
//
// The port sends only the L3 renderer's ops, with the injection's nonce added by the shim, and
// receives every host message that is not for the L2 shim: the L3 pushes (surface.tree, l3.mounts,
// dialog.*, modal.*) and the responses to its own requests.
import { ShimError } from "./errors";
import { isObject, type JsonObject } from "./wire";

/** Shim ops that belong to shim-l3 (§7.1). */
export const L3_OPS: readonly string[] = [
  "l3.health",
  "surface.open",
  "surface.close",
  "ui.event",
  "ui.setting",
  "link.open",
  "menu.run",
  "dialog.answer",
  "media.get",
  "plugin.instructions",
];

export interface L3Port {
  readonly v: 1;
  /** Fire-and-forget op (no id). False when it was refused or the port is closed. */
  send(op: string, p: unknown): boolean;
  /** Op with an id: resolves with `v`, rejects with `{code, message}`. */
  request(op: string, p: unknown): Promise<unknown>;
  /** Host messages for shim-l3 (pushes `{ev, p}`). One handler; a later call replaces it. */
  onMessage(fn: (msg: JsonObject) => void): void;
  /** Called once when the port closes. */
  onClose(fn: () => void): void;
  isClosed(): boolean;
}

export interface PortHost {
  /** Send an op for shim-l3; returns the request id (or null for fire-and-forget). Throws ShimError. */
  send(op: string, p: JsonObject, withId: boolean): number | null;
}

export class PortState {
  private closed = false;
  private handler: ((msg: JsonObject) => void) | null = null;
  private closers: (() => void)[] = [];
  private readonly pending = new Map<number, { resolve(v: unknown): void; reject(e: unknown): void }>();
  readonly port: L3Port;

  constructor(host: PortHost) {
    const state = this;
    const check = (op: unknown, p: unknown): JsonObject => {
      if (state.closed) throw new ShimError("EINTERNAL", "port closed");
      if (typeof op !== "string" || !L3_OPS.includes(op)) throw new ShimError("EINVAL", "not an L3 op");
      if (!isObject(p)) throw new ShimError("EINVAL", "params must be an object");
      return p;
    };
    this.port = Object.freeze({
      v: 1 as const,
      send(op: string, p: unknown): boolean {
        try {
          host.send(op, check(op, p), false);
          return true;
        } catch {
          return false;
        }
      },
      request(op: string, p: unknown): Promise<unknown> {
        try {
          const id = host.send(op, check(op, p), true);
          if (id === null) return Promise.reject(new ShimError("EINTERNAL", "no request id"));
          return new Promise((resolve, reject) => state.pending.set(id, { resolve, reject }));
        } catch (e) {
          return Promise.reject(e instanceof ShimError ? e : new ShimError("EINTERNAL", "send failed"));
        }
      },
      onMessage(fn: (msg: JsonObject) => void): void {
        if (typeof fn === "function") state.handler = fn;
      },
      onClose(fn: () => void): void {
        if (typeof fn !== "function") return;
        if (state.closed) fn();
        else state.closers.push(fn);
      },
      isClosed(): boolean {
        return state.closed;
      },
    });
  }

  owns(id: number): boolean {
    return this.pending.has(id);
  }

  /** A response to one of this port's requests. */
  answer(id: number, ok: boolean, v: unknown, e: unknown): void {
    const p = this.pending.get(id);
    if (p === undefined) return;
    this.pending.delete(id);
    if (ok) p.resolve(v);
    else p.reject(e);
  }

  deliver(msg: JsonObject): void {
    if (this.closed || this.handler === null) return;
    try {
      this.handler(msg);
    } catch {
      // shim-l3's own bug; the shim carries on.
    }
  }

  close(): void {
    if (this.closed) return;
    this.closed = true;
    for (const p of this.pending.values()) p.reject({ code: "EINTERNAL", message: "the shim stopped" });
    this.pending.clear();
    for (const fn of this.closers.splice(0)) {
      try {
        fn();
      } catch {
        // ignore
      }
    }
    this.handler = null;
  }
}
