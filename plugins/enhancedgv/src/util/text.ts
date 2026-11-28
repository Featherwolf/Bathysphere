// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/**
 * String helpers shared by the fetchers and the UI. Limits are in UTF-8 bytes or in Unicode scalar
 * values, the units SPEC §6.3 counts in; JavaScript's `length` (UTF-16 units) is used for neither.
 */

const encoder = new TextEncoder();

export function utf8Length(s: string): number {
  return encoder.encode(s).length;
}

/** `s` cut to at most `maxBytes` UTF-8 bytes, never inside a code point. */
export function truncateUtf8(s: string, maxBytes: number): string {
  if (s.length <= maxBytes / 3 || utf8Length(s) <= maxBytes) return s;
  let bytes = 0;
  let out = "";
  for (const ch of s) {
    const cp = ch.codePointAt(0)!;
    const n = cp < 0x80 ? 1 : cp < 0x800 ? 2 : cp < 0x10000 ? 3 : 4;
    if (bytes + n > maxBytes) break;
    bytes += n;
    out += ch;
  }
  return out;
}

/** Unicode scalar values in `s`. */
export function charLength(s: string): number {
  return [...s].length;
}

/** `s` cut to at most `max` scalar values, with an ellipsis when something was cut. */
export function truncateChars(s: string, max: number): string {
  const chars = [...s];
  return chars.length <= max ? s : chars.slice(0, Math.max(0, max - 1)).join("") + "…";
}

const ESCAPES: Record<string, string> = { "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#x27;" };

/** Python's `html.escape(s, quote=True)`. */
export function escapeHtml(s: string): string {
  return s.replace(/[&<>"']/g, (c) => ESCAPES[c]!);
}

/** `html.escape(s, quote=False)`. */
export function escapeText(s: string): string {
  return s.replace(/[&<>]/g, (c) => ESCAPES[c]!);
}

/**
 * Named entities Steam and perfectly-nintendo.com use in plain-text fields. Python's
 * `html.unescape` knows all of HTML5's; anything not listed here stays as written.
 */
const NAMED: Record<string, string> = {
  amp: "&", lt: "<", gt: ">", quot: '"', apos: "'", nbsp: " ", ndash: "–", mdash: "—",
  hellip: "…", lsquo: "‘", rsquo: "’", ldquo: "“", rdquo: "”", laquo: "«", raquo: "»",
  trade: "™", reg: "®", copy: "©", deg: "°", middot: "·", bull: "•", times: "×", eacute: "é",
  egrave: "è", ecirc: "ê", aacute: "á", agrave: "à", acirc: "â", atilde: "ã", auml: "ä",
  ccedil: "ç", iacute: "í", oacute: "ó", ocirc: "ô", otilde: "õ", ouml: "ö", uacute: "ú",
  uuml: "ü", ntilde: "ñ", szlig: "ß", Eacute: "É", Aacute: "Á", Ccedil: "Ç", Oacute: "Ó",
};

/** Decodes character references once (`&amp;#106;` becomes `&#106;`, as Python does). */
export function unescapeHtml(s: string): string {
  if (!s.includes("&")) return s;
  return s.replace(/&(#[0-9]{1,7}|#[xX][0-9a-fA-F]{1,6}|[A-Za-z][A-Za-z0-9]{1,31});?/g, (whole, body: string) => {
    if (body[0] === "#") {
      const cp = body[1] === "x" || body[1] === "X" ? parseInt(body.slice(2), 16) : parseInt(body.slice(1), 10);
      if (!Number.isFinite(cp) || cp === 0 || cp > 0x10ffff || (cp >= 0xd800 && cp <= 0xdfff)) return "�";
      return String.fromCodePoint(cp);
    }
    return NAMED[body] ?? whole;
  });
}

/** Decodes character references until nothing changes (at most 8 rounds), like `_safe_url`. */
export function unescapeFully(s: string): string {
  let cur = s;
  for (let i = 0; i < 8; i++) {
    const next = unescapeHtml(cur);
    if (next === cur) break;
    cur = next;
  }
  return cur;
}

/**
 * Tags removed, as `re.sub(r"<[^>]+>", "", s)` but with no `<` inside a tag: a run of `<` with no
 * `>` after it is then left as text in one pass, instead of rescanned to the end from each `<`.
 */
export function stripTags(html: string): string {
  return html.replace(/<[^<>]+>/g, "");
}

/**
 * A title for comparing two titles: ™ ® © dropped first (NFKD would turn ™ into "TM"), then accents
 * folded ("Pokémon" is "pokemon"), lowercase, anything but a-z0-9 as single spaces.
 */
export function normTitle(s: unknown): string {
  const t = String(s ?? "").replace(/[™®©]/g, "").normalize("NFKD").replace(/\p{M}/gu, "").toLowerCase();
  return t.replace(/[^a-z0-9]+/g, " ").trim();
}

/** perfectly-nintendo.com's way of writing a title: an accent-free lowercase slug. */
export function nintendoSlug(s: unknown): string {
  const t = String(s ?? "").normalize("NFKD").replace(/\p{M}/gu, "").replace(/[™®©]/g, "");
  return t.replace(/[^A-Za-z0-9]+/g, "-").replace(/^-+|-+$/g, "").toLowerCase();
}

/** The first standalone four-digit run ("Nov 27, 2016" gives "2016"), else "". */
export function yearFrom(s: unknown): string {
  return /\b(\d{4})\b/.exec(String(s ?? ""))?.[1] ?? "";
}

/**
 * A short blurb that never ends mid-word or mid-sentence (port of `_summarize`): whole when under
 * `limit` chars; else the last sentence end at or before the limit (looking `overshoot` past it so a
 * sentence finishing just beyond is kept), ignoring endings before 45% of the limit; else the last
 * word boundary and an ellipsis.
 */
export function summarize(text: unknown, limit = 320, overshoot = 80): string {
  const t = String(text ?? "").replace(/\s+/g, " ").trim();
  const chars = [...t];
  if (chars.length <= limit) return t;
  const window = chars.slice(0, limit + overshoot).join("");
  const ends: number[] = [];
  for (const m of window.matchAll(/[.!?]["')\]]?(?=\s|$)/g)) {
    const end = charLength(window.slice(0, m.index + m[0].length));
    if (end >= limit * 0.45) ends.push(end);
  }
  if (ends.length) {
    const within = ends.filter((e) => e <= limit);
    const cut = within.length ? Math.max(...within) : Math.min(...ends);
    return chars.slice(0, cut).join("").trim();
  }
  const head = chars.slice(0, limit).join("");
  const space = head.lastIndexOf(" ");
  const cut = (space >= 0 ? head.slice(0, space) : head).replace(/[ ,;:\-—]+$/, "");
  return cut ? cut + "…" : head;
}

/** Review text for a card: BBCode tags dropped, whitespace runs collapsed, at most `max` chars. */
export function bbcodePreview(text: string, max = 1000): string {
  const plain = text.replace(/\[\/?[A-Za-z0-9*]+(?:=[^\]]*)?\]/g, "").replace(/\s+/g, " ").trim();
  return truncateChars(plain, max);
}

/**
 * Text that goes next to a formatted `date`/`number` must hold `{}` exactly once (SPEC §6.2), so a
 * `{}` that came from the network is written `{ }`.
 */
export function safePlaceholder(s: string): string {
  return s.replaceAll("{}", "{ }");
}

/** "DefaultControllerConfigFullyFunctional" as "Default Controller Config Fully Functional". */
export function splitWords(token: string): string {
  return token.replace(/(?<!^)(?=[A-Z])/g, " ");
}
