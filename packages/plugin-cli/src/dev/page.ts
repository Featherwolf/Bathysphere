// SPDX-License-Identifier: MIT
/**
 * The `bathys-plugin dev` page: the plugin drawn by `@bathysphere/renderer` in a 1280x800 frame
 * (scaled down to fit, never up), with the plugin's surfaces, commands, settings and events on the
 * left and its log and toasts on the right. The browser code is `client.js` and `page.css` next
 * to this file.
 */
import { readFileSync } from "node:fs";

let client: string | undefined;
let css: string | undefined;

function asset(name: string): string {
  return readFileSync(new URL(`./${name}`, import.meta.url), "utf8");
}

const esc = (s: string) => s.replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);

export function devPage(opts: { renderer: boolean; title?: string }): string {
  client ??= asset("client.js");
  css ??= asset("page.css");
  const config = JSON.stringify({ renderer: opts.renderer, width: 1280, height: 800 }).replace(/</g, "\\u003c");
  return `<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<title>${esc(opts.title ?? "Bathysphere plugin preview")}</title>
<style>${css}</style>
${opts.renderer ? '<link rel="stylesheet" href="/renderer/renderer.css">' : ""}
</head><body>
<aside id="side">
  <h1 id="title">Plugin</h1>
  <div id="meta" class="muted"></div>
  <div id="build" class="build"></div>
  <button id="rebuild" type="button">Rebuild</button>
  <h2>Surfaces</h2><div id="contribs"></div>
  <h2>Commands</h2><div id="commands"></div>
  <h2>Settings</h2><div id="settings"></div>
  <h2>Events</h2><div id="events"></div>
  <h2>Keys</h2>
  <div class="muted keys">Arrows: move · Enter: A · Escape: B · X, Y · Q/E: LB/RB. A gamepad works too (standard mapping). Click the frame to give it the keyboard.</div>
</aside>
<main id="main">
  <div id="tabs"></div>
  <div id="viewport"><div id="frame-wrap"><div id="frame" tabindex="0" aria-label="Plugin preview, 1280 by 800">
    <div id="stage"></div>
    <div id="overlay" hidden></div>
    <div id="flash" hidden>reloaded</div>
  </div></div></div>
  <div id="frame-info" class="muted"></div>
</main>
<section id="right"><h2>Toasts</h2><div id="toasts"></div><h2>Log</h2><div id="logs"></div></section>
<script type="module">
window.__BATHYS_DEV__ = ${config};
${client}
</script>
</body></html>`;
}
