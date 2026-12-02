// SPDX-License-Identifier: GPL-2.0-or-later
/** The plugin list: robustness label and live status of every installed plugin (SPEC §3.4, §8.3). */
import { type App, type Screen, href } from "../app.js";
import { may } from "../api/access.js";
import type { PluginEntry } from "../api/protocol.js";
import { pluginIcon } from "../model/media.js";
import { button, emptyState, h, mount, notice, spinner } from "../ui/dom.js";
import { avatar, robustnessBadge, screenHead, shimPausedBadge, stateBadge, surfaceChips } from "./common.js";

export function pluginsScreen(app: App): Screen {
  const list = h("div", { attrs: { "data-testid": "plugin-list" } });
  const el = h("section", { class: "screen", attrs: { "aria-labelledby": "plugins-title" } });
  const busy = new Set<string>();

  function row(p: PluginEntry): HTMLElement {
    const cls = app.cls();
    const canToggle = p.enabled ? may("plugin.disable", cls) : may("plugin.enable", cls);
    const toggle = button(
      p.enabled ? "Disable" : "Enable",
      async () => {
        busy.add(p.id);
        render();
        try {
          await app.client.call(p.enabled ? "plugin.disable" : "plugin.enable", { id: p.id });
          await app.reloadPlugins();
        } catch (e) {
          app.fail(p.enabled ? `Could not disable ${p.name}` : `Could not enable ${p.name}`, e);
        } finally {
          busy.delete(p.id);
          render();
        }
      },
      {
        variant: p.enabled ? "secondary" : "primary",
        disabled: busy.has(p.id) || !canToggle,
        title: canToggle ? undefined : "Enable it from Bathysphere Home or the web UI on the handheld",
        testid: `toggle-${p.id}`,
      },
    );
    return h(
      "li",
      { class: "plugin-row", attrs: { "data-plugin": p.id } },
      avatar(app.images, p.name, pluginIcon(p)),
      h(
        "div",
        { class: "plugin-row-main" },
        h("a", { attrs: { href: href("plugin", p.id) } }, p.name),
        h("p", { class: "muted small plugin-version" }, `v${p.version}`, p.source === "file" ? " · Local package" : ""),
      ),
      h("div", { class: "plugin-row-act" }, toggle),
      h("div", { class: ["plugin-meta", "plugin-row-meta"] }, robustnessBadge(p.robustness), stateBadge(p), shimPausedBadge(p)),
      h("div", { class: "plugin-row-surfaces" }, surfaceChips(p)),
    );
  }

  function render(): void {
    const st = app.state.get();
    if (st.plugins === null) {
      mount(list, st.pluginsError ? notice("bad", "Could not load your plugins", h("p", null, st.pluginsError)) : spinner("Loading plugins"));
      return;
    }
    if (st.plugins.length === 0) {
      mount(
        list,
        emptyState(
          "No plugins yet",
          "Plugins add pages, Quick Access tabs and game-page sections to your handheld.",
          h("a", { class: ["btn", "btn-primary"], attrs: { href: "#/store" } }, "Browse the store"),
        ),
      );
      return;
    }
    const sorted = [...st.plugins].sort((a, b) => a.name.localeCompare(b.name));
    mount(list, st.pluginsError ? notice("warn", "The list may be out of date", h("p", null, st.pluginsError)) : null, h("ul", { class: "rows" }, sorted.map(row)));
  }

  const count = h("span");
  function renderHead(): void {
    const n = app.state.get().plugins?.length;
    count.textContent = n === undefined ? "" : `${n} installed`;
  }

  mount(el, screenHead("Plugins", count), list);
  render();
  renderHead();
  return {
    el,
    onSession: () => void app.reloadPlugins(),
    onState: () => {
      render();
      renderHead();
    },
  };
}
