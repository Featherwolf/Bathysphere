// SPDX-License-Identifier: BSD-3-Clause
// Game Notes: notes per game in three places.
//
// - A game-page section (`gamePageSections`, an L3 point): inside Steam on each game's page.
// - A Quick Access tab (`quickAccessTabs`, L3): in Steam's Quick Access menu, for the game that is
//   running or whose page is open, so notes are at hand in game.
// - A panel (`panels`, L1): every game's notes on the plugin's page in Bathysphere Home.
//
// L3 points pause after a Steam update until Bathysphere has data for the new build. While they
// are paused, Bathysphere draws the same game-page section and Quick Access tab trees on the
// plugin's page in Home (SPEC §3.4), so the plugin's render functions must not assume where they
// are drawn: no Steam-only behaviour, a Quick Access ctx that may have no game, and nothing that
// L3 does not draw (secret text fields). The panel tells the user where the notes are right now.
import {
  Callout,
  definePlugin,
  host,
  isHostError,
  List,
  ListItem,
  Panel,
  Section,
  Setting,
  Text,
  TextField,
  type Element,
  type SurfaceRef,
} from "@bathysphere/sdk";
import { appidOfKey, cleanNote, keyFor, parseGameNotes, preview, withNote, withoutNote, type GameNotes } from "./notes.js";

/** Notes loaded so far, by appid. */
const games = new Map<number, GameNotes>();
/** Text field drafts, per surface and game (each field is controlled: its value comes from here). */
const drafts = new Map<string, string>();
/** Names of games without notes yet (steam.apps.details), by appid. */
const names = new Map<number, string>();
let newestFirst = true;
/** The last storage failure, shown until a save works again. */
let problem: string | null = null;

async function gameName(appid: number): Promise<string> {
  const known = games.get(appid)?.name ?? names.get(appid);
  if (known !== undefined) return known;
  let name = `App ${appid}`;
  try {
    name = (await host.steam.apps.details(appid)).name; // permission steam.apps.read
  } catch (e) {
    if (!isHostError(e, "ENOENT")) throw e; // Steam does not know this appid on this device
  }
  names.set(appid, name);
  return name;
}

async function load(appid: number, name: string): Promise<GameNotes> {
  let g = games.get(appid);
  if (!g) {
    g = parseGameNotes(await host.storage.get(keyFor(appid)), name);
    games.set(appid, g);
  }
  return g;
}

/** Stores a game's notes (removing the key when none are left). False when storage refused. */
async function save(appid: number, g: GameNotes): Promise<boolean> {
  try {
    if (g.notes.length === 0) await host.storage.delete(keyFor(appid));
    else await host.storage.set(keyFor(appid), { name: g.name, next: g.next, notes: g.notes.map((n) => ({ id: n.id, text: n.text, at: n.at })) });
  } catch (e) {
    problem = isHostError(e, "EQUOTA") ? "Storage is full (1 MiB per plugin): delete some notes first." : `The note was not saved: ${String(e)}`;
    return false;
  }
  games.set(appid, g);
  problem = null;
  return true;
}

async function addNote(appid: number, name: string, draftKey: string, text: string): Promise<void> {
  const clean = cleanNote(text);
  if (clean === null) return;
  const g = await load(appid, name);
  // Keep what was typed when the save fails, so the user can try again after making room.
  if (await save(appid, withNote(g, clean, Math.floor(Date.now() / 1000)))) drafts.delete(draftKey);
  else drafts.set(draftKey, text);
}

async function deleteNote(appid: number, id: number): Promise<void> {
  const g = games.get(appid);
  const note = g?.notes.find((n) => n.id === id);
  if (!g || !note) return;
  // A host-drawn dialog: the user confirms in Home, the overlay or Steam, wherever this surface is.
  const ok = await host.ui.confirm({ title: "Delete this note?", body: preview(note.text), ok: "Delete", destructive: true });
  if (ok) await save(appid, withoutNote(g, id));
}

/** Appids with stored notes, from the storage keys. */
async function storedGames(): Promise<number[]> {
  return (await host.storage.keys()).map(appidOfKey).filter((a): a is number => a !== null);
}

