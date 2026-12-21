// SPDX-License-Identifier: GPL-2.0-or-later
// @layer L3
// shim-l3's start (SPEC §7.3): take the port the live L2 shim handed out (hostd calls
// `start(this.l3port(), boot)` on the shim's handler), check the boot object hostd passed
// (`{clstamp, bundler, pack}`: the anchor packs that apply to the running build), resolve the
// chosen pack over the live page, report `l3.health` per point, and run the points that passed:
// the game-page section, the Quick Access tab, library context-menu entries and route pages, all
// drawn by the in-Steam renderer. Everything is torn down when the port closes (the shim stopped): roots
// unmounted, wrappers restored, observers and timers stopped.
import { inputContractProblem } from "./constants";
import { Elements, reportElements } from "./elements";
import { Health } from "./health";
import { Host, isPort } from "./host";
import { blobApi, Media } from "./media";
import { choosePack, type Era } from "./pack";
import { ContextMenuPoint } from "./points/contextmenu";
import { HomePoint } from "./points/home";
import { GamePagePoint } from "./points/gamepage";
import { QamPoint } from "./points/qam";
import { RoutePoint } from "./points/route";
import { SteamReact } from "./react";
import { ViteRegistry, type ViteEnv } from "./registry/vite";
import { Slicer, type ModuleSystem } from "./registry/types";
import { WebpackRegistry, webpackChunks } from "./registry/webpack";
import { resolve, selectorClasses, type Resolution } from "./resolver";
import { clearOffRules } from "./render/budget";
import { elementKit, untrackMoves, type ElementKit } from "./render/elements";
import { slotKit, type SteamComponents } from "./render/slot";
import { mainDocument, mainWindows } from "./steamwin";
import { parseMounts, Surfaces } from "./surfaces";
import { steamTokens } from "./theme";
import { get, isBag, isObject, Log, realClock, type Clock } from "./util";

export const VERSION = "0.1.0";
const CLSTAMP_RE = /^[0-9]{1,12}$/;

export interface L3Env {
  root: unknown;
  clock: Clock;
  /** Vite chunk access (tests replace it). */
  vite?: Partial<ViteEnv>;
}

export interface Boot {
  clstamp: string;
  bundler: Era;
  packs: unknown[];
}

/** Check hostd's boot object (strict: exactly `clstamp`, `bundler`, `pack`). */
export function parseBoot(boot: unknown): Boot | string {
  if (!isObject(boot)) return "the boot object is missing (placeholder not replaced?)";
  const extra = Object.keys(boot).filter((k) => !["clstamp", "bundler", "pack"].includes(k));
  if (extra.length) return `unknown boot field(s) ${extra.sort().join(", ")}`;
  const { clstamp, bundler, pack } = boot;
  if (typeof clstamp !== "string" || !CLSTAMP_RE.test(clstamp)) return "boot.clstamp must be a CLSTAMP";
  if (bundler !== "webpack" && bundler !== "vite") return "boot.bundler must be webpack or vite";
  if (!isObject(pack) && !Array.isArray(pack)) return "boot.pack must be an anchor pack (or a list of them)";
  return { clstamp, bundler, packs: Array.isArray(pack) ? pack : [pack] };
}

/** The bundler era of the running client (anchors/README.md). */
export function detectBundler(root: unknown): Era | null {
  if (webpackChunks(root)) return "webpack";
  const doc = get(root, "document") as Document | undefined;
  try {
    if (doc && doc.querySelector('script[type="module"]')) return "vite";
  } catch {
    // ignore
  }
  return null;
}

/** The page's CLSTAMP (`window.CLSTAMP` / `globalThis.CLSTAMP`). */
export function pageClstamp(root: unknown): string | null {
  const c = get(root, "CLSTAMP");
  return typeof c === "string" && CLSTAMP_RE.test(c) ? c : typeof c === "number" && Number.isSafeInteger(c) ? String(c) : null;
}

export class L3 {
  readonly log = new Log();
  readonly health: Health;
  readonly media: Media;
  readonly surfaces: Surfaces;
  res: Resolution | null = null;
  gamePage: GamePagePoint | null = null;
  qam: QamPoint | null = null;
  menu: ContextMenuPoint | null = null;
  home: HomePoint | null = null;
  route: RoutePoint | null = null;
  /** The element look (§6.8, §6.9), while the `elements` point is up. */
  elements: { kit: ElementKit; E: Elements } | null = null;
  private stopped = false;
  private mountsSeen: unknown = null;
  /**
   * The pack among hostd's that shim-l3 takes (chosen at start, for the bundler hostd names: a
   * page of another bundler fails the resolver before the pack is used); null without a boot.
   */
  readonly choice: ReturnType<typeof choosePack> | null;

