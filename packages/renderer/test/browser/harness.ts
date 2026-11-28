// SPDX-License-Identifier: MIT
/**
 * Loaded by the test page (CSP script-src 'self'): imports the built renderer from /dist/index.js
 * and exposes `window.__bs` for Playwright to drive. Events are recorded with timestamps.
 */
import type { Renderer, RendererEvent, RendererOptions } from "../../src/types.js";

interface Recorded {
  t: number;
  e: RendererEvent;
}

interface Bs {
  ready: boolean;
  events: Recorded[];
  closes: number;
  r: Renderer | null;
  cspViolations: string[];
  /** `noVideo`: this renderer may play no video host (every video is its poster). */
  mount(tree: unknown, opts?: Partial<RendererOptions> & { noVideo?: boolean }): void;
}

declare global {
  interface Window {
    __bs: Bs;
  }
}

const VIDEO_ORIGIN = "https://video.example.test";

const bs: Bs = {
  ready: false,
  events: [],
  closes: 0,
  r: null,
  cspViolations: [],
  mount() {
    throw new Error("not ready");
  },
};
window.__bs = bs;
document.addEventListener("securitypolicyviolation", (e) => bs.cspViolations.push(`${e.violatedDirective} ${e.blockedURI}`));

const path = "/dist/" + "index.js";
import(path).then((mod: { createRenderer: (el: Element, o: RendererOptions) => Renderer }) => {
  bs.mount = (tree, opts = {}) => {
    bs.r?.destroy();
    bs.events.length = 0;
    bs.closes = 0;
    const app = document.getElementById("app")!;
    bs.r = mod.createRenderer(app, {
      pluginName: "Test plugin",
      media: (ref) => `/media/test?u=${encodeURIComponent(ref)}`,
      canPlayVideo: (url) => !opts.noVideo && url.startsWith(`${VIDEO_ORIGIN}/`),
      onEvent: (e) => bs.events.push({ t: performance.now(), e }),
      onClose: () => {
        bs.closes++;
      },
      ...opts,
    });
    bs.r.render(tree);
  };
  bs.ready = true;
});
