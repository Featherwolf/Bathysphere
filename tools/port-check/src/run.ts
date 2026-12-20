// SPDX-License-Identifier: GPL-2.0-or-later
// The built fork in fake-host: each Quick Access tab, route and game-page section drawn once as element trees (SPEC
// §6.8), what fails or throws ENOTSUP while it draws, the trees and stylesheets checked as hostd checks them (§6.8 rule
// 3, §6.9), and what shim-l3 draws as a `div` or leaves as written with the shipped anchor packs (§6.8 rules 8, 9; §7.3).
import { FakeHost } from "@bathysphere/fake-host";
import { protoCheckCss, protoCheckElements } from "@bathysphere/plugin-cli";
import COMPONENTS from "../../../crates/bathys-proto/element-components.json";
import vite from "../../../packages/shim-l3/anchors/vite.json";
import webpack from "../../../packages/shim-l3/anchors/webpack.json";
import { CLASS_MAPS, lookupOf, MODALS, STEAM_COMPONENTS } from "../../../packages/shim-l3/src/elements";
import type { Finding } from "./scan";

type Node = { text?: string; tag?: string; slot?: string; props?: Record<string, unknown>; children?: Node[] };
/** The game of game-page sections and route `:params`. */
const APPID = 570;
/** What each shipped anchor pack's `elements` point looks up, by the bundler of the Steam builds it is for. */
const PACKS: [string, Set<string>][] = [webpack, vite].map((p) => [p.appliesTo.bundler, new Set(p.points.elements.lookups)]);
const STEAM = new Set<string>(STEAM_COMPONENTS);
const missingOn = (lookup: string): string => PACKS.filter(([, l]) => !l.has(lookup)).map(([n]) => n).join(" and ");
/** A plugin's CSS, its `ui.styles` set and its trees' `style` elements together: bytes and rules (§6.9 rule 4). */
const MAX_CSS = { bytes: 512 * 1024, rules: 10_000 };

/** Why shim-l3 draws component `name` as a `div` with its children, outside a modal, if it does. */
function divWhy(name: string): string | undefined {
  if (!(name in COMPONENTS)) return "drawn as a div: not a component Bathysphere draws";
  if (MODALS.has(name)) return "drawn as a div: a modal component outside a modal";
  if (/^Menu/.test(name)) return "drawn as a div: a menu component outside a context menu";
  const on = STEAM.has(name) ? missingOn(lookupOf(name)) : "";
  return on ? `drawn as a div on Steam's ${on} builds (Steam's is not found there)` : undefined;
}

const nodes = (n: Node): Node[] => [n, ...(n.children ?? []).flatMap(nodes)];