  constructor(
    readonly env: L3Env,
    readonly host: Host,
    readonly boot: Boot | string,
  ) {
    this.choice = typeof boot === "string" ? null : choosePack(boot.packs, boot.bundler, boot.clstamp);
    this.health = new Health(host);
    // blob: URLs from shim-l3's own context, which outlives Steam's windows: the desktop window closes when Big
    // Picture opens, and Big Picture may close and open again (else the icons are gone)
    this.media = new Media(host, blobApi(null), (plugin, ref) => {
      this.surfaces.refreshPlugin(plugin, ref);
      this.qam?.refresh(plugin);
      this.route?.refresh(plugin);
    });
    this.surfaces = new Surfaces({
      host,
      media: this.media,
      log: this.log,
      tokens: () => this.tokens(),
      textEntry: (field, done) => this.textEntry(field, done),
      elements: () => this.elements,
      mainWindow: () => mainWindows(this.env.root)[0] ?? null,
      sheet: (win, bridge, cancel) => this.kit?.openSheet(win, bridge, cancel) ?? null,
    });
    host.on("l3.mounts", (p) => this.onMounts(p));
    host.on("route.open", (p) => this.route?.open(p));
    host.on("route.close", (p) => this.route?.close(p));
    host.on("sideMenus.close", () => this.route?.closeSideMenus());
    host.onClose(() => this.stop());
  }

  private kit: ReturnType<typeof slotKit> | null = null;

  private tokens(): Record<string, string> {
    const doc = mainDocument(this.env.root);
    const cls = (id: string): string | undefined => this.res?.value<string>(id);
    return steamTokens(doc?.body ?? null, { dialogButton: cls("theme.dialogButton"), gpfocus: cls("theme.gpfocus") }) as Record<string, string>;
  }

  private textEntry(field: Parameters<NonNullable<ReturnType<typeof slotKit>["openTextEntry"]>>[1], done: (v: string | null) => void): boolean {
    const win = mainWindows(this.env.root)[0];
    return !!this.kit && !!win && this.kit.openTextEntry(win, field, done);
  }

  /** Resolve the pack and start the points. */
  async run(): Promise<void> {
    const boot = this.boot;
    if (typeof boot === "string") return this.resolverFailed(boot);
    const era = detectBundler(this.env.root);
    if (era === null) return this.resolverFailed("cannot tell Steam's bundler (no webpackChunksteamui, no module scripts)");
    if (era !== boot.bundler) return this.resolverFailed(`build mismatch: hostd says ${boot.bundler}, the page is ${era}`);
    const page = pageClstamp(this.env.root);
    if (page !== null && page !== boot.clstamp) return this.resolverFailed(`build mismatch: hostd says CLSTAMP ${boot.clstamp}, the page ${page}`);
    const chosen = this.choice!;
    if ("error" in chosen) return this.resolverFailed(chosen.error);
    const modules = this.modules(era);
    if (!modules) return this.resolverFailed(era === "webpack" ? "the webpack module registry is not reachable" : "the Vite chunks are not reachable");
    const clock = this.env.clock;
    const slicer = new Slicer(() => clock.now(), () => new Promise<void>((r) => void clock.setTimeout(r, 0)));
    const root = this.env.root;
    const res = await resolve(chosen.pack, {
      era,
      modules,
      slicer,
      styleClasses: async () => {
        const docs = [get(root, "document") as Document | undefined, mainDocument(root) ?? undefined].filter((d): d is Document => isBag(d));
        return selectorClasses([...new Set(docs)]);
      },
    });
    if (this.stopped) return;
    this.res = res;
    // resolver self-test: the core lookups and the input contract
    const react = res.get("core.react");
    if (!react || react.status !== "resolved") return this.resolverFailed(`core.react ${react?.status ?? "missing"}${react?.reason ? ` (${react.reason})` : ""}`);
    const R = SteamReact.from(res.value("core.react"), res.value("core.reactDom"), res.value("core.reactDomClient"));
    if (!R) return this.resolverFailed("core.react is not a usable React");
    const input = inputContractProblem();
    if (input) return this.resolverFailed(input);
    const notes = [...res.notes()];
    const themeBad = Object.keys(res.pack.points).includes("themes") && !res.point("themes").ok ? res.point("themes").reason : undefined;
    if (themeBad) notes.push(`theme tokens use the renderer's defaults (${themeBad})`);
    this.health.set("resolver", true, notes.length ? `degraded: ${notes.join("; ")}` : undefined);
    this.health.set("media", !!blobApi(null), undefined);
    const comps: SteamComponents = {
      Focusable: res.value("renderer.focusable"),
      DialogButton: res.value("renderer.dialogButton"),
      TextField: res.value("renderer.textField"),
      ModalRoot: res.value("renderer.modalRoot"),
      showModal: res.value("renderer.showModal"),
    };
    const kitFor = (): ReturnType<typeof slotKit> | null => {
      if (!comps.Focusable || !R.Component) return null;
      this.kit ??= slotKit(R, comps, () => this.elements?.kit ?? null);
      return this.kit;
    };
    this.elements = this.startElements(res, R);
    const common = { root, clock, res, R, health: this.health, log: this.log };
    const kit = kitFor();
    // the points
    if (kit) {
      this.gamePage = new GamePagePoint({ ...common, kit, surfaces: this.surfaces });
      this.qam = new QamPoint({ ...common, kit, surfaces: this.surfaces, media: this.media });
      this.route = new RoutePoint({ ...common, kit, surfaces: this.surfaces, media: this.media });
      this.gamePage.start();
      this.qam.start();
      this.route.start();
    } else {
      for (const p of ["gamePage", "quickAccessTab", "route"] as const) this.health.set(p, false, "renderer.focusable is not usable");
    }
    this.menu = new ContextMenuPoint({ ...common, host: this.host });
    this.menu.start();
    this.home = new HomePoint(common);
    this.home.start();
    if (this.mountsSeen) this.onMounts(this.mountsSeen);
  }

