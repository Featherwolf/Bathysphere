// SPDX-License-Identifier: GPL-2.0-or-later
/** Playwright helpers: a fake hostd, Chromium, and pages that record what the page did. */
import { mkdirSync } from "node:fs";
import { join } from "node:path";
import { DIST, RENDERER, SCHEMA, SHOTS, WEB } from "../paths.js";
import { FakeHostd, type FakeOptions } from "../fake-hostd/server.js";

// eslint-disable-next-line @typescript-eslint/no-require-imports
const playwright = require("playwright") as typeof import("playwright");

export type Browser = import("playwright").Browser;
export type Page = import("playwright").Page;
export type Context = import("playwright").BrowserContext;

export const PHONE = { width: 390, height: 844 };
export const DESKTOP = { width: 1280, height: 800 };

let fakes = 0;
/**
 * A fake hostd. Its transcript goes to .test-out/transcripts/ for scripts/proto-check.mjs, except
 * with `settingDefs` (a field bathys-proto does not have yet, so it would rightly fail there).
 */
export function fake(opts: Partial<FakeOptions> = {}): FakeHostd {
  const transcriptFile = opts.settingDefs ? undefined : join(WEB, ".test-out", "transcripts", `${process.pid}-${++fakes}.jsonl`);
  return new FakeHostd({ distDir: DIST, rendererDir: RENDERER, schemaPath: SCHEMA, ...(transcriptFile ? { transcriptFile } : {}), ...opts });
}

let browserP: Promise<Browser> | null = null;
export function browser(): Promise<Browser> {
  browserP ??= playwright.chromium.launch();
  return browserP;
}

export async function closeBrowser(): Promise<void> {
  if (browserP) await (await browserP).close();
  browserP = null;
}

export interface Opened {
  page: Page;
  ctx: Context;
  errors: string[];
  console: string[];
  /** Every request URL the page made (to check where the token went). */
  urls: string[];
  /** Frames the page sent on its WebSockets. */
  sent: string[];
  close(): Promise<void>;
}

export async function open(
  url: string,
  o: { viewport?: { width: number; height: number }; colorScheme?: "dark" | "light"; ctx?: Context; lan?: boolean; mobile?: boolean } = {},
): Promise<Opened> {
  const b = await browser();
  const ctx =
    o.ctx ??
    (await b.newContext({
      viewport: o.viewport ?? DESKTOP,
      deviceScaleFactor: 1,
      colorScheme: o.colorScheme ?? "dark",
      ...(o.lan ? { ignoreHTTPSErrors: true } : {}),
      ...(o.mobile ? { isMobile: true, hasTouch: true, userAgent: "Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0 Mobile Safari/537.36" } : {}),
    }));
  const page = await ctx.newPage();
  const out: Opened = {
    page,
    ctx,
    errors: [],
    console: [],
    urls: [],
    sent: [],
    close: async () => {
      if (!o.ctx) await ctx.close();
      else await page.close();
    },
  };
  page.on("pageerror", (e) => out.errors.push(String(e)));
  page.on("console", (m) => {
    out.console.push(`${m.type()}: ${m.text()}`);
    if (m.type() === "error" && !/Failed to load resource|WebSocket connection/.test(m.text())) out.errors.push(m.text());
  });
  page.on("request", (r) => out.urls.push(r.url()));
  page.on("websocket", (ws) => {
    out.urls.push(ws.url());
    ws.on("framesent", (f) => out.sent.push(String(f.payload)));
  });
  await page.goto(url);
  return out;
}

/** Ops the page sent (from its WebSocket frames). */
export function sentOps(o: Opened): string[] {
  return o.sent.flatMap((s) => {
    try {
      const m = JSON.parse(s) as { op?: string };
      return m.op ? [m.op] : [];
    } catch {
      return [];
    }
  });
}

export async function waitFor(cond: () => boolean | Promise<boolean>, what: string, timeoutMs = 8000): Promise<void> {
  const t0 = Date.now();
  for (;;) {
    if (await cond()) return;
    if (Date.now() - t0 > timeoutMs) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 40));
  }
}

export async function connected(page: Page): Promise<void> {
  await page.waitForSelector('[data-testid="conn"][data-state="open"]', { timeout: 8000 });
}

export async function shot(page: Page, name: string): Promise<string> {
  mkdirSync(SHOTS, { recursive: true });
  const path = join(SHOTS, `${name}.png`);
  await page.screenshot({ path });
  return path;
}
