// SPDX-License-Identifier: GPL-2.0-or-later
// @layer L3
// shim-l3's line to hostd: the port the live L2 shim hands out (packages/shim README "shim-l3").
// shim.js took the binding off `window` before shim-l3 runs, so shim-l3 dispatches an "attach"
// event tagged with the injection's tag (FNV-1a of the nonce, never the nonce itself) and the shim
// of that injection accepts with a port that sends only the §7.1 L3 ops. The port closes when the
// shim stops or is replaced, or when a later shim-l3 attaches; shim-l3 then tears everything down.
import { clip, get, isBag, isObject } from "./util";

export const SHIM_EVENT = "bathysphere-shim";

/** FNV-1a (32-bit) over the nonce's characters, 8 lowercase hex digits (packages/shim injectionTag). */
export function injectionTag(nonce: string): string {
  let h = 0x811c9dc5;
  for (let i = 0; i < nonce.length; i++) {
    h ^= nonce.charCodeAt(i);
    h = Math.imul(h, 0x01000193) >>> 0;
  }
  return h.toString(16).padStart(8, "0");
}

export interface Port {
  send(op: string, p: unknown): boolean;
  request(op: string, p: unknown): Promise<unknown>;
  onMessage(fn: (msg: Record<string, unknown>) => void): void;
  onClose(fn: () => void): void;
  isClosed(): boolean;
}

function isPort(v: unknown): v is Port {
  return isBag(v) && ["send", "request", "onMessage", "onClose", "isClosed"].every((k) => typeof get(v, k) === "function");
}

/** Ask the live shim of this injection for a port. Null when no shim of this injection answers. */
export function attachPort(root: unknown, nonce: string): Port | null {
  const Ev = get(root, "CustomEvent");
  const dispatch = get(root, "dispatchEvent");
  if (typeof Ev !== "function" || typeof dispatch !== "function") return null;
  let port: Port | null = null;
  const detail = Object.freeze({
    v: 1,
    kind: "attach",
    tag: injectionTag(nonce),
    accept(p: unknown): void {
      if (port === null && isPort(p)) port = p;
    },
  });
  try {
    const ev = Reflect.construct(Ev as new (t: string, o: object) => Event, [SHIM_EVENT, { detail }]);
    Reflect.apply(dispatch, root, [ev]);
  } catch {
    return null;
  }
  return port;
}

/** An error hostd answered with (`{code, message}`). */
export class HostError extends Error {
  constructor(
    readonly code: string,
    message: string,
  ) {
    super(message);
  }
}

function asHostError(e: unknown): HostError {
  if (e instanceof HostError) return e;
  const code = get(e, "code");
  const msg = get(e, "message");
  return new HostError(typeof code === "string" ? code : "EINTERNAL", typeof msg === "string" ? clip(msg) : "request failed");
}

type PushHandler = (p: Record<string, unknown>) => void;

/** The port with request/response helpers and push dispatch by `ev`. */
export class Host {
  private readonly handlers = new Map<string, PushHandler[]>();
  private readonly closers: (() => void)[] = [];
  private closed = false;

  constructor(private readonly port: Port) {
    port.onMessage((msg) => this.dispatch(msg));
    port.onClose(() => {
      if (this.closed) return;
      this.closed = true;
      for (const f of this.closers.splice(0)) {
        try {
          f();
        } catch {
          // teardown is best effort
        }
      }
    });
  }

  isClosed(): boolean {
    return this.closed || this.port.isClosed();
  }

  /** Fire-and-forget op (`l3.health`). */
  send(op: string, p: Record<string, unknown>): boolean {
    if (this.isClosed()) return false;
    try {
      return this.port.send(op, p);
    } catch {
      return false;
    }
  }

  /** An op with an id; resolves `v`, rejects a HostError. */
  async request(op: string, p: Record<string, unknown>): Promise<unknown> {
    if (this.isClosed()) throw new HostError("EINTERNAL", "the port is closed");
    try {
      return await this.port.request(op, p);
    } catch (e) {
      throw asHostError(e);
    }
  }

  on(ev: string, fn: PushHandler): void {
    const l = this.handlers.get(ev) ?? [];
    l.push(fn);
    this.handlers.set(ev, l);
  }

  onClose(fn: () => void): void {
    if (this.closed) fn();
    else this.closers.push(fn);
  }

  private dispatch(msg: Record<string, unknown>): void {
    if (this.closed || !isObject(msg)) return;
    const ev = msg["ev"];
    const p = msg["p"];
    if (typeof ev !== "string" || !isObject(p)) return;
    for (const fn of this.handlers.get(ev) ?? []) {
      try {
        fn(p);
      } catch {
        // one handler's bug must not stop the others
      }
    }
  }
}
