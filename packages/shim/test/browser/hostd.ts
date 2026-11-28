// SPDX-License-Identifier: GPL-2.0-or-later
// The hostd side of the CDP browser tests (SPEC §7.1): the fake SharedJSContext page's files, the
// injection as hostd's CDP link does it (the previous instance stopped through its handler,
// Runtime.addBinding, Runtime.evaluate of dist/shim.js with the binding name and nonce embedded),
// host → shim messages through Runtime.callFunctionOn and shim → host messages from
// Runtime.bindingCalled.
import assert from "node:assert/strict";
import { randomBytes } from "node:crypto";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import type { BrowserContext, CDPSession, Page } from "playwright";

export const PKG = join(dirname(fileURLToPath(import.meta.url)), "..");
// The test build (the fixture plugin-callable list; scripts/build-tests.mjs), same contract as dist/.
export const SHIM = readFileSync(join(PKG, ".test-out/shim.js"), "utf8");
export const META = JSON.parse(readFileSync(join(PKG, ".test-out/shim.meta.json"), "utf8")) as { placeholders: { binding: string; nonce: string }; receiveFunction: string };
export const FAKE_PAGE = readFileSync(join(PKG, ".test-out/fake-page.js"), "utf8");
export const ORIGIN = "https://steamloopback.host";
export const RECEIVE = "function(m){this.receive(m)}";
/** How hostd stops an instance before it ends or replaces the injection. */
export const STOP = "function(){this.stop()}";
/** How hostd starts shim-l3: its start function, called on the shim's handler. */
export const L3_START = "function(start, boot){return start(this.l3port(), boot)}";

export const PAGE_HTML = `<!doctype html><html style="width: 100%; height: 100%"><head><title>SharedJSContext</title><meta charset="utf-8">
<script>globalThis.CLSTAMP="11272995";</script><script src="/fake-page.js"></script></head>
<body style="margin:0;font:14px sans-serif;background:#16202d;color:#dfe3e6"><div id="root">fake SharedJSContext</div>
<iframe id="main" src="/routes/main-window" style="width:640px;height:120px;border:1px solid #555"></iframe></body></html>`;
export const MAIN_HTML = `<!doctype html><html><head><title>SP BPM</title><meta charset="utf-8"></head><body>Steam main window (fake)</body></html>`;

export interface Called {
  name: string;
  payload: string;
  executionContextId: number;
}
export interface Msg {
  nonce: string;
  id?: number;
  op: string;
  p: Record<string, unknown> & { id?: number; ok?: boolean; v?: unknown; e?: { code: string } };
}

export function embed(binding: string, nonce: string): string {
  assert.equal(SHIM.split(META.placeholders.binding).length, 2);
  assert.equal(SHIM.split(META.placeholders.nonce).length, 2);
  return SHIM.replace(META.placeholders.binding, binding).replace(META.placeholders.nonce, nonce);
}

/** The hostd side of one CDP session: injections, messages in both directions. */
export class Hostd {
  readonly called: Called[] = [];
  binding = "";
  nonce = "";
  objectId = "";
  injections = 0;
  constructor(readonly cdp: CDPSession) {
    cdp.on("Runtime.bindingCalled", (p) => this.called.push(p as unknown as Called));
  }

  static fresh(): { binding: string; nonce: string } {
    return { binding: `b${randomBytes(16).toString("hex")}`, nonce: randomBytes(32).toString("hex") };
  }

  async evaluate(expression: string, returnByValue = true): Promise<Record<string, unknown>> {
    const r = await this.cdp.send("Runtime.evaluate", { expression, returnByValue, awaitPromise: false });
    assert.equal(r.exceptionDetails, undefined, JSON.stringify(r.exceptionDetails));
    return r.result as Record<string, unknown>;
  }

  async value<T>(expression: string): Promise<T> {
    return (await this.evaluate(expression)).value as T;
  }