/** The notes of one game and a field to add one; the same tree on every surface. */
function notesView(appid: number, g: GameNotes, draftKey: string): Element {
  const notes = newestFirst ? [...g.notes].reverse() : g.notes;
  return (
    <>
      {problem !== null && <Callout key={`problem-${draftKey}`} tone="bad" text={problem} />}
      {notes.length === 0 ? (
        <Text key={`empty-${draftKey}`} variant="muted" text="No notes for this game yet." />
      ) : (
        <List key={`list-${draftKey}`}>
          {notes.map((n) => (
            <ListItem
              key={`${draftKey}-${n.id}`}
              label={preview(n.text)}
              description="{}"
              date={n.at}
              details={{ title: "Note", body: n.text }}
              actions={{ secondary: { label: "Delete", handler: () => deleteNote(appid, n.id) } }}
            />
          ))}
        </List>
      )}
      {/* In Steam this is Steam's own text field, so the on-screen keyboard works there too. */}
      <TextField
        key={`new-${draftKey}`}
        label="Add a note"
        placeholder="Boss pattern, a setting that worked, where you stopped…"
        value={drafts.get(draftKey) ?? ""}
        onChange={(v) => void drafts.set(draftKey, v)}
        onSubmit={(v) => addNote(appid, g.name, draftKey, v)}
      />
    </>
  );
}

async function openGameModal(parent: SurfaceRef, appid: number): Promise<void> {
  const g = await load(appid, await gameName(appid));
  await host.ui.modal.open(parent, () => <Panel title={g.name}>{notesView(appid, games.get(appid) ?? g, `modal-${appid}`)}</Panel>);
}

export default definePlugin({
  activate({ settings }) {
    newestFirst = settings.newestFirst !== false;
  },

  onSettingsChanged({ settings }) {
    newestFirst = settings.newestFirst !== false;
  },

  gamePageSections: {
    // One instance per game. On L3 Steam shows a placeholder until this answers, so read only
    // what this game needs.
    notes: async ({ appid, name }) => {
      const g = await load(appid, name);
      return <Panel title={`Notes: ${name}`}>{notesView(appid, g, `page-${appid}`)}</Panel>;
    },
  },

  quickAccessTabs: {
    // ctx.appid: the game page on screen, else the running game, else absent (also on L1, where
    // it is the game that ran before Home).
    notes: async (ctx) => {
      if (ctx.appid !== undefined) {
        const g = await load(ctx.appid, await gameName(ctx.appid));
        return <Panel title={g.name}>{notesView(ctx.appid, g, `qam-${ctx.appid}`)}</Panel>;
      }
      const ids = await storedGames();
      const list = await Promise.all(ids.map(async (appid) => ({ appid, g: await load(appid, `App ${appid}`) })));
      return (
        <Panel title="Game Notes">
          <Text key="hint" wrap variant="muted" text="Start a game or open its page to see its notes here." />
          {list.length > 0 && (
            <List key="games">
              {list.map(({ appid, g }) => (
                <ListItem key={`game-${appid}`} label={g.name} trailing={String(g.notes.length)} icon="file" actionLabel="Open" onClick={() => openGameModal(ctx, appid)} />
              ))}
            </List>
          )}
        </Panel>
      );
    },
  },

  panels: {
    all: async () => {
      const [info, ids] = await Promise.all([host.plugin.info(), storedGames()]);
      const list = await Promise.all(ids.map(async (appid) => ({ appid, g: await load(appid, `App ${appid}`) })));
      // `layers` says which layers are on for this plugin now: declared, enabled and healthy.
      const inSteam = info.layers.l3;
      return (
        <Panel title="Game Notes">
          <Callout
            key="where"
            tone={inSteam ? "neutral" : "warn"}
            title={inSteam ? "In Steam" : "Paused in Steam"}
            text={
              inSteam
                ? "Your notes are on each game's page and in the Quick Access menu, and here."
                : "Steam integration is off or paused on this Steam version. The Notes section and the Quick Access tab are on this page in Bathysphere Home until it is back."
            }
          />
          {list.length === 0 && <Text key="none" text="No notes yet. Add one on a game's page." />}
          {list.map(({ appid, g }) => (
            <Section key={`game-${appid}`} title={g.name} subtitle={g.notes.length === 1 ? "1 note" : `${g.notes.length} notes`} collapsible defaultOpen={list.length === 1}>
              {notesView(appid, g, `panel-${appid}`)}
            </Section>
          ))}
          <Setting key="newestFirst" />
        </Panel>
      );
    },
  },
});
