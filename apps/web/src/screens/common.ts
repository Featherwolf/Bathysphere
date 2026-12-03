// SPDX-License-Identifier: GPL-2.0-or-later
/** Pieces several screens draw: avatars, labels, permission lists, the screen header. */
import type { HostImages } from "../api/assets.js";
import type { PluginEntry, Robustness } from "../api/protocol.js";
import { PLUGIN_STATE, ROBUSTNESS, SURFACE_KIND, SURFACE_STATUS, permissionWords } from "../model/labels.js";
import { badge, h, icon, type Child } from "../ui/dom.js";

/**
 * A plugin's icon (`plugins.list` `icon`, fetched with the token and drawn from a `blob:` URL), or
 * the first letter of its name while it loads and when there is none.
 */
export function avatar(images: HostImages, name: string, iconUrl: string | null, large = false): HTMLElement {
  const letter = [...name.trim()][0]?.toUpperCase() ?? "?";
  const el = h("span", { class: ["avatar", large && "avatar-lg"], attrs: { "aria-hidden": "true" } }, letter);
  if (iconUrl) {
    const img = h("img", { attrs: { alt: "", decoding: "async" } });
    images.load(img, iconUrl, () => el.replaceChildren(letter));
    img.addEventListener("load", () => el.replaceChildren(img), { once: true });
  }
  return el;
}

/** A catalog entry's icon: v1.1 serves no catalog icons, so a generic one (§8.2 `CatalogEntry`). */
export function genericAvatar(large = false): HTMLElement {
  return h("span", { class: ["avatar", "avatar-generic", large && "avatar-lg"], attrs: { "aria-hidden": "true", "data-testid": "generic-icon" } }, icon("gamepad"));
}

export function robustnessBadge(r: Robustness): HTMLElement {
  const info = ROBUSTNESS[r] ?? { label: r, tone: "neutral" as const, hint: "" };
  const b = badge(info.label, info.tone, "robustness");
  b.title = info.hint;
  b.dataset["testid"] = "robustness";
  return b;
}

/** `plugins.list` `shimCallsSuspended` (§4 crash breaker): the plugin's Steam functions are paused. */
export function shimPausedBadge(p: PluginEntry): HTMLElement | null {
  if (p.shimCallsSuspended !== true) return null;
  const b = badge("Steam functions paused", "warn", "shim-paused");
  b.dataset["testid"] = "shim-paused";
  return b;
}

export function stateBadge(p: PluginEntry): HTMLElement {
  if (!p.enabled) return badge("Disabled", "neutral", "state");
  const s = PLUGIN_STATE[p.state] ?? { label: p.state, tone: "neutral" as const };
  const b = badge(s.label, s.tone, "state");
  b.dataset["testid"] = "state";
  return b;
}

/** Live status per surface on this device (§3.4). */
export function surfaceChips(p: PluginEntry): HTMLElement | null {
  if (p.surfaces.length === 0) return null;
  return h(
    "ul",
    { class: "chips", attrs: { "aria-label": "Where it shows up", "data-testid": "surfaces" } },
    p.surfaces.map((s) => {
      const st = SURFACE_STATUS[s.status] ?? { label: s.status, tone: "neutral" as const };
      return h(
        "li",
        { class: "chip", attrs: { title: `${SURFACE_KIND[s.surface] ?? s.surface}: ${st.label}`, "data-status": s.status } },
        h("span", { class: ["dot", `tone-${st.tone}`], attrs: { "aria-hidden": "true" } }),
        h(
          "span",
          null,
          s.title,
          h("span", { class: "sr-only" }, ` (${SURFACE_KIND[s.surface] ?? s.surface}: ${st.label})`),
          s.status !== "works" ? h("span", { class: "muted small", attrs: { "aria-hidden": "true" } }, ` · ${st.label}`) : null,
        ),
      );
    }),
  );
}

export function permissionList(perms: string[], granted?: string[]): HTMLElement {
  if (perms.length === 0) return h("p", { class: "muted" }, "No permissions: it only draws its own pages.");
  return h(
    "ul",
    { class: "perm-list", attrs: { "data-testid": "permissions" } },
    perms.map((p) =>
      h(
        "li",
        null,
        icon(granted && !granted.includes(p) ? "lock" : "check"),
        h(
          "span",
          null,
          permissionWords(p),
          granted && !granted.includes(p) ? h("span", { class: "muted small" }, " (not granted)") : null,
          h("span", { class: "perm-name" }, p),
        ),
      ),
    ),
  );
}

export function screenHead(title: string, sub?: Child, ...actions: Child[]): HTMLElement {
  return h(
    "div",
    { class: "screen-head" },
    h("div", { class: "screen-title" }, h("h1", null, title), sub ? h("p", { class: "screen-sub" }, sub) : null),
    actions.length ? h("div", { class: "btn-row" }, ...actions) : null,
  );
}

export function kv(rows: [string, Child][]): HTMLElement {
  return h(
    "dl",
    { class: "kv" },
    rows.flatMap(([k, v]) => [h("dt", null, k), h("dd", null, v)]),
  );
}
