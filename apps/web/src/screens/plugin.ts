// SPDX-License-Identifier: GPL-2.0-or-later
/**
 * A plugin's page (SPEC §8.3): its panels, its Quick Access tabs and game-page sections (both
 * drawn here on L1 with the same tree, §3.4, so an L3 pause never hides them), its commands and
 * library-menu entries, the settings form, its Run-this-yourself cards and what it may do.
 */
import { createRenderer, type Renderer } from "@bathysphere/renderer";
import { type App, type Route, type Screen, errorText, href } from "../app.js";
import { may } from "../api/access.js";
import type { Health, LogEntry, PluginEntry, SurfaceKind } from "../api/protocol.js";
import { ROBUSTNESS, SURFACE_KIND, SURFACE_STATUS } from "../model/labels.js";
import { pluginIcon } from "../model/media.js";
import { buildFields, descriptor } from "../model/settingsForm.js";
import { focusAppidOf } from "../model/wire.js";
import { badge, button, emptyState, h, mount, notice, spinner, type Child } from "../ui/dom.js";
import { avatar, kv, permissionList, robustnessBadge, shimPausedBadge, stateBadge, surfaceChips } from "./common.js";
import { settingsForm } from "./pluginSettings.js";
import { autoFocus, rendererTheme } from "./rendererOpts.js";
import { hostCopy, instructionData, SurfaceHost } from "./surfaceHost.js";

interface Tab {
  key: string;
  label: string;
  surface?: { kind: SurfaceKind; id: string };
}

const RECENT_KEY = "bathys.recentApps";

export function tabsFor(p: PluginEntry): Tab[] {
  const c = p.contributes;
  const tabs: Tab[] = [];
  for (const x of c.panels ?? []) tabs.push({ key: `panel.${x.id}`, label: x.title, surface: { kind: "panel", id: x.id } });
  for (const x of c.quickAccessTabs ?? []) tabs.push({ key: `qam.${x.id}`, label: `${x.title} · Quick Access`, surface: { kind: "quickAccessTab", id: x.id } });
  for (const x of c.gamePageSections ?? []) tabs.push({ key: `game.${x.id}`, label: `${x.title} · Game page`, surface: { kind: "gamePageSection", id: x.id } });
  if ((c.commands?.length ?? 0) > 0) tabs.push({ key: "commands", label: "Commands" });
  tabs.push({ key: "settings", label: "Settings" });
  if ((c.instructions?.length ?? 0) > 0) tabs.push({ key: "instructions", label: "Run this yourself" });
  tabs.push({ key: "about", label: "About" });
  return tabs;
}

function recentApps(): number[] {
  try {
    const v = JSON.parse(localStorage.getItem(RECENT_KEY) ?? "[]") as unknown;
    return Array.isArray(v) ? v.filter((n): n is number => Number.isInteger(n) && n > 0 && n <= 0xffffffff).slice(0, 8) : [];
  } catch {
    return [];
  }
}

function rememberApp(appid: number): void {
  try {
    localStorage.setItem(RECENT_KEY, JSON.stringify([appid, ...recentApps().filter((n) => n !== appid)].slice(0, 8)));
  } catch {
    /* storage blocked */
  }
}

