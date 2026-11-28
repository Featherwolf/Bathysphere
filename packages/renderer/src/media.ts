// SPDX-License-Identifier: MIT
/*
 * Media nodes: image, video and the host-owned mediaGallery (SPEC §6.2, §6.4, §6.6).
 *
 * The gallery's interaction model is EnhancedGV's MediaHero (src/components/MediaGallery.tsx,
 * Copyright (c) 2026, Featherwolf; BSD-3-Clause, see NOTICE): A plays/pauses a video item or opens
 * an image fullscreen, X mutes, Y toggles fullscreen, B leaves it, left/right on the hero browse in
 * place, the thumbnail strip is a horizontal focus row with the selected thumb centred, stills
 * dwell then advance, a playing video advances only when it ends, nothing advances in fullscreen
 * (a video that ended there advances on exit), a single item loops. Only the user's selections
 * are reported with `onIndexChange`.
 */
import { later } from "./timer.js";
import type { ActionSpec } from "./focus.js";
import { iconSvg } from "./icons.js";
import type * as N from "./nodes.js";
import type { DeliveredNode } from "./nodes.js";
import { fill } from "./text.js";
import { BaseView, css, h, stateOf, stopId, type Ctx } from "./view.js";
import { VideoPlayer } from "./video.js";

const SEEK_S = 10;

/** An image element (or its placeholder) for an image reference; lazy loads within one viewport. */
export function imageEl(ctx: Ctx, ref: string, alt: string, kind: "image" | "full" | "thumb" | "poster", cls: string, lazy: boolean, dispose: (d: () => void) => void): HTMLElement {
  const doc = ctx.doc;
  const placeholder = (): HTMLElement => h(doc, "div", { class: `bs-ph ${cls}`, role: alt ? "img" : "presentation", "aria-label": alt || undefined }, alt);
  const url = ctx.core.media(ref, kind);
  if (!url) return placeholder();
  const img = h(doc, "img", { class: cls, alt, decoding: "async", role: alt ? undefined : "presentation" });
  const fail = (): void => {
    const ph = placeholder();
    copySize(img, ph);
    img.parentNode?.replaceChild(ph, img);
  };
  img.addEventListener("error", fail);
  if (!lazy) ctx.core.setSrc(img, "src", url, fail);
  else {
    let done = false;
    const stop = ctx.core.observeVisibility(
      img,
      0,
      (v) => {
        if (v && !done) {
          done = true;
          ctx.core.setSrc(img, "src", url, fail);
          stop();
        }
      },
      "100% 0px",
    );
    dispose(stop);
  }
  return img;
}

function copySize(from: HTMLElement, to: HTMLElement): void {
  for (const p of ["width", "height", "aspect-ratio"]) {
    const v = from.style?.getPropertyValue(p);
    if (v) css(to, p, v);
  }
}

export class ImageView extends BaseView<N.ImageNode> {
  readonly el: HTMLElement;

  constructor(ctx: Ctx, node: N.ImageNode, path: string) {
    super(ctx, node, path);
    const size = node.size ? ` bs-size-${node.size}` : "";
    const img = imageEl(ctx, node.src, node.alt, "image", `bs-img${size}`, node.lazy !== false, (d) => this.disposers.push(d));
    if (node.fit) img.setAttribute("data-fit", node.fit);
    if (node.width) css(img, "width", `calc(${node.width} * var(--bs-lpx))`);
    if (node.height) css(img, "height", `calc(${node.height} * var(--bs-lpx))`);
    if (node.aspect) {
      const [a, b] = node.aspect.split(":");
      css(img, "aspect-ratio", `${a} / ${b}`);
      if (!node.height && node.size !== "thumb" && node.size !== "hero") css(img, "height", "auto");
    }
    if (node.zoomable) {
      this.el = h(this.doc, "div", { class: "bs-img-wrap", role: "button", "aria-label": node.alt || this.s.view }, img);
      this.stop(this.el, {
        id: this.id,
        type: "image",
        a: () => this.s.view,
        onA: () => ctx.core.openZoom(node.srcFull ?? node.src, node.alt, this.el),
      });
    } else this.el = img;
  }
}

