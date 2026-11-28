// SPDX-License-Identifier: GPL-2.0-or-later
/**
 * Updates (SPEC §8.2 `update.check`, `update.apply {id} -> {consent?}`): an update that adds a
 * permission or changes a consent field waits for the user's answer on the handheld; the others
 * install at once (`plugins.changed` follows). Paired phones may check but not apply.
 */
import { type App, type Screen, errorText, href } from "../app.js";
import { may } from "../api/access.js";
import type { MaybeConsent, UpdateInfo } from "../api/protocol.js";
import { badge, button, emptyState, h, mount, notice, spinner, switchControl } from "../ui/dom.js";
import { screenHead } from "./common.js";
import { consentWaitCard } from "./consentWait.js";

export function updatesScreen(app: App): Screen {
  const el = h("section", { class: "screen", attrs: { "data-testid": "updates" } });
  const auto = h("div");
  const pendingArea = h("div", { class: "rows" });
  const list = h("div", { class: "stack" });
  let updates: UpdateInfo[] | null = null;
  let error: string | null = null;
  let checking = false;
  const applying = new Set<string>();

  async function check(): Promise<void> {
    checking = true;
    renderList();
    try {
      updates = await app.client.call<UpdateInfo[]>("update.check");
      error = null;
      app.state.set({ updates: updates.length });
    } catch (e) {
      error = errorText(e);
    } finally {
      checking = false;
    }
    renderList();
  }

  async function apply(u: UpdateInfo): Promise<void> {
    applying.add(u.id);
    renderList();
    const name = app.plugin(u.id)?.name ?? u.id;
    try {
      const r = await app.client.call<MaybeConsent>("update.apply", { id: u.id });
      // With a consent the update waits for the handheld; without one it installs now.
      if (r.consent) {
        app.addPending({ kind: "update", pluginId: u.id, name, version: r.consent.plugin.version, consent: r.consent });
      } else {
        app.toast({ title: `Updating ${name} to ${u.to}`, tone: "good" });
        await app.reloadPlugins();
      }
    } catch (e) {
      app.fail(`Could not update ${name}`, e);
    } finally {
      applying.delete(u.id);
      renderList();
    }
  }

  function renderAuto(): void {
    const s = app.state.get().settings;
    const v = s?.["autoUpdate"];
    if (typeof v !== "boolean") {
      mount(auto);
      return;
    }
    const canSet = may("settings.set", app.cls(), { key: "autoUpdate" });
    mount(
      auto,
      h(
        "div",
        { class: "card" },
        switchControl({
          id: "auto-update",
          label: "Install updates automatically",
          description: canSet
            ? "Updates that need new permissions always wait for your OK on the handheld."
            : "Change this in Bathysphere Home or the web UI on the handheld.",
          checked: v,
          disabled: !canSet,
          onChange: async (on) => {
            try {
              await app.client.call("settings.set", { key: "autoUpdate", value: on });
              await app.reloadSettings();
            } catch (e) {
              app.fail("The setting was not changed", e);
              renderAuto();
            }
          },
        }),
      ),
    );
  }

  function renderPending(): void {
    mount(pendingArea, app.state.get().pending.filter((p) => p.kind === "update").map((p) => consentWaitCard(app, p)));
  }

  function renderList(): void {
    if (updates === null) {
      mount(list, error ? notice("bad", "Could not check for updates", h("p", null, error)) : spinner("Checking for updates"));
      return;
    }
    const canApply = may("update.apply", app.cls());
    const pending = app.state.get().pending;
    // An update the plugin list already shows as installed is done.
    const open = updates.filter((u) => app.plugin(u.id)?.version !== u.to);
    if (app.state.get().updates !== open.length) queueMicrotask(() => app.state.set({ updates: open.length }));
    mount(
      list,
      error ? notice("warn", "The last check failed", h("p", null, error)) : null,
      open.length === 0
        ? emptyState("Everything is up to date", "Bathysphere checks the catalog for new versions of your plugins.")
        : h(
            "ul",
            { class: "rows", attrs: { "data-testid": "update-list" } },
            open.map((u) => {
              const p = app.plugin(u.id);
              const waiting = pending.some((x) => x.pluginId === u.id && x.state === "waiting");
              return h(
                "li",
                { class: ["card", "update-row"], attrs: { "data-update": u.id } },
                h(
                  "div",
                  { class: "field-row" },
                  h(
                    "div",
                    { class: "grow" },
                    h("a", { attrs: { href: href("plugin", u.id) }, class: "strong" }, p?.name ?? u.id),
                    h("p", { class: "small muted" }, `${u.from} → ${u.to}`),
                    u.needsConsent ? badge("Needs your OK on the handheld", "warn") : null,
                  ),
                  canApply
                    ? button(applying.has(u.id) ? "Updating…" : "Update", () => void apply(u), {
                        variant: "primary",
                        disabled: applying.has(u.id) || waiting,
                        testid: `apply-${u.id}`,
                      })
                    : h("span", { class: "small muted" }, "Update from the handheld"),
                ),
              );
            }),
          ),
      h("p", null, button(checking ? "Checking…" : "Check again", () => void check(), { disabled: checking, testid: "check-updates" })),
    );
  }

  mount(el, screenHead("Updates"), auto, pendingArea, list);
  renderAuto();
  renderPending();
  renderList();
  let sig = "";
  return {
    el,
    onSession: () => void check(),
    onState: () => {
      const st = app.state.get();
      const s = JSON.stringify([st.settings?.["autoUpdate"], st.pending, st.plugins?.map((p) => [p.id, p.version, p.name])]);
      if (s === sig) return;
      sig = s;
      renderAuto();
      renderPending();
      renderList();
    },
  };
}
