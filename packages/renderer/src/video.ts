// SPDX-License-Identifier: MIT
/*
 * Host-owned video (SPEC §6.4, §6.6). The ladder, the stall backstops, the visibility-gated muted
 * autoplay and the in-page fullscreen follow EnhancedGV's MediaHero (src/components/MediaGallery.tsx,
 * Copyright (c) 2026, Featherwolf; BSD-3-Clause, see NOTICE):
 * - sources in order (the first this renderer may and can play), then `dash` through the MSE player
 *   (dash.ts), then the poster. One `src` at a time, never <source> children: resource selection
 *   with children raced play() in CEF.
 * - A source that shows no frame within 12 s is skipped; 40 s without reaching playback ends at the
 *   poster. A user's explicit selection retries a failed video once.
 * - Muted autoplay only while at least 50% of the video is visible and the surface is shown; it
 *   pauses below that. Audio only after the user unmutes (X). No native controls.
 * - At most one playing video per surface: starting one pauses the other.
 */
import { later } from "./timer.js";
import { playDashInto, type DashHandle } from "./dash.js";
import { iconSvg } from "./icons.js";
import type { VideoSource } from "./nodes.js";
import type { CoreApi } from "./view.js";
import { h } from "./view.js";

export const NO_FRAME_MS = 12_000;
export const NO_PLAYBACK_MS = 40_000;

/** One playing video per surface. */
export class VideoCoordinator {
  private current: VideoPlayer | null = null;
  readonly players = new Set<VideoPlayer>();

  claim(p: VideoPlayer): void {
    if (this.current && this.current !== p) this.current.pause("other");
    this.current = p;
  }

  release(p: VideoPlayer): void {
    if (this.current === p) this.current = null;
  }

  /** Another video is playing. */
  busy(p: VideoPlayer): boolean {
    return this.current !== null && this.current !== p;
  }

  playing(): VideoPlayer | null {
    return this.current;
  }

  /** The surface was hidden or shown. */
  surfaceVisible(visible: boolean): void {
    for (const p of this.players) p.refresh(visible);
  }
}

export interface VideoSpec {
  sources: VideoSource[];
  dash?: string | undefined;
  poster: string;
  loop: boolean;
  autoplay: "muted" | "off";
  title?: string | undefined;
}

type Step = { kind: "src"; url: string } | { kind: "dash"; url: string };

export type PlayerState = "poster" | "loading" | "playing" | "paused" | "failed";

export class VideoPlayer {
  readonly el: HTMLElement;
  state: PlayerState = "poster";
  muted = true;
  /** The ladder is exhausted (or nothing can play here): the poster stands in. */
  failed = false;
  private video: HTMLVideoElement | null = null;
  private poster: Element;
  private steps: Step[];
  private stepIndex = 0;
  private timers: ReturnType<typeof setTimeout>[] = [];
  private dash: DashHandle | null = null;
  private visible = false;
  private surfaceShown = true;
  private userPaused = false;
  private userStarted = false;
  private retried = false;
  private unobserve: () => void;
  private destroyed = false;

  constructor(
    private core: CoreApi,
    private spec: VideoSpec,
    private hooks: { onEnded?: () => void; onChange?: () => void } = {},
  ) {
    const doc = core.doc;
    this.el = h(doc, "div", { class: "bs-player" });
    this.poster = this.posterEl();
    this.el.appendChild(this.poster);
    this.steps = this.ladder();
    if (this.steps.length === 0) this.failed = true;
    core.videos.players.add(this);
    this.unobserve = core.observeVisibility(this.el, 0.5, (v) => {
      this.visible = v;
      this.refresh(this.surfaceShown);
    });
  }

  /** Can anything play here at all? */
  get playable(): boolean {
    return !this.failed;
  }

  get isPlaying(): boolean {
    return this.state === "playing";
  }

