// SPDX-License-Identifier: MIT
// The host side of §5.2 against a misbehaving runtime: a scripted stand-in for bathys-runtime
// (a Node program given as `runtimeBin`) that writes exactly the lines a test wants. Every
// envelope problem kills the sandbox as a crash; the tolerated problems (late replies, trees for
// closed surfaces, non-object params) do not; invoke timeouts are ETIMEDOUT, not crashes; a tree
// pushed after a render's reply replaces the reply's tree even when both are read at once.
import assert from "node:assert/strict";
import { chmodSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { after, describe, test } from "node:test";
import { FakeHost, InvokeError } from "@bathysphere/fake-host";
import { probeManifest } from "./helpers.js";

const dir = mkdtempSync("/tmp/bathys-fh-test-");
after(() => rmSync(dir, { recursive: true, force: true }));

// The script: main.js is JSON {ready: [lines], invoke: {method: [lines]}}; `$ID` is the invoke id.
// A line starting with "b64:" is written as raw bytes.
const bin = join(dir, "scripted-runtime.mjs");
writeFileSync(
  bin,
  `#!${process.execPath}
import { readFileSync } from "node:fs";
const dir = process.argv[process.argv.indexOf("--plugin-dir") + 1];
let script = {};
let rest = "";
const out = (lines, id) => { for (const l of lines) process.stdout.write(l.startsWith("b64:") ? Buffer.from(l.slice(4), "base64") : l.replaceAll("$ID", String(id)) + "\\n"); };
process.stdin.setEncoding("utf8");
process.stdin.on("data", (c) => {
  const parts = (rest + c).split("\\n");
  rest = parts.pop();
  for (const line of parts) {
    const m = JSON.parse(line);
    if (m.t === "init") { script = JSON.parse(readFileSync(dir + "/main.js", "utf8")); out(script.ready ?? ['{"t":"ready"}'], 0); }
    else if (m.t === "invoke") out(script.invoke?.[m.m] ?? ['{"t":"reply","id":$ID,"ok":true,"v":{}}'], m.id);
    else if (m.t === "shutdown") process.exit(0);
  }
});
process.stdin.on("end", () => process.exit(0));
`,
);
chmodSync(bin, 0o755);

const PANEL = '{"type":"panel","children":[{"type":"button","label":"Go","onClick":"h:1"}]}';

function scripted(script: { ready?: string[]; invoke?: Record<string, string[]> }, opts: Parameters<typeof FakeHost.start>[0] = {}) {
  return FakeHost.start({ mode: "native", runtimeBin: bin, bundle: JSON.stringify(script), manifest: probeManifest(), ...opts });
}

const render = [`{"t":"reply","id":$ID,"ok":true,"v":${PANEL}}`];

describe("host-side §5.2 enforcement (scripted runtime)", () => {
  const violations: Array<[string, string[], RegExp]> = [
    ["a tree for a surface instance without inst", ['{"t":"tree","surface":"panel","id":"main","tree":{"type":"panel"}}', '{"t":"reply","id":$ID,"ok":true,"v":{}}'], /missing `inst`/],
    ["an unknown message type", ['{"t":"hello"}'], /unknown message type/],
    ["an unknown envelope field", ['{"t":"log","level":"info","msg":"x","extra":1}'], /unknown field `extra`/],
    ["a line that is not one object", ["[1,2]"], /exactly one JSON object/],
    ["a reply with both v and e", ['{"t":"reply","id":$ID,"ok":true,"v":{},"e":{"code":"EPLUGIN","message":""}}'], /both/],
    ["a lone surrogate", ['{"t":"log","level":"info","msg":"\\udc00"}'], /lone UTF-16 surrogate/],
    ["invalid UTF-8", [`b64:${Buffer.from([0x7b, 0x22, 0x74, 0x22, 0x3a, 0x22, 0xff, 0x22, 0x7d, 0x0a]).toString("base64")}`], /not valid UTF-8/],
    ["a line over 1 MiB", [`{"t":"log","level":"info","msg":"${"a".repeat(1024 * 1024)}"}`], /1048576-byte limit/],
    ["a line nested 129 levels", [`{"t":"reply","id":$ID,"ok":true,"v":${"[".repeat(128)}${"]".repeat(128)}}`], /nests 129 arrays and objects; at most 128/],
    ["a timer delay over 2^31-1", ['{"t":"timer.set","id":1,"ms":4294967296}'], /2\^31/],
  ];
  for (const [name, lines, re] of violations) {
    test(`${name} is a protocol violation: the sandbox is killed and it counts as a crash`, async () => {
      const host = await scripted({ invoke: { "go": lines } }, { activate: false });
      try {
        await host.invokeOutcome("go", {});
        await host.waitFor(() => host.exit !== undefined);
        assert.match(host.problems.find((p) => p.kind === "protocol")?.message ?? "", re);
        assert.equal(host.exit?.kind, "killed");
        assert.equal(host.crashes.length, 1);
      } finally {
        await host.stop();
      }
    });
  }

  test("more than 1,000 active timers is a violation; 1,000 are fine", async () => {
    const set = (n: number) => Array.from({ length: n }, (_, i) => `{"t":"timer.set","id":${i + 1},"ms":60000}`);
    const ok = await scripted({ invoke: { go: [...set(1000), '{"t":"reply","id":$ID,"ok":true,"v":{}}'] } }, { activate: false, clock: "manual" });
    try {
      assert.deepEqual(await ok.invoke("go"), {});
      assert.equal(ok.running, true);
    } finally {
      await ok.stop();
    }
    const bad = await scripted({ invoke: { go: set(1001) } }, { activate: false, clock: "manual" });
    try {
      await bad.invokeOutcome("go", {});
      await bad.waitFor(() => bad.exit !== undefined);
      assert.match(bad.problems[0]?.message ?? "", /more than 1000 active timers/);
    } finally {
      await bad.stop();
    }
  });

  test("tolerated: a reply nobody waits for, a tree for a closed surface, params that are not an object", async () => {
    const host = await scripted(
      {
        invoke: {
          render,
          go: [
            '{"t":"reply","id":999,"ok":true,"v":{}}',
            `{"t":"tree","surface":"panel","id":"main","inst":77,"tree":${PANEL}}`,
            '{"t":"call","id":1,"m":"storage.get","p":[1]}',
            '{"t":"call","id":2,"m":"nope.nope","p":{}}',
            '{"t":"reply","id":$ID,"ok":true,"v":{}}',
          ],
        },
      },
      { activate: false },
    );
    try {
      await host.render("panel", "main");
      await host.invoke("go");
      await host.settle();
      assert.equal(host.running, true);
      assert.equal(host.stats.lateReplies, 1);
      assert.equal(host.stats.droppedTrees, 1);
      assert.deepEqual(host.calls.map((c) => [c.method, c.error?.code]), [["storage.get", "EINVAL"], ["nope.nope", "EINVAL"]]);
      assert.deepEqual(host.crashes, []);
    } finally {
      await host.stop();
    }
  });

  test("an invoke that gets no reply fails with ETIMEDOUT (render: 5 s), and is not a crash", async () => {
    const host = await scripted({ invoke: { render: [] } }, { activate: false, clock: "manual" });
    try {
      const pending = host.render("panel", "main");
      await host.advance(4999);
      let settled = false;
      void pending.catch(() => (settled = true));
      await host.settle();
      assert.equal(settled, false);
      await host.advance(1);
      await assert.rejects(pending, (e: unknown) => e instanceof InvokeError && e.code === "ETIMEDOUT");
      assert.equal(host.running, true);
    } finally {
      await host.stop();
    }
  });

  test("a render reply that breaks §6 rejects with the tree error and leaves the error card", async () => {
    const host = await scripted({ invoke: { render: ['{"t":"reply","id":$ID,"ok":true,"v":{"type":"section"}}'] } }, { activate: false });
    try {
      await assert.rejects(host.render("panel", "main"), /root-not-panel|panel/);
      const s = host.surface("panel", "main")!;
      assert.equal(s.errorCard?.code, "root-not-panel");
      assert.equal(host.problems[0]?.kind, "tree");
    } finally {
      await host.stop();
    }
  });

  test("a tree pushed right after a render reply and read with it in one chunk replaces the reply's tree, also on ui.refresh", async () => {
    // One write, so the host reads both lines at once; inst 1 is the first render's instance, and
    // $ID the render's invoke: 1 first, then 3 for the render ui.refresh asks for (after go's 2).
    const pushed = '{"type":"panel","children":[{"type":"text","text":"pushed $ID"}]}';
    const host = await scripted(
      {
        invoke: {
          render: [`${render[0]}\n{"t":"tree","surface":"panel","id":"main","inst":1,"tree":${pushed}}`],
          go: ['{"t":"call","id":1,"m":"ui.refresh","p":{"surface":"panel","id":"main","inst":1}}', '{"t":"reply","id":$ID,"ok":true,"v":{}}'],
        },
      },
      { activate: false },
    );
    try {
      const s = await host.render("panel", "main");
      assert.deepEqual(s.tree, JSON.parse(pushed.replace("$ID", "1")));
      await host.invoke("go");
      await host.waitFor(() => host.callsTo("ui.refresh")[0]?.ok !== undefined);
      assert.deepEqual(s.tree, JSON.parse(pushed.replace("$ID", "3")));
    } finally {
      await host.stop();
    }
  });

  test("a sandbox that dies before ready makes start() reject with its stderr", async () => {
    await assert.rejects(scripted({ ready: ['{"t":"log","level":"error","msg":"runtime: load: nope"}', "b64:"] }, { startTimeoutMs: 500 }), /did not become ready|ended before ready/);
  });
});
