// SPDX-License-Identifier: MIT
// The parts of Playwright's API the dev-page test uses. Playwright is installed globally on the
// test machines (not a dependency of this package), so its own types are not resolvable here.
declare module "playwright" {
  export interface Locator {
    innerText(): Promise<string>;
  }
  export interface Keyboard {
    press(key: string): Promise<void>;
  }
  export interface Page {
    goto(url: string): Promise<unknown>;
    evaluate<R>(fn: () => R | Promise<R>): Promise<R>;
    evaluate<R, A>(fn: (arg: A) => R | Promise<R>, arg: A): Promise<R>;
    waitForFunction(fn: () => unknown, arg?: unknown, opts?: { timeout?: number }): Promise<unknown>;
    waitForTimeout(ms: number): Promise<void>;
    setViewportSize(size: { width: number; height: number }): Promise<void>;
    locator(selector: string): Locator;
    on(event: "pageerror", fn: (e: Error) => void): void;
    readonly keyboard: Keyboard;
  }
  export interface BrowserContext {
    addInitScript(script: string): Promise<void>;
    newPage(): Promise<Page>;
  }
  export interface Browser {
    newContext(o?: { viewport?: { width: number; height: number }; deviceScaleFactor?: number }): Promise<BrowserContext>;
    close(): Promise<void>;
  }
  export const chromium: { launch(): Promise<Browser> };
}
