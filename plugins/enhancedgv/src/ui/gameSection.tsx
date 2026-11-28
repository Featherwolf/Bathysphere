// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/**
 * The game-page section "Store". The host draws it inside Steam's game page when its L3 point is
 * healthy and in Bathysphere Home otherwise (SPEC §3.4, §7.3); the tree is the same. There is one
 * instance per game, and the render answers at once from memory: a Steam game resolves with one
 * storage read, a shortcut's title search runs in the background.
 */
import { Panel, type Element, type GamePageSectionContext } from "@bathysphere/sdk";
import { t } from "../i18n/index.js";
import { gameState, resolution } from "../model/games.js";
import { refKey } from "../model/types.js";
import { dep, track } from "../model/views.js";
import { modalDetailOpener } from "./detail.js";
import { drawable, renderFailedTree } from "./fallback.js";
import { loadingBody, storeBody, unmatchedBody } from "./store.js";

export async function renderStoreSection(ctx: GamePageSectionContext): Promise<Element> {
  const viewId = `${ctx.surface}:${ctx.inst}`;
  const deps = [dep.game(ctx.appid)];
  try {
    const res = await resolution({ appid: ctx.appid, isShortcut: ctx.isShortcut, name: ctx.name });
    if (!res) return <Panel title={t("store.title")}>{loadingBody()}</Panel>;
    // "Leave unmatched": the user asked for nothing here. A section cannot hide itself, so it is empty.
    if (res.status === "unmatched" || !res.ref) return <Panel title={t("store.title")}>{unmatchedBody(res)}</Panel>;
    const state = gameState(res.ref);
    deps.push(dep.ref(refKey(res.ref)), dep.chips(res.ref.id));
    return drawable(<Panel title={t("store.title")}>{storeBody({ viewId, state, detail: modalDetailOpener(ctx) })}</Panel>);
  } catch (e) {
    return renderFailedTree(e);
  } finally {
    track(viewId, deps, ctx.refresh);
  }
}
