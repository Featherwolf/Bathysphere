// SPDX-License-Identifier: MIT
/** Playwright helpers for the browser tests. */
import { readFileSync, existsSync } from "node:fs";
import { extname, join, normalize } from "node:path";
import { PKG } from "../paths.js";
import { startServer, VIDEO_ORIGIN, type TestServer } from "./serve.js";

// eslint-disable-next-line @typescript-eslint/no-require-imports
const playwright = require("playwright") as typeof import("playwright");

export type Browser = import("playwright").Browser;
export type Page = import("playwright").Page;

export interface Env {
  browser: Browser;
  server: TestServer;
  close(): Promise<void>;
}

export async function launch(csp?: string): Promise<Env> {
  const browser = await playwright.chromium.launch();
  const server = await startServer(csp === undefined ? {} : { csp });
  return {
    browser,
    server,
    close: async () => {
      await browser.close();
      await server.close();
    },
  };
}

const MEDIA_TYPES: Record<string, string> = { ".webm": "video/webm", ".mpd": "application/dash+xml", ".m4s": "video/iso.segment", ".mp4": "video/mp4" };

export interface PageOpts {
  width?: number;
  height?: number;
  colorScheme?: "dark" | "light";
  /** A script run before the page's own scripts (e.g. a fake gamepad). */
  init?: string;
}

/** A page on the test server; `https://video.example.test/<path>` serves test/media/<path>. */
export async function openPage(env: Env, opts: PageOpts = {}): Promise<{ page: Page; requests: string[]; console: string[] }> {
  const ctx = await env.browser.newContext({ viewport: { width: opts.width ?? 1280, height: opts.height ?? 800 }, deviceScaleFactor: 1, colorScheme: opts.colorScheme ?? "dark" });
  if (opts.init) await ctx.addInitScript(opts.init);
  const page = await ctx.newPage();
  const requests: string[] = [];
  const consoleLines: string[] = [];
  page.on("console", (m) => {
    if (m.type() === "error" || m.type() === "warning") consoleLines.push(`${m.type()}: ${m.text()}`);
  });
  page.on("pageerror", (e) => consoleLines.push(`pageerror: ${e.message}`));
  await page.route(`${VIDEO_ORIGIN}/**`, async (route) => {
    const u = new URL(route.request().url());
    requests.push(u.pathname);
    const rel = normalize(decodeURIComponent(u.pathname)).replace(/^\/+/, "");
    const p = join(PKG, "test/media", rel);
    if (rel.startsWith("..") || !existsSync(p)) return route.fulfill({ status: 404, body: "missing" });
    const body = readFileSync(p);
    const headers: Record<string, string> = { "content-type": MEDIA_TYPES[extname(p)] ?? "application/octet-stream", "access-control-allow-origin": "*", "accept-ranges": "bytes" };
    // Byte ranges, as a CDN serves them (media seeking needs them).
    const range = /^bytes=(\d*)-(\d*)$/.exec(route.request().headers()["range"] ?? "");
    if (range) {
      const start = range[1] ? Number(range[1]) : 0;
      const end = range[2] ? Math.min(Number(range[2]), body.length - 1) : body.length - 1;
      await route.fulfill({ status: 206, body: body.subarray(start, end + 1), headers: { ...headers, "content-range": `bytes ${start}-${end}/${body.length}` } });
      return;
    }
    await route.fulfill({ status: 200, body, headers });
  });
  await page.goto(env.server.url + "/");
  await page.waitForFunction(() => window.__bs?.ready === true);
  return { page, requests, console: consoleLines };
}

export async function mount(page: Page, tree: unknown, opts: Record<string, unknown> = {}): Promise<void> {
  await page.evaluate(([t, o]) => window.__bs.mount(t, o as never), [tree, opts] as const);
  await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
}

export const focusedId = (page: Page): Promise<string | null> => page.evaluate(() => window.__bs.r!.test.focusedId());
export const layers = (page: Page): Promise<string[]> => page.evaluate(() => window.__bs.r!.test.layers());
export const events = (page: Page): Promise<{ t: number; e: Record<string, unknown> }[]> => page.evaluate(() => JSON.parse(JSON.stringify(window.__bs.events)));

/** Press and release a key, then let microtasks (legend, repair) run. */
export async function key(page: Page, k: string): Promise<void> {
  await page.keyboard.press(k);
  await page.evaluate(() => new Promise((r) => setTimeout(r, 0)));
}

export function stripSpaces(s: string): string {
  return s.replace(/\s+/g, " ").trim();
}