function sameMedia(a: { sources?: N.VideoSource[]; dash?: string; poster?: string }, b: { sources?: N.VideoSource[]; dash?: string; poster?: string }): boolean {
  return JSON.stringify([a.sources, a.dash, a.poster]) === JSON.stringify([b.sources, b.dash, b.poster]);
}

export class VideoView extends BaseView<N.VideoNode> {
  readonly el: HTMLElement;
  private player: VideoPlayer;
  private bar: HTMLElement;
  private hint: HTMLElement;

  constructor(ctx: Ctx, node: N.VideoNode, path: string) {
    super(ctx, node, path);
    const doc = this.doc;
    this.el = h(doc, "div", { class: "bs-video", role: "group", "aria-roledescription": "video", "aria-label": node.title ?? "Video" });
    this.bar = h(doc, "div", { class: "bs-media-bar", "aria-hidden": "true" });
    this.hint = h(doc, "div", { class: "bs-fs-hint", "aria-hidden": "true", hidden: true });
    this.player = this.makePlayer(node);
    this.el.append(this.player.el, this.bar, this.hint);
    this.stop(this.el, {
      id: this.id,
      type: "video",
      label: () => this.node.title ?? "Video",
      a: () => this.aLabel(),
      onA: () => {
        this.player.togglePlay();
        this.paint();
      },
      x: () => this.xAction(),
      y: () => ({ label: this.fullscreen ? this.s.exitFullscreen : this.s.fullscreen, run: () => this.toggleFullscreen() }),
      onDir: (dir) => {
        if (!this.fullscreen) return false;
        if (dir === "left" || dir === "right") this.player.seek(dir === "left" ? -SEEK_S : SEEK_S);
        return true;
      },
    });
    this.disposers.push(() => {
      if (this.fullscreen) ctx.core.exitFullscreen(this.el);
      this.player.destroy();
    });
    this.paint();
  }

  private get fullscreen(): boolean {
    return this.ctx.core.isFullscreen(this.el);
  }

  private makePlayer(node: N.VideoNode): VideoPlayer {
    return new VideoPlayer(
      this.ctx.core,
      { sources: node.sources, dash: node.dash, poster: node.poster, loop: node.loop === true, autoplay: node.autoplay ?? "muted", title: node.title },
      { onChange: () => this.paint() },
    );
  }

  private aLabel(): string | null {
    if (!this.player.playable) return null;
    return this.player.isPlaying ? this.s.pause : this.s.play;
  }

  private xAction(): ActionSpec | null {
    if (!this.player.playable) return null;
    return {
      label: this.player.muted ? this.s.unmute : this.s.mute,
      run: () => {
        this.player.toggleMute();
        this.paint();
      },
    };
  }

  private toggleFullscreen(): void {
    if (this.fullscreen) this.ctx.core.exitFullscreen(this.el);
    else this.ctx.core.enterFullscreen(this.el, () => this.paint());
    this.paint();
  }

  private paint(): void {
    const doc = this.doc;
    const title = h(doc, "span", { class: "bs-media-title" }, this.node.title ?? "", this.player.failed && this.player.state === "failed" ? ` · ${this.s.previewUnavailable}` : "");
    this.bar.replaceChildren(title, ...this.player.statusIcons());
    const fs = this.fullscreen;
    this.hint.toggleAttribute("hidden", !fs);
    if (fs) {
      const glyph = (b: string, label: string): HTMLElement => h(doc, "span", null, h(doc, "span", { class: "bs-glyph" }, b), " ", label);
      const parts = [
        h(doc, "span", { class: "bs-fs-title" }, this.node.title ?? ""),
        this.player.playable ? glyph("◀ ▶", this.s.seek) : null,
        this.player.playable ? glyph("A", this.player.isPlaying ? this.s.pause : this.s.play) : null,
        this.player.playable ? glyph("X", this.player.muted ? this.s.unmute : this.s.mute) : null,
        glyph("B", this.s.exitFullscreen),
      ];
      this.hint.replaceChildren(...parts.filter((x): x is HTMLElement => x !== null));
    }
    this.el.setAttribute("data-state", this.player.state);
    this.ctx.core.refreshLegend();
  }

