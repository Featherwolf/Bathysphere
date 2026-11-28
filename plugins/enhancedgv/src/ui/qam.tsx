// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/**
 * The Quick Access tab: this game (when a game page is on screen or a game runs), language, which
 * sections the game page shows, non-Steam games, troubleshooting and patch notes. The host draws
 * the setting controls; inside Steam it is the L3 Quick Access tab, elsewhere Home or the overlay.
 */
import { Button, Callout, Panel, Section, Setting, Text, type Element, type QuickAccessTabContext } from "@bathysphere/sdk";
import { t } from "../i18n/index.js";
import { gameInfo, gameState, resolution } from "../model/games.js";
import { l3Healthy } from "../model/pluginInfo.js";
import { COLLAPSIBLE_SECTIONS, mediaShown, sectionMode } from "../model/settings.js";
import { refKey } from "../model/types.js";
import { dep, track } from "../model/views.js";
import { nonSteamSection } from "./nonSteam.js";
import { openPatchNotes } from "./patchNotes.js";
import { drawable, renderFailedTree } from "./fallback.js";
import { openStoreView } from "./storeView.js";
import { thisGameSection } from "./thisGame.js";
import { troubleshootingSection } from "./troubleshooting.js";

/** "4 of 6 shown · 1 start expanded". */
export function sectionsSummary(): string {
  const modes = COLLAPSIBLE_SECTIONS.map(sectionMode);
  const shown = modes.filter((m) => m !== "hidden").length + (mediaShown() ? 1 : 0);
  const open = modes.filter((m) => m === "expanded").length;
  return t("sections.summary", { shown, total: COLLAPSIBLE_SECTIONS.length + 1, open });
}

const SECTION_SETTINGS = ["sectionMedia", "sectionAbout", "sectionFeatures", "sectionDeck", "sectionReviews", "sectionNews"];

export async function renderQam(ctx: QuickAccessTabContext): Promise<Element> {
  const viewId = `${ctx.surface}:${ctx.inst}`;
  const deps: string[] = [];
  try {
    let thisGame: Element | null = null;
    if (ctx.appid !== undefined) {
      const game = await gameInfo(ctx.appid);
      const res = await resolution(game);
      const state = res?.ref ? gameState(res.ref) : undefined;
      deps.push(dep.game(game.appid));
      if (res?.ref) deps.push(dep.ref(refKey(res.ref)));
      thisGame = thisGameSection({
        viewId,
        game,
        resolution: res,
        state,
        refresh: ctx.refresh,
        lead: <Button key="open-store-view" icon="fullscreen" label={t("settings.openStoreView")} onClick={() => openStoreView(ctx, game)} />,
      });
    }
    return drawable(
      <Panel title="EnhancedGV">
        {!(await l3Healthy()) && <Callout key="l3-paused" tone="warn" text={t("settings.l3Paused")} />}
        {thisGame}
        <Section key="language" title={t("settings.language")}>
          <Setting key="uiLanguage" />
          <Text key="language-desc" variant="muted" wrap text={t("settings.languageDesc")} />
        </Section>
        <Section key="game-page" title={t("settings.gamePage")}>
          <Section key="sections" collapsible defaultOpen={false} title={t("settings.chooseSections")} subtitle={sectionsSummary()}>
            {SECTION_SETTINGS.map((k) => (
              <Setting key={k} />
            ))}
          </Section>
        </Section>
        {nonSteamSection(viewId, ctx.appid, ctx.refresh)}
        {await troubleshootingSection(ctx.appid)}
        <Button key="patch-notes" icon="news" label={t("settings.patchNotesForVersion")} onClick={() => openPatchNotes(ctx)} />
      </Panel>,
    );
  } catch (e) {
    return renderFailedTree(e);
  } finally {
    track(viewId, deps, ctx.refresh);
  }
}
