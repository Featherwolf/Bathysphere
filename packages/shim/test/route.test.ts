// SPDX-License-Identifier: GPL-2.0-or-later
// The route parser and the main-window lookup through g_PopupManager.
import assert from "node:assert/strict";
import { test } from "node:test";
import { createAdapter } from "../src/adapter";
import { appidFromPath, mainWindows } from "../src/route";

test("game-page routes", () => {
  for (const [p, want] of [
    ["/routes/library/app/570", 570],
    ["/library/app/570", 570],
    ["/routes/library/app/570/achievements", 570],
    ["/routes/library/app/3000000001", 3000000001],
    ["/routes/library/app/4294967295?x=1", 4294967295],
    ["/routes/library/app/4294967296", null],
    ["/routes/library/app/0", null],
    ["/routes/library/app/57a", null],
    ["/routes/library/home", null],
    ["/routes/library/appdetails/570", null],
    ["", null],
    [5, null],
  ] as const) {
    assert.equal(appidFromPath(p), want, String(p));
  }
});

test("main windows: SP BPM before SP Desktop, other popups ignored, broken managers survive", () => {
  const bpm = { location: { pathname: "/a" } };
  const desk = { location: { pathname: "/b" } };
  const popups = [
    { GetName: () => "SP Desktop_uid12", window: desk },
    { GetName: () => "SP Overlay: 570", window: {} },
    { GetName: () => "SP DesktopLoginWindow_uid12", window: {} },
    { m_strName: "SP BPM-Desktop_uid12", m_popup: bpm },
    { GetName: () => { throw new Error("x"); }, window: {} },
  ];
  const root = { g_PopupManager: { GetPopups: () => popups.values() } };
  assert.deepEqual(mainWindows(createAdapter(root)), [bpm, desk]);
  assert.deepEqual(mainWindows(createAdapter({})), []);
  assert.deepEqual(mainWindows(createAdapter({ g_PopupManager: { GetPopups: () => { throw new Error("x"); } } })), []);
  assert.deepEqual(mainWindows(createAdapter({ g_PopupManager: { GetPopups: () => 5 } })), []);
});
