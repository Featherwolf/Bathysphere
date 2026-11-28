// SPDX-License-Identifier: MIT
// The parts of Playwright's API the browser tests use. Playwright is installed globally on the test
// machines (require("playwright")), not as a dependency of this package, so its own types are not
// resolvable from here.
declare module "playwright" {
  export interface Request {
    url(): string;
    headers(): Record<string, string>;
  }
  export interface Route {
    request(): Request;
    fulfill(o: { status?: number; body?: string | Uint8Array; headers?: Record<string, string> }): Promise<void>;
  }
  export interface ConsoleMessage {
    type(): string;
    text(): string;
  }
  export interface Locator {
    click(): Promise<void>;
    innerText(): Promise<string>;
    textContent(): Promise<string | null>;
    isVisible(): Promise<boolean>;
    boundingBox(): Promise<{ x: number; y: number; width: number; height: number } | null>;
  }
  export interface Mouse {
    move(x: number, y: number): Promise<void>;
    down(): Promise<void>;
    up(): Promise<void>;
  }
  export interface Keyboard {
    press(key: string): Promise<void>;
    down(key: string): Promise<void>;
    up(key: string): Promise<void>;
    type(text: string): Promise<void>;
  }
  export interface Page {
    goto(url: string): Promise<unknown>;
    evaluate<R>(fn: () => R | Promise<R>): Promise<R>;
    evaluate<R, A>(fn: (arg: A) => R | Promise<R>, arg: A): Promise<R>;
    waitForFunction(fn: () => unknown): Promise<unknown>;
    waitForTimeout(ms: number): Promise<void>;
    route(url: string, handler: (route: Route) => Promise<void> | void): Promise<void>;
    on(event: "console", fn: (m: ConsoleMessage) => void): void;
    on(event: "pageerror", fn: (e: Error) => void): void;
    on(event: "request", fn: (r: Request) => void): void;
    locator(selector: string, o?: { hasText?: string }): Locator;
    screenshot(o: { path: string }): Promise<unknown>;
    context(): BrowserContext;
    keyboard: Keyboard;
    mouse: Mouse;
  }
  export interface BrowserContext {
    newPage(): Promise<Page>;
    addInitScript(script: string): Promise<void>;
    close(): Promise<void>;
  }
  export interface Browser {
    newContext(o?: { viewport?: { width: number; height: number }; deviceScaleFactor?: number; colorScheme?: "dark" | "light" }): Promise<BrowserContext>;
    close(): Promise<void>;
  }
  export const chromium: { launch(o?: Record<string, unknown>): Promise<Browser> };
}
