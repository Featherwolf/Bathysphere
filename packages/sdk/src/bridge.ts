// SPDX-License-Identifier: MIT
/**
 * Access to `globalThis.__bathys`, the bridge the Bathysphere runtime installs before evaluating
 * `main.js` (SPEC §5.2).
 */
import { HostError } from "./errors.js";
import type { Layers, Manifest } from "./types.js";

export type LogLevel = "debug" | "info" | "warn" | "error";

/** Handler the SDK registers with {@link BathysBridge.onInvoke}. */
export type InvokeHandler = (method: string, params: unknown) => unknown;

/** Shape of `globalThis.__bathys` (SPEC §5.2). */
export interface BathysBridge {
  readonly version: number;
  /** The host API version (`init.api`, e.g. `"1.1.0"`). */
  readonly api: string;
  readonly manifest: Manifest;
  readonly layers: Layers;
  /** BCP 47 tag: Steam's client language when known, else from `LANG`, else `en`. */
  readonly locale: string;
  /** Steam's own language name (`english`, `brazilian`, …); present only when the host knows it. */
  readonly steamLanguage?: string;
  /** Broker call; rejects with an `Error` carrying `code` and `message`. */
  call(method: string, params?: unknown): Promise<unknown>;
  onInvoke(handler: InvokeHandler): void;
  /**
   * Pushes a new tree for an open surface instance (`inst`), or for a modal (`surface: "modal"`,
   * `id` = modal id, no `inst`).
   */
  pushTree(surface: string, id: string, tree: unknown, inst?: number): void;
  log(level: LogLevel, ...args: unknown[]): void;
}

interface BridgeGlobal {
  __bathys?: BathysBridge;
}

/** The bridge, or `undefined` outside the Bathysphere runtime. */
export function peekBridge(): BathysBridge | undefined {
  const b = (globalThis as unknown as BridgeGlobal).__bathys;
  return b !== null && typeof b === "object" && typeof b.call === "function" ? b : undefined;
}

/** The bridge; throws `HostError("ENOTSUP")` outside the Bathysphere runtime. */
export function getBridge(): BathysBridge {
  const b = peekBridge();
  if (!b) {
    throw new HostError(
      "ENOTSUP",
      "globalThis.__bathys is missing: @bathysphere/sdk must run inside the Bathysphere plugin runtime (or a fake host)",
    );
  }
  return b;
}

/** Read-only view of what the runtime was started with (`init`). */
export const runtime = {
  /** True when running inside the Bathysphere runtime (the bridge exists). */
  get available(): boolean {
    return peekBridge() !== undefined;
  },
  /** Bridge protocol version (1 for this SDK). */
  get bridgeVersion(): number | undefined {
    return peekBridge()?.version;
  },
  /** The host API version the runtime was started with (`init.api`). */
  get api(): string | undefined {
    const v = peekBridge()?.api;
    return typeof v === "string" ? v : undefined;
  },
  get manifest(): Manifest | undefined {
    return peekBridge()?.manifest;
  },
  get layers(): Layers | undefined {
    return peekBridge()?.layers;
  },
  get locale(): string | undefined {
    return peekBridge()?.locale;
  },
  /** Steam's language name from `registry.vdf` (`english`, `brazilian`, …), when the host knows it. */
  get steamLanguage(): string | undefined {
    const v = peekBridge()?.steamLanguage;
    return typeof v === "string" ? v : undefined;
  },
};

type ConsoleLike = Partial<Record<LogLevel | "log", (...args: unknown[]) => void>>;

function emit(level: LogLevel, args: unknown[]): void {
  const b = peekBridge();
  if (b && typeof b.log === "function") {
    try {
      b.log(level, ...args);
    } catch {
      // Logging must never throw into plugin code.
    }
    return;
  }
  const c = (globalThis as unknown as { console?: ConsoleLike }).console;
  const fn = c?.[level] ?? c?.log;
  if (typeof fn === "function") {
    try {
      fn.apply(c, args);
    } catch {
      // ignore
    }
  }
}

/** Plugin log (`plugin.logs` in the host). `console.*` maps to the same sink inside the runtime. */
export const log = {
  debug: (...args: unknown[]): void => emit("debug", args),
  info: (...args: unknown[]): void => emit("info", args),
  warn: (...args: unknown[]): void => emit("warn", args),
  error: (...args: unknown[]): void => emit("error", args),
};
