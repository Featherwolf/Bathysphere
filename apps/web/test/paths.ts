// SPDX-License-Identifier: GPL-2.0-or-later
/** Paths the tests use, from the bundled test file in apps/web/.test-out/. */
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

/** apps/web */
export const WEB = join(dirname(fileURLToPath(import.meta.url)), "..");
export const REPO = join(WEB, "..", "..");
export const DIST = join(WEB, "dist");
export const RENDERER = join(REPO, "packages", "renderer");
export const SCHEMA = join(REPO, "schemas", "hostd-api.schema.json");
export const SHOTS = join(WEB, "test", "screenshots");
