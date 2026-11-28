// SPDX-License-Identifier: MIT
// Globals the Bathysphere plugin runtime provides (SPEC §5.2), for plugins compiled with
// `"lib": ["ES2023"]` and no DOM or Node types. Opt in with
//   "types": ["@bathysphere/sdk/runtime-globals"]
// in tsconfig.json. Do not combine with the DOM lib or @types/node: they declare the same names.
// There is no `Intl`: format dates and numbers with the `date` and `number` UI props (SPEC §6.2).

interface BathysConsole {
  debug(...args: unknown[]): void;
  info(...args: unknown[]): void;
  log(...args: unknown[]): void;
  warn(...args: unknown[]): void;
  error(...args: unknown[]): void;
}

/** Writes to the plugin log (`debug`/`info`/`warn`/`error`; `log` is `info`). */
declare var console: BathysConsole;

/** Timer ids are numbers. Timers fire from the runtime's event loop (`timer` messages). */
declare function setTimeout(callback: (...args: any[]) => void, ms?: number, ...args: any[]): number;
declare function clearTimeout(id: number | undefined): void;
declare function setInterval(callback: (...args: any[]) => void, ms?: number, ...args: any[]): number;
declare function clearInterval(id: number | undefined): void;
declare function queueMicrotask(callback: () => void): void;

/** Base64 of a binary string (each char code 0..255). */
declare function btoa(data: string): string;
/** Binary string from base64. */
declare function atob(data: string): string;

/** Deep copy of JSON-compatible values. */
declare function structuredClone<T>(value: T): T;

interface TextEncoder {
  readonly encoding: "utf-8";
  encode(input?: string): Uint8Array;
}
declare var TextEncoder: {
  prototype: TextEncoder;
  new (): TextEncoder;
};

interface TextDecoder {
  readonly encoding: "utf-8";
  decode(input?: Uint8Array | ArrayBuffer | ArrayBufferView): string;
}
declare var TextDecoder: {
  prototype: TextDecoder;
  /** UTF-8 only. */
  new (label?: "utf-8" | "utf8", options?: { fatal?: boolean; ignoreBOM?: boolean }): TextDecoder;
};

/** WHATWG `URLSearchParams`. */
interface URLSearchParams extends Iterable<[string, string]> {
  readonly size: number;
  append(name: string, value: string): void;
  delete(name: string, value?: string): void;
  get(name: string): string | null;
  getAll(name: string): string[];
  has(name: string, value?: string): boolean;
  set(name: string, value: string): void;
  sort(): void;
  forEach(callback: (value: string, name: string, params: URLSearchParams) => void): void;
  entries(): IterableIterator<[string, string]>;
  keys(): IterableIterator<string>;
  values(): IterableIterator<string>;
  toString(): string;
}
declare var URLSearchParams: {
  prototype: URLSearchParams;
  new (init?: string | Record<string, string> | Iterable<readonly [string, string]> | URLSearchParams): URLSearchParams;
};

/** WHATWG `URL`. */
interface URL {
  hash: string;
  host: string;
  hostname: string;
  href: string;
  readonly origin: string;
  password: string;
  pathname: string;
  port: string;
  protocol: string;
  search: string;
  readonly searchParams: URLSearchParams;
  username: string;
  toString(): string;
  toJSON(): string;
}
declare var URL: {
  prototype: URL;
  new (url: string | URL, base?: string | URL): URL;
  canParse(url: string | URL, base?: string | URL): boolean;
};
