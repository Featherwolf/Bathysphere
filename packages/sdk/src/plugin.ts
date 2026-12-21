// SPDX-License-Identifier: MIT
/**
 * `definePlugin`: registers the plugin with the runtime bridge and answers the host's invokes
 * (SPEC §5.2): `activate`, `deactivate`, `render`, `ui.event`, `surface.closed`, `event`,
 * `command`, `menu`, `settings.changed`.
 *
 * Surface instances: the host keeps one instance per panel / quick access tab and one per
 * (game-page section, appid), each with an `inst` number unique per sandbox run; `render`,
 * `ui.event`, `surface.closed` and tree pushes carry it. A modal (`ui.modal.open`) is an instance of
 * surface `"modal"` named by its modal id, without `inst`.
 *
 * Rendering serializes the returned tree; handler functions become `"h:<n>"` ids that are fresh for
 * every render. `ui.event` resolves the id against the instance's current tree and the tree before
 * it (so a press that raced a re-render still lands), like the host. A handler that throws is
 * answered with the error's §5.2 `code` when it has one (a `HostError`), else `EPLUGIN`; it never
 * takes the dispatcher down.
 */
import { getBridge, peekBridge, type BathysBridge, type LogLevel } from "./bridge.js";
import { HostError, InvokeError, isErrorCode, isHostError, safeString, toHostError, type ErrorCode } from "./errors.js";
import { dispatchEvent, markDispatcherDefined } from "./events.js";
import { isRecord } from "./internal/json.js";
import type { Element, HandlerId, WireNode } from "./ui/nodes.js";
import { serializeTree, type AnyHandler } from "./ui/serialize.js";
import { treeContextFromManifest, type TreeContext } from "./ui/validate.js";
import type { AppCtx, GameCtx, InvokeSurface, Layers, Manifest, SettingValue, Settings, SurfaceKind } from "./types.js";
import { SURFACE_KINDS } from "./types.js";

export type MaybePromise<T> = T | Promise<T>;

/** Names an open surface instance: what `ui.modal.open` and `ui.refresh` take. A render ctx is one. */
export interface SurfaceRef {
  readonly surface: SurfaceKind;
  readonly id: string;
  /** The instance number the host sent with `render` (§5.2). */
  readonly inst: number;
}

/** Passed to every render function. */
export interface SurfaceContext extends SurfaceRef {
  /**
   * Re-renders this surface instance and pushes the new tree to the host. Resolves `true` if a
   * tree was pushed, `false` if the instance is closed or rendering failed (the error is logged).
   * Never rejects, so it is safe to call from timers.
   */
  refresh(): Promise<boolean>;
}

/** A panel: `appid` is the game page on screen, else the running game, else absent (§5.2). */
export interface PanelContext extends SurfaceContext, Readonly<AppCtx> {
  readonly surface: "panel";
}

/** A Quick Access tab: `appid` as for panels. */
export interface QuickAccessTabContext extends SurfaceContext, Readonly<AppCtx> {
  readonly surface: "quickAccessTab";
}

/** A route (Phase D): a full page in Steam; `appid` as for panels. */
export interface RouteContext extends SurfaceContext, Readonly<AppCtx> {
  readonly surface: "route";
}

/** A game-page section: one instance per game, with the game's `{appid, name, isShortcut, installed}`. */
export interface GamePageSectionContext extends SurfaceContext, Readonly<GameCtx> {
  readonly surface: "gamePageSection";
}

/** A store-page section (host API 1.2): drawn on a game's page in Steam's store, with the game's ctx. */
export interface StorePageSectionContext extends SurfaceContext, Readonly<GameCtx> {
  readonly surface: "storePageSection";
}

export interface ActivateContext {
  /** Settings values at activation. */
  readonly settings: Settings;
  readonly manifest: Manifest | undefined;
  readonly layers: Layers | undefined;
  /** BCP 47 tag (`pt-BR`). */
  readonly locale: string | undefined;
  /** Steam's language name (`brazilian`), when known. */
  readonly steamLanguage: string | undefined;
}