  /**
   * The `elements` point (§7.3): a pack without it pauses it (hostd sends §6 trees; nothing is
   * reported, as there is nothing of this build to pause), else its self-test reports it.
   */
  private startElements(res: Resolution, R: SteamReact): { kit: ElementKit; E: Elements } | null {
    if (!res.pack.points["elements"]) return null;
    if (!res.value("renderer.focusable")) {
      this.health.set("elements", false, "renderer.focusable is not usable");
      return null;
    }
    const E = new Elements(res, res.value("renderer.showModal"), (plugin, ref) => this.media.resolve(plugin, ref), res.value("contextMenu.show"));
    const doc = mainDocument(this.env.root) ?? (get(this.env.root, "document") as Document);
    return reportElements(this.health, doc, E) ? { kit: elementKit(R, E), E } : null;
  }

  private modules(era: Era): ModuleSystem | null {
    const root = this.env.root;
    if (era === "webpack") return WebpackRegistry.from(root);
    const doc = get(root, "document") as Document | undefined;
    if (!isBag(doc)) return null;
    const perf = get(root, "performance");
    const f = get(root, "fetch");
    const v = this.env.vite ?? {};
    return new ViteRegistry({
      doc: v.doc ?? doc,
      resources:
        v.resources ??
        (() => {
          try {
            const g = get(perf, "getEntriesByType");
            const list = typeof g === "function" ? (Reflect.apply(g, perf, ["resource"]) as { name: unknown; initiatorType: unknown }[]) : [];
            // scripts and preloads only: our own fetch() of a chunk's text is no sign the page loaded it
            return list.filter((e) => e.initiatorType === "script" || e.initiatorType === "link").map((e) => e.name).filter((n): n is string => typeof n === "string");
          } catch {
            return [];
          }
        }),
      fetchText:
        v.fetchText ??
        (async (url) => {
          if (typeof f !== "function") return null;
          const r = (await Reflect.apply(f, root, [url, { credentials: "same-origin" }])) as Response;
          return r.ok ? await r.text() : null;
        }),
      importModule: v.importModule ?? ((url) => import(/* @vite-ignore */ url)),
    });
  }

  private resolverFailed(reason: string): void {
    this.log.add(`resolver: ${reason}`);
    this.health.set("resolver", false, reason);
  }

  private onMounts(p: unknown): void {
    this.mountsSeen = p;
    const mounts = parseMounts(p);
    if (!mounts) {
      this.log.add("ignored an invalid l3.mounts push");
      return;
    }
    this.gamePage?.setMounts(mounts);
    this.qam?.setMounts(mounts);
    this.menu?.setMounts(mounts);
    this.route?.setMounts(mounts);
    this.home?.setMounts(mounts);
  }

  stop(): void {
    if (this.stopped) return;
    this.stopped = true;
    this.gamePage?.stop();
    this.qam?.stop();
    this.menu?.stop();
    this.route?.stop();
    this.home?.stop();
    this.surfaces.closeAll();
    this.elements?.E.styles.clear();
    untrackMoves();
    clearOffRules();
    this.media.destroy();
  }

  get isStopped(): boolean {
    return this.stopped;
  }
}

/**
 * The bundle's entry: start shim-l3 for this injection. Returns a short status string and the
 * index in `boot.pack` of the pack it took (null when it took none), which hostd's health names
 * (the value goes back to hostd by value). Nothing is put on `window`.
 */
export function startL3(port: unknown, boot: unknown, env?: Partial<L3Env>): { status: string; pack: number | null; l3: L3 | null } {
  const root = env?.root ?? globalThis;
  // The shim hands its port out once per injection: a second start in one injection gets null.
  if (!isPort(port)) return { status: "inert: no port", pack: null, l3: null };
  const host = new Host(port);
  const win = (get(root, "window") ?? root) as (Window & typeof globalThis) | null;
  const l3 = new L3({ root, clock: env?.clock ?? realClock(isBag(win) ? win : null), ...(env?.vite ? { vite: env.vite } : {}) }, host, parseBoot(boot));
  void l3.run().catch((e) => l3.health.set("resolver", false, `internal error: ${String((e as Error)?.message ?? e)}`));
  const pack = l3.choice && "index" in l3.choice ? l3.choice.index : null;
  return { status: `bathysphere shim-l3 ${VERSION}: started`, pack, l3 };
}
