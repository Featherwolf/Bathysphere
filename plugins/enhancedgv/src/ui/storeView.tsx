// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/**
 * "Open store view": the store panel in the plugin's modal, from Quick Access. The modal is the
 * plugin's only one, so a review or a news post opens inside it with a Back button (B closes the
 * whole modal: there is no modal back stack).
 */
import { Panel, type SurfaceRef } from "@bathysphere/sdk";
import { t } from "../i18n/index.js";
import { gameState, resolution } from "../model/games.js";
import { refKey } from "../model/types.js";
import { dep, track } from "../model/views.js";
import type { GameInfo } from "../resolve/resolver.js";
import { inPlaceDetail, type Detail } from "./detail.js";
import { nextModalViewId, openModal } from "./modal.js";
import { labelOf } from "../util/bounds.js";
import { drawable, renderFailedTree } from "./fallback.js";
import { loadingBody, storeBody, unmatchedBody } from "./store.js";

export async function openStoreView(parent: SurfaceRef, game: GameInfo): Promise<void> {
  const viewId = nextModalViewId();
  let detail: Detail | undefined;
  await openModal(parent, async (m) => {
    const deps = [dep.game(game.appid)];
    try {
      if (detail) return drawable(inPlaceDetail(detail, () => void (detail = undefined)));
      const title = labelOf(game.name) || t("store.title");
      const res = await resolution(game);
      if (!res) return <Panel title={title}>{loadingBody()}</Panel>;
      if (res.status === "unmatched" || !res.ref) return <Panel title={title}>{unmatchedBody(res)}</Panel>;
      deps.push(dep.ref(refKey(res.ref)), dep.chips(res.ref.id));
      const opener = { open: (d: Detail) => void (detail = d) };
      return drawable(<Panel title={title}>{storeBody({ viewId, state: gameState(res.ref), detail: opener })}</Panel>);
    } catch (e) {
      return renderFailedTree(e);
    } finally {
      track(viewId, deps, () => m.refresh());
    }
  });
}