/** A command's ctx: the game on screen or running, if any. */
export type CommandContext = Readonly<AppCtx>;

/** A library context menu entry's ctx: the game the menu was opened on. */
export type MenuContext = Readonly<GameCtx>;

export interface SettingsChange {
  key: string;
  value: SettingValue;
  /** All settings after the change. */
  settings: Settings;
}

export type RenderFunction<C extends SurfaceContext> = (ctx: C) => MaybePromise<Element>;

/** Passed to a modal's render function. */
export interface ModalContext {
  readonly surface: "modal";
  /** `m:<n>`; `undefined` during the first render (before the host opened the modal). */
  readonly modalId: string | undefined;
  /** Re-renders the modal and pushes its tree (`false` if it is closed or rendering failed). */
  refresh(): Promise<boolean>;
  /** Closes the modal (`ui.modal.close`). */
  close(): Promise<void>;
}

export type ModalRender = (ctx: ModalContext) => MaybePromise<Element>;

/** An open (or closed) modal from `host.ui.modal.open`. */
export interface ModalHandle {
  /** The modal id, `m:<n>`. */
  readonly id: string;
  /** False once the modal closed (B, `close()`, the parent surface closing, deactivate). */
  readonly isOpen: boolean;
  /** Resolves when the modal closes. */
  readonly closed: Promise<void>;
  refresh(): Promise<boolean>;
  close(): Promise<void>;
}

export interface PluginDefinition {
  /** Called once the sandbox is up, before any surface is rendered (5 s timeout). */
  activate?(ctx: ActivateContext): MaybePromise<void>;
  /** Called before the sandbox stops (idle, disable, shutdown; 2 s timeout). */
  deactivate?(): MaybePromise<void>;
  /** `contributes.panels` render functions, by id. */
  panels?: Record<string, RenderFunction<PanelContext>>;
  /** `contributes.gamePageSections` render functions, by id. */
  gamePageSections?: Record<string, RenderFunction<GamePageSectionContext>>;
  /** `contributes.storePageSections` render functions, by id. */
  storePageSections?: Record<string, RenderFunction<StorePageSectionContext>>;
  /** `contributes.quickAccessTabs` render functions, by id. */
  quickAccessTabs?: Record<string, RenderFunction<QuickAccessTabContext>>;
  /** `contributes.routes` render functions, by id (Phase D). */
  routes?: Record<string, RenderFunction<RouteContext>>;
  /** `contributes.commands` handlers, by id. */
  commands?: Record<string, (ctx: CommandContext) => MaybePromise<void>>;
  /** `contributes.libraryContextMenu` handlers, by id. */
  menus?: Record<string, (ctx: MenuContext) => MaybePromise<void>>;
  /** A setting changed (in the host's settings form or a `setting` node). */
  onSettingsChanged?(change: SettingsChange): MaybePromise<void>;
  /**
   * Re-render open surfaces and modals after UI handlers, commands, menu actions and settings
   * changes (default `true`). Event listeners and timers call `refresh()` themselves.
   */
  autoRefresh?: boolean;
}

export interface OpenSurface {
  surface: InvokeSurface;
  /** Contribution id, or the modal id for a modal. */
  id: string;
  /** Instance number (absent for modals). */
  inst: number | undefined;
  /** Ctx the host passed with the last `render` (`{}`, `{appid}` or the game ctx). */
  ctx: Record<string, unknown>;
}

export interface PluginHandle {
  readonly definition: PluginDefinition;
  /** Latest settings values (from `activate` and `settings.changed`). */
  readonly settings: Settings;
  /** See {@link refresh}. */
  refresh(surface?: InvokeSurface, id?: string): Promise<boolean>;
  /** Surface instances and modals rendered and not yet closed. */
  openSurfaces(): OpenSurface[];
  /** The invoke handler registered with the bridge (useful for custom hosts and tests). */
  dispatch(method: string, params: unknown): Promise<unknown>;
}

