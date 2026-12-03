// SPDX-License-Identifier: GPL-2.0-or-later
/**
 * The store (SPEC §8.2 `store.catalog`, `store.search`, `install.start {source: "catalog"}`;
 * §9.1 `CatalogEntry`). Only when a catalog is configured (`catalogUrl`, §8.3). Installing starts
 * here and is confirmed on the handheld (consentWait.ts); paired phones cannot install (§8.2).
 * `CatalogEntry.icon` names a catalog TUF target that v1.1 does not serve, so an entry shows a
 * generic icon until the plugin is installed, then its `plugins.list` `icon`.
 */
import { type App, type Route, type Screen, errorText, href } from "../app.js";
import { may } from "../api/access.js";
import type { CatalogEntry, CatalogVersion, ConsentRequest, StoreCatalogResult } from "../api/protocol.js";
import { ago, ROBUSTNESS } from "../model/labels.js";
import { pluginIcon } from "../model/media.js";
import { button, emptyState, h, mount, notice, spinner } from "../ui/dom.js";
import { avatar, genericAvatar, kv, permissionList, robustnessBadge, screenHead } from "./common.js";
import { consentWaitCard } from "./consentWait.js";

function newest(e: CatalogEntry): CatalogVersion | undefined {
  return e.versions[0];
}