  override update(node: DeliveredNode, path: string): boolean {
    const n = node as N.VideoNode;
    if (stopId(n, path) !== this.id || !sameMedia(n, this.node) || (n.loop === true) !== (this.node.loop === true) || n.autoplay !== this.node.autoplay) return false;
    this.node = n;
    this.path = path;
    this.el.setAttribute("aria-label", n.title ?? "Video");
    this.paint();
    return true;
  }
}

export class GalleryView extends BaseView<N.MediaGalleryNode> {
  readonly el: HTMLElement;
  private hero: HTMLElement;
  private stage: HTMLElement;
  private bar: HTMLElement;
  private hint: HTMLElement;
  private strip: HTMLElement;
  private thumbStops: (() => void)[] = [];
  private thumbs: HTMLElement[] = [];
  private player: VideoPlayer | null = null;
  private index: { get(): number; set(v: number): void };
  private dwell: ReturnType<typeof setTimeout> | null = null;
  private visible = false;
  private endedInFullscreen = false;
  private shownKey: string | null = null;

  constructor(ctx: Ctx, node: N.MediaGalleryNode, path: string) {
    super(ctx, node, path);
    const doc = this.doc;
    const start = Math.min(Math.max(node.startIndex ?? 0, 0), node.items.length - 1);
    this.index = stateOf(ctx, `gallery:${this.id}`, () => start);
    if (this.index.get() >= node.items.length) this.index.set(start);
    this.el = h(doc, "div", { class: "bs-gallery", role: "region", "aria-roledescription": "carousel" });
    this.stage = h(doc, "div", { class: "bs-stage" });
    this.bar = h(doc, "div", { class: "bs-media-bar", "aria-hidden": "true" });
    this.hint = h(doc, "div", { class: "bs-fs-hint", "aria-hidden": "true", hidden: true });
    this.hero = h(doc, "div", { class: "bs-hero", role: "group", "aria-roledescription": "slide" }, this.stage, this.bar, this.hint);
    this.strip = h(doc, "div", { class: "bs-strip", "data-bs-flow": "row", role: "group" });
    this.el.append(this.hero, this.strip);
    this.stop(this.hero, {
      id: `${this.id}/hero`,
      type: "mediaGallery",
      label: () => this.current()?.title ?? fill(this.s.position, { i: this.index.get() + 1, n: this.node.items.length }),
      a: () => this.aLabel(),
      onA: () => this.activate(),
      x: () => this.xAction(),
      y: () => ({ label: this.fullscreen ? this.s.exitFullscreen : this.s.fullscreen, run: () => this.toggleFullscreen() }),
      onDir: (dir) => {
        const n = this.node.items.length;
        // Host-owned: the hero consumes left/right (browse), and up/down while fullscreen (§6.6).
        if (dir === "left" || dir === "right") {
          if (n > 1) this.select((this.index.get() + (dir === "right" ? 1 : -1) + n) % n, true);
          return true;
        }
        return this.fullscreen;
      },
    });
    const unobserve = ctx.core.observeVisibility(this.el, 0.5, (v) => {
      this.visible = v;
      this.schedule();
    });
    this.disposers.push(() => {
      unobserve();
      if (this.dwell) clearTimeout(this.dwell);
      if (this.fullscreen) ctx.core.exitFullscreen(this.hero);
      this.player?.destroy();
      for (const d of this.thumbStops.splice(0)) d();
    });
    this.drawThumbs();
    this.show();
  }