const DEF_KEY: Readonly<Record<SurfaceKind, "panels" | "gamePageSections" | "storePageSections" | "quickAccessTabs" | "routes">> = {
  panel: "panels",
  gamePageSection: "gamePageSections",
  storePageSection: "storePageSections",
  quickAccessTab: "quickAccessTabs",
  route: "routes",
};

const MAX_ERROR_MESSAGE = 4096;
/** `__bathys.version` this SDK is written for (SPEC §5.2). */
const BRIDGE_VERSION = 1;

interface ModalState {
  modalId: string | undefined;
  closeRequested: boolean;
  resolveClosed: () => void;
  closed: Promise<void>;
}

interface Instance {
  key: string;
  readonly surface: InvokeSurface;
  id: string;
  readonly inst: number | undefined;
  ctx: Record<string, unknown>;
  open: boolean;
  current: Map<HandlerId, AnyHandler>;
  previous: Map<HandlerId, AnyHandler>;
  started: number;
  installed: number;
  lastTree: WireNode | undefined;
  pending: Promise<boolean> | undefined;
  /** Modals: their render function and state. */
  modal?: { render: ModalRender; ctx: ModalContext; state: ModalState };
}

function own<T>(map: Record<string, T> | undefined, key: string): T | undefined {
  return map !== undefined && Object.prototype.hasOwnProperty.call(map, key) ? map[key] : undefined;
}

function isSurfaceKind(value: unknown): value is SurfaceKind {
  return typeof value === "string" && (SURFACE_KINDS as readonly string[]).includes(value);
}

function isInvokeSurface(value: unknown): value is InvokeSurface {
  return value === "modal" || isSurfaceKind(value);
}

function clip(text: string): string {
  return text.length > MAX_ERROR_MESSAGE ? text.slice(0, MAX_ERROR_MESSAGE - 1) + "…" : text;
}

function errorText(err: unknown): string {
  let text: string;
  if (err instanceof Error) text = err.message || err.name || "Error";
  else if (isRecord(err) && typeof err.message === "string") text = err.message;
  else text = safeString(err);
  return clip(text);
}

/** The §5.2 code a thrown value carries (a `HostError` or any `{code}` with a known code), else EPLUGIN. */
function errorCode(err: unknown): ErrorCode {
  if (isHostError(err)) return err.code;
  if (isRecord(err) && isErrorCode(err.code)) return err.code;
  return "EPLUGIN";
}

function validateDefinition(def: PluginDefinition): void {
  if (!isRecord(def)) throw new TypeError("definePlugin() expects an object");
  for (const name of ["activate", "deactivate", "onSettingsChanged"] as const) {
    if (def[name] !== undefined && typeof def[name] !== "function") {
      throw new TypeError(`definePlugin(): "${name}" must be a function`);
    }
  }
  for (const group of ["panels", "gamePageSections", "storePageSections", "quickAccessTabs", "routes", "commands", "menus"] as const) {
    const map = def[group];
    if (map === undefined) continue;
    if (!isRecord(map)) throw new TypeError(`definePlugin(): "${group}" must be an object of functions by id`);
    for (const id of Object.keys(map)) {
      if (typeof (map as Record<string, unknown>)[id] !== "function") {
        throw new TypeError(`definePlugin(): ${group}["${id}"] must be a function`);
      }
    }
  }
  if (def.autoRefresh !== undefined && typeof def.autoRefresh !== "boolean") {
    throw new TypeError('definePlugin(): "autoRefresh" must be a boolean');
  }
}

