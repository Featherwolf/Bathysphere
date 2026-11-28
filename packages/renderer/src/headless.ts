// SPDX-License-Identifier: MIT
/**
 * The headless renderer: the same views, focus engine and dialogs as {@link createRenderer}, drawn
 * into a small in-memory DOM (no browser, no layout, no media playback). Spatial navigation uses a
 * synthetic box layout (rows side by side, everything else stacked), so up/down follow reading
 * order and left/right stay within a row. For tests and host emulators:
 *
 * ```ts
 * const r = createHeadlessRenderer({ pluginName: "Notes" });
 * r.render(tree);
 * r.test.press("down");
 * r.test.press("a");
 * assert.deepEqual(r.events.at(-1), { kind: "ui.event", handler: "h:3" });
 * ```
 */
import { Core } from "./core.js";
import { HDocument, type HElement } from "./headless/dom.js";
import type { Renderer, RendererEvent, RendererOptions } from "./types.js";

export type * from "./types.js";
export type * from "./nodes.js";
export { checkDeliveredTree } from "./gate.js";

export interface HeadlessRenderer extends Renderer {
  /** Every event the renderer emitted, in order. */
  readonly events: RendererEvent[];
  /** Times `onClose` was called (B with nothing left to close). */
  readonly closes: number;
  /** The in-memory document. */
  readonly document: HDocument;
  /** The renderer's root element. */
  readonly root: HElement;
  /** A readable dump of the DOM (for failure messages). */
  dump(): string;
}

export type HeadlessOptions = Omit<RendererOptions, "onEvent" | "input" | "styles"> & {
  onEvent?: RendererOptions["onEvent"];
  /** Width of the synthetic layout (default 1280). */
  width?: number;
};

export function createHeadlessRenderer(options: HeadlessOptions = {}): HeadlessRenderer {
  const doc = new HDocument();
  if (options.width) doc.width = options.width;
  const events: RendererEvent[] = [];
  let closes = 0;
  const container = doc.createElement("div");
  doc.body.appendChild(container);
  const core = new Core(
    container as unknown as Element,
    {
      ...options,
      styles: "none",
      onEvent: (e) => {
        events.push(e);
        options.onEvent?.(e);
      },
      onClose: () => {
        closes++;
        options.onClose?.();
      },
    },
    { headless: true, rectOf: (el) => (el as unknown as HElement).getBoundingClientRect() },
  );
  const handle = core.handle();
  return {
    ...handle,
    events,
    get closes() {
      return closes;
    },
    document: doc,
    root: core.root as unknown as HElement,
    dump: () => doc.serialize(core.root as unknown as HElement),
  };
}
