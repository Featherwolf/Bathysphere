// SPDX-License-Identifier: GPL-2.0-or-later
/**
 * The web UI shell: state, routes, the connection banner, toasts and the screens (SPEC §8.3's
 * screen list for a browser): plugins, plugin page, store, updates, host settings, health, and on
 * the LAN port the pairing page (§8.5).
 *
 * Why no framework: plugin surfaces are drawn by @bathysphere/renderer, which owns its DOM and
 * focus engine. What remains is a handful of host screens of lists and forms, which a ~100-line
 * DOM builder covers without a runtime dependency, a virtual DOM or any HTML parsing, and which
 * runs unchanged under the page's CSP (no eval, no inline styles).
 */
import type { ClientClass } from "./api/access.js";
import { HostImages, mediaFetcher } from "./api/assets.js";
import { HostError, type ConnState, type HostClient } from "./api/client.js";
import type { ConsentRequest, ConsentResolvedPush, HelloResult, HostSettingsView, PluginEntry, ToastPush } from "./api/protocol.js";
import type { TokenStore } from "./api/token.js";
import { pluginIcon } from "./model/media.js";
import { readPluginEntries } from "./model/wire.js";
import { button, h, icon, mount, notice } from "./ui/dom.js";
import { clip, PLUGIN_TOAST_LIMITS, pluginToastMs, Toasts, type ToastSpec } from "./ui/toasts.js";
import { parseRoute, type Route } from "./routes.js";

export { href, parseRoute, type Route } from "./routes.js";

export interface PendingConsent {
  kind: "install" | "update";
  pluginId: string;
  name: string;
  /** The version that is installed once the user allows it on the handheld. */
  version: string;
  consent: ConsentRequest | null;
  startedAt: number;
  /**
   * `waiting` for the handheld; `done` once accepted (`consent.resolved` or the plugin list showing
   * the version); `declined` when `consent.resolved` says it was declined or withdrawn.
   */
  state: "waiting" | "done" | "declined";
}

export interface AppState {
  conn: ConnState;
  hello: HelloResult | null;
  plugins: PluginEntry[] | null;
  pluginsError: string | null;
  settings: HostSettingsView | null;
  overlayShown: boolean | null;
  pending: PendingConsent[];
  updates: number;
}

export interface Screen {
  readonly el: HTMLElement;
  /** A connection session opened (first connect or reconnect): reload what the screen shows. */
  onSession?(): void;
  /** App state changed (plugins list, settings, pending consents). */
  onState?(): void;
  destroy?(): void;
}

export type ScreenFactory = (app: App, route: Route) => Screen;

export class Store<T extends object> {
  private listeners = new Set<() => void>();
  constructor(private value: T) {}
  get(): T {
    return this.value;
  }
  set(patch: Partial<T>): void {
    this.value = { ...this.value, ...patch };
    for (const fn of [...this.listeners]) fn();
  }
  subscribe(fn: () => void): () => void {
    this.listeners.add(fn);
    return () => this.listeners.delete(fn);
  }
}

export interface AppDeps {
  client: HostClient;
  tokens: TokenStore;
  lan: boolean;
  version: string;
  screens: (route: Route) => ScreenFactory;
}

export type ThemeChoice = "auto" | "dark" | "light";
const THEME_KEY = "bathys.theme";

export class App {
  readonly client: HostClient;
  readonly tokens: TokenStore;
  readonly lan: boolean;
  readonly version: string;
  readonly state = new Store<AppState>({
    conn: { kind: "stopped" },
    hello: null,
    plugins: null,
    pluginsError: null,
    settings: null,
    overlayShown: null,
    pending: [],
    updates: 0,
  });
  /**
   * Fetches a hostd media path (`/plugin-assets/`, `/media/`) with the token (§8.1): the renderer's
   * `mediaFetch` hook, and the source of {@link images}.
   */
  readonly mediaFetch: (url: string) => Promise<Blob | null>;
  /** `blob:` URLs of plugin icons for the host's own screens. */
  readonly images: HostImages;
  readonly toasts: Toasts;
  private readonly root: HTMLElement;
  private readonly shell: HTMLElement;
  private readonly main: HTMLElement;
  private readonly banner: HTMLElement;
  private readonly conn: HTMLElement;
  private readonly nav: HTMLElement;
  private screen: Screen | null = null;
  private route: Route = { name: "plugins" };
  private reloadTimer: number | null = null;
  private readonly screensFor: (route: Route) => ScreenFactory;
  private themeListeners = new Set<(t: ThemeChoice) => void>();

