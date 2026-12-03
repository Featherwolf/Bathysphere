// SPDX-License-Identifier: GPL-2.0-or-later
/**
 * Toasts (SPEC §8.2 `toast {plugin, pluginName, title, body?, durationMs}`, drawn with the plugin's
 * name and icon for the push's `durationMs`) and the web UI's own short messages. Plugin text is
 * shown as text nodes only.
 */
import type { HostImages } from "../api/assets.js";
import { h, type Tone } from "./dom.js";

export interface ToastSpec {
  /** The plugin's name (plugin toasts), or absent for the host's own. */
  from?: string;
  /** A hostd path of the plugin's icon (fetched with the token, drawn from a `blob:` URL). */
  iconUrl?: string | null;
  title: string;
  body?: string;
  tone?: Tone;
  /** Milliseconds on screen (default 6 s; errors 9 s; plugin toasts {@link pluginToastMs}). */
  ttl?: number;
}

export const MAX_TOASTS = 4;

/** §5.3 `toasts.show` limits (title 1–64 chars, body ≤ 300 chars), applied to plugin toast pushes. */
export const PLUGIN_TOAST_LIMITS = Object.freeze({ title: 64, body: 300, from: 64 });
/** Any toast (the host's own carry hostd's error messages): a toast never grows past these. */
export const TOAST_LIMITS = Object.freeze({ title: 160, body: 600, from: 64 });
/** §5.3 / §8.2: a plugin toast shows 1,000–10,000 ms, 4,000 when the push gives no duration. */
export const PLUGIN_TOAST_MS = Object.freeze({ min: 1000, max: 10_000, default: 4000 });

/** How long a plugin toast push shows: its `durationMs` clamped to 1,000–10,000, else 4,000. */
export function pluginToastMs(durationMs: unknown): number {
  if (typeof durationMs !== "number" || !Number.isFinite(durationMs)) return PLUGIN_TOAST_MS.default;
  return Math.min(PLUGIN_TOAST_MS.max, Math.max(PLUGIN_TOAST_MS.min, Math.round(durationMs)));
}

/** `s` cut to at most `max` code points, with an ellipsis when it was longer. */
export function clip(s: string, max: number): string {
  if (s.length <= max) return s;
  const cps = Array.from(s);
  return cps.length <= max ? s : `${cps.slice(0, Math.max(0, max - 1)).join("")}…`;
}

export class Toasts {
  readonly el: HTMLElement;

  constructor(private readonly images: HostImages | null = null) {
    this.el = h("div", { class: "toasts", attrs: { "aria-live": "polite", "aria-relevant": "additions", "data-testid": "toasts" } });
  }

  show(spec: ToastSpec): void {
    const t: ToastSpec = { ...spec, title: clip(spec.title, TOAST_LIMITS.title) };
    if (spec.body !== undefined) t.body = clip(spec.body, TOAST_LIMITS.body);
    if (spec.from !== undefined) t.from = clip(spec.from, TOAST_LIMITS.from);
    const initial = (t.from ?? "B").trim().charAt(0).toUpperCase() || "B";
    const avatar = h("span", { class: "avatar", attrs: { "aria-hidden": "true" } });
    avatar.textContent = t.from ? initial : "";
    if (!t.from) avatar.classList.add("avatar-host");
    if (t.iconUrl && t.from && this.images) {
      const img = h("img", { attrs: { alt: "" } });
      this.images.load(img, t.iconUrl, () => avatar.replaceChildren(initial));
      img.addEventListener("load", () => avatar.replaceChildren(img), { once: true });
    }
    const el = h(
      "div",
      { class: ["toast", t.tone && `tone-${t.tone}`], attrs: { role: t.tone === "bad" ? "alert" : "status", "data-testid": "toast" } },
      t.from ? avatar : null,
      h(
        "div",
        { class: "toast-body" },
        t.from ? h("p", { class: "toast-from" }, t.from) : null,
        h("p", { class: "toast-title" }, t.title),
        t.body ? h("p", { class: "toast-text" }, t.body) : null,
      ),
      h("button", { class: ["btn", "btn-ghost"], attrs: { type: "button", "aria-label": "Dismiss" }, on: { click: () => el.remove() } }, "✕"),
    );
    const ttl = t.ttl ?? (t.tone === "bad" ? 9000 : 6000);
    el.dataset["ttl"] = String(ttl);
    this.el.appendChild(el);
    while (this.el.childElementCount > MAX_TOASTS) this.el.firstElementChild?.remove();
    window.setTimeout(() => el.remove(), ttl);
  }
}
