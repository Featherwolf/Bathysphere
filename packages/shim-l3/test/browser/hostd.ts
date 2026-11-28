// SPDX-License-Identifier: GPL-2.0-or-later
// The hostd side of the browser tests: one CDP session using only the Runtime domain, the way
// crates/bathys-hostd src/steam/cdp.rs does it: Runtime.addBinding, Runtime.evaluate of the L2
// shim (packages/shim dist/shim.js, binding and nonce embedded, the injector suffix appended,
// returnByValue false and the handler's objectId kept), Runtime.evaluate of shim-l3.js (nonce and
// boot object embedded, by value), host → shim messages through Runtime.callFunctionOn, shim →
// host messages from Runtime.bindingCalled. A small fake hostd answers shim-l3's requests.
import assert from "node:assert/strict";
import { randomBytes } from "node:crypto";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import type { CDPSession } from "playwright";

const PKG = join(dirname(fileURLToPath(import.meta.url)), "..");
export const SHIM = readFileSync(join(PKG, "../shim/dist/shim.js"), "utf8");
export const L3 = readFileSync(join(PKG, "dist/shim-l3.js"), "utf8");
export const RECEIVE = "function(m){this.receive(m)}";

export interface Msg {
  nonce: string;
  id?: number;
  op: string;
  p: Record<string, unknown>;
}

export type Answer = (m: Msg) => unknown | Promise<unknown>;

export class Hostd {
  readonly msgs: Msg[] = [];
  binding = "";
  nonce = "";
  objectId = "";
  injections = 0;
  /** Per-op answers for requests (`{v}`, or throw `{code}` to answer an error). */
  readonly answers = new Map<string, Answer>();
  private inst = 100;

  constructor(readonly cdp: CDPSession) {
    cdp.on("Runtime.bindingCalled", (p) => void this.onCalled(p as { name: string; payload: string }));
    this.answers.set("hello", () => ({ hostVersion: "0.1.0", api: "1.1.0" }));
    this.answers.set("surface.close", () => ({}));
    this.answers.set("ui.event", () => ({}));
    this.answers.set("menu.run", () => ({}));
    this.answers.set("dialog.answer", () => ({}));
    this.answers.set("link.open", () => ({ opened: true }));
    this.answers.set("plugin.instructions", () => []);
    this.answers.set("surface.open", (m) => ({ inst: this.inst++, tree: simpleTree(String(m.p["id"]), m.p["ctx"] as Record<string, unknown>) }));
  }

  private async onCalled(p: { name: string; payload: string }): Promise<void> {
    if (p.name !== this.binding) return;
    let m: Msg;
    try {
      m = JSON.parse(p.payload) as Msg;
    } catch {
      return;
    }
    if (m.nonce !== this.nonce) return;
    this.msgs.push(m);
    if (m.id === undefined) return;
    const a = this.answers.get(m.op);
    if (!a) return;
    try {
      const v = await a(m);
      await this.send({ id: m.id, ok: true, v });
    } catch (e) {
      await this.send({ id: m.id, ok: false, e: { code: String((e as { code?: string }).code ?? "EINTERNAL"), message: "test" } }).catch(() => {});
    }
  }

  async evaluate(expression: string, returnByValue = true): Promise<Record<string, unknown>> {
    const r = await this.cdp.send("Runtime.evaluate", { expression, returnByValue, awaitPromise: true });
    assert.equal(r.exceptionDetails, undefined, JSON.stringify(r.exceptionDetails));
    return r.result as Record<string, unknown>;
  }

  async value<T>(expression: string): Promise<T> {
    return (await this.evaluate(expression)).value as T;
  }

  /** Inject the L2 shim with fresh values (removeBinding of the previous one first). */
  async injectShim(): Promise<void> {
    if (this.binding) await this.cdp.send("Runtime.removeBinding", { name: this.binding });
    this.binding = `b${randomBytes(16).toString("hex")}`;
    this.nonce = randomBytes(32).toString("hex");
    await this.cdp.send("Runtime.addBinding", { name: this.binding });
    this.injections++;
    const src = SHIM.replace("__BATHYS_SHIM_BINDING__", this.binding).replace("__BATHYS_SHIM_NONCE__", this.nonce);
    const r = await this.cdp.send("Runtime.evaluate", { expression: `${src}\n;var {} = ((() => {})(), {});\n//# sourceURL=bathysphere://inject/shim`, returnByValue: false });
    assert.equal(r.exceptionDetails, undefined, JSON.stringify(r.exceptionDetails));
    this.objectId = (r.result as { objectId: string }).objectId;
    assert.ok(this.objectId);
  }

  /** Evaluate shim-l3.js as hostd's l3_source does: quoted placeholders replaced by JSON. */
  async injectL3(boot: unknown): Promise<string> {
    const src = L3.replace('"__BATHYS_SHIM_NONCE__"', JSON.stringify(this.nonce)).replace('"__BATHYS_L3_BOOT__"', JSON.stringify(boot));
    const r = await this.cdp.send("Runtime.evaluate", { expression: `${src}\n;var {} = ((() => {})(), {});\n//# sourceURL=bathysphere://inject/shim-l3`, returnByValue: true });
    assert.equal(r.exceptionDetails, undefined, JSON.stringify(r.exceptionDetails));
    return String((r.result as { value?: unknown }).value);
  }

  async send(msg: unknown): Promise<void> {
    const r = await this.cdp.send("Runtime.callFunctionOn", { objectId: this.objectId, functionDeclaration: RECEIVE, arguments: [{ value: JSON.stringify(msg) }] });
    assert.equal(r.exceptionDetails, undefined);
  }

  push(ev: string, p: unknown): Promise<void> {
    return this.send({ ev, p });
  }

  ops(op: string): Msg[] {
    return this.msgs.filter((m) => m.op === op);
  }

  health(point?: string): Record<string, unknown>[] {
    return this.ops("l3.health")
      .map((m) => m.p)
      .filter((p) => point === undefined || p["point"] === point);
  }

  lastHealth(point: string): Record<string, unknown> | undefined {
    const h = this.health(point);
    return h[h.length - 1];
  }

  async until<T>(f: () => T | undefined | null | false | Promise<T | undefined | null | false>, what: string, ms = 8000): Promise<T> {
    const end = Date.now() + ms;
    for (;;) {
      const v = await f();
      if (v !== undefined && v !== null && v !== false) return v;
      if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
      await new Promise((r) => setTimeout(r, 25));
    }
  }

  /** Call a fake-page control. */
  fake<T = unknown>(call: string): Promise<T> {
    return this.value<T>(`window.__fake.${call}`);
  }
}

/** A plugin tree for a section: a heading, two buttons and a toggle, keyed. */
export function simpleTree(id: string, ctx: Record<string, unknown> | undefined): unknown {
  const app = ctx && typeof ctx["appid"] === "number" ? ` for ${ctx["appid"]}` : "";
  return {
    type: "panel",
    children: [
      { type: "text", key: "title", text: `Section ${id}${app}`, variant: "heading" },
      {
        type: "row",
        children: [
          { type: "button", key: "b1", label: "First", onClick: "h:1" },
          { type: "button", key: "b2", label: "Second", onClick: "h:2" },
        ],
      },
      { type: "toggle", key: "t1", label: "Enabled", value: false, onChange: "h:3" },
      { type: "textField", key: "name", label: "Name", value: "Ada", onChange: "h:4" },
      { type: "textField", key: "pw", label: "Password", value: "", secret: true, onChange: "h:5" },
    ],
  };
}