  constructor(root: HTMLElement, deps: AppDeps) {
    this.root = root;
    this.client = deps.client;
    this.tokens = deps.tokens;
    this.lan = deps.lan;
    this.version = deps.version;
    this.screensFor = deps.screens;
    this.mediaFetch = mediaFetcher(() => this.tokens.bearer());
    this.images = new HostImages(this.mediaFetch);
    this.toasts = new Toasts(this.images);
    this.conn = h("span", { class: "conn", attrs: { "data-testid": "conn", "aria-live": "polite" } });
    this.banner = h("div", { attrs: { "data-testid": "banner" } });
    this.main = h("main", { class: "content", attrs: { id: "main", tabindex: "-1" } });
    this.nav = h("nav", { class: "nav", attrs: { "aria-label": "Sections" } });
    this.shell = h(
      "div",
      { class: "app" },
      h(
        "header",
        { class: "topbar" },
        h("a", { class: "brand", attrs: { href: "#/plugins" } }, h("span", { class: "brand-mark", attrs: { "aria-hidden": "true" } }), "Bathysphere"),
        this.conn,
      ),
      this.nav,
      h("div", { class: "main" }, this.banner, this.main),
    );
    this.applyTheme(this.theme());
  }

  // --- lifecycle --------------------------------------------------------------------------

  start(): void {
    mount(this.root, this.shell, this.toasts.el);
    this.client.onState((s) => this.onConn(s));
    this.client.on("plugins.changed", () => this.scheduleReload());
    this.client.on("toast", (p) => this.onToast(p as unknown as ToastPush));
    this.client.on("consent.resolved", (p) => this.onConsentResolved(p as unknown as ConsentResolvedPush));
    this.client.on("overlay.visibility", (p) => this.state.set({ overlayShown: p["shown"] === true }));
    this.state.subscribe(() => {
      this.renderNav();
      this.guard(() => this.screen?.onState?.());
    });
    window.addEventListener("hashchange", () => this.go(parseRoute(location.hash)));
    window.addEventListener("online", () => this.client.retryNow());
    document.addEventListener("visibilitychange", () => {
      if (document.visibilityState !== "visible") return;
      const k = this.client.current.kind;
      if (k === "open") void this.client.probe();
      else if (k === "waiting") this.client.retryNow();
    });
    this.route = parseRoute(location.hash);
    this.renderConn(this.client.current);
    this.renderNav();
    this.go(this.route);
    this.client.start();
  }

  /** The class of this page's connection (§8.2 access). */
  cls(): ClientClass {
    return this.client.cls;
  }

  navigate(hash: string): void {
    if (location.hash === hash) this.go(parseRoute(hash));
    else location.hash = hash;
  }

  currentRoute(): Route {
    return this.route;
  }

  toast(t: ToastSpec): void {
    this.toasts.show(t);
  }

  /** Report a failed call as a toast; returns the error for callers that show it inline too. */
  fail(what: string, e: unknown): HostError {
    const err = e instanceof HostError ? e : new HostError("EINTERNAL", e instanceof Error ? e.message : String(e));
    this.toast({ title: what, body: errorText(err), tone: "bad" });
    return err;
  }

  /**
   * Drop this phone's device token and the images fetched with it (their `blob:` URLs are
   * revoked), then reconnect unpaired (§8.5).
   */
  forgetDevice(): void {
    this.tokens.clearDevice();
    this.images.clear();
    this.client.restart();
  }

