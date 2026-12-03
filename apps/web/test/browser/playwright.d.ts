// SPDX-License-Identifier: GPL-2.0-or-later
// The parts of Playwright's API the browser tests use. Playwright is installed globally on the test
// machines (require("playwright")), not as a dependency of this package, so its own types are not
// resolvable from here.
declare module "playwright" {
  export interface Request {
    url(): string;
    method(): string;
    headers(): Record<string, string>;
  }
  export interface Response {
    status(): number;
    headers(): Record<string, string>;
    url(): string;
  }
  export interface ConsoleMessage {
    type(): string;
    text(): string;
  }
  export interface WebSocket {
    url(): string;
    on(event: "framesent" | "framereceived", fn: (f: { payload: string | Buffer }) => void): void;
    on(event: "close", fn: () => void): void;
  }
  export interface Locator {
    click(o?: { timeout?: number; force?: boolean; noWaitAfter?: boolean }): Promise<void>;
    fill(v: string): Promise<void>;
    press(key: string): Promise<void>;
    check(): Promise<void>;
    uncheck(): Promise<void>;
    selectOption(v: string): Promise<unknown>;
    focus(): Promise<void>;
    innerText(): Promise<string>;
    textContent(): Promise<string | null>;
    getAttribute(name: string): Promise<string | null>;
    isVisible(): Promise<boolean>;
    isChecked(): Promise<boolean>;
    isDisabled(): Promise<boolean>;
    count(): Promise<number>;
    first(): Locator;
    last(): Locator;
    nth(i: number): Locator;
    locator(selector: string, o?: { hasText?: string | RegExp }): Locator;
    getByRole(role: string, o?: { name?: string | RegExp; exact?: boolean }): Locator;
    getByText(text: string | RegExp, o?: { exact?: boolean }): Locator;
    waitFor(o?: { state?: "attached" | "detached" | "visible" | "hidden"; timeout?: number }): Promise<void>;
    scrollIntoViewIfNeeded(): Promise<void>;
    evaluate<R>(fn: (el: Element) => R): Promise<R>;
    evaluateAll<R>(fn: (els: Element[]) => R): Promise<R>;
    allInnerTexts(): Promise<string[]>;
    inputValue(): Promise<string>;
    filter(o: { hasText?: string | RegExp }): Locator;
  }
  export interface Keyboard {
    press(key: string): Promise<void>;
    type(text: string): Promise<void>;
  }
  export interface Page {
    goto(url: string, o?: { waitUntil?: "load" | "domcontentloaded" | "networkidle" }): Promise<Response | null>;
    reload(): Promise<Response | null>;
    url(): string;
    evaluate<R>(fn: () => R | Promise<R>): Promise<R>;
    evaluate<R, A>(fn: (arg: A) => R | Promise<R>, arg: A): Promise<R>;
    waitForFunction<A>(fn: (arg: A) => unknown, arg?: A, o?: { timeout?: number }): Promise<unknown>;
    waitForTimeout(ms: number): Promise<void>;
    waitForSelector(selector: string, o?: { state?: "attached" | "detached" | "visible" | "hidden"; timeout?: number }): Promise<unknown>;
    on(event: "console", fn: (m: ConsoleMessage) => void): void;
    on(event: "pageerror", fn: (e: Error) => void): void;
    on(event: "request", fn: (r: Request) => void): void;
    on(event: "websocket", fn: (ws: WebSocket) => void): void;
    on(event: "popup", fn: (p: Page) => void): void;
    locator(selector: string, o?: { hasText?: string | RegExp }): Locator;
    getByRole(role: string, o?: { name?: string | RegExp; exact?: boolean }): Locator;
    getByText(text: string | RegExp, o?: { exact?: boolean }): Locator;
    getByTestId(id: string): Locator;
    screenshot(o: { path: string; fullPage?: boolean }): Promise<unknown>;
    setViewportSize(s: { width: number; height: number }): Promise<void>;
    context(): BrowserContext;
    close(): Promise<void>;
    waitForLoadState(state?: "load" | "domcontentloaded" | "networkidle"): Promise<void>;
    keyboard: Keyboard;
  }
  export interface Cookie {
    name: string;
    value: string;
    httpOnly: boolean;
    sameSite: string;
    secure: boolean;
  }
  export interface Route {
    request(): Request;
    fulfill(o: { status?: number; body?: string; headers?: Record<string, string>; contentType?: string }): Promise<void>;
  }
  export interface BrowserContext {
    newPage(): Promise<Page>;
    route(url: string, handler: (route: Route) => Promise<void> | void): Promise<void>;
    on(event: "page", fn: (p: Page) => void): void;
    pages(): Page[];
    waitForEvent(event: "page", o?: { timeout?: number }): Promise<Page>;
    addInitScript(script: string): Promise<void>;
    cookies(): Promise<Cookie[]>;
    clearCookies(): Promise<void>;
    grantPermissions(p: string[], o?: { origin?: string }): Promise<void>;
    setOffline(offline: boolean): Promise<void>;
    close(): Promise<void>;
  }
  export interface Browser {
    newContext(o?: {
      viewport?: { width: number; height: number };
      deviceScaleFactor?: number;
      colorScheme?: "dark" | "light";
      ignoreHTTPSErrors?: boolean;
      isMobile?: boolean;
      hasTouch?: boolean;
      userAgent?: string;
    }): Promise<BrowserContext>;
    close(): Promise<void>;
  }
  export const chromium: { launch(o?: Record<string, unknown>): Promise<Browser> };
}
