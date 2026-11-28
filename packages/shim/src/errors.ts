// SPDX-License-Identifier: GPL-2.0-or-later
// Error codes the shim answers with (SPEC §5.2): the subset that can come out of Steam's realm.

export type ShimErrorCode = "EPERM" | "EINVAL" | "ENOTSUP" | "ETIMEDOUT" | "EINTERNAL" | "EQUOTA" | "ENOENT" | "EBUSY";

export class ShimError extends Error {
  readonly code: ShimErrorCode;
  constructor(code: ShimErrorCode, message: string) {
    super(message);
    this.code = code;
  }
}

/** The error a failure turns into: a ShimError keeps its code, anything else is Steam (or a bug) throwing. */
export function toShimError(e: unknown, fallback: ShimErrorCode = "EINTERNAL"): ShimError {
  if (e instanceof ShimError) return e;
  let msg = "";
  try {
    msg = e instanceof Error ? String(e.message) : typeof e === "string" ? e : "";
  } catch {
    msg = "";
  }
  return new ShimError(fallback, msg === "" ? "Steam threw" : `Steam threw: ${msg.slice(0, 200)}`);
}
