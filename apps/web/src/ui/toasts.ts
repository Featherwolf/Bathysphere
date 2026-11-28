// SPDX-License-Identifier: GPL-2.0-or-later
/**
 * Toasts (SPEC §8.2 `toast {plugin, pluginName, title, body?}`, drawn with the plugin's name and
 * icon) and the web UI's own short messages. Plugin text is shown as text nodes only.
 */
import { h, type Tone } from "./dom.js";

export interface ToastSpec {
  /** The plugin's name (plugin toasts), or absent for the host's own. */
  from?: string;
  iconUrl?: string | null;
  title: string;
  body?: string;
  tone?: Tone;
  /** Milliseconds on screen (default 6 s; errors 9 s). */
  ttl?: number;
}

export const MAX_TOASTS = 4;

/** §5.3 `toasts.show` limits (title 1–64 chars, body ≤ 300 chars), applied to plugin toast pushes. */
export const PLUGIN_TOAST_LIMITS = Object.freeze({ title: 64, body: 300, from: 64 });
/** Any toast (the host's own carry hostd's error messages): a toast never grows past these. */
export const TOAST_LIMITS = Object.freeze({ title: 160, body: 600, from: 64 });

/** `s` cut to at most `max` code points, with an ellipsis when it was longer. */
export function clip(s: string, max: number): string {
  if (s.length <= max) return s;
  const cps = Array.from(s);
  return cps.length <= max ? s : `${cps.slice(0, Math.max(0, max - 1)).join("")}…`;
}

export class Toasts {
  readonly el: HTMLElement;

  constructor() {
    this.el = h("div", { class: "toasts", attrs: { "aria-live": "polite", "aria-relevant": "additions", "data-testid": "toasts" } });
  }

  show(spec: ToastSpec): void {
    const t: ToastSpec = { ...spec, title: clip(spec.title, TOAST_LIMITS.title) };
    if (spec.body !== undefined) t.body = clip(spec.body, TOAST_LIMITS.body);
    if (spec.from !== undefined) t.from = clip(spec.from, TOAST_LIMITS.from);
    const initial = (t.from ?? "B").trim().charAt(0).toUpperCase() || "B";
    const avatar = h("span", { class: "avatar", attrs: { "aria-hidden": "true" } });
    if (t.iconUrl) {
      const img = h("img", { attrs: { src: t.iconUrl, alt: "" } });
      img.addEventListener("error", () => avatar.replaceChildren(initial));
      avatar.appendChild(img);
    } else {
      avatar.textContent = t.from ? initial : "";
      if (!t.from) avatar.classList.add("avatar-host");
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
    this.el.appendChild(el);
    while (this.el.childElementCount > MAX_TOASTS) this.el.firstElementChild?.remove();
    const ttl = t.ttl ?? (t.tone === "bad" ? 9000 : 6000);
    window.setTimeout(() => el.remove(), ttl);
  }
}
