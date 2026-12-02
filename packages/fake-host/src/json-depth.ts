// SPDX-License-Identifier: MIT
/**
 * The §5.2 nesting rule, shared by the host-side decoder (`protocol.ts`) and the vm runtime
 * (`vm/runtime.ts`, which must not load the rest of the package): a line nests at most
 * {@link MAX_JSON_DEPTH} arrays and objects, the envelope included. Counted the way
 * `bathys_proto::rpc::json_nesting_depth` counts it, so both hosts refuse the same lines.
 */

/** A line nests at most this many arrays and objects, the envelope included (`{}` is depth 1). */
export const MAX_JSON_DEPTH = 128;

/**
 * The deepest nesting of arrays and objects in `text`; brackets inside strings do not count.
 * Brackets, quotes and backslashes are ASCII, so counting UTF-16 code units gives the same
 * result as counting the UTF-8 bytes.
 */
export function jsonNestingDepth(text: string): number {
  let depth = 0;
  let max = 0;
  let inString = false;
  let escaped = false;
  for (let i = 0; i < text.length; i++) {
    const c = text.charCodeAt(i);
    if (inString) {
      if (escaped) escaped = false;
      else if (c === 0x5c) escaped = true;
      else if (c === 0x22) inString = false;
      continue;
    }
    if (c === 0x22) {
      inString = true;
    } else if (c === 0x5b || c === 0x7b) {
      depth++;
      if (depth > max) max = depth;
    } else if ((c === 0x5d || c === 0x7d) && depth > 0) {
      depth--;
    }
  }
  return max;
}
