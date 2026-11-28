// SPDX-License-Identifier: MIT
/** Error types of the fake host: broker refusals (§5.2 codes) and test-API failures. */
import { PROTO_TABLES } from "./tables.js";

/** A §5.2 error code. */
export type ErrorCode = (typeof PROTO_TABLES.errorCodes)[number];

export const ERROR_CODES: readonly ErrorCode[] = PROTO_TABLES.errorCodes;

export function isErrorCode(v: unknown): v is ErrorCode {
  return typeof v === "string" && (ERROR_CODES as readonly string[]).includes(v);
}

/**
 * A broker refusal: what a `result {ok: false, e: {code, message}}` carries. Thrown by method
 * implementations and by responders (`fixtures.responders`) to fail a call with a code.
 */
export class BrokerError extends Error {
  readonly code: ErrorCode;
  constructor(code: ErrorCode, message: string) {
    super(message);
    this.name = "BrokerError";
    this.code = code;
  }
}

/** Shorthand for `new BrokerError(code, message)`. */
export function brokerError(code: ErrorCode, message: string): BrokerError {
  return new BrokerError(code, message);
}

/**
 * The plugin answered an invoke with an error (`reply {ok: false}`), or the invoke failed on the
 * host side (`ETIMEDOUT`, the sandbox crashed). `code` is the §5.2 code.
 */
export class InvokeError extends Error {
  readonly code: string;
  readonly method: string;
  constructor(method: string, code: string, message: string) {
    super(`${method}: ${code}: ${message}`);
    this.name = "InvokeError";
    this.code = code;
    this.method = method;
  }
}

/** Misuse of the test API (unknown surface, no matching node, sandbox not running, ...). */
export class FakeHostError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "FakeHostError";
  }
}
