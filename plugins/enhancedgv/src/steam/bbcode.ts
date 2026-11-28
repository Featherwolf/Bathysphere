// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/**
 * Steam news BBCode as HTML (port of `_bbcode_to_html`). The host has a BBCode converter, but not
 * for the forms Steam's event editor writes today ([img src="…"], quoted [url="…"], [*]…[/*],
 * {STEAM_CLAN_IMAGE} placeholders, "\[" escapes), and it would print Steam's other tags as text. The
 * output goes to a `richText` node, which hostd sanitises; this escapes all text anyway.
 */
import { escapeHtml, unescapeFully } from "../util/text.js";

const CLAN_IMAGE_BASE = "https://clan.akamai.steamstatic.com/images";

/** Tags Steam news uses that are not rendered: dropped. Other bracketed text ("[Xbox only]") stays. */
const KNOWN = "(?:p|b|i|u|s|strike|h[1-6]|list|olist|quote|code|url|img|hr|table|tr|td|th|spoiler|noparse|previewyoutube|expand|video|dynamiclink|carousel)";

/** An http(s) URL with entities decoded to a fixed point; anything else is "" (the host drops it). */
function linkTarget(u: string): string {
  const s = [...unescapeFully(u).trim()].filter((c) => c.codePointAt(0)! >= 0x20).join("");
  return /^https?:\/\//i.test(s) ? s : "";
}

/** A tag argument: the quoted value Steam's event editor writes (`"…"`, anything after it ignored), else the bare text. */
function bbArg(s: string): string {
  const quoted = /^\s*(["'])(.*?)\1/.exec(s);
  return (quoted ? quoted[2]! : s).trim();
}

const NUL = "\u0000";

export function bbcodeToHtml(text: string): string {
  if (!text) return "";
  let t = text.replaceAll(NUL, "").replaceAll("{STEAM_CLAN_IMAGE}", CLAN_IMAGE_BASE).replaceAll("{STEAM_CLAN_LOC_IMAGE}", CLAN_IMAGE_BASE);
  // Steam writes a literal "[" as "\[": set it aside before anything reads tags.
  t = t.replaceAll("\\[", `${NUL}LB${NUL}`);
  // Images and links become placeholder tokens before the escape pass, then real tags after it.
  t = t.replace(/\[img\s+src="?([^"\]]+)"?[^\]]*\](?:\s*\[\/img\])?/gi, (_m, u: string) => `${NUL}IMG${NUL}${u.trim()}${NUL}`);
  t = t.replace(/\[img\]([\s\S]*?)\[\/img\]/gi, (_m, u: string) => `${NUL}IMG${NUL}${u.trim()}${NUL}`);
  t = t.replace(/\[url=([^\]]+)\]([\s\S]*?)\[\/url\]/gi, (_m, u: string, label: string) => `${NUL}A${NUL}${bbArg(u)}${NUL}${label}${NUL}/A${NUL}`);
  t = t.replace(/\[url\]([\s\S]*?)\[\/url\]/gi, (_m, u: string) => `${NUL}A${NUL}${u.trim()}${NUL}${u.trim()}${NUL}/A${NUL}`);

  t = escapeHtml(t).replaceAll(`${NUL}LB${NUL}`, "&#91;");
  t = t.replaceAll(`${NUL}/A${NUL}`, "</a>");
  t = t.replace(/\u0000A\u0000([\s\S]*?)\u0000/g, (_m, u: string) => {
    const href = linkTarget(u);
    return href ? `<a href="${escapeHtml(href)}">` : "<a>";
  });
  t = t.replace(/\u0000IMG\u0000([\s\S]*?)\u0000/g, (_m, u: string) => {
    const src = linkTarget(u);
    return src ? `<img src="${escapeHtml(src)}" />` : "";
  });

  const pair = (tag: string, open: string, close: string): [RegExp, (m: string) => string] => [
    new RegExp(`\\[/?${tag}\\]`, "gi"),
    (m) => (m[1] === "/" ? close : open),
  ];
  const rules: Array<[RegExp, (m: string) => string]> = [
    [/\[p(?:\s[^\]]*)?\]/gi, () => "<p>"],
    [/\[\/p\]/gi, () => "</p>"],
    pair("b", "<b>", "</b>"),
    pair("i", "<i>", "</i>"),
    pair("u", "<u>", "</u>"),
    pair("strike", "<s>", "</s>"),
    [/\[h1\]/gi, () => "<h3>"],
    [/\[\/h1\]/gi, () => "</h3>"],
    [/\[h2\]/gi, () => "<h3>"],
    [/\[\/h2\]/gi, () => "</h3>"],
    [/\[h3\]/gi, () => "<h4>"],
    [/\[\/h3\]/gi, () => "</h4>"],
    pair("list", "<ul>", "</ul>"),
    pair("olist", "<ol>", "</ol>"),
    [/\[\*\]/gi, () => "<li>"],
    [/\[\/\*\]/gi, () => "</li>"],
    [/\[\/?quote(=[^\]]*)?\]/gi, (m) => (m[1] === "/" ? "</blockquote>" : "<blockquote>")],
    pair("code", "<code>", "</code>"),
  ];
  for (const [re, fn] of rules) t = t.replace(re, fn);

  t = t.replace(new RegExp(`\\[/?${KNOWN}\\b[^\\]]*\\]`, "gi"), "");
  // A newline right after a block tag is source layout, not a line break in the text.
  t = t.replace(/(<\/?(?:p|ul|ol|li|h3|h4|blockquote)>)[ \t]*\r?\n/g, "$1");
  return t.replaceAll("\r\n", "\n").replaceAll("\n", "<br>").trim();
}