  plugin(id: string): PluginEntry | undefined {
    return this.state.get().plugins?.find((p) => p.id === id);
  }

  // --- theme (a per-browser convenience) ---------------------------------------------------

  theme(): ThemeChoice {
    try {
      const t = localStorage.getItem(THEME_KEY);
      if (t === "dark" || t === "light" || t === "auto") return t;
    } catch {
      /* storage blocked */
    }
    return "auto";
  }

  setTheme(t: ThemeChoice): void {
    try {
      localStorage.setItem(THEME_KEY, t);
    } catch {
      /* storage blocked */
    }
    this.applyTheme(t);
    for (const fn of this.themeListeners) fn(t);
  }

  onTheme(fn: (t: ThemeChoice) => void): () => void {
    this.themeListeners.add(fn);
    return () => this.themeListeners.delete(fn);
  }

  private applyTheme(t: ThemeChoice): void {
    document.documentElement.dataset["theme"] = t;
  }

  // --- data -------------------------------------------------------------------------------

  async reloadPlugins(): Promise<void> {
    try {
      const { entries: plugins, dropped } = readPluginEntries(await this.client.call<unknown>("plugins.list"));
      this.state.set({ plugins, pluginsError: dropped ? `Bathysphere sent ${dropped === 1 ? "an entry" : `${dropped} entries`} this page cannot read; ${dropped === 1 ? "it is" : "they are"} left out.` : null });
      this.settlePending(plugins);
    } catch (e) {
      if (e instanceof HostError && e.code === "EDISCONNECTED") return;
      this.state.set({ pluginsError: errorText(e) });
    }
  }

  async reloadSettings(): Promise<void> {
    try {
      const settings = await this.client.call<HostSettingsView>("settings.get");
      this.state.set({ settings });
    } catch {
      /* the settings screen shows its own error */
    }
  }

  /** Track an install or update that waits for consent on the handheld. */
  addPending(p: Omit<PendingConsent, "startedAt" | "state">): void {
    const rest = this.state.get().pending.filter((x) => x.pluginId !== p.pluginId);
    this.state.set({ pending: [...rest, { ...p, startedAt: Date.now(), state: "waiting" }] });
  }

  dismissPending(pluginId: string): void {
    this.state.set({ pending: this.state.get().pending.filter((x) => x.pluginId !== pluginId) });
  }

  pendingFor(pluginId: string): PendingConsent | undefined {
    return this.state.get().pending.find((x) => x.pluginId === pluginId);
  }

  private settlePending(plugins: PluginEntry[]): void {
    const pending = this.state.get().pending;
    let changed = false;
    const next = pending.map((p) => {
      if (p.state !== "waiting") return p;
      const now = plugins.find((x) => x.id === p.pluginId);
      if (now && now.version === p.version) {
        changed = true;
        this.toast({ title: p.kind === "install" ? `Installed ${p.name}` : `Updated ${p.name} to ${p.version}`, tone: "good" });
        return { ...p, state: "done" as const };
      }
      return p;
    });
    if (changed) this.state.set({ pending: next });
  }

  /**
   * `consent.resolved` (§8.2): the handheld answered a consent this connection started, or hostd
   * withdrew it (declined, replaced by a newer request, expired, plugin uninstalled or revoked).
   * The waiting card becomes done or declined; an accepted one is also settled by the plugin list.
   */
  private onConsentResolved(r: ConsentResolvedPush): void {
    if (typeof r.consentId !== "string" || typeof r.accepted !== "boolean") return;
    const pending = this.state.get().pending;
    const hit = pending.find((p) => p.state === "waiting" && p.consent?.consentId === r.consentId);
    if (!hit) return;
    const state = r.accepted ? ("done" as const) : ("declined" as const);
    this.state.set({ pending: pending.map((p) => (p === hit ? { ...p, state } : p)) });
    if (r.accepted) {
      this.toast({ title: hit.kind === "install" ? `Installed ${hit.name}` : `Updated ${hit.name} to ${hit.version}`, tone: "good" });
      this.scheduleReload();
    } else {
      this.toast({ title: hit.kind === "install" ? `${hit.name} was not installed` : `${hit.name} was not updated`, body: "The request was declined on the handheld or withdrawn.", tone: "warn" });
    }
  }