  /**
   * Inject with new values (or the given ones) as hostd does: stop the previous instance through
   * its handler, removeBinding(old), addBinding(new), evaluate. `evaluateOnly`: just evaluate
   * (nothing stopped, no binding added).
   */
  async inject(values = Hostd.fresh(), opts: { evaluateOnly?: boolean } = {}): Promise<string> {
    if (!opts.evaluateOnly) {
      if (this.objectId !== "") await this.stop();
      if (this.binding !== "" && this.binding !== values.binding) {
        await this.cdp.send("Runtime.removeBinding", { name: this.binding });
      }
      await this.cdp.send("Runtime.addBinding", { name: values.binding });
    }
    this.binding = values.binding;
    this.nonce = values.nonce;
    this.injections++;
    const r = await this.cdp.send("Runtime.evaluate", {
      expression: embed(values.binding, values.nonce),
      returnByValue: false,
      userGesture: false,
    });
    assert.equal(r.exceptionDetails, undefined, JSON.stringify(r.exceptionDetails));
    const result = r.result as { type: string; objectId?: string };
    assert.equal(result.type, "object");
    assert.ok(result.objectId);
    this.objectId = result.objectId;
    return result.objectId;
  }

  /** Stop the instance behind `objectId` (errors, e.g. a dead object after a reload, are ignored). */
  async stop(objectId = this.objectId): Promise<void> {
    await this.cdp.send("Runtime.callFunctionOn", { objectId, functionDeclaration: STOP, returnByValue: true }).catch(() => undefined);
  }

  /** Call a function on the handler (`this` is the handler), by value. */
  async onHandler(functionDeclaration: string, args: unknown[] = [], objectId = this.objectId): Promise<unknown> {
    const r = await this.cdp.send("Runtime.callFunctionOn", { objectId, functionDeclaration, arguments: args as never, returnByValue: true });
    assert.equal(r.exceptionDetails, undefined, JSON.stringify(r.exceptionDetails));
    return (r.result as { value?: unknown }).value;
  }

  async send(msg: unknown, objectId = this.objectId): Promise<void> {
    const r = await this.cdp.send("Runtime.callFunctionOn", {
      objectId,
      functionDeclaration: RECEIVE,
      arguments: [{ value: JSON.stringify(msg) }],
    });
    assert.equal(r.exceptionDetails, undefined);
  }

  /** Messages hostd accepts: this binding name and nonce, valid JSON (§7.1). */
  messages(nonce = this.nonce, binding = this.binding): Msg[] {
    const out: Msg[] = [];
    for (const c of this.called) {
      if (c.name !== binding) continue;
      try {
        const m = JSON.parse(c.payload) as Msg;
        if (m.nonce === nonce) out.push(m);
      } catch {
        // dropped
      }
    }
    return out;
  }

  async until<T>(f: () => T | undefined, what: string, ms = 5000): Promise<T> {
    const end = Date.now() + ms;
    for (;;) {
      const v = f();
      if (v !== undefined) return v;
      if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
      await new Promise((r) => setTimeout(r, 10));
    }
  }

  async ask(ev: string, p: { id: number } & Record<string, unknown>, ms = 5000): Promise<Msg["p"]> {
    await this.send({ ev, p });
    const m = await this.until(() => this.messages().find((x) => x.op === "shim.result" && x.p.id === p.id), `${ev} ${p.id}`, ms);
    return m.p;
  }

  events(name?: string): Msg[] {
    return this.messages().filter((m) => m.op === "shim.event" && (name === undefined || m.p.name === name));
  }

  /** Call a test control on the fake page. */
  async fake(call: string): Promise<unknown> {
    return this.value(`window.__fakeSteam.${call}`);
  }
}


/** Serve the fake SharedJSContext (and its main-window iframe) at ORIGIN on `page`'s context. */
export async function routeFakeSteam(page: Page): Promise<void> {
  await page.route(`${ORIGIN}/**`, (route) => {
    const path = new URL(route.request().url()).pathname;
    if (path === "/fake-page.js") return route.fulfill({ body: FAKE_PAGE, headers: { "content-type": "text/javascript" } });
    if (path === "/routes/main-window") return route.fulfill({ body: MAIN_HTML, headers: { "content-type": "text/html" } });
    return route.fulfill({ body: PAGE_HTML, headers: { "content-type": "text/html" } });
  });
}

/** A Hostd on a new CDP session for `page`. */
export async function hostdFor(context: BrowserContext, page: Page): Promise<Hostd> {
  return new Hostd(await context.newCDPSession(page));
}