  private get fullscreen(): boolean {
    return this.ctx.core.isFullscreen(this.hero);
  }

  private current(): N.GalleryItem | undefined {
    return this.node.items[this.index.get()];
  }

  /** The current item is a still: an image, or a video that cannot play here (its poster). */
  private isStill(): boolean {
    const it = this.current();
    return !it || it.kind === "image" || !this.player || !this.player.playable;
  }

  private aLabel(): string {
    if (!this.isStill()) return this.player!.isPlaying ? this.s.pause : this.s.play;
    return this.fullscreen ? this.s.exitFullscreen : this.s.fullscreen;
  }

  private xAction(): ActionSpec | null {
    if (this.isStill() || !this.player) return null;
    const p = this.player;
    return {
      label: p.muted ? this.s.unmute : this.s.mute,
      run: () => {
        p.toggleMute();
        this.paint();
      },
    };
  }

  private activate(): void {
    if (!this.isStill() && this.player) {
      this.player.togglePlay();
      this.paint();
      return;
    }
    this.toggleFullscreen();
  }

  private toggleFullscreen(): void {
    if (this.fullscreen) this.ctx.core.exitFullscreen(this.hero);
    else
      this.ctx.core.enterFullscreen(this.hero, () => {
        if (this.endedInFullscreen) {
          this.endedInFullscreen = false;
          this.advance();
        }
        this.paint();
        this.schedule();
      });
    this.paint();
    this.schedule();
  }

  private advance(): void {
    const n = this.node.items.length;
    if (n > 1) this.select((this.index.get() + 1) % n, false);
  }

  /**
   * Select item `i`. `user` selections (left/right on the hero, A on a thumbnail) retry a failed
   * video once and are the only ones reported with `onIndexChange` (§6.2): the dwell and a video's
   * end advance the gallery without telling the plugin.
   */
  select(i: number, user: boolean): void {
    const n = this.node.items.length;
    if (i < 0 || i >= n) return;
    const changed = i !== this.index.get();
    this.index.set(i);
    this.show(user);
    if (changed && user) {
      this.ctx.fire(this.node.onIndexChange, i);
    }
  }

  /** Draw the current item in the hero. */
  private show(user = false): void {
    const it = this.current();
    const key = it ? `${it.key}|${JSON.stringify(it)}` : null;
    if (key !== this.shownKey) {
      this.shownKey = key;
      this.player?.destroy();
      this.player = null;
      this.stage.replaceChildren();
      if (it?.kind === "video") {
        const single = this.node.items.length === 1;
        this.player = new VideoPlayer(
          this.ctx.core,
          { sources: it.sources, dash: it.dash, poster: it.poster, loop: single, autoplay: "muted", title: it.title },
          {
            onChange: () => {
              this.paint();
              this.schedule();
            },
            onEnded: () => {
              if (this.node.items.length <= 1) return;
              if (this.fullscreen) this.endedInFullscreen = true;
              else this.advance();
            },
          },
        );
        this.stage.appendChild(this.player.el);
      } else if (it) {
        this.stage.appendChild(imageEl(this.ctx, it.full, it.title ?? "", "full", "bs-poster", false, (d) => this.disposers.push(d)));
      }
    } else if (user && this.player?.failed) {
      this.player.retry();
    }
    this.markThumbs();
    this.paint();
    this.schedule();
  }

  private drawThumbs(): void {
    for (const d of this.thumbStops.splice(0)) d();
    this.strip.replaceChildren();
    this.thumbs = this.node.items.map((it, i) => {
      const label = it.title ?? fill(this.s.position, { i: i + 1, n: this.node.items.length });
      const t = h(this.doc, "div", { class: "bs-thumb", role: "button", "aria-label": label });
      t.appendChild(imageEl(this.ctx, it.thumb, "", "thumb", "bs-thumb-img", true, (d) => this.thumbStops.push(d)));
      if (it.kind === "video") {
        const play = iconSvg(this.doc, "play");
        if (play) t.appendChild(play);
      }
      this.strip.appendChild(t);
      this.thumbStops.push(
        this.ctx.core.focus.register(t, {
          id: `${this.id}/thumb:${it.key}`,
          type: "thumb",
          scrollInline: true,
          a: () => this.s.select,
          onA: () => this.select(i, true),
        }),
      );
      return t;
    });
    this.strip.toggleAttribute("hidden", this.node.items.length < 2);
  }