/** Ids declared in the manifest vs. defined in code; mismatches are logged as warnings. */
function checkAgainstManifest(def: PluginDefinition, manifest: Manifest | undefined, warn: (msg: string) => void): void {
  const contributes = manifest?.contributes;
  if (!isRecord(contributes)) return;
  const pairs: Array<[keyof typeof contributes, keyof PluginDefinition]> = [
    ["panels", "panels"],
    ["gamePageSections", "gamePageSections"],
    ["storePageSections", "storePageSections"],
    ["quickAccessTabs", "quickAccessTabs"],
    ["routes", "routes"],
    ["commands", "commands"],
    ["libraryContextMenu", "menus"],
  ];
  for (const [mKey, dKey] of pairs) {
    const declared = contributes[mKey];
    const ids = new Set<string>(
      Array.isArray(declared) ? declared.map((c: unknown) => (isRecord(c) ? c.id : undefined)).filter((x): x is string => typeof x === "string") : [],
    );
    const defined = isRecord(def[dKey]) ? Object.keys(def[dKey] as object) : [];
    for (const id of ids) {
      if (!defined.includes(id)) warn(`manifest contributes.${String(mKey)} declares "${id}" but definePlugin({ ${dKey} }) has no "${id}"`);
    }
    for (const id of defined) {
      if (!ids.has(id)) warn(`definePlugin({ ${dKey} }) defines "${id}", which manifest contributes.${String(mKey)} does not declare; the host will never call it`);
    }
  }
}

interface Runtime {
  handle: PluginHandle;
  openModal(parent: SurfaceRef, render: ModalRender | Element): Promise<ModalHandle>;
}