  private posterEl(): Element {
    const doc = this.core.doc;
    const url = this.core.media(this.spec.poster, "poster");
    const alt = this.spec.title ?? "";
    if (!url) return h(doc, "div", { class: "bs-ph bs-poster", role: "img", "aria-label": alt }, alt);
    const img = h(doc, "img", { class: "bs-poster", alt, decoding: "async" });
    const fail = (): void => {
      const ph = h(doc, "div", { class: "bs-ph bs-poster", role: "img", "aria-label": alt }, alt);
      if (img.parentNode) img.parentNode.replaceChild(ph, img);
      if (this.poster === img) this.poster = ph;
    };
    img.addEventListener("error", fail);
    this.core.setSrc(img, "src", url, fail);
    return img;
  }

  private ladder(): Step[] {
    const steps: Step[] = [];
    const probe = this.core.doc.createElement("video") as HTMLVideoElement;
    const canType = (t: string | undefined): boolean => {
      if (typeof probe.canPlayType !== "function") return false;
      return t === undefined ? true : probe.canPlayType(t) !== "";
    };
    if (typeof probe.canPlayType !== "function") return steps;
    for (const s of this.spec.sources) if (this.core.canPlayVideo(s.url) && canType(s.type)) steps.push({ kind: "src", url: s.url });
    const win = this.core.win as (Window & { MediaSource?: unknown }) | null;
    if (this.spec.dash && this.core.canPlayVideo(this.spec.dash) && win?.MediaSource) steps.push({ kind: "dash", url: this.spec.dash });
    return steps;
  }

  /** Visibility or surface state changed: autoplay or pause. */
  refresh(surfaceShown: boolean): void {
    if (this.destroyed) return;
    this.surfaceShown = surfaceShown;
    const inView = this.visible && surfaceShown;
    if (!inView) {
      if (this.state === "playing" || this.state === "loading") this.pause("hidden");
      return;
    }
    if (this.failed || this.userPaused) return;
    const wants = this.spec.autoplay === "muted" || this.userStarted;
    if (wants && !this.core.videos.busy(this) && (this.state === "poster" || this.state === "paused")) this.start();
  }

  /** A: play or pause. */
  togglePlay(): void {
    if (this.failed) {
      this.retry();
      return;
    }
    if (this.state === "playing" || this.state === "loading") {
      this.userPaused = true;
      this.pause("user");
    } else {
      this.userPaused = false;
      this.userStarted = true;
      this.start();
    }
  }

  /** X: mute or unmute (audio only ever after this). */
  toggleMute(): void {
    this.muted = !this.muted;
    if (this.video) {
      this.video.muted = this.muted;
      this.video.defaultMuted = this.muted;
    }
    this.hooks.onChange?.();
  }

  /** An explicit selection gives a failed video one more chance (§6.4). */
  retry(): void {
    if (!this.failed || this.retried) return;
    this.retried = true;
    this.steps = this.ladder();
    if (this.steps.length === 0) return;
    this.failed = false;
    this.stepIndex = 0;
    this.userStarted = true;
    this.userPaused = false;
    this.start();
  }

  seek(deltaS: number): void {
    const v = this.video;
    if (!v || !Number.isFinite(v.duration)) return;
    v.currentTime = Math.max(0, Math.min(v.duration, v.currentTime + deltaS));
  }

  private setState(s: PlayerState): void {
    this.state = s;
    this.el.setAttribute("data-state", s);
    this.hooks.onChange?.();
  }

  private clearTimers(): void {
    for (const t of this.timers.splice(0)) clearTimeout(t);
  }

  private start(): void {
    if (this.destroyed || this.failed) return;
    if (this.video && this.state === "paused") {
      this.core.videos.claim(this);
      this.kick();
      return;
    }
    if (this.state === "loading" || this.state === "playing") return;
    this.core.videos.claim(this);
    this.setState("loading");
    this.clearTimers();
    this.timers.push(later(() => this.giveUp(), NO_PLAYBACK_MS));
    this.tryStep();
  }

