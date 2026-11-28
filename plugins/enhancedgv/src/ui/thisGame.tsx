// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/**
 * "This game": which store page or listing the game is matched to, and the match editor (a Steam
 * app ID or store link, igdb:ID or hasheous:ID; Detect again; Leave unmatched). A change re-resolves
 * every open view of the game.
 */
import { Button, Field, Section, Text, TextField, type Child, type Element } from "@bathysphere/sdk";
import { t } from "../i18n/index.js";
import { forgetResolution, type GameState } from "../model/games.js";
import { dep, notify } from "../model/views.js";
import type { Resolution } from "../resolve/matches.js";
import { blankMatch, clearMatch, lookupRef, setMatch, type GameInfo } from "../resolve/resolver.js";
import { Lru } from "../util/lru.js";
import { labelOf } from "../util/bounds.js";
import { yearFrom } from "../util/text.js";
import { providerLabel } from "./store.js";

interface EditorState {
  appid: number;
  draft: string;
  /** The user typed: the draft is theirs, not the current match. */
  edited: boolean;
  msg: string;
  busy: boolean;
  detecting: boolean;
}

const editors = new Lru<string, EditorState>(16);

function editorFor(viewId: string, appid: number): EditorState {
  let e = editors.get(viewId);
  if (!e || e.appid !== appid) {
    e = { appid, draft: "", edited: false, msg: "", busy: false, detecting: false };
    editors.set(viewId, e);
  }
  return e;
}

/** A game's match changed: work it out again and redraw everything that shows it. */
export function afterMatchChange(appid: number): void {
  forgetResolution(appid);
  notify(dep.game(appid));
}

function storePageLine(res: Resolution | undefined, state: GameState | undefined): string {
  if (!res) return "…";
  if (res.status !== "content" || !res.ref) return res.transient ? t("settings.notCheckedYet") : t("settings.notMatched");
  const d = state?.details.status === "ok" ? state.details.data : undefined;
  const name = res.name || d?.name || "?";
  const year = res.year || yearFrom(d?.releaseDate) || "—";
  if (res.ref.provider === "steam") return `${name} (${year})${res.source === "manual" ? t("settings.setByYou") : ""}`;
  return `${name} (${year})${t("settings.viaProvider", { provider: providerLabel(res.ref.provider) })}`;
}

function currentRefText(res: Resolution | undefined): string {
  if (res?.status !== "content" || !res.ref) return "";
  return res.ref.provider === "steam" ? String(res.ref.id) : `${res.ref.provider}:${res.ref.id}`;
}

async function save(e: EditorState, refresh: () => Promise<boolean>): Promise<void> {
  const input = e.draft.trim();
  if (e.busy || !input) return;
  e.busy = true;
  e.msg = t("settings.lookingUp");
  await refresh();
  try {
    const look = await lookupRef(input);
    if (!look.ok) {
      e.msg = t(look.message, look.vars);
      return;
    }
    await setMatch(e.appid, look);
    e.edited = false;
    afterMatchChange(e.appid);
    const vars = { name: look.name, year: look.year || "—" };
    e.msg = look.provider === "steam" ? t("settings.matchedTo", vars) : t("settings.matchedToVia", { ...vars, provider: providerLabel(look.provider) });
  } catch (err) {
    e.msg = t("settings.couldNotSave", { error: err instanceof Error ? err.message : String(err) });
  } finally {
    e.busy = false;
  }
}

async function change(e: EditorState, action: () => Promise<void>, msg: string): Promise<void> {
  if (e.busy) return;
  e.busy = true;
  try {
    await action();
    e.msg = msg;
    e.edited = false;
    afterMatchChange(e.appid);
  } catch (err) {
    e.msg = t("settings.couldNotSave", { error: err instanceof Error ? err.message : String(err) });
  } finally {
    e.busy = false;
  }
}

export interface ThisGameOptions {
  viewId: string;
  game: GameInfo;
  resolution: Resolution | undefined;
  state: GameState | undefined;
  /** Pushes this view's tree now (for "Looking up…" while a handler still runs). */
  refresh: () => Promise<boolean>;
  /** Nodes before the rows (Quick Access: the "Open store view" button). */
  lead?: Child;
}

export function thisGameSection(o: ThisGameOptions): Element {
  const { game, resolution: res } = o;
  const e = editorFor(o.viewId, game.appid);
  if (!e.edited && !e.busy) e.draft = currentRefText(res);
  if (e.detecting && res) {
    e.detecting = false;
    e.msg = "";
  }
  return (
    <Section key="this-game" title={t("settings.thisGame")}>
      {o.lead}
      {game.isShortcut && <Field key="this-game-shortcut" label={t("settings.shortcutLabel")} value={labelOf(game.name) || String(game.appid)} />}
      {game.isShortcut && (
        <Field key="this-game-system" label={t("settings.systemLabel")} value={!res ? "…" : res.systems.length ? res.systems.join(" / ") : t("settings.systemUnknown")} />
      )}
      <Field key="this-game-store-page" label={t("settings.storePageLabel")} value={storePageLine(res, o.state)} />
      <Section key="match" collapsible defaultOpen={false} title={t("settings.changeMatch")}>
        <TextField
          key="match-input"
          label={t("settings.matchToLabel")}
          placeholder={t("settings.matchToDesc")}
          value={e.draft}
          onChange={(v) => {
            e.draft = v;
            e.edited = true;
          }}
          onSubmit={async (v) => {
            e.draft = v;
            e.edited = true;
            await save(e, o.refresh);
          }}
        />
        <Button key="match-save" label={t("settings.saveMatch")} disabled={e.busy || !e.draft.trim()} onClick={() => save(e, o.refresh)} />
        <Button
          key="match-detect"
          label={t("settings.detectAgain")}
          disabled={e.busy}
          onClick={async () => {
            e.detecting = true;
            await change(e, () => clearMatch(game.appid), t("settings.detecting"));
          }}
        />
        <Button key="match-blank" variant="danger" label={t("settings.leaveUnmatched")} disabled={e.busy} onClick={() => change(e, () => blankMatch(game.appid), t("settings.leftUnmatchedMsg"))} />
      </Section>
      {e.msg && <Text key="match-msg" wrap text={e.msg} />}
    </Section>
  );
}
