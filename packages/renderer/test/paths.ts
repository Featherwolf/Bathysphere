// SPDX-License-Identifier: MIT
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

/** packages/renderer (the bundled tests run from packages/renderer/.test-out). */
export const PKG = join(dirname(fileURLToPath(import.meta.url)), "..");
export const REPO = join(PKG, "..", "..");
export const FIXTURES = join(REPO, "schemas", "fixtures");
