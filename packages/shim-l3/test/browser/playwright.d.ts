// SPDX-License-Identifier: GPL-2.0-or-later
// The parts of Playwright's API the browser tests use. Playwright is installed globally on the
// test machines (require("playwright")), not as a dependency of this package.
declare module "playwright" {
  export interface Route {
    request(): { url(): string };
    fulfill(o: { status?: number; body?: string | Buffer; headers?: Record<string, string> }): Promise<void>;
    abort(reason?: string): Promise<void>;
  }
  export interface CDPSession {
    send(method: string, params?: Record<string, unknown>): Promise<Record<string, unknown>>;
    on(event: string, fn: (params: Record<string, unknown>) => void): void;
    detach(): Promise<void>;
  }
  export interface Page {
    goto(url: string): Promise<unknown>;
    reload(): Promise<unknown>;
    route(url: string, handler: (route: Route) => Promise<void> | void): Promise<void>;
    on(event: "pageerror", fn: (e: Error) => void): void;
    on(event: "console", fn: (m: { type(): string; text(): string }) => void): void;
    screenshot(o: { path: string; fullPage?: boolean }): Promise<unknown>;
    waitForTimeout(ms: number): Promise<void>;
    title(): Promise<string>;
    evaluate<T>(fn: string | ((arg: unknown) => T), arg?: unknown): Promise<T>;
    addScriptTag(o: { content?: string; path?: string }): Promise<unknown>;
    setContent(html: string): Promise<void>;
    setViewportSize(size: { width: number; height: number }): Promise<void>;
    click(selector: string): Promise<void>;
    focus(selector: string): Promise<void>;
    keyboard: { type(text: string): Promise<void>; press(key: string): Promise<void> };
    mouse: { click(x: number, y: number): Promise<void>; move(x: number, y: number): Promise<void> };
    close(): Promise<void>;
  }
  export interface BrowserContext {
    newPage(): Promise<Page>;
    newCDPSession(page: Page): Promise<CDPSession>;
    close(): Promise<void>;
    route(url: string | ((u: URL) => boolean), handler: (route: Route) => Promise<void> | void): Promise<void>;
    grantPermissions(permissions: string[], o?: { origin?: string }): Promise<void>;
    addInitScript(script: string): Promise<void>;
  }
  export interface Browser {
    newContext(o?: { viewport?: { width: number; height: number }; deviceScaleFactor?: number }): Promise<BrowserContext>;
    close(): Promise<void>;
    version(): string;
  }
  export const chromium: { launch(o?: Record<string, unknown>): Promise<Browser> };
}
