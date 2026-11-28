// SPDX-License-Identifier: MIT
/**
 * Error codes of the runtime protocol (SPEC §5.2).
 */
export const ERROR_CODES = [
  "EPERM",
  "EINVAL",
  "ENOTSUP",
  "ERATE",
  "EQUOTA",
  "ENET",
  "ETIMEDOUT",
  "EINTERNAL",
  "EPLUGIN",
  "ENOENT",
  "EBUSY",
] as const;

/**
 * - `EPERM`: permission not granted, or the layer was not declared
 * - `EINVAL`: bad parameters or unknown method
 * - `ENOTSUP`: not available on this device
 * - `ERATE`: rate limit hit
 * - `EQUOTA`: a quota or size limit (storage, files, the 768 KiB inline payload rule)
 * - `ENET`: network failure
 * - `ETIMEDOUT`: the call (or an invoke the host sent) timed out
 * - `EINTERNAL`: host-side failure
 * - `EPLUGIN`: plugin code threw
 * - `ENOENT`: not found (a file, key, app or Steam process)
 * - `EBUSY`: busy or refused for now (a second modal or dialog, a running game, a refused restart)
 */
export type ErrorCode = (typeof ERROR_CODES)[number];

const CODE_SET: ReadonlySet<string> = new Set<string>(ERROR_CODES);

export function isErrorCode(value: unknown): value is ErrorCode {
  return typeof value === "string" && CODE_SET.has(value);
}

export interface HostErrorOptions {
  /** Broker method that failed, e.g. `"storage.get"`. */
  method?: string;
  cause?: unknown;
}

/**
 * Rejection value of every `host.*` call. `code` is one of the §5.2 error codes; codes the SDK does
 * not know are reported as `EINTERNAL` (the original text stays in `message`).
 */
export class HostError extends Error {
  override name = "HostError";
  readonly code: ErrorCode;
  readonly method: string | undefined;

  constructor(code: ErrorCode, message: string, options: HostErrorOptions = {}) {
    super(message, options.cause === undefined ? undefined : { cause: options.cause });
    this.code = code;
    this.method = options.method;
  }
}

/**
 * True for a {@link HostError} (also one created by another copy of the SDK), optionally with the
 * given code.
 */
export function isHostError(value: unknown, code?: ErrorCode): value is HostError {
  if (value instanceof HostError) return code === undefined || value.code === code;
  if (typeof value !== "object" || value === null) return false;
  const v = value as { name?: unknown; code?: unknown };
  return v.name === "HostError" && isErrorCode(v.code) && (code === undefined || v.code === code);
}

/** Converts whatever the bridge rejected with into a {@link HostError}. */
export function toHostError(err: unknown, method?: string): HostError {
  if (err instanceof HostError) return err;
  let code: ErrorCode = "EINTERNAL";
  let message: string;
  if (typeof err === "object" && err !== null) {
    const e = err as { code?: unknown; message?: unknown };
    if (isErrorCode(e.code)) code = e.code;
    message = typeof e.message === "string" ? e.message : safeString(err);
    if (!isErrorCode(e.code) && typeof e.code === "string" && e.code !== "") {
      message = `${e.code}: ${message}`;
    }
  } else {
    message = safeString(err);
  }
  const options: HostErrorOptions = { cause: err };
  if (method !== undefined) options.method = method;
  return new HostError(code, message, options);
}

/** `String(x)` that never throws (objects without a prototype, throwing `toString`, ...). */
export function safeString(value: unknown): string {
  try {
    return String(value);
  } catch {
    return Object.prototype.toString.call(value);
  }
}

/**
 * Error the SDK's invoke dispatcher rejects with. The runtime turns `{code, message}` into the
 * `reply` (`ok:false`). Internal: plugin code never sees it.
 */
export class InvokeError extends Error {
  override name = "InvokeError";
  readonly code: ErrorCode;

  constructor(code: ErrorCode, message: string) {
    super(message);
    this.code = code;
  }
}
