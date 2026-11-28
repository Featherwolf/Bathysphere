// SPDX-License-Identifier: MIT
// The committed differential corpus (schemas/fixtures/ui-trees/diff-corpus.jsonl): mutated UI trees
// with the verdict validateWireTree gives them. crates/bathys-proto/tests/sdk_diff.rs checks that
// bathys_proto::ui::validate_tree gives the same verdict (same code, same JSON Pointer) on every
// line, so these two tests together keep the SDK and the host in agreement. Long runs:
// `node scripts/diff-fuzz.mjs --count 20000 --seed 7 --out /tmp/d.jsonl` and
// `BATHYS_SDK_DIFF_CORPUS=/tmp/d.jsonl cargo test -p bathys-proto --test sdk_diff`.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { TreeError, validateWireTree, type TreeContext } from "@bathysphere/sdk";

const sdkRoot = join(dirname(fileURLToPath(import.meta.url)), "..");
const corpus = join(sdkRoot, "..", "..", "schemas", "fixtures", "ui-trees", "diff-corpus.jsonl");

interface Line {
  i: number;
  base: string;
  ctx?: TreeContext;
  tree: unknown;
  sdk: { ok: true } | { code: string; pointer: string };
}

test("every corpus tree still gets its recorded verdict (the host's, checked by sdk_diff.rs)", () => {
  const lines = readFileSync(corpus, "utf8").trim().split("\n").map((l) => JSON.parse(l) as Line);
  assert.ok(lines.length >= 1000, `${lines.length} lines`);
  const wrong: string[] = [];
  let accepted = 0;
  for (const l of lines) {
    let got: Line["sdk"];
    try {
      validateWireTree(l.tree, l.ctx);
      got = { ok: true };
      accepted++;
    } catch (e) {
      assert.ok(e instanceof TreeError, `${l.base} #${l.i}: ${String(e)}`);
      got = { code: e.code, pointer: e.pointer ?? "" };
    }
    if (JSON.stringify(got) !== JSON.stringify(l.sdk)) wrong.push(`${l.base} #${l.i}: recorded ${JSON.stringify(l.sdk)}, now ${JSON.stringify(got)}`);
  }
  assert.deepEqual(wrong, []);
  assert.ok(accepted * 10 > lines.length && (lines.length - accepted) * 4 > lines.length, `accepted ${accepted} of ${lines.length}`);
});

test("the corpus is what scripts/diff-fuzz.mjs generates (node scripts/diff-fuzz.mjs --corpus --check)", () => {
  const r = spawnSync(process.execPath, [join(sdkRoot, "scripts", "diff-fuzz.mjs"), "--corpus", "--check"], { cwd: sdkRoot, encoding: "utf8" });
  assert.equal(r.status, 0, `${r.stdout}\n${r.stderr}`);
});