/** Run the fork built in `dist`. */
export async function run(dist: string, manifest: Record<string, any>) {
  const failed: Finding[] = [];
  const dropped: Finding[] = [];
  let host: FakeHost;
  try {
    host = await FakeHost.start({ pluginDir: dist, mode: "vm", strict: false, fixtures: { steam: { apps: [{ appid: APPID, name: "A game", installed: true }] } } });
  } catch (e) {
    // its module or definePlugin callback threw: nothing draws
    return { failed: [{ what: "activate", why: (e as Error).message }], unsupported: [], fallbacks: [], dropped, painted: [], sheets: [], backend: false };
  }
  const drawn: { name: string; raw: Node; width: number }[] = [];
  try {
    const kinds = [
      ["quickAccessTab", "quickAccessTabs", () => undefined, 460],
      ["route", "routes", (c: { path: string }) => ({ params: Object.fromEntries((c.path.match(/:\w+/g) ?? []).map((s) => [s.slice(1), `${APPID}`])) }), 1280],
      ["gamePageSection", "gamePageSections", () => ({ appid: APPID, name: "A game", isShortcut: false, installed: true }), 1280],
    ] as const;
    for (const [surface, list, ctxOf, width] of kinds) {
      for (const c of manifest.contributes?.[list] ?? []) {
        const name = `${surface} ${c.id}`;
        try {
          await host.render(surface, c.id, ctxOf(c), "elements");
          await host.settle();
          await new Promise((done) => setTimeout(done, 200));
          await host.settle();
        } catch (e) {
          failed.push({ what: name, why: (e as Error).message });
        }
        const raw = host.tree(surface, c.id, surface === "gamePageSection" ? APPID : undefined) as (Node & { type?: string }) | undefined;
        if (raw?.type === "elements") drawn.push({ name, raw, width });
      }
    }
  } finally {
    await host.stop();
  }
  const thrown = new Set(host.logs.flatMap((l) => /(\S+) is not available in Bathysphere yet/.exec(l.msg)?.[1] ?? []));
  const unsupported: Finding[] = [...thrown].map((what) => ({ what, why: "throws ENOTSUP (while it drew)" }));

  const fallbacks: Finding[] = [];
  const painted: { name: string; tree: unknown; width: number }[] = [];
  const tokens = new Set<string>();
  const css = { bytes: 0, rules: 0 };
  // `ui.styles` is checked whole: one sheet over §6.9's limits refuses the set (more than 64, or one over 256 KiB, before
  // its checks)
  const sheets: string[] = [];
  const checked = host.state.styles.map((text) => protoCheckCss(manifest.id, text));
  const over = checked.findIndex((r) => !r.ok);
  const refused = host.calls.find((c) => c.method === "ui.styles" && c.error?.code === "EQUOTA");
  if (refused) dropped.push({ what: "ui.styles", why: `refused (EQUOTA): ${refused.error!.message}, so none applies` });
  if (over >= 0) dropped.push({ what: "ui.styles", why: `refused (EQUOTA): stylesheet ${over + 1} is over a plugin's CSS limits once checked, so none applies` });
  else {
    checked.forEach((r, i) => {
      if (!r.ok) return;
      sheets.push(r.text);
      css.bytes += Buffer.byteLength(r.text);
      css.rules += r.rules;
      for (const [kind, at] of r.dropped) dropped.push({ what: `stylesheet ${i + 1}`, why: `${kind} dropped`, at });
    });
  }
  for (const t of host.state.styles) for (const m of t.matchAll(/\bbs-([A-Za-z]+)-\w+/g)) tokens.add(m[1]!);
  for (const { name, raw, width } of drawn) {
    const seen = new Set<string>();
    for (const n of nodes(raw)) {
      const why = n.tag && /^[A-Z]/.test(n.tag) && !seen.has(n.tag) ? divWhy(n.tag) : undefined;
      if (why) fallbacks.push({ what: n.tag!, why, at: name });
      if (n.tag) seen.add(n.tag);
      const classes = Object.entries(n.props ?? {}).flatMap(([k, v]) => (k === "class" || /className$/i.test(k) ? [v] : []));
      for (const v of [...classes, n.tag === "style" ? n.children?.map((c) => c.text).join("") : undefined]) {
        if (typeof v === "string") for (const m of v.matchAll(/\bbs-([A-Za-z]+)-\w+/g)) tokens.add(m[1]!);
      }
    }
    const r = protoCheckElements(manifest.id, raw);
    if (!r.ok) {
      dropped.push({ what: name, why: `draws the error card: ${r.message}`, at: r.pointer || "/" });
      continue;
    }
    for (const [kind, at] of r.dropped) dropped.push({ what: name, why: `${kind} dropped`, at });
    css.bytes += r.css[0];
    css.rules += r.css[1];
    painted.push({ name, tree: r.tree, width });
  }
  if (css.bytes > MAX_CSS.bytes || css.rules > MAX_CSS.rules) {
    dropped.push({ what: "plugin CSS", why: `${css.bytes} bytes and ${css.rules} rules with its trees' style elements, over 512 KiB or 10,000: ui.styles fails or a tree draws the error card` });
  }
  for (const map of CLASS_MAPS) {
    const on = tokens.has(map) ? missingOn(`classes.${map}`) : "";
    if (on) fallbacks.push({ what: map, why: `class tokens stay as written on Steam's ${on} builds (its map is not found there)` });
  }
  const backend = host.calls.some((c) => c.method === "backend.call");
  return { failed, unsupported, fallbacks, dropped, painted, sheets, backend };
}