function createRuntime(def: PluginDefinition, bridge: BathysBridge): Runtime {
  const instances = new Map<string, Instance>();
  const autoRefresh = def.autoRefresh !== false;
  let settings: Settings = {};
  let handlerCounter = 0;
  let activation: Promise<void> | undefined;
  let treeContext: TreeContext | undefined;

  const nextHandlerId = (): number => ++handlerCounter;
  const surfaceKey = (surface: SurfaceKind, id: string, inst: number | undefined): string =>
    inst === undefined ? `s:${surface}\u0000${id}` : `i:${inst}`;
  const modalKey = (modalId: string): string => `m:${modalId}`;

  const writeLog = (level: LogLevel, ...args: unknown[]): void => {
    try {
      bridge.log(level, ...args);
    } catch {
      // never let logging break dispatch
    }
  };

  const fail = (code: ErrorCode, message: string): InvokeError => new InvokeError(code, message);

  /** The manifest's instruction ids and setting keys, for `instructions` and `setting` nodes. */
  const context = (): TreeContext | undefined => {
    if (treeContext === undefined && isRecord(bridge.manifest)) treeContext = treeContextFromManifest(bridge.manifest);
    return treeContext;
  };

  /**
   * Runs plugin code; anything it throws becomes an InvokeError (and is logged): the error's §5.2
   * code when it carries one, else EPLUGIN.
   */
  const runPlugin = async <T>(fn: () => T | Promise<T>, what: string): Promise<T> => {
    try {
      return await fn();
    } catch (err) {
      if (err instanceof InvokeError) throw err;
      const message = errorText(err);
      const code = errorCode(err);
      const stack = err instanceof Error && typeof err.stack === "string" ? `\n${err.stack}` : "";
      writeLog("error", `${what} failed: ${code === "EPLUGIN" ? "" : `${code}: `}${message}${stack}`);
      throw fail(code, message);
    }
  };

  const param = {
    string(p: Record<string, unknown>, name: string): string {
      const v = p[name];
      if (typeof v !== "string") throw fail("EINVAL", `"${name}" must be a string`);
      return v;
    },
    surface(p: Record<string, unknown>): InvokeSurface {
      const v = p.surface;
      if (!isInvokeSurface(v)) throw fail("EINVAL", `"surface" must be one of ${[...SURFACE_KINDS, "modal"].join(", ")}`);
      return v;
    },
    inst(p: Record<string, unknown>): number | undefined {
      const v = p.inst;
      if (v === undefined) return undefined;
      if (typeof v !== "number" || !Number.isSafeInteger(v) || v < 0) throw fail("EINVAL", '"inst" must be a non-negative integer');
      return v;
    },
    object(p: Record<string, unknown>, name: string): Record<string, unknown> {
      const v = p[name];
      if (v === undefined) return {};
      if (!isRecord(v)) throw fail("EINVAL", `"${name}" must be an object`);
      return v;
    },
  };

  const renderFunction = (surface: SurfaceKind, id: string): RenderFunction<SurfaceContext> => {
    const fn = own(def[DEF_KEY[surface]] as Record<string, RenderFunction<SurfaceContext>> | undefined, id);
    if (typeof fn !== "function") throw fail("EINVAL", `this plugin has no ${surface} "${id}"`);
    return fn;
  };

  const makeContext = (inst: Instance): SurfaceContext =>
    ({
      ...inst.ctx,
      surface: inst.surface as SurfaceKind,
      id: inst.id,
      inst: inst.inst as number,
      refresh: () => scheduleRefresh(inst),
    }) as SurfaceContext;

  /** Renders `inst`; installs its handlers unless a newer render of the same instance finished first. */
  const renderInstance = async (inst: Instance): Promise<{ tree: WireNode; fresh: boolean }> => {
    const seq = ++inst.started;
    const what = inst.modal ? `render of modal ${inst.id || "(opening)"}` : `render of ${inst.surface} "${inst.id}"`;
    let element: Element;
    if (inst.modal) {
      const m = inst.modal;
      element = await runPlugin(() => m.render(m.ctx), what);
    } else {
      const fn = renderFunction(inst.surface as SurfaceKind, inst.id);
      element = await runPlugin(() => fn(makeContext(inst)), what);
    }
    const serialized = await runPlugin(() => serializeTree(element, nextHandlerId, context()), what);
    if (seq < inst.installed && inst.lastTree) return { tree: inst.lastTree, fresh: false };
    inst.previous = inst.current;
    inst.current = serialized.handlers;
    inst.installed = seq;
    inst.lastTree = serialized.tree;
    return { tree: serialized.tree, fresh: true };
  };

  const isLive = (inst: Instance): boolean => inst.open && instances.get(inst.key) === inst;

  const push = (inst: Instance, tree: WireNode): void => {
    if (inst.surface === "modal" || inst.inst === undefined) bridge.pushTree(inst.surface, inst.id, tree);
    else bridge.pushTree(inst.surface, inst.id, tree, inst.inst);
  };

  /** Schedules a re-render + push of `inst`; calls made before it starts share one render. */
  const scheduleRefresh = (inst: Instance): Promise<boolean> => {
    if (inst.pending) return inst.pending;
    const p: Promise<boolean> = Promise.resolve().then(async () => {
      if (inst.pending === p) inst.pending = undefined;
      if (!isLive(inst)) return false;
      try {
        const { tree, fresh } = await renderInstance(inst);
        if (!fresh || !isLive(inst)) return false;
        push(inst, tree);
        return true;
      } catch (err) {
        if (!(err instanceof InvokeError)) {
          // InvokeErrors were already logged by runPlugin.
          writeLog("error", `refresh of ${inst.surface} "${inst.id}" failed: ${errorText(err)}`);
        }
        return false;
      }
    });
    inst.pending = p;
    return p;
  };

  /**
   * Re-renders open surface instances and modals and pushes their trees: all of them, all of one
   * kind, or one id. Resolves `true` if at least one tree was pushed. Never rejects for render errors.
   */
  const refresh = async (surface?: InvokeSurface, id?: string): Promise<boolean> => {
    if (surface !== undefined && !isInvokeSurface(surface)) {
      throw new TypeError(`refresh(): unknown surface "${String(surface)}"`);
    }
    const targets = [...instances.values()].filter(
      (i) => i.open && (surface === undefined || i.surface === surface) && (id === undefined || i.id === id),
    );
    const results = await Promise.all(targets.map(scheduleRefresh));
    return results.some(Boolean);
  };

  const refreshAllIfAuto = async (): Promise<void> => {
    if (autoRefresh) await refresh();
  };

  const closeInstance = (inst: Instance): void => {
    inst.open = false;
    if (instances.get(inst.key) === inst) instances.delete(inst.key);
    inst.modal?.state.resolveClosed();
  };

  /** The instance an invoke names (`surface`, `id`, `inst`), or undefined. */
  const lookup = (p: Record<string, unknown>): { inst: Instance | undefined; surface: InvokeSurface; id: string } => {
    const surface = param.surface(p);
    const id = param.string(p, "id");
    if (surface === "modal") return { inst: instances.get(modalKey(id)), surface, id };
    const n = param.inst(p);
    const inst = instances.get(surfaceKey(surface, id, n));
    // An inst names one instance; it must be the surface and id the host says it is.
    if (inst && (inst.surface !== surface || inst.id !== id)) {
      throw fail("EINVAL", `instance ${String(n)} is ${inst.surface} "${inst.id}", not ${surface} "${id}"`);
    }
    return { inst, surface, id };
  };

  const describeInstance = (surface: InvokeSurface, id: string, n: unknown): string =>
    surface === "modal" ? `modal ${id}` : `${surface} "${id}"${typeof n === "number" ? ` (instance ${n})` : ""}`;

  const handlers: Record<string, (p: Record<string, unknown>) => Promise<unknown>> = {
    async activate(p) {
      settings = isRecord(p.settings) ? (p.settings as Settings) : {};
      const ctx: ActivateContext = {
        settings,
        manifest: bridge.manifest,
        layers: bridge.layers,
        locale: bridge.locale,
        steamLanguage: typeof bridge.steamLanguage === "string" ? bridge.steamLanguage : undefined,
      };
      const run = runPlugin(() => def.activate?.(ctx), "activate");
      activation = run.then(
        () => undefined,
        () => undefined,
      );
      await run;
      return {};
    },

    async deactivate() {
      try {
        await runPlugin(() => def.deactivate?.(), "deactivate");
      } finally {
        for (const inst of [...instances.values()]) closeInstance(inst);
        instances.clear();
        activation = undefined;
      }
      return {};
    },

    async render(p) {
      const surface = param.surface(p);
      if (surface === "modal") throw fail("EINVAL", "render is never sent for a modal (its tree comes with ui.modal.open)");
      const id = param.string(p, "id");
      const n = param.inst(p);
      const ctx = param.object(p, "ctx");
      renderFunction(surface, id); // EINVAL before opening anything
      const key = surfaceKey(surface, id, n);
      let inst = instances.get(key);
      if (inst && (inst.surface !== surface || inst.id !== id)) {
        throw fail("EINVAL", `instance ${String(n)} is ${inst.surface} "${inst.id}", not ${surface} "${id}"`);
      }
      if (!inst) {
        inst = {
          key,
          surface,
          id,
          inst: n,
          ctx,
          open: true,
          current: new Map(),
          previous: new Map(),
          started: 0,
          installed: 0,
          lastTree: undefined,
          pending: undefined,
        };
        instances.set(key, inst);
      } else {
        // Same instance rendered again (a ctx change, ui.refresh, or the host's own re-render).
        inst.ctx = ctx;
        inst.open = true;
      }
      const { tree } = await renderInstance(inst);
      return tree;
    },

    async "ui.event"(p) {
      const { inst, surface, id } = lookup(p);
      const handlerId = param.string(p, "handler");
      if (!inst || !inst.open) throw fail("EINVAL", `${describeInstance(surface, id, p.inst)} is not open`);
      const fn = inst.current.get(handlerId as HandlerId) ?? inst.previous.get(handlerId as HandlerId);
      if (!fn) throw fail("EINVAL", `unknown or expired handler "${handlerId}" for ${describeInstance(surface, id, p.inst)}`);
      await runPlugin(() => fn(p.value), `handler ${handlerId} of ${describeInstance(surface, id, p.inst)}`);
      await refreshAllIfAuto();
      return {};
    },

    async "surface.closed"(p) {
      const { inst } = lookup(p);
      if (inst) closeInstance(inst);
      return {};
    },

    async event(p) {
      const name = param.string(p, "name");
      const payload = p.payload === undefined || p.payload === null ? {} : p.payload;
      await dispatchEvent(name, payload, runPlugin);
      return {};
    },

    async command(p) {
      const id = param.string(p, "id");
      const ctx = param.object(p, "ctx");
      const fn = own(def.commands, id);
      if (typeof fn !== "function") throw fail("EINVAL", `this plugin has no command "${id}"`);
      await runPlugin(() => fn(ctx as CommandContext), `command "${id}"`);
      await refreshAllIfAuto();
      return {};
    },

    async menu(p) {
      const id = param.string(p, "id");
      const ctx = param.object(p, "ctx");
      const fn = own(def.menus, id);
      if (typeof fn !== "function") throw fail("EINVAL", `this plugin has no menu entry "${id}"`);
      await runPlugin(() => fn(ctx as unknown as MenuContext), `menu "${id}"`);
      await refreshAllIfAuto();
      return {};
    },

    async "settings.changed"(p) {
      const key = param.string(p, "key");
      const value = p.value as SettingValue;
      settings = isRecord(p.settings) ? (p.settings as Settings) : { ...settings, [key]: value };
      const change: SettingsChange = { key, value, settings };
      if (def.onSettingsChanged) await runPlugin(() => def.onSettingsChanged!(change), "onSettingsChanged");
      await refreshAllIfAuto();
      return {};
    },
  };

  const dispatch = async (method: string, params: unknown): Promise<unknown> => {
    try {
      if (typeof method !== "string") throw fail("EINVAL", "invoke method must be a string");
      const handler = Object.prototype.hasOwnProperty.call(handlers, method) ? handlers[method] : undefined;
      if (!handler) throw fail("EINVAL", `unknown invoke method "${method}"`);
      if (!isRecord(params)) throw fail("EINVAL", `params of "${method}" must be an object`);
      // Invokes that race an async activate() wait for it (its failure was already reported).
      if (method !== "activate" && activation) await activation;
      return await handler(params);
    } catch (err) {
      if (err instanceof InvokeError) throw err;
      // Not expected (SDK bug or exotic value); still answer instead of crashing.
      throw fail(errorCode(err), errorText(err));
    }
  };

  const openModalImpl = async (parent: SurfaceRef, render: ModalRender | Element): Promise<ModalHandle> => {
    const method = "ui.modal.open";
    if (!isRecord(parent) || !isSurfaceKind(parent.surface) || typeof parent.id !== "string") {
      throw new HostError("EINVAL", `${method}: parent must be an open surface ({surface, id, inst}; pass the render ctx)`, { method });
    }
    if (typeof parent.inst !== "number" || !Number.isSafeInteger(parent.inst) || parent.inst < 0) {
      throw new HostError("EINVAL", `${method}: parent.inst must be the instance number of an open surface`, { method });
    }
    const renderFn: ModalRender = typeof render === "function" ? render : () => render;
    let resolveClosed!: () => void;
    const closed = new Promise<void>((resolve) => {
      resolveClosed = resolve;
    });
    const state: ModalState = { modalId: undefined, closeRequested: false, resolveClosed, closed };
    const inst: Instance = {
      key: "",
      surface: "modal",
      id: "",
      inst: undefined,
      ctx: {},
      open: false,
      current: new Map(),
      previous: new Map(),
      started: 0,
      installed: 0,
      lastTree: undefined,
      pending: undefined,
    };
    const close = async (): Promise<void> => {
      if (state.modalId === undefined) {
        state.closeRequested = true;
        return;
      }
      if (!inst.open) return;
      try {
        await bridge.call("ui.modal.close", { modalId: state.modalId });
      } catch (err) {
        throw toHostError(err, "ui.modal.close");
      }
      closeInstance(inst);
    };
    const ctx: ModalContext = {
      surface: "modal",
      get modalId() {
        return state.modalId;
      },
      refresh: () => (inst.open ? scheduleRefresh(inst) : Promise.resolve(false)),
      close,
    };
    inst.modal = { render: renderFn, ctx, state };

    // First render: plugin errors and invalid trees reject the open (nothing is sent).
    let tree: WireNode;
    try {
      tree = (await renderInstance(inst)).tree;
    } catch (err) {
      if (err instanceof InvokeError) throw new HostError(err.code, err.message, { method, cause: err });
      throw err;
    }
    let result: unknown;
    try {
      result = await bridge.call(method, { surface: parent.surface, id: parent.id, inst: parent.inst, tree });
    } catch (err) {
      throw toHostError(err, method);
    }
    if (!isRecord(result) || typeof result.modalId !== "string") {
      throw new HostError("EINTERNAL", `${method}: malformed result`, { method });
    }
    const modalId = result.modalId;
    state.modalId = modalId;
    inst.id = modalId;
    inst.key = modalKey(modalId);
    inst.open = true;
    instances.set(inst.key, inst);
    if (state.closeRequested) await close();
    return {
      id: modalId,
      get isOpen() {
        return inst.open;
      },
      closed,
      refresh: ctx.refresh,
      close,
    };
  };

  checkAgainstManifest(def, bridge.manifest, (msg) => writeLog("warn", msg));

  const handle: PluginHandle = {
    definition: def,
    get settings() {
      return settings;
    },
    refresh,
    openSurfaces: () =>
      [...instances.values()].filter((i) => i.open).map((i) => ({ surface: i.surface, id: i.id, inst: i.inst, ctx: { ...i.ctx } })),
    dispatch,
  };
  return { handle, openModal: openModalImpl };
}