export function storeScreen(app: App, route: Route): Screen {
  const detailId = route.name === "store" ? route.id : null;
  const el = h("section", { class: "screen", attrs: { "data-testid": detailId ? "store-details" : "store" } });
  const pendingArea = h("div", { class: "rows" });
  const content = h("div", { class: "stack" });
  let catalog: StoreCatalogResult | null = null;
  let catalogError: string | null = null;
  let results: CatalogEntry[] | null = null;
  let query = "";
  let category: string | null = null;
  let searchTimer: number | null = null;
  let searchGen = 0;
  let loading = false;
  let installing: string | null = null;

  function configured(): boolean | null {
    const s = app.state.get().settings;
    if (!s) return null;
    return typeof s["catalogUrl"] === "string" && s["catalogUrl"].length > 0;
  }

  async function load(refresh = false): Promise<void> {
    if (configured() !== true) {
      render();
      return;
    }
    loading = true;
    render();
    try {
      catalog = await app.client.call<StoreCatalogResult>("store.catalog", refresh ? { refresh: true } : {});
      catalogError = null;
    } catch (e) {
      catalogError = errorText(e);
    } finally {
      loading = false;
    }
    render();
  }

  function scheduleSearch(): void {
    if (searchTimer !== null) window.clearTimeout(searchTimer);
    searchTimer = window.setTimeout(() => void runSearch(), 250);
  }

  async function runSearch(): Promise<void> {
    searchTimer = null;
    const gen = ++searchGen;
    if (query.trim() === "" && category === null) {
      results = null;
      renderResults();
      return;
    }
    try {
      const r = await app.client.call<CatalogEntry[]>("store.search", category ? { q: query.trim(), category } : { q: query.trim() });
      if (gen === searchGen) results = r;
    } catch (e) {
      if (gen === searchGen) {
        results = [];
        app.fail("Search did not work", e);
      }
    }
    if (gen === searchGen) renderResults();
  }

  async function install(e: CatalogEntry): Promise<void> {
    installing = e.id;
    render();
    try {
      const consent = await app.client.call<ConsentRequest>("install.start", { source: "catalog", id: e.id });
      app.addPending({ kind: "install", pluginId: e.id, name: consent.plugin.name, version: consent.plugin.version, consent });
    } catch (err) {
      app.fail(`Could not start installing ${e.name}`, err);
    } finally {
      installing = null;
      render();
    }
  }

  function installed(id: string) {
    return app.plugin(id);
  }

  /** The installed plugin's icon, else a generic one (no catalog icons in v1.1, §8.2). */
  function entryIcon(e: CatalogEntry, large = false): HTMLElement {
    const inst = installed(e.id);
    return inst ? avatar(app.images, inst.name, pluginIcon(inst), large) : genericAvatar(large);
  }

  function card(e: CatalogEntry): HTMLElement {
    const v = newest(e);
    const inst = installed(e.id);
    return h(
      "a",
      { class: "store-card", attrs: { href: href("store", e.id), "data-entry": e.id } },
      h(
        "div",
        { class: "store-card-head" },
        entryIcon(e),
        h("div", null, h("p", { class: "store-card-title" }, e.name), h("p", { class: "small muted" }, e.authors.join(", "))),
      ),
      h("p", { class: "clamp-2 small" }, e.description),
      h(
        "div",
        { class: "badges" },
        v ? robustnessBadge(v.robustness) : null,
        inst ? h("span", { class: ["badge", "tone-good"] }, inst.version === v?.version ? "Installed" : "Update available") : null,
      ),
    );
  }

  const search = h("input", {
    attrs: { type: "search", placeholder: "Search plugins", "aria-label": "Search plugins", autocomplete: "off", "data-testid": "store-search" },
    on: {
      input: () => {
        query = search.value;
        scheduleSearch();
      },
    },
  });
  const chips = h("div", { class: "chips", attrs: { "aria-label": "Categories" } });
  const resultsEl = h("div", { attrs: { "data-testid": "store-results" } });

  function renderChips(): void {
    const cats = [...new Set((catalog?.plugins ?? []).flatMap((p) => p.categories))].sort();
    mount(
      chips,
      cats.length
        ? [null, ...cats].map((c) =>
            h(
              "button",
              {
                class: "chip",
                attrs: { type: "button", "aria-pressed": String(category === c), "data-category": c ?? "all" },
                on: {
                  click: () => {
                    category = c;
                    renderChips();
                    void runSearch();
                  },
                },
              },
              c ?? "All",
            ),
          )
        : null,
    );
  }

  function renderResults(): void {
    const list = results ?? catalog?.plugins ?? [];
    if (results !== null && list.length === 0) {
      mount(resultsEl, emptyState("Nothing found", "Try another word or category."));
      return;
    }
    if (list.length === 0) {
      mount(resultsEl, emptyState("The catalog is empty", "No plugins are published in this catalog yet."));
      return;
    }
    mount(resultsEl, h("div", { class: "grid" }, list.map(card)));
  }

  function renderPending(): void {
    const pend = app.state.get().pending.filter((p) => p.kind === "install" && (detailId === null || p.pluginId === detailId));
    mount(pendingArea, pend.map((p) => consentWaitCard(app, p)));
  }

  function renderBrowse(): void {
    const fetched = catalog?.fetchedAt;
    mount(
      content,
      h("div", { class: "card" }, search, h("div", { class: "spacer-8" }), chips),
      catalogError ? notice("bad", "Could not load the catalog", h("p", null, catalogError)) : null,
      catalog === null ? (catalogError ? null : spinner("Loading the catalog")) : resultsEl,
      h(
        "p",
        { class: "small muted" },
        fetched ? `Catalog checked ${ago(fetched)}. ` : "The catalog has not been checked yet. ",
        button("Check now", () => void load(true), { variant: "ghost", disabled: loading, testid: "store-refresh" }),
      ),
    );
    renderChips();
    renderResults();
  }

  function renderDetails(id: string): void {
    const e = catalog?.plugins.find((p) => p.id === id);
    if (!e) {
      mount(
        content,
        catalog === null && !catalogError ? spinner("Loading") : emptyState("Not in the catalog", "This plugin is not offered by your catalog.", h("a", { class: "btn", attrs: { href: "#/store" } }, "Back to the store")),
      );
      return;
    }
    const v = newest(e);
    const inst = installed(e.id);
    const pending = app.pendingFor(e.id);
    const canInstall = may("install.start", app.cls(), { source: "catalog" });
    let action: HTMLElement;
    if (inst && inst.version === v?.version) {
      action = h("a", { class: ["btn", "btn-primary"], attrs: { href: href("plugin", e.id) } }, "Open");
    } else if (inst) {
      action = h("a", { class: ["btn", "btn-primary"], attrs: { href: "#/updates" } }, `Update to ${v?.version ?? "the newest version"}`);
    } else if (!canInstall) {
      action = h("p", { class: "small muted", attrs: { "data-testid": "install-unavailable" } }, "Installing is done on the handheld (Bathysphere Home or the web UI there). A paired phone can browse only.");
    } else {
      action = button(installing === e.id ? "Starting…" : "Install", () => void install(e), {
        variant: "primary",
        disabled: installing !== null || (pending?.state === "waiting"),
        testid: "install",
      });
    }
    mount(
      content,
      h("p", { class: "small" }, h("a", { attrs: { href: "#/store" } }, "‹ Store")),
      h(
        "div",
        { class: "plugin-head" },
        entryIcon(e, true),
        h(
          "div",
          { class: "plugin-head-main" },
          h("h1", null, e.name),
          h("p", { class: "muted" }, e.authors.length ? `by ${e.authors.join(", ")}` : ""),
          h("div", { class: "badges" }, v ? robustnessBadge(v.robustness) : null, e.categories.map((c) => h("span", { class: "badge" }, c))),
        ),
      ),
      h("div", { class: "btn-row" }, action),
      h(
        "div",
        { class: "two-col" },
        h(
          "div",
          { class: "card" },
          h("h2", null, "About"),
          h("p", null, e.description),
          v
            ? kv([
                ["Version", v.version],
                ["Host API", h("span", { class: "mono" }, v.api)],
                ["Robustness", h("span", null, ROBUSTNESS[v.robustness]?.label ?? v.robustness, h("span", { class: "small muted" }, ` — ${ROBUSTNESS[v.robustness]?.hint ?? ""}`))],
                ["Id", h("span", { class: "mono" }, e.id)],
              ])
            : null,
        ),
        h(
          "div",
          { class: "card" },
          h("h2", null, "What it asks for"),
          v ? permissionList(v.permissions) : null,
          v && v.network.length
            ? h("div", null, h("h3", null, "Can contact these servers"), h("ul", { class: "list-plain" }, v.network.map((n) => h("li", { class: "mono" }, n))))
            : null,
          v?.media && ((v.media.images?.length ?? 0) > 0 || (v.media.video?.length ?? 0) > 0)
            ? h(
                "div",
                null,
                h("h3", null, "Shows pictures and video from"),
                h("ul", { class: "list-plain" }, [...(v.media.images ?? []), ...(v.media.video ?? [])].filter((x, i, a) => a.indexOf(x) === i).map((n) => h("li", { class: "mono" }, n))),
              )
            : null,
          h("p", { class: "small muted" }, "Your handheld shows the full list and asks before anything is installed."),
        ),
      ),
      e.versions.length > 1
        ? h(
            "div",
            { class: "card" },
            h("h2", null, "Versions"),
            h(
              "div",
              { class: "table-wrap" },
              h(
                "table",
                { class: "table" },
                h("thead", null, h("tr", null, h("th", null, "Version"), h("th", null, "Robustness"), h("th", null, "Permissions"))),
                h(
                  "tbody",
                  null,
                  e.versions.map((x) => h("tr", null, h("td", null, x.version), h("td", null, ROBUSTNESS[x.robustness]?.label ?? x.robustness), h("td", { class: "mono" }, x.permissions.join(", ") || "none"))),
                ),
              ),
            ),
          )
        : null,
    );
  }

  function render(): void {
    renderPending();
    const c = configured();
    if (c === null) {
      mount(content, spinner("Loading"));
      return;
    }
    if (!c) {
      mount(content, emptyState("No catalog is set up", "Choose a catalog in Bathysphere Home on your handheld (Settings, Catalog). Plugins can also be installed there as local packages in developer mode."));
      return;
    }
    if (detailId) renderDetails(detailId);
    else renderBrowse();
  }

  mount(el, detailId ? null : screenHead("Store", "Plugins from your catalog"), pendingArea, content);
  render();
  let lastConfigured = configured();
  let lastSig = "";
  return {
    el,
    onSession: () => void load(),
    onState: () => {
      const c = configured();
      if (c !== lastConfigured) {
        lastConfigured = c;
        void load();
        return;
      }
      // Avoid rebuilding the search box while the user types: only pending installs and the
      // installed badges follow app state.
      const st = app.state.get();
      const sig = JSON.stringify([st.pending, st.plugins?.map((p) => [p.id, p.version])]);
      if (sig === lastSig) return;
      lastSig = sig;
      renderPending();
      if (detailId) renderDetails(detailId);
      else if (catalog) renderResults();
    },
    destroy: () => {
      if (searchTimer !== null) window.clearTimeout(searchTimer);
    },
  };
}
