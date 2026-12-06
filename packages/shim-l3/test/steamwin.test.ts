// SPDX-License-Identifier: GPL-2.0-or-later
// Steam's windows as current builds hand them out: `g_PopupManager.GetPopups()` returns an
// iterator (`m_mapPopups.values()`), and a window's UI is drawn through portals from one root
// (`#root` in SharedJSContext), so a window's document has no root of its own.
import assert from "node:assert/strict";
import { test } from "node:test";
import { rootFiberOfDoc } from "../src/points/gamepage";
import { mainWindows } from "../src/steamwin";

const popup = (name: string) => ({ GetName: () => name, window: { document: { title: name } } });

test("Steam's windows: from an iterator, a Map or an array; the gamepad UI first; else SharedJSContext's own", () => {
  const [bpm, desktop, chat] = [popup("SP BPM_uid0"), popup("SP Desktop_uid0"), popup("chat_1")];
  const map = new Map([["c", chat], ["d", desktop], ["b", bpm]]);
  for (const all of [map.values(), map, [chat, desktop, bpm]]) {
    const root = { g_PopupManager: { GetPopups: () => all }, document: {} };
    assert.deepEqual(mainWindows(root), [bpm.window, desktop.window]);
  }
  const shared = { g_PopupManager: { GetPopups: () => [chat] }, document: {} };
  assert.deepEqual(mainWindows(shared), [shared]);
});

test("a window drawn through a portal: its root is found by climbing to the one whose container is #root", () => {
  const rootOf = (id: string) => {
    const container: Record<string, unknown> = { id };
    const host: Record<string, unknown> = { tag: 3, return: null };
    host["stateNode"] = { current: host, containerInfo: container };
    container["__reactContainer$x"] = host;
    return host;
  };
  const node = (top: Record<string, unknown>, depth: number): Record<string, unknown> => {
    let f = top;
    for (let i = 0; i < depth; i++) f = { tag: i ? 5 : 4, return: f };
    return { "__reactFiber$x": f };
  };
  const main = rootOf("root");
  const tooltip = rootOf("");
  const doc = (els: unknown[]) => ({ getElementById: () => null, body: { getElementsByTagName: () => els } });
  // a tooltip's small root comes first in the document; the main root wins
  assert.equal(rootFiberOfDoc(doc([{}, node(tooltip, 2), node(main, 30)]) as unknown as Document), main);
  // only a small root: that one, rather than nothing
  assert.equal(rootFiberOfDoc(doc([node(tooltip, 2)]) as unknown as Document), tooltip);
  assert.equal(rootFiberOfDoc(doc([{}]) as unknown as Document), null);
});
