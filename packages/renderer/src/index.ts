// SPDX-License-Identifier: MIT
/**
 * @bathysphere/renderer: the web renderer for Bathysphere's delivered UI trees (SPEC §6) with a
 * gamepad and keyboard focus engine (§6.6). Used by the web UI (apps/web).
 *
 * ```ts
 * const r = createRenderer(document.getElementById("app")!, {
 *   onEvent: (e) => ws.send(...),        // ui.event, ui.setting, link.open, dialog.answer, …
 *   onClose: () => showPluginList(),
 *   media: (ref) => `/media/${pluginId}?u=${encodeURIComponent(ref)}`,
 *   canPlayVideo: (url) => steamMediaHosts.has(new URL(url).host),
 *   theme: "auto",
 * });
 * r.render(tree);      // surface.open result
 * r.update(nextTree);  // surface.tree push
 * ```
 */
import { Core } from "./core.js";
import type { Renderer, RendererOptions } from "./types.js";

export type * from "./types.js";
export type * from "./nodes.js";
export { NODE_TYPES } from "./nodes.js";
export { adoptStyles, DEFAULT_STRINGS, RENDERER_CSS } from "./core.js";
export { checkDeliveredTree, checkDoc, DELIVERED_LIMITS } from "./gate.js";
export type { GateError } from "./gate.js";
export { ICON_PATHS } from "./icons.js";
export { groupBlocks, linksOf } from "./richtext.js";
export { codeBanners, adminReason, runsCode } from "./shell.js";
export { REPEAT_DELAY_MS, REPEAT_INTERVAL_MS } from "./input.js";

/** Draw delivered trees into `container` (the renderer appends its root to it). */
export function createRenderer(container: Element, options: RendererOptions): Renderer {
  return new Core(container, options).handle();
}
export { playDashInto, type DashHandle } from "./dash.js";