  private scheduleReload(): void {
    if (this.reloadTimer !== null) return;
    this.reloadTimer = window.setTimeout(() => {
      this.reloadTimer = null;
      void this.reloadPlugins();
    }, 120);
  }

  private onToast(p: ToastPush): void {
    if (typeof p.title !== "string") return;
    const entry = typeof p.plugin === "string" ? this.plugin(p.plugin) : undefined;
    // §5.3 bounds plugin toasts; a push past them (a hostd bug, or not hostd) is cut, not drawn whole.
    const L = PLUGIN_TOAST_LIMITS;
    const spec: ToastSpec = {
      from: clip(typeof p.pluginName === "string" ? p.pluginName : (entry?.name ?? "A plugin"), L.from),
      iconUrl: entry ? pluginIcon(entry) : null,
      title: clip(p.title, L.title),
      // The plugin's `toasts.show` duration, bounded to 1,000–10,000 ms; 4,000 without one (§8.2).
      ttl: pluginToastMs(p.durationMs),
    };
    if (typeof p.body === "string") spec.body = clip(p.body, L.body);
    this.toast(spec);
  }

  // --- connection -------------------------------------------------------------------------

  private onConn(s: ConnState): void {
    const prev = this.state.get().conn;
    this.state.set({ conn: s, hello: s.kind === "open" ? s.hello : this.state.get().hello });
    this.renderConn(s);
    if (s.kind === "open") {
      void this.reloadPlugins();
      void this.reloadSettings();
      if (this.route.name === "pair") this.navigate("#/plugins");
      else this.guard(() => this.screen?.onSession?.());
    } else if (s.kind === "pairing") {
      if (this.route.name !== "pair") this.navigate("#/pair");
    } else if (s.kind === "unauthorized" && this.lan && this.tokens.device()) {
      // hostd no longer accepts this phone's token (revoked, expired): pair again.
      this.toast({ title: "This phone needs to be paired again", body: "Its pairing was removed or has expired.", tone: "bad" });
      this.forgetDevice();
    }
    if (prev.kind !== s.kind) this.shell.classList.toggle("app-pair", s.kind === "pairing" || this.route.name === "pair");
  }

  private renderConn(s: ConnState): void {
    this.conn.dataset["state"] = s.kind;
    const label: Record<ConnState["kind"], string> = {
      connecting: "Connecting…",
      open: s.kind === "open" && s.cls === "remote" ? "Connected (phone)" : "Connected",
      pairing: "Not paired",
      waiting: "Reconnecting…",
      unauthorized: "Signed out",
      stopped: "Offline",
    };
    mount(this.conn, h("span", { class: "conn-dot", attrs: { "aria-hidden": "true" } }), h("span", null, label[s.kind]));
    this.renderBanner(s);
  }

  private renderBanner(s: ConnState): void {
    if (s.kind === "waiting") {
      const secs = Math.max(1, Math.round((s.retryAt - Date.now()) / 1000));
      mount(
        this.banner,
        h(
          "div",
          { class: "banner", attrs: { role: "status" } },
          h("p", null, `Bathysphere is not reachable (${s.reason}). Trying again in ${secs} s.`),
          button("Try now", () => this.client.retryNow(), { variant: "secondary", testid: "retry" }),
        ),
      );
    } else if (s.kind === "unauthorized" && !this.lan) {
      mount(
        this.banner,
        h(
          "div",
          { class: ["banner", "tone-bad"], attrs: { role: "alert", "data-testid": "signed-out" } },
          h(
            "p",
            null,
            s.noToken
              ? "This page was opened without its sign-in link. Open the web UI from Bathysphere Home on your handheld: Settings, Web UI, Open in browser."
              : "This page's sign-in has ended (Bathysphere restarted, so its token changed). Open the web UI again from Bathysphere Home on your handheld: Settings, Web UI, Open in browser.",
          ),
          button("Try again", () => this.client.retryNow(), { variant: "secondary" }),
        ),
      );
    } else if (s.kind === "connecting" && s.attempt > 1) {
      mount(this.banner, h("div", { class: "banner", attrs: { role: "status" } }, h("p", null, "Reconnecting to Bathysphere…")));
    } else {
      mount(this.banner);
    }
  }