let current: { bridge: BathysBridge; runtime: Runtime } | undefined;

/**
 * Registers the plugin. Call once, at the top level of `main.js`:
 *
 * ```ts
 * export default definePlugin({
 *   panels: { main: (ctx) => ui.panel({ title: "Hello" }, ui.text("Hi")) },
 * });
 * ```
 */
export function definePlugin(def: PluginDefinition): PluginHandle {
  validateDefinition(def);
  const bridge = getBridge();
  if (typeof bridge.onInvoke !== "function" || typeof bridge.pushTree !== "function") {
    throw new TypeError("globalThis.__bathys lacks onInvoke/pushTree: not a Bathysphere runtime bridge");
  }
  if (bridge.version !== BRIDGE_VERSION) {
    try {
      bridge.log("warn", `@bathysphere/sdk expects bridge version ${BRIDGE_VERSION}, the runtime reports ${String(bridge.version)}`);
    } catch {
      // ignore
    }
  }
  if (current && current.bridge === bridge) {
    throw new Error("definePlugin() was already called: a plugin defines itself once");
  }
  const runtime = createRuntime(def, bridge);
  current = { bridge, runtime };
  markDispatcherDefined();
  bridge.onInvoke((method, params) => runtime.handle.dispatch(method, params));
  return runtime.handle;
}