  private tryStep(): void {
    const step = this.steps[this.stepIndex];
    if (!step) {
      this.giveUp();
      return;
    }
    this.dropVideo();
    const doc = this.core.doc;
    const v = doc.createElement("video") as HTMLVideoElement;
    v.muted = this.muted;
    v.defaultMuted = this.muted;
    v.playsInline = true;
    v.setAttribute("playsinline", "");
    v.preload = "auto";
    v.loop = this.spec.loop;
    v.controls = false;
    v.disablePictureInPicture = true;
    v.setAttribute("aria-label", this.spec.title ?? "");
    v.setAttribute("hidden", "");
    const posterUrl = this.core.media(this.spec.poster, "poster");
    if (posterUrl) this.core.setSrc(v, "poster", posterUrl);
    this.video = v;
    const mine = (): boolean => this.video === v && !this.destroyed;
    let framed = false;
    const onFrame = (): void => {
      if (!mine() || framed) return;
      framed = true;
      v.removeAttribute("hidden");
      this.poster.setAttribute("hidden", "");
    };
    v.addEventListener("loadeddata", onFrame);
    v.addEventListener("playing", () => {
      if (!mine()) return;
      onFrame();
      this.clearTimers();
      this.core.videos.claim(this);
      this.setState("playing");
    });
    v.addEventListener("pause", () => {
      if (mine() && this.state === "playing") this.setState("paused");
    });
    v.addEventListener("ended", () => {
      if (!mine()) return;
      this.core.videos.release(this);
      // A finished standalone video stays finished (no replay when it scrolls back into view); a
      // gallery moves on to its next item.
      if (!this.hooks.onEnded) this.userPaused = true;
      this.setState("paused");
      this.hooks.onEnded?.();
    });
    const next = (): void => {
      if (!mine()) return;
      this.stepIndex++;
      this.tryStep();
    };
    v.addEventListener("error", next);
    v.addEventListener("bs-dash-error", next);
    v.addEventListener("bs-dash-ready", () => mine() && this.kick());
    // A source that shows no frame within 12 s is skipped.
    const t = later(() => {
      if (mine() && !framed) next();
    }, NO_FRAME_MS);
    this.timers.push(t);
    this.el.appendChild(v);
    if (step.kind === "src") {
      v.src = step.url;
      this.kick();
    } else {
      playDashInto(v, step.url, this.core.opts.dashFetch)
        .then((handle) => {
          if (mine()) this.dash = handle;
          else handle.stop();
        })
        .catch(() => next());
    }
  }

  private kick(): void {
    const v = this.video;
    if (!v) return;
    v.muted = this.muted;
    try {
      const p = v.play();
      // AbortError is benign (a newer load interrupted play()); the stall timers decide failure.
      if (p && typeof p.catch === "function") p.catch(() => undefined);
    } catch {
      /* ignore */
    }
  }

  pause(reason: "user" | "other" | "hidden"): void {
    const v = this.video;
    if (reason === "other") this.userStarted = false;
    if (v && typeof v.pause === "function") v.pause();
    this.core.videos.release(this);
    if (this.state === "loading" && !v?.currentTime) {
      // Not started yet: drop the attempt (it restarts from the current step when shown again).
      this.clearTimers();
      this.dropVideo();
      this.poster.removeAttribute("hidden");
      this.setState("poster");
      return;
    }
    if (this.state === "playing" || this.state === "loading") this.setState("paused");
  }

  private giveUp(): void {
    this.clearTimers();
    this.dropVideo();
    this.failed = true;
    this.core.videos.release(this);
    this.poster.removeAttribute("hidden");
    this.setState("failed");
  }

  private dropVideo(): void {
    this.dash?.stop();
    this.dash = null;
    const v = this.video;
    this.video = null;
    if (v) {
      try {
        v.pause();
        v.removeAttribute("src");
        v.load();
      } catch {
        /* ignore */
      }
      v.parentNode?.removeChild(v);
    }
  }

  /** Icons for the media bar: muted and paused state. */
  statusIcons(): Element[] {
    const out: Element[] = [];
    if (!this.failed && this.muted) {
      const i = iconSvg(this.core.doc, "mute");
      if (i) out.push(i);
    }
    if (!this.failed && this.state !== "playing") {
      const i = iconSvg(this.core.doc, "play");
      if (i) out.push(i);
    }
    return out;
  }

  destroy(): void {
    this.destroyed = true;
    this.clearTimers();
    this.dropVideo();
    this.core.videos.release(this);
    this.core.videos.players.delete(this);
    this.unobserve();
  }
}