  // --- navigation -------------------------------------------------------------------------

  private renderNav(): void {
    const st = this.state.get();
    const pairing = st.conn.kind === "pairing";
    this.nav.hidden = pairing;
    if (pairing) return;
    const cur = this.route.name === "plugin" ? "plugins" : this.route.name;
    const items: [string, string, string, number][] = [
      ["plugins", "Plugins", "gamepad", 0],
      ["store", "Store", "download", 0],
      ["updates", "Updates", "refresh", st.updates],
      ["settings", "Settings", "settings", 0],
      ["health", "Health", "info", 0],
    ];
    mount(
      this.nav,
      items.map(([name, label, ic, count]) =>
        h(
          "a",
          { attrs: { href: `#/${name}`, "aria-current": cur === name ? "page" : null, "data-testid": `nav-${name}` } },
          icon(ic),
          h("span", null, label),
          count > 0 ? h("span", { class: "nav-badge", attrs: { "aria-label": `${count} available` } }, String(count)) : null,
        ),
      ),
    );
  }

  private go(route: Route): void {
    const st = this.state.get().conn;
    if (this.lan && st.kind === "pairing" && route.name !== "pair") route = { name: "pair" };
    this.route = route;
    const old = this.screen;
    this.screen = null;
    this.guard(() => old?.destroy?.());
    // A screen that throws while it is built (data it cannot draw) is replaced by a notice; the
    // rest of the page, the navigation included, keeps working.
    let screen: Screen;
    try {
      screen = this.screensFor(route)(this, route);
    } catch (e) {
      console.error(e);
      screen = this.brokenScreen(route);
    }
    this.screen = screen;
    mount(this.main, screen.el);
    this.shell.classList.toggle("app-pair", route.name === "pair");
    this.renderNav();
    if (this.client.current.kind === "open") this.guard(() => screen.onSession?.());
    window.scrollTo({ top: 0 });
  }

  /** Run a screen callback; an exception becomes a notice in place of that screen. */
  private guard(fn: () => void): void {
    try {
      fn();
    } catch (e) {
      console.error(e);
      const broken = this.screen;
      if (!broken || broken.el.dataset["testid"] === "screen-error") return;
      this.screen = null;
      try {
        broken.destroy?.();
      } catch {
        /* already failing */
      }
      this.screen = this.brokenScreen(this.route);
      mount(this.main, this.screen.el);
    }
  }

  private brokenScreen(route: Route): Screen {
    const el = h(
      "section",
      { class: "screen", attrs: { "data-testid": "screen-error" } },
      h("h1", null, "This screen could not be drawn"),
      notice(
        "bad",
        "Bathysphere sent something this page does not understand",
        h("p", null, "The other screens still work. Try again, or reload the page."),
        button("Try again", () => {
          void this.reloadPlugins().then(() => this.go(route));
        }),
      ),
    );
    return { el };
  }
}

/** A short human message for a failed call. */
export function errorText(e: unknown): string {
  if (e instanceof HostError) {
    switch (e.code) {
      case "EDISCONNECTED":
        return "Not connected to Bathysphere.";
      case "ETIMEDOUT":
        return "Bathysphere did not answer in time.";
      case "EPERM":
        return e.local ? `Not from this device: ${e.message}.` : `Not allowed: ${e.message}`;
      case "EBUSY":
        return `Busy: ${e.message}`;
      case "ERATE":
        return "Too many requests; wait a moment and try again.";
      default:
        return e.message || e.code;
    }
  }
  return e instanceof Error ? e.message : String(e);
}