/**
 * Re-renders open surfaces and modals and pushes the new trees (`__bathys.pushTree`): `refresh()`
 * for all, `refresh("panel")` for one kind, `refresh("panel", "main")` for every instance of one
 * contribution. Resolves `true` if at least one tree was pushed; render errors are logged, not thrown.
 */
export function refresh(surface?: InvokeSurface, id?: string): Promise<boolean> {
  return current ? current.runtime.handle.refresh(surface, id) : Promise.resolve(false);
}

/** The handle returned by `definePlugin`, if it has been called. */
export function currentPlugin(): PluginHandle | undefined {
  return current?.runtime.handle;
}

/** @internal `host.ui.modal.open`: needs `definePlugin` (the modal's events come through its dispatcher). */
export async function openModal(parent: SurfaceRef, render: ModalRender | Element): Promise<ModalHandle> {
  const bridge = peekBridge();
  if (!bridge) throw new HostError("ENOTSUP", "ui.modal.open: no Bathysphere runtime bridge", { method: "ui.modal.open" });
  if (!current || current.bridge !== bridge) {
    throw new HostError("EINVAL", "ui.modal.open: call definePlugin() first (the modal's events reach the plugin through it)", {
      method: "ui.modal.open",
    });
  }
  return current.runtime.openModal(parent, render);
}