export function pluginScreen(app: App, route: Route): Screen {
  if (route.name !== "plugin") throw new Error("pluginScreen needs a plugin route");
  const pluginId = route.id;
  const routeTab = route.tab;
  const routeAppid = route.appid;
  const el = h("section", { class: "screen", attrs: { "data-testid": "plugin-page", "data-plugin": pluginId } });
  const head = h("div");
  const tabBar = h("nav", { class: "tabs", attrs: { "aria-label": "Plugin sections" } });
  const body = h("div", { class: ["plugin-body", "stack"] });
  let host: SurfaceHost | null = null;
  let hostKey = "";
  let instr: Renderer | null = null;
  let values: Record<string, unknown> | null = null;
  let valuesError: string | null = null;
  let valuesLoading: Promise<void> | null = null;
  /** The screen's first session started: surfaces may open. */
  let sessionSeen = false;
  /** The screen was left: a late reply (values, the focused game) draws and opens nothing. */
  let destroyed = false;
  let lastEntry: PluginEntry | undefined;
  /**
   * `health.focusAppid` (§5.2: the game page Steam shows, else the running game), read when a
   * game-page section is shown and again on `health.changed`. Without an app id in the route the
   * section opens for it; with one, the picker offers it.
   */
  let focusAppid: number | null = null;
  let focus: "unknown" | "loading" | "known" = "unknown";
  /** The last refused "Re-enable Steam functions" (shown in its notice until it works). */
  let shimError: string | null = null;
  let shimBusy = false;
  const form = settingsForm(app, pluginId, (key, value) => {
    if (values) values[key] = value;
  });

  const fieldFor = (key: string) => {
    if (!values) return undefined;
    return buildFields(values, lastEntry?.settings).find((f) => f.key === key);
  };

  function loadValues(): Promise<void> {
    if (valuesLoading) return valuesLoading;
    valuesLoading = (async () => {
      try {
        values = await app.client.call<Record<string, unknown>>("plugin.settings.get", { id: pluginId });
        valuesError = null;
      } catch (e) {
        valuesError = errorText(e);
      } finally {
        valuesLoading = null;
      }
      if (currentTab()?.key === "settings") renderBody();
    })();
    return valuesLoading;
  }

  function currentTab(): Tab | undefined {
    const p = app.plugin(pluginId);
    if (!p) return undefined;
    const tabs = tabsFor(p);
    return tabs.find((t) => t.key === routeTab) ?? tabs[0];
  }

  function dropSurface(): void {
    host?.destroy();
    host = null;
    hostKey = "";
  }

  function dropInstructions(): void {
    instr?.destroy();
    instr = null;
  }

  function renderHead(p: PluginEntry): void {
    mount(
      head,
      h("p", { class: "small" }, h("a", { attrs: { href: "#/plugins" } }, "‹ Plugins")),
      h(
        "div",
        { class: "plugin-head" },
        avatar(app.images, p.name, pluginIcon(p), true),
        h(
          "div",
          { class: "plugin-head-main" },
          h("h1", null, p.name),
          h(
            "div",
            { class: "plugin-meta" },
            h("span", { class: "muted small" }, `v${p.version}`),
            p.source === "file" ? badge("Local package, not from the catalog", "warn") : null,
            robustnessBadge(p.robustness),
            stateBadge(p),
            shimPausedBadge(p),
          ),
        ),
      ),
      shimNotice(p),
    );
  }

  /**
   * `shimCallsSuspended` (§4): the crash breaker paused the plugin's `steam.call` and
   * `steam.store.get`. "Re-enable Steam functions" sends `plugin.enable` for the (enabled) plugin,
   * which lifts it. hostd refuses `plugin.enable` to a paired phone (§8.2); the error is shown here.
   */
  function shimNotice(p: PluginEntry): HTMLElement | null {
    if (p.shimCallsSuspended !== true) {
      shimError = null;
      return null;
    }
    return h(
      "div",
      { attrs: { "data-testid": "shim-suspended" } },
      notice(
        "warn",
        "Steam functions paused",
        h(
          "p",
          null,
          "Steam stopped while this plugin was using one of Steam's functions, so Bathysphere paused its Steam functions. Its other features keep working.",
        ),
        h(
          "div",
          { class: "btn-row" },
          button(shimBusy ? "Re-enabling…" : "Re-enable Steam functions", () => void reenableShim(p), {
            variant: "secondary",
            disabled: shimBusy || !p.enabled,
            testid: "shim-reenable",
          }),
        ),
        shimError ? h("p", { class: "field-error", attrs: { role: "alert", "data-testid": "shim-error" } }, shimError) : null,
      ),
    );
  }

  async function reenableShim(p: PluginEntry): Promise<void> {
    shimBusy = true;
    shimError = null;
    renderHead(p);
    try {
      await app.client.call("plugin.enable", { id: p.id });
      app.toast({ title: `Steam functions of ${p.name} are back on`, tone: "good" });
      await app.reloadPlugins();
    } catch (e) {
      shimError = `Could not re-enable them: ${errorText(e)}`;
    } finally {
      shimBusy = false;
      renderHead(app.plugin(p.id) ?? p);
    }
  }

  function renderTabs(p: PluginEntry, cur: Tab): void {
    mount(
      tabBar,
      tabsFor(p).map((t) =>
        h("a", { class: "chip", attrs: { href: href("plugin", p.id, t.key), "aria-current": t.key === cur.key ? "page" : null, "data-tab": t.key } }, t.label),
      ),
    );
    // Keep the current tab visible in the scrolling strip (phones).
    const active = tabBar.querySelector<HTMLElement>('[aria-current="page"]');
    if (active && tabBar.scrollWidth > tabBar.clientWidth) tabBar.scrollLeft = Math.max(0, active.offsetLeft - (tabBar.clientWidth - active.offsetWidth) / 2);
  }

  function disabledNotice(p: PluginEntry): HTMLElement | null {
    if (p.enabled && p.state !== "suspended" && p.state !== "revoked") return null;
    const why = !p.enabled
      ? "This plugin is turned off, so its pages cannot open."
      : p.state === "suspended"
        ? "This plugin crashed repeatedly and was suspended. Turn it on again to retry."
        : "The catalog revoked this version, so Bathysphere turned it off.";
    const canEnable = p.state !== "revoked" && may("plugin.enable", app.cls());
    return notice(
      p.state === "revoked" ? "bad" : "warn",
      p.enabled ? "Not running" : "Disabled",
      h("p", null, why),
      canEnable ? button("Enable", () => void toggleEnabled(p, true), { variant: "primary", testid: "enable" }) : null,
    );
  }

  async function toggleEnabled(p: PluginEntry, on: boolean): Promise<void> {
    try {
      await app.client.call(on ? "plugin.enable" : "plugin.disable", { id: p.id });
      await app.reloadPlugins();
    } catch (e) {
      app.fail(on ? `Could not enable ${p.name}` : `Could not disable ${p.name}`, e);
    }
  }

  function surfaceTab(p: PluginEntry, t: Tab & { surface: { kind: SurfaceKind; id: string } }): void {
    const entry = p.surfaces.find((s) => s.surface === t.surface.kind && s.id === t.surface.id);
    const blocked = disabledNotice(p);
    if (blocked) {
      dropSurface();
      mount(body, blocked);
      return;
    }
    const steamStatus =
      entry && t.surface.kind !== "panel"
        ? h(
            "p",
            { class: "small muted", attrs: { "data-testid": "steam-status" } },
            `In Steam (${SURFACE_KIND[t.surface.kind]}): ${SURFACE_STATUS[entry.status]?.label ?? entry.status}. It works here either way.`,
          )
        : null;
    if (t.surface.kind === "gamePageSection") {
      // An app id in the route wins; without one the section follows the game in focus on the
      // handheld (health.focusAppid), and the picker offers another (or the focused one).
      if (focus === "unknown") void loadFocus();
      const appid = routeAppid ?? focusAppid;
      const picker = gamePicker(p, t, appid, routeAppid === null && appid !== null);
      if (appid === null) {
        dropSurface();
        mount(body, steamStatus, picker);
        return;
      }
      openSurface(p, t.surface.kind, t.surface.id, appid);
      mount(body, steamStatus, picker, host?.el ?? null);
      return;
    }
    openSurface(p, t.surface.kind, t.surface.id, null);
    mount(body, steamStatus, host?.el ?? null);
  }

  let focusAgain = false;
  async function loadFocus(): Promise<void> {
    if (destroyed || !sessionSeen || app.client.current.kind !== "open") return;
    if (focus === "loading") {
      focusAgain = true;
      return;
    }
    focus = "loading";
    focusAgain = false;
    let next: number | null;
    try {
      next = focusAppidOf(await app.client.call<Health>("health"));
      focus = "known";
    } catch {
      focus = "unknown";
      return;
    }
    const changed = next !== focusAppid;
    focusAppid = next;
    if (changed && currentTab()?.surface?.kind === "gamePageSection") renderBody();
    if (focusAgain) void loadFocus();
  }

  const unsubHealth = app.client.on("health.changed", () => {
    if (currentTab()?.surface?.kind === "gamePageSection") void loadFocus();
    else focus = "unknown";
  });

  function openSurface(p: PluginEntry, kind: SurfaceKind, id: string, appid: number | null): void {
    const key = `${kind}:${id}:${appid ?? ""}`;
    if (host && hostKey === key) {
      host.setPlugin(p);
      return;
    }
    dropSurface();
    host = new SurfaceHost(app, { plugin: p, surface: kind, id, appid }, {
      settings: (k) => descriptor(fieldFor(k)),
      onSettingChanged: (k, v) => {
        if (values) values[k] = v;
      },
    });
    hostKey = key;
    if (sessionSeen && app.client.current.kind === "open") void host.open();
  }

  /** `followsFocus`: `appid` is the handheld's focused game (no app id in the route). */
  function gamePicker(p: PluginEntry, t: Tab, appid: number | null, followsFocus: boolean): HTMLElement {
    const input = h("input", {
      attrs: {
        type: "text",
        inputmode: "numeric",
        pattern: "[0-9]*",
        placeholder: "Steam app id, e.g. 1245620",
        "aria-label": "Steam app id",
        value: followsFocus ? "" : (appid ?? ""),
      },
    });
    const err = h("p", { class: "field-error", attrs: { "aria-live": "polite" } });
    const submit = (ev: Event) => {
      ev.preventDefault();
      const v = input.value.trim();
      if (!/^[1-9][0-9]{0,9}$/.test(v) || Number(v) > 0xffffffff) {
        err.textContent = "Enter the game's Steam app id (digits only).";
        return;
      }
      rememberApp(Number(v));
      app.navigate(href("plugin", p.id, t.key, v));
    };
    const recent = recentApps().filter((n) => n !== appid && n !== focusAppid);
    const menu = p.contributes.libraryContextMenu ?? [];
    // The focused game as a choice when another one is shown (the link without an app id follows it).
    const focusChip =
      focusAppid !== null && !followsFocus && focusAppid !== appid
        ? h("a", { class: "chip", attrs: { href: href("plugin", p.id, t.key), "data-testid": "focus-game" } }, `In focus: ${focusAppid}`)
        : null;
    return h(
      "div",
      { class: ["card", "game-picker"], attrs: { "data-testid": "game-picker", "data-follows-focus": followsFocus ? "true" : null } },
      h("h2", null, appid === null ? "Choose a game" : followsFocus ? `Game in focus: ${appid}` : `Game ${appid}`),
      appid === null
        ? h(
            "p",
            { class: "small muted" },
            "This section belongs on a game's page. No game is in focus on your handheld right now (a game's page in Steam, or a running game), so type its Steam app id; it is in the game's store address.",
          )
        : followsFocus
          ? h("p", { class: "small muted" }, "The game whose page Steam shows on your handheld, or else the game that is running. It follows the handheld; enter an app id to pick another game.")
          : null,
      h("form", { on: { submit }, attrs: { novalidate: true } }, input, button(appid === null ? "Open" : "Switch", () => undefined, { variant: "primary", type: "submit", testid: "open-game" })),
      err,
      recent.length || focusChip
        ? h(
            "div",
            { class: "chips", attrs: { "aria-label": "Games" } },
            focusChip,
            recent.map((n) => h("a", { class: "chip", attrs: { href: href("plugin", p.id, t.key, n) } }, String(n))),
          )
        : null,
      appid !== null && menu.length
        ? h(
            "div",
            { class: "btn-row" },
            h("span", { class: "small muted" }, "Game menu:"),
            menu.map((m) =>
              button(m.label, () => void runMenu(p, m.id, m.label, appid), { testid: `menu-${m.id}` }),
            ),
          )
        : null,
    );
  }

  async function runMenu(p: PluginEntry, id: string, label: string, appid: number): Promise<void> {
    try {
      await app.client.call("menu.run", { plugin: p.id, id, ctx: { appid } });
      app.toast({ title: `${label}: done`, from: p.name });
    } catch (e) {
      app.fail(`${label} did not run`, e);
    }
  }

  function commandsTab(p: PluginEntry): void {
    const cmds = p.contributes.commands ?? [];
    mount(
      body,
      disabledNotice(p),
      h(
        "div",
        { class: "card" },
        h("h2", null, "Commands"),
        h("p", { class: "small muted" }, "A command runs in the plugin straight away."),
        h(
          "ul",
          { class: "rows" },
          cmds.map((c) =>
            h(
              "li",
              { class: "field-row" },
              h("span", { class: "grow" }, c.title),
              button(
                "Run",
                async (ev) => {
                  const b = ev.currentTarget as HTMLButtonElement;
                  b.disabled = true;
                  try {
                    await app.client.call("command.run", { plugin: p.id, id: c.id });
                    app.toast({ title: `${c.title}: done`, from: p.name });
                  } catch (e) {
                    app.fail(`${c.title} did not run`, e);
                  } finally {
                    b.disabled = false;
                  }
                },
                { variant: "primary", testid: `command-${c.id}` },
              ),
            ),
          ),
        ),
      ),
    );
  }

  function settingsTab(p: PluginEntry): void {
    if (values === null) {
      mount(body, valuesError ? notice("bad", "Could not load the settings", h("p", null, valuesError), button("Try again", () => void loadValues())) : spinner("Loading settings"));
      if (!valuesError && sessionSeen && app.client.current.kind === "open") void loadValues();
      return;
    }
    form.render(values, p.settings);
    mount(body, form.el);
  }

  function instructionsTab(p: PluginEntry): void {
    // The same host-drawn Run-this-yourself card every renderer draws (§8.3), built from the
    // installed manifest's instructions with hostd's runsCode flags.
    const list = p.contributes.instructions ?? [];
    const frame = h("div", { class: ["surface-frame", "instructions-frame"], attrs: { "data-testid": "instructions" } });
    mount(
      body,
      h("p", { class: "small muted" }, "Steps the plugin asks you to run yourself, for example in Desktop Mode. Bathysphere never runs them for you."),
      frame,
    );
    dropInstructions();
    instr = createRenderer(frame, {
      onEvent: (e) => {
        // The card's Copy buttons are host Copy buttons too (§3.2, D-COPY-PATH): copy.done follows.
        if (e.kind === "copy") void hostCopy(app, p.id, e.text);
      },
      onClose: () => app.navigate(href("plugin", p.id)),
      theme: rendererTheme(app.theme()),
      autoFocus: autoFocus(),
      input: { keyboard: frame, gamepad: false, pointer: true },
      pluginName: p.name,
      instructions: (id) => instructionData(p, id),
    });
    instr.render({ type: "panel", title: "Run this yourself", children: list.map((i) => ({ type: "instructions", id: i.id })) });
  }

  function aboutTab(p: PluginEntry): void {
    const cls = app.cls();
    const info = ROBUSTNESS[p.robustness];
    const lifecycle: Child[] = [];
    if (p.enabled) {
      lifecycle.push(button("Disable", () => void toggleEnabled(p, false), { testid: "disable", disabled: !may("plugin.disable", cls) }));
    } else if (p.state !== "revoked") {
      lifecycle.push(button("Enable", () => void toggleEnabled(p, true), { variant: "primary", testid: "enable", disabled: !may("plugin.enable", cls) }));
    }
    const uninstallArea = h("div");
    const renderUninstall = (confirming: boolean) => {
      if (!may("plugin.uninstall", cls)) {
        mount(uninstallArea, h("p", { class: "small muted" }, "Uninstall it from Bathysphere Home or the web UI on the handheld."));
        return;
      }
      if (!confirming) {
        mount(uninstallArea, button("Uninstall…", () => renderUninstall(true), { variant: "danger", testid: "uninstall" }));
        return;
      }
      const purge = h("input", { attrs: { type: "checkbox", id: "purge" } });
      mount(
        uninstallArea,
        notice(
          "warn",
          `Uninstall ${p.name}?`,
          h("label", { class: "check", attrs: { for: "purge" } }, purge, "Also delete its data and settings"),
          h(
            "div",
            { class: "btn-row" },
            button("Cancel", () => renderUninstall(false)),
            button(
              "Uninstall",
              async () => {
                try {
                  await app.client.call("plugin.uninstall", purge.checked ? { id: p.id, purge: true } : { id: p.id });
                  app.toast({ title: `Uninstalled ${p.name}`, tone: "good" });
                  await app.reloadPlugins();
                  app.navigate("#/plugins");
                } catch (e) {
                  app.fail(`Could not uninstall ${p.name}`, e);
                }
              },
              { variant: "danger", testid: "uninstall-confirm" },
            ),
          ),
        ),
      );
    };
    renderUninstall(false);

    const logs = h("div");
    const loadLogs = async () => {
      mount(logs, spinner("Loading log"));
      try {
        const lines = await app.client.call<LogEntry[]>("plugin.logs", { id: p.id, lines: 200 });
        mount(
          logs,
          lines.length === 0
            ? h("p", { class: "muted small" }, "Nothing logged yet.")
            : h(
                "ol",
                { class: "log", attrs: { "data-testid": "logs" } },
                lines.map((l) => h("li", { class: `lvl-${l.level}` }, `${new Date(l.ts).toLocaleTimeString()} ${l.level.toUpperCase()} ${l.msg}`)),
              ),
        );
      } catch (e) {
        mount(logs, h("p", { class: "field-error" }, errorText(e)));
      }
    };
    mount(logs, button("Show recent log lines", () => void loadLogs(), { testid: "load-logs" }));

    mount(
      body,
      h(
        "div",
        { class: "two-col" },
        h(
          "div",
          { class: "card" },
          h("h2", null, "About"),
          kv([
            ["Id", h("span", { class: "mono" }, p.id)],
            ["Version", p.version],
            ["From", p.source === "catalog" ? "The catalog" : "A local package (developer mode), not from the catalog"],
            ["Robustness", h("span", null, robustnessBadge(p.robustness), h("span", { class: "small muted" }, ` ${info?.hint ?? ""}`))],
            ["State", stateBadge(p)],
            ["Runs in the background", p.contributes.background ? "Yes, whenever Game Mode starts" : "No"],
            ["Where it shows up", surfaceChips(p) ?? "Only on this page"],
            ...(p.lateReplies > 0 ? ([["Late replies dropped", String(p.lateReplies)]] as [string, Child][]) : []),
          ]),
          h("div", { class: "btn-row" }, ...lifecycle),
        ),
        h("div", { class: "card" }, h("h2", null, "What it may do"), permissionList(p.permissions, p.granted)),
        h("div", { class: "card" }, h("h2", null, "Log"), logs),
        h("div", { class: "card" }, h("h2", null, "Remove"), uninstallArea),
      ),
    );
  }

  function renderBody(): void {
    if (destroyed) return;
    const p = app.plugin(pluginId);
    const plugins = app.state.get().plugins;
    if (!p) {
      dropSurface();
      dropInstructions();
      mount(head);
      mount(tabBar);
      mount(
        body,
        plugins === null
          ? spinner("Loading")
          : emptyState("This plugin is not installed", "It may have been uninstalled.", h("a", { class: ["btn", "btn-primary"], attrs: { href: "#/plugins" } }, "All plugins")),
      );
      return;
    }
    lastEntry = p;
    const t = currentTab();
    if (!t) return;
    renderHead(p);
    renderTabs(p, t);
    if (t.key !== "instructions") dropInstructions();
    if (t.surface) {
      surfaceTab(p, t as Tab & { surface: { kind: SurfaceKind; id: string } });
      return;
    }
    dropSurface();
    if (t.key === "commands") commandsTab(p);
    else if (t.key === "settings") settingsTab(p);
    else if (t.key === "instructions") instructionsTab(p);
    else aboutTab(p);
  }

  mount(el, head, tabBar, body);
  renderBody();

  // Re-render the body only when what it shows changed (not on every pending/settings update),
  // so typing in a field is never interrupted.
  let sig = "";
  const signature = (p: PluginEntry | undefined) => (p ? JSON.stringify(p) : "none");
  return {
    el,
    onSession: () => {
      sessionSeen = true;
      values = null;
      focus = "unknown";
      void loadValues();
      if (host) void host.open();
      renderBody();
    },
    onState: () => {
      const p = app.plugin(pluginId);
      const s = signature(p) + String(app.state.get().plugins === null);
      if (s === sig) return;
      sig = s;
      const t = currentTab();
      // A surface keeps its instance across list changes; only head and tabs follow.
      if (p && t?.surface && host) {
        lastEntry = p;
        host.setPlugin(p);
        renderHead(p);
        renderTabs(p, t);
        const blocked = disabledNotice(p);
        if (blocked) renderBody();
        return;
      }
      renderBody();
    },
    destroy: () => {
      destroyed = true;
      unsubHealth();
      dropSurface();
      dropInstructions();
    },
  };
}