  private markThumbs(): void {
    const idx = this.index.get();
    this.thumbs.forEach((t, i) => t.setAttribute("aria-current", String(i === idx)));
    // Keep the selected thumbnail centred, scrolling only the strip, unless the user is browsing it.
    const t = this.thumbs[idx];
    const strip = this.strip as HTMLElement;
    if (!t || this.ctx.core.headless || strip.contains(this.ctx.core.focus.focused)) return;
    if (typeof strip.scrollTo === "function") strip.scrollTo({ left: t.offsetLeft - (strip.clientWidth - t.offsetWidth) / 2, behavior: "instant" as ScrollBehavior });
  }

  /** Stills advance after dwellMs while visible and not fullscreen; a playing video only on `ended`. */
  private schedule(): void {
    if (this.dwell) clearTimeout(this.dwell);
    this.dwell = null;
    if (this.node.items.length < 2 || !this.visible || this.fullscreen) return;
    if (!this.isStill()) return;
    this.dwell = later(() => {
      this.dwell = null;
      this.advance();
    }, this.node.dwellMs ?? 5000);
  }

  private paint(): void {
    const doc = this.doc;
    const it = this.current();
    const n = this.node.items.length;
    const pos = fill(this.s.position, { i: this.index.get() + 1, n });
    const failed = it?.kind === "video" && this.player?.state === "failed";
    this.bar.replaceChildren(
      h(doc, "span", { class: "bs-media-title" }, it?.title ?? "", failed ? ` · ${this.s.previewUnavailable}` : ""),
      ...(this.player && !this.isStill() ? this.player.statusIcons() : []),
      h(doc, "span", { class: "bs-media-pos" }, pos),
    );
    const fs = this.fullscreen;
    this.hint.toggleAttribute("hidden", !fs);
    if (fs) {
      const glyph = (b: string, label: string): HTMLElement => h(doc, "span", null, h(doc, "span", { class: "bs-glyph" }, b), " ", label);
      const parts = [
        h(doc, "span", { class: "bs-fs-title" }, it?.title ?? "", h(doc, "span", { class: "bs-fs-pos" }, pos)),
        n > 1 ? glyph("◀ ▶", this.s.browse) : null,
        !this.isStill() ? glyph("A", this.player!.isPlaying ? this.s.pause : this.s.play) : null,
        !this.isStill() ? glyph("X", this.player!.muted ? this.s.unmute : this.s.mute) : null,
        glyph("B", this.s.exitFullscreen),
      ];
      this.hint.replaceChildren(...parts.filter((x): x is HTMLElement => x !== null));
    }
    this.hero.setAttribute("aria-label", `${it?.title ?? ""} ${pos}`.trim());
    this.ctx.core.refreshLegend();
  }

  override update(node: DeliveredNode, path: string): boolean {
    const n = node as N.MediaGalleryNode;
    if (stopId(n, path) !== this.id) return false;
    const curKey = this.current()?.key;
    const sameItems = JSON.stringify(n.items) === JSON.stringify(this.node.items);
    this.node = n;
    this.path = path;
    if (!sameItems) {
      // Keep the current item by key; else clamp.
      const i = n.items.findIndex((x) => x.key === curKey);
      this.index.set(i >= 0 ? i : Math.min(this.index.get(), n.items.length - 1));
      this.drawThumbs();
      this.show();
    } else {
      this.paint();
      this.schedule();
    }
    return true;
  }
}
