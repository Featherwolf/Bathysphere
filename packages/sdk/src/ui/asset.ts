// SPDX-License-Identifier: MIT
import type { AssetRef } from "./nodes.js";
import { packagePathProblem } from "./validate.js";

/**
 * Reference to a file inside the plugin package, for `image.src` and `icon` props:
 * `asset("assets/icon.png")` → `"asset:assets/icon.png"`.
 *
 * The path is relative to the package root (a leading `./` is dropped) and must follow the host's
 * package path rule (SPEC §3.1): segments `[A-Za-z0-9_-][A-Za-z0-9._-]*` separated by `/`, so no
 * absolute paths, no `.`/`..`/empty/hidden segments, at most 256 characters. Anything else throws
 * `TypeError`. (Images must also be `.png`, `.jpg`, `.jpeg` or `.webp`; that is checked when the
 * tree is serialized, since `icon` props take other files too.)
 */
export function asset(path: string): AssetRef {
  if (typeof path !== "string") throw new TypeError("asset(): path must be a string");
  let p = path;
  while (p.startsWith("./")) p = p.slice(2);
  const problem = packagePathProblem(p);
  if (problem) throw new TypeError(`asset(): "${path}" is not a valid path inside the plugin package (${problem})`);
  return `asset:${p}`;
}
