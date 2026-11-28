// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/**
 * Remote rich text fitted to one `richText` node (SPEC §6.2, §6.3): `html` at most 256 KiB, and a
 * document of at most 2,000 parsed nodes, 50 images and 10 clips. hostd refuses a document past any
 * of these and draws its error card in place of the whole tree, so text from a reply is fitted
 * before it becomes a node. hostd's parser decides the real counts; these are estimates from the
 * markup (an element or a text run is one node) that leave room for the paragraphs hostd adds
 * around loose text. Every scan is linear, and stops once the budget is spent.
 */
import { truncateUtf8, utf8Length } from "./text.js";

/** SPEC §6.2: one richText `html` is at most 256 KiB. */
export const MAX_RICH_TEXT_BYTES = 256 * 1024;
/** Of the 2,000 nodes a document may have. */
const NODE_BUDGET = 1800;
const MAX_IMAGES = 50;
const MAX_CLIPS = 10;
/** Input scanned past this many times the byte budget (dropped media only) is cut. */
const SCAN_FACTOR = 4;
const HTML_CUT_MARK = "<p>…</p>";
const MARKUP_CUT_MARK = "\n…";

/**
 * C0 controls other than tab and line breaks: meaningless in HTML, and six bytes each once the tree
 * is JSON (SPEC §6.3 counts the serialized tree), so 256 KiB of them would overrun its 960 KiB.
 */
const CONTROLS = /[\u0000-\u0008\u000B\u000C\u000E-\u001F]/g;
/**
 * One tag from `<` to `>`; a `>` inside a quoted attribute value does not end it. Every character
 * can belong to only one part of the pattern, so a failed match costs one pass, not a backtrack
 * per position.
 */
const TAG = /<[^>"']*(?:(?:"[^"]*"|'[^']*')[^>"']*)*>/y;
const TAG_NAME = /^<\/?([A-Za-z][A-Za-z0-9]*)/;
const VIDEO_END = /<\/video\s*>/gi;

export interface FitOptions {
  maxBytes?: number;
  maxImages?: number;
}

/** Whether `<` at `i` starts markup (HTML5: a letter, `/`, `!` or `?` follows); otherwise it is text. */
function startsMarkup(html: string, i: number): boolean {
  const c = html.charCodeAt(i + 1);
  return (c >= 65 && c <= 90) || (c >= 97 && c <= 122) || c === 47 || c === 33 || c === 63;
}

function nextMarkup(html: string, from: number): number {
  for (let i = html.indexOf("<", from); i >= 0; i = html.indexOf("<", i + 1)) if (startsMarkup(html, i)) return i;
  return html.length;
}

/**
 * HTML cut to one document. Images past the 50th and clips past the 10th are dropped and the text
 * around them kept; past the node or byte budget the HTML is cut at a tag boundary and ends with a
 * "…" paragraph. HTML within every limit comes back as it is.
 */
export function fitHtml(source: string, opts: FitOptions = {}): string {
  const html = source.replace(CONTROLS, "");
  const room = (opts.maxBytes ?? MAX_RICH_TEXT_BYTES) - utf8Length(HTML_CUT_MARK);
  const maxImages = opts.maxImages ?? MAX_IMAGES;
  const scanLimit = SCAN_FACTOR * room;
  const kept: string[] = [];
  let bytes = 0;
  let nodes = 0;
  let images = 0;
  let clips = 0;
  let dropped = html !== source;
  const done = (cut: boolean): string => (cut ? kept.join("") + HTML_CUT_MARK : dropped ? kept.join("") : source);
  /** Keeps one piece if it fits the budget. */
  const keep = (piece: string, cost: number): boolean => {
    const size = utf8Length(piece);
    if (nodes + cost > NODE_BUDGET || bytes + size > room) return false;
    kept.push(piece);
    bytes += size;
    nodes += cost;
    return true;
  };

  let pos = 0;
  while (pos < html.length) {
    if (pos > scanLimit) return done(true);
    const at = nextMarkup(html, pos);
    if (at > pos) {
      const run = html.slice(pos, at);
      if (!keep(run, /\S/.test(run) ? 1 : 0)) {
        // A text run longer than what is left is cut inside it.
        if (nodes < NODE_BUDGET) kept.push(truncateUtf8(run, room - bytes));
        return done(true);
      }
      pos = at;
      continue;
    }
    if (html.startsWith("<!--", pos)) {
      const end = html.indexOf("-->", pos + 2);
      if (end < 0 || !keep(html.slice(pos, end + 3), 0)) return done(true);
      pos = end + 3;
      continue;
    }
    TAG.lastIndex = pos;
    const tag = TAG.exec(html)?.[0];
    // An unterminated tag: to a parser the rest of the text is its attributes.
    if (tag === undefined) return done(true);
    const end = pos + tag.length;
    const closing = tag[1] === "/";
    const name = closing ? "" : (TAG_NAME.exec(tag)?.[1]?.toLowerCase() ?? "");
    if (name === "img" && images >= maxImages) {
      dropped = true;
      pos = end;
      continue;
    }
    if (name === "video" && clips >= MAX_CLIPS) {
      // The clip goes with its sources.
      dropped = true;
      VIDEO_END.lastIndex = end;
      if (!VIDEO_END.exec(html)) return done(true);
      pos = VIDEO_END.lastIndex;
      continue;
    }
    // A `<source>` belongs to its clip, a `<!doctype>` or `<?…>` is no node.
    if (!keep(tag, name && name !== "source" ? 1 : 0)) return done(true);
    if (name === "img") images++;
    if (name === "video") clips++;
    pos = end;
  }
  return done(false);
}

function occurrences(s: string, needle: string): number {
  let n = 0;
  for (let i = s.indexOf(needle); i >= 0; i = s.indexOf(needle, i + needle.length)) n++;
  return n;
}

/**
 * BBCode or Markdown, which hostd converts to HTML, cut at a line end within the budgets: every
 * line break becomes a `<br>` beside a text run (two nodes per line), every `[` may open a tag or a
 * link, and `[img]` and `![` are images. Text within every limit comes back as it is.
 */
export function fitMarkup(source: string, maxBytes = MAX_RICH_TEXT_BYTES): string {
  const text = source.replace(CONTROLS, "");
  const room = maxBytes - utf8Length(MARKUP_CUT_MARK);
  let nodes = 0;
  let images = 0;
  let bytes = 0;
  for (let pos = 0; pos < text.length; ) {
    const nl = text.indexOf("\n", pos);
    const end = nl < 0 ? text.length : nl + 1;
    const line = text.slice(pos, end);
    nodes += 2 + occurrences(line, "[");
    images += occurrences(line.toLowerCase(), "[img") + occurrences(line, "![");
    bytes += utf8Length(line);
    if (nodes > NODE_BUDGET || images > MAX_IMAGES) return text.slice(0, pos).trimEnd() + MARKUP_CUT_MARK;
    if (bytes > room) return truncateUtf8(text.slice(0, end), room).trimEnd() + MARKUP_CUT_MARK;
    pos = end;
  }
  return text === source ? source : text;
}
