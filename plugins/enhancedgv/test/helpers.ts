// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/**
 * Test helpers: a fake host running the built package (dist/), and the checks every test ends
 * with (valid trees, no protocol problems, no secret in a log line or a tree).
 */
import assert from "node:assert/strict";
import { existsSync, readdirSync, statSync } from "node:fs";
import { after } from "node:test";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { FakeHost, textContent, type FakeHostOptions, type Fixtures, type WireNode } from "../../../packages/fake-host/dist/index.js";

const here = dirname(fileURLToPath(import.meta.url));
/** .test-out/ (or .test-out/unit/) sits beside dist/ in the plugin directory. */
export const PLUGIN_DIR = [join(here, "..", "dist"), join(here, "..", "..", "dist")].find((d) => existsSync(join(d, "main.js")))!;
export const MODE = (process.env.BATHYS_FAKE_HOST_MODE as "vm" | "native" | undefined) ?? "vm";

/** Hosts still running when a test file ends (its test failed before `finish`) are stopped then. */
const running = new Set<FakeHost>();
after(async () => {
  for (const h of running) await h.stop().catch(() => undefined);
});

export async function startHost(fixtures: Fixtures = {}, opts: Partial<FakeHostOptions> = {}): Promise<FakeHost> {
  const host = await FakeHost.start({ pluginDir: PLUGIN_DIR, mode: MODE, fixtures, ...opts });
  running.add(host);
  return host;
}

/** Waits until `pred` holds (re-checked after every runtime line). */
export async function until(host: FakeHost, pred: () => boolean, timeoutMs = 8000): Promise<void> {
  await host.waitFor(pred, timeoutMs);
}

export function text(tree: unknown): string {
  return textContent(tree as WireNode);
}

/** Every node of a tree, depth first. */
export function nodes(tree: unknown): WireNode[] {
  const out: WireNode[] = [];
  const walk = (n: unknown): void => {
    if (!n || typeof n !== "object") return;
    const node = n as WireNode;
    out.push(node);
    for (const c of node.children ?? []) walk(c);
  };
  walk(tree);
  return out;
}

export function byKey(tree: unknown, key: string): WireNode | undefined {
  return nodes(tree).find((n) => n.key === key);
}

/** Requests the plugin made (every `net.fetch` call, answered or refused). */
export function fetchedUrls(host: FakeHost): string[] {
  return host.callsTo("net.fetch").map((c) => (c.params as { url: string }).url);
}

/** Files under the plugin's files/ dir, relative paths. */
export function listFiles(host: FakeHost, sub = ""): string[] {
  const root = join(host.state.filesDir, sub);
  const out: string[] = [];
  const walk = (d: string): void => {
    if (!existsSync(d)) return;
    for (const name of readdirSync(d)) {
      const full = join(d, name);
      if (statSync(full).isDirectory()) walk(full);
      else out.push(full.slice(host.state.filesDir.length + 1));
    }
  };
  walk(root);
  return out.sort();
}

/**
 * The checks every test ends with: the host found no invalid tree or protocol problem; the plugin
 * logged no error (the SDK drops an invalid pushed tree with only an error line, so a view frozen on
 * its last tree shows up here), left no promise rejection unhandled, failed no invoke and did not
 * crash; and none of `secrets` appears in a log line, a pushed tree or a rendered tree.
 */
export async function finish(host: FakeHost, secrets: string[] = []): Promise<void> {
  try {
    await host.settle();
    assert.deepEqual(
      host.problems.filter((p) => p.kind !== "dropped-tree"),
      [],
      "the host reported problems",
    );
    assert.deepEqual(
      host.pluginLogs("error").map((l) => l.msg),
      [],
      "the plugin logged errors",
    );
    assert.deepEqual(
      host.logs.filter((l) => /unhandled promise rejection/i.test(l.msg)).map((l) => l.msg),
      [],
      "a promise rejection went unhandled",
    );
    assert.deepEqual(
      host.invokes.filter((i) => i.outcome?.ok === false).map((i) => `${i.method}: ${JSON.stringify(i.outcome)}`),
      [],
      "an invoke failed",
    );
    assert.deepEqual(
      host.crashes.filter((c) => !(c.kind === "killed" && c.message === "restart")),
      [],
      "the sandbox crashed",
    );
    const seen = JSON.stringify([host.logs, host.pushes.map((p) => p.tree), host.invokes.map((i) => i.outcome)]);
    for (const s of secrets) assert.ok(!seen.includes(s), `a secret value leaked into a log line or a tree`);
    // Requests are logged by host and path: a query string can carry a game title or a search.
    for (const l of host.pluginLogs()) assert.ok(!/\?[\w%-]+=/.test(l.msg), `a query string in a log line: ${l.msg}`);
  } finally {
    running.delete(host);
    await host.stop();
  }
}
