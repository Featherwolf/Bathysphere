// SPDX-License-Identifier: BSD-3-Clause
// The notes model: one storage key per game, checked whenever it is read back.

export interface Note {
  /** Increasing per game. */
  id: number;
  text: string;
  /** Unix seconds (the `date` prop's unit). */
  at: number;
}

export interface GameNotes {
  /** The game's name when the note was written, for lists outside the game's page. */
  name: string;
  /** The next note id. */
  next: number;
  notes: Note[];
}

/** Characters per note (Unicode scalar values, as SPEC limits count them). */
export const MAX_NOTE_CHARS = 1000;
/** Notes per game; the oldest are dropped beyond it. */
export const MAX_NOTES = 100;
/** Characters of a note shown in a list item's label (the full text is in its details). */
export const PREVIEW_CHARS = 80;

const KEY_PREFIX = "notes:";

export function keyFor(appid: number): string {
  return `${KEY_PREFIX}${appid}`;
}

/** The appid a storage key belongs to, or null for keys that are not notes. */
export function appidOfKey(key: string): number | null {
  if (!key.startsWith(KEY_PREFIX)) return null;
  const rest = key.slice(KEY_PREFIX.length);
  if (!/^[1-9][0-9]{0,9}$/.test(rest)) return null;
  const n = Number(rest);
  return n <= 4_294_967_295 ? n : null;
}

const CONTROL = /[\u0000-\u001f\u007f-\u009f\u2028\u2029]+/g;

/** A note as typed: control characters become spaces, outer space is trimmed, the length is capped. Null when empty. */
export function cleanNote(text: string): string | null {
  const flat = text.replace(CONTROL, " ").trim();
  if (flat === "") return null;
  const chars = [...flat];
  return chars.length > MAX_NOTE_CHARS ? chars.slice(0, MAX_NOTE_CHARS).join("") : flat;
}

export function preview(text: string): string {
  const chars = [...text];
  return chars.length > PREVIEW_CHARS ? `${chars.slice(0, PREVIEW_CHARS - 1).join("")}…` : text;
}

/** Stored notes for a game, keeping only well-formed entries (older versions or bugs may have written anything). */
export function parseGameNotes(v: unknown, fallbackName: string): GameNotes {
  const empty: GameNotes = { name: fallbackName, next: 1, notes: [] };
  if (v === null || typeof v !== "object" || Array.isArray(v)) return empty;
  const o = v as Record<string, unknown>;
  const name = typeof o.name === "string" && o.name.trim() !== "" ? o.name : fallbackName;
  const notes: Note[] = [];
  const seen = new Set<number>();
  for (const n of Array.isArray(o.notes) ? o.notes : []) {
    if (n === null || typeof n !== "object") continue;
    const { id, text, at } = n as Record<string, unknown>;
    if (typeof id !== "number" || !Number.isSafeInteger(id) || id < 1 || seen.has(id)) continue;
    if (typeof text !== "string") continue;
    const clean = cleanNote(text);
    if (clean === null) continue;
    const when = typeof at === "number" && Number.isInteger(at) && at >= 0 && at <= 253_402_300_799 ? at : 0;
    seen.add(id);
    notes.push({ id, text: clean, at: when });
  }
  notes.sort((a, b) => a.id - b.id);
  const maxId = notes.reduce((m, n) => Math.max(m, n.id), 0);
  const next = typeof o.next === "number" && Number.isSafeInteger(o.next) && o.next > maxId ? o.next : maxId + 1;
  return { name, next, notes: notes.slice(-MAX_NOTES) };
}

/** A copy of `g` with one more note (the oldest dropped past MAX_NOTES). */
export function withNote(g: GameNotes, text: string, at: number): GameNotes {
  const notes = [...g.notes, { id: g.next, text, at }].slice(-MAX_NOTES);
  return { name: g.name, next: g.next + 1, notes };
}

export function withoutNote(g: GameNotes, id: number): GameNotes {
  return { ...g, notes: g.notes.filter((n) => n.id !== id) };
}
