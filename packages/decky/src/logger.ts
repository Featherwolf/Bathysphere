// SPDX-License-Identifier: MIT
/** What `@decky/ui/dist/logger` resolves to in a `bathys-plugin build --decky` bundle (SPEC §5.6): a named console logger. */
export default class Logger {
  constructor(readonly name: string) {}
  log = (...args: unknown[]) => console.log(`[${this.name}]`, ...args);
  debug = (...args: unknown[]) => console.debug(`[${this.name}]`, ...args);
  warn = (...args: unknown[]) => console.warn(`[${this.name}]`, ...args);
  error = (...args: unknown[]) => console.error(`[${this.name}]`, ...args);
}
