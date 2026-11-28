// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/** Synthetic perfectly-nintendo.com pages (the markup of its WordPress theme as of 2026-11). */

/** A search-results page listing `[href, title]` entries. */
export const results = (...items: Array<[string, string]>): string => items.map(([h, t]) => `<h2 class="cm-entry-title"> <a href="${h}" title="${t}">`).join("");

/** One release block: heading, metadata list, changes, trailer list. */
export function release(name: string, changes: string, subs: string[] = []): string {
  const hotfixes = subs.map((v) => `<h4>Ver. ${v}</h4><ul><li>fix ${v}</li></ul>`).join("");
  return (
    `<h3><span style="color:red">Game &#8211; ${name}</span></h3>` +
    `<ul><li><strong>Release date</strong>: Jan 1st 2026</li><li>File size: 1GB</li><li><strong>Patch notes</strong>:</li></ul><hr />${hotfixes}<ul><li>${changes}</li></ul><hr />` +
    `<ul><li><strong>Additional notes</strong>: none.</li><li><strong>Source</strong>: <a href="https://src.example">Src</a></li></ul>`
  );
}

/** An article with four releases, a hotfix release with sub-versions and a one-line patch note. */
export const ARTICLE =
  '<h1 class="cm-entry-title">Game: all the updates (latest: Ver. 5.0)</h1><time class="entry-date" datetime="2026-11-20T10:00:00+00:00">x</time>' +
  '<div class="cm-entry-summary"><p>In this post, you will find all there is to know.</p>' +
  '<p><a href="https://www.perfectly-nintendo.com/nintendo-updates/">Click here</a></p>' +
  release("Ver. 5.0 Hotfixes", "hotfix notes", ["5.01", "5.02"]) +
  release("Ver. 5.0", "big update") +
  "<h3>Game &#8211; Ver. 4.1</h3><ul><li>Release date: x</li><li>Patch notes: Minor bug fixes</li></ul><ul><li>Additional notes: none</li></ul>" +
  release("Ver. 4.0", "old update") +
  "<div class=\"inner\"><p>nested</p></div></div><div class=\"footer\">Footer text</div>";
