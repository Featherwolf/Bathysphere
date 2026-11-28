// SPDX-License-Identifier: MIT
// A fake `globalThis.__bathys` that behaves like the runtime bridge of SPEC §5.2: broker calls go
// to scripted responders, invokes are driven by the test and their replies are shaped exactly like
// the runtime's `reply` lines ({ok, v} / {ok:false, e:{code, message}}).
import type { BathysBridge, InvokeHandler, Layers, LogLevel, Manifest } from "@bathysphere/sdk";

export type Responder = (params: Record<string, unknown>) => unknown;

export interface RecordedCall {
  method: string;
  params: Record<string, unknown>;
}

export interface Push {
  surface: string;
  id: string;
  /** The instance number (absent for modals). */
  inst: number | undefined;
  tree: any;
}

export type Reply = { ok: true; v: any } | { ok: false; e: { code: string; message: string } };

const CODES = new Set(["EPERM", "EINVAL", "ENOTSUP", "ERATE", "EQUOTA", "ENET", "ETIMEDOUT", "EINTERNAL", "EPLUGIN", "ENOENT", "EBUSY"]);

export function hostError(code: string, message: string): Error {
  return Object.assign(new Error(message), { code });
}

export const baseManifest: Manifest = {
  manifestVersion: 1,
  id: "io.github.test.sample",
  name: "Sample",
  version: "1.0.0",
  description: "Test plugin",
  authors: ["test"],
  license: "MIT",
  api: "^1.1",
  main: "main.js",
  contributes: {
    panels: [{ id: "main", title: "Main" }],
  },
  permissions: ["storage"],
};

export class FakeBathys implements BathysBridge {
  readonly version = 1;
  readonly api = "1.1.0";
  manifest: Manifest;
  layers: Layers = { l0: true, l1: true, l2: false, l3: false };
  locale = "en";
  steamLanguage: string | undefined = "english";
  calls: RecordedCall[] = [];
  pushes: Push[] = [];
  logs: Array<{ level: LogLevel; text: string }> = [];
  responders: Record<string, Responder> = {};
  handler: InvokeHandler | undefined;
  onInvokeCount = 0;

  constructor(manifest: Manifest = baseManifest) {
    this.manifest = manifest;
  }

  install(): this {
    (globalThis as any).__bathys = this;
    return this;
  }

  /** Scripts `method`: a function gets the params, any other value is returned as is. */
  respond(method: string, responder: Responder): this;
  respond(method: string, value: unknown): this;
  respond(method: string, responder: unknown): this {
    this.responders[method] = typeof responder === "function" ? (responder as Responder) : () => responder;
    return this;
  }

  call(method: string, params?: unknown): Promise<unknown> {
    const p = (params ?? {}) as Record<string, unknown>;
    // The runtime serializes params as JSON; make sure the SDK only sends JSON.
    const wire = JSON.parse(JSON.stringify(p)) as Record<string, unknown>;
    this.calls.push({ method, params: wire });
    const r = this.responders[method];
    if (!r) return Promise.reject(hostError("EINVAL", `unknown method ${method}`));
    try {
      const v = r(wire);
      return Promise.resolve(v).then((x) => (x === undefined ? {} : JSON.parse(JSON.stringify(x))));
    } catch (err) {
      return Promise.reject(err);
    }
  }

  onInvoke(handler: InvokeHandler): void {
    this.handler = handler;
    this.onInvokeCount++;
  }

  pushTree(surface: string, id: string, tree: unknown, inst?: number): void {
    if (arguments.length > 3 && (typeof inst !== "number" || surface === "modal")) {
      throw new Error(`pushTree: bad inst ${String(inst)} for ${surface}`);
    }
    this.pushes.push({ surface, id, inst, tree: JSON.parse(JSON.stringify(tree)) });
  }

  log(level: LogLevel, ...args: unknown[]): void {
    this.logs.push({ level, text: args.map((a) => (typeof a === "string" ? a : JSON.stringify(a))).join(" ") });
  }

  /** Sends an invoke the way the runtime does and returns the reply it would write. */
  async invoke(method: string, params: Record<string, unknown> = {}): Promise<Reply> {
    if (!this.handler) throw new Error("plugin did not register an invoke handler");
    const wireParams = JSON.parse(JSON.stringify(params));
    try {
      const v = await this.handler(method, wireParams);
      // Replies are JSON lines; a value that does not survive JSON is a bug in the SDK.
      const text = JSON.stringify(v === undefined ? null : v);
      return { ok: true, v: JSON.parse(text) };
    } catch (err: any) {
      const code = err && typeof err.code === "string" && CODES.has(err.code) ? err.code : "EPLUGIN";
      const message = err && typeof err.message === "string" ? err.message : String(err);
      return { ok: false, e: { code, message } };
    }
  }

  /** Like {@link invoke} but throws unless the reply is ok, returning `v`. */
  async ok(method: string, params: Record<string, unknown> = {}): Promise<any> {
    const r = await this.invoke(method, params);
    if (!r.ok) throw new Error(`invoke ${method} failed: ${r.e.code} ${r.e.message}`);
    return r.v;
  }

  callsTo(method: string): RecordedCall[] {
    return this.calls.filter((c) => c.method === method);
  }

  lastPush(): Push | undefined {
    return this.pushes[this.pushes.length - 1];
  }
}

/** Waits until all pending promise jobs (and one macrotask turn) have run. */
export function settle(): Promise<void> {
  return new Promise((resolve) => setImmediate(() => setImmediate(resolve)));
}

/** Depth-first search for the first node matching `pred`. */
export function find(tree: any, pred: (n: any) => boolean): any {
  if (!tree || typeof tree !== "object") return undefined;
  if (pred(tree)) return tree;
  for (const c of tree.children ?? []) {
    const hit = find(c, pred);
    if (hit) return hit;
  }
  return undefined;
}

export function findByType(tree: any, type: string, index = 0): any {
  const all: any[] = [];
  const visit = (n: any): void => {
    if (!n || typeof n !== "object") return;
    if (n.type === type) all.push(n);
    for (const c of n.children ?? []) visit(c);
  };
  visit(tree);
  return all[index];
}
