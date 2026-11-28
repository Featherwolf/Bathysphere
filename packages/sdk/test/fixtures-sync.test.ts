// SPDX-License-Identifier: MIT
// The SDK-generated shared fixtures (schemas/fixtures/ui-trees/sdk-generated/ and
// schemas/fixtures/broker/sdk-calls.json) must match what the current SDK produces: bathys-proto
// validates the committed files, so stale files would hide an SDK/host mismatch.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const sdkRoot = join(dirname(fileURLToPath(import.meta.url)), "..");

test("SDK-generated fixtures are up to date (node scripts/gen-fixtures.mjs --check)", () => {
  const r = spawnSync(process.execPath, [join(sdkRoot, "scripts", "gen-fixtures.mjs"), "--check"], { cwd: sdkRoot, encoding: "utf8" });
  assert.equal(r.status, 0, `${r.stdout}\n${r.stderr}`);
});
