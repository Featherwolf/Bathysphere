// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/**
 * The per-game page in Bathysphere Home: "This game" with the match editor, then the store panel.
 * Its game is the one on screen in Steam or running; without one, it offers the recently played
 * games, and the one picked stays until the host reports another game.
 */
import { Button, Callout, host, List, ListItem, Panel, Section, type Element, type PanelContext } from "@bathysphere/sdk";
import { t } from "../i18n/index.js";
import { gameInfo, gameState, resolution } from "../model/games.js";
import { l3Healthy } from "../model/pluginInfo.js";
import { refKey } from "../model/types.js";
import { dep, track } from "../model/views.js";
import { Lru } from "../util/lru.js";
import { modalDetailOpener } from "./detail.js";
import { labelOf } from "../util/bounds.js";
import { drawable, renderFailedTree } from "./fallback.js";
import { loadingBody, storeBody, unmatchedBody } from "./store.js";
import { thisGameSection } from "./thisGame.js";

const RECENT_GAMES = 12;

/** A game picked in this view, kept while the host's game (`ctx.appid`) stays what it was then. */
const picks = new Lru<string, { ctxAppid: number | undefined; appid: number }>(8);

async function picker(viewId: string): Promise<Element> {
  const apps = await host.steam.apps.list().catch(() => []);
  const recent = [...apps].sort((a, b) => (b.lastPlayed ?? 0) - (a.lastPlayed ?? 0) || a.appid - b.appid).slice(0, RECENT_GAMES);
  return (
    <Panel title="EnhancedGV">
      <Callout key="no-game" text={t("panel.noGame")} />
      {recent.length > 0 && (
        <Section key="recent" title={t("panel.recentGames")}>
          <List key="recent-list">
            {recent.map((a) => {
              const pick = () => void picks.set(viewId, { ctxAppid: undefined, appid: a.appid });
              const label = labelOf(a.name) || String(a.appid);
              return a.lastPlayed ? (
                <ListItem key={`recent-${a.appid}`} label={label} description="{}" date={a.lastPlayed} onClick={pick} />
              ) : (
                <ListItem key={`recent-${a.appid}`} label={label} onClick={pick} />
              );
            })}
          </List>
        </Section>
      )}
    </Panel>
  );
}

export async function renderGamePanel(ctx: PanelContext): Promise<Element> {
  const viewId = `${ctx.surface}:${ctx.inst}`;
  const deps: string[] = [];
  try {
    const pick = picks.get(viewId);
    if (pick && pick.ctxAppid !== ctx.appid) picks.delete(viewId);
    const appid = ctx.appid ?? (pick && pick.ctxAppid === ctx.appid ? pick.appid : undefined);
    if (appid === undefined) return await picker(viewId);

    const game = await gameInfo(appid);
    const res = await resolution(game);
    const state = res?.ref ? gameState(res.ref) : undefined;
    deps.push(dep.game(appid));
    if (res?.ref) deps.push(dep.ref(refKey(res.ref)), dep.chips(res.ref.id));
    const store = !res ? loadingBody() : !state ? unmatchedBody(res) : storeBody({ viewId, state, detail: modalDetailOpener(ctx) });
    return drawable(
      <Panel title={labelOf(game.name) || "EnhancedGV"}>
        {!(await l3Healthy()) && <Callout key="l3-paused" tone="warn" text={t("settings.l3Paused")} />}
        {thisGameSection({ viewId, game, resolution: res, state, refresh: ctx.refresh })}
        <Section key="store" title={t("store.title")}>
          {store}
        </Section>
        {ctx.appid === undefined && <Button key="pick-again" icon="chevron-left" label={t("common.back")} onClick={() => void picks.delete(viewId)} />}
      </Panel>,
    );
  } catch (e) {
    return renderFailedTree(e);
  } finally {
    track(viewId, deps, ctx.refresh);
  }
}
