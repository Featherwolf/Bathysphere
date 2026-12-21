// SPDX-License-Identifier: MIT
/**
 * What `@decky/ui`, `@decky/api`, `decky-frontend-lib` and `react-dom` resolve to in a
 * `bathys-plugin build --decky` bundle (SPEC §5.6): every name the plugins of Decky's database import.
 * Written from the names, signatures and behaviour those plugins rely on, never from Decky's code.
 */
import { cloneElement, createContext, createElement, forwardRef, isValidElement, useContext, useSyncExternalStore } from "react";
import { appDetails } from "./library.js";
import { bg, bridge, broker, components, Elements, inSlot, mount, opt, text, unmount, unsupported, update, type Inst, type Root } from "./renderer.js";
import { FINDS_NOTHING, UNSUPPORTED } from "./unsupported.js";

const noop = () => {};

/** The React content in a `type` component's props, each as a slot named by its path (`label`, `rgOptions/2/label`; §6.8 rule 2). */
function slots(type: string, p: object, path = "", out: unknown[] = [], depth = 0): unknown[] {
  for (const [k, v] of Object.entries(p)) {
    const at = path ? `${path}/${k}` : k;
    if (at === "children") continue;
    if (inSlot(type, at, v)) out.push(createElement("#slot", { key: at, slot: at }, v));
    else if (v && typeof v === "object" && depth < 8) slots(type, v, at, out, depth + 1);
  }
  return out;
}

/**
 * The component `name`. Called without a ref, as in `DialogButton.render({}).type`, it gives Steam's button without its
 * look, which plugins get this way.
 */
function component(name: string) {
  const c = forwardRef((...[p, ...ref]: any[]) =>
    // On an element-tree root its children always come first in one list, so a slot appearing remounts nothing.
    ref.length ? createElement(name, { ...p, ref: ref[0], ...(useContext(Elements) && { children: [p.children, ...slots(name, p)] }) }) : createElement(PlainButton),
  );
  components.add(c);
  return c;
}
const PlainButton = component("Button");

/**
 * Components: host types of their own name. The renderer draws those §5.6 maps; any other draws its children. On an
 * element-tree root they draw the React content of their props in slots too.
 */
export const {
  AppAchievements, AppDetails, AppLifetimeNotification, AppOverview, Button, ButtonItem, ButtonItemProps,
  ButtonProps, ColorPickerModal, ConfirmModal, ConfirmModalProps, ControlsList, DialogBody, DialogBodyText,
  DialogButton, DialogButtonPrimary, DialogButtonProps, DialogButtonSecondary, DialogCheckbox, DialogCheckboxProps,
  DialogControlsSection, DialogControlsSectionHeader, DialogFooter, DialogHeader, DialogLabel, DialogSubHeader,
  Dropdown, DropdownItem, DropdownItemProps, DropdownOption, DropdownProps, EHIDKeyboardKey, ELibraryAssetType,
  EResult, ESuspendResumeProgressState, EThirdPartyControllerConfiguration, EUIMode, Export, Field, FieldProps,
  FilePickerRes, FileSelectionType, Focusable, FocusableProps, FooterLegendProps, GamepadEvent,
  GamepadEventDetail, ItemProps, LifetimeNotification, Marquee, Menu, MenuGroup, MenuGroupProps,
  MenuItem, MenuItemProps, ModalPosition, ModalRoot, ModalRootProps, Module, MultiDropdownOption,
  NavEntryPositionPreferences, NotchLabel, Panel, PanelSection, PanelSectionProps, PanelSectionRow, Patch,
  PatchOptions, ProgressBar, ProgressBarItem, ProgressBarWithInfo, QuickAccessTab, ReactRouter, ReorderableEntry,
  ReorderableList, RoutePatch, Screenshot, ScreenshotNotification, ScrollPanel, ScrollPanelGroup, ServerAPI,
  ServerResponse, ShowModalResult, SideMenu, SidebarNavigation, SidebarNavigationPage, SimpleModal,
  SingleDropdownOption, SliderField, SliderFieldProps, Spinner, SteamAppOverview, SteamSpinner, SuspendProgress,
  SuspensefulImage, SystemInfo, Tab, Tabs, TabsProps, TextField, TextFieldProps, ToastData, ToastNotification,
  Toaster, Toggle, ToggleField, ToggleFieldProps, ToggleProps, Unregisterable, WindowRouter,
} = new Proxy({}, { get: (_, name: string) => component(name) }) as Record<string, any>;

/** Steam's icons by name, which can't be looked up: each draws nothing. */
const NoIcon = () => null;
export const IconsModule = new Proxy({}, { get: () => NoIcon }) as Record<string, any>;

/** Steam's gamepad buttons, numbered as @decky/ui's public typings number them (a gamepad event's `detail.button`). */
export const GamepadButton = Object.fromEntries(
  "INVALID OK CANCEL SECONDARY OPTIONS BUMPER_LEFT BUMPER_RIGHT TRIGGER_LEFT TRIGGER_RIGHT DIR_UP DIR_DOWN DIR_LEFT DIR_RIGHT SELECT START LSTICK_CLICK RSTICK_CLICK LSTICK_TOUCH RSTICK_TOUCH LPAD_TOUCH LPAD_CLICK RPAD_TOUCH RPAD_CLICK REAR_LEFT_UPPER REAR_LEFT_LOWER REAR_RIGHT_UPPER REAR_RIGHT_LOWER STEAM_GUIDE STEAM_QUICK_MENU"
    .split(" ")
    .flatMap((name, n) => [[name, n], [n, name]]),
);

/** Decky's class maps: for each key the class token `bs-<map>-<key>` (§6.8 rule 8), which shim-l3 maps to Steam's class name. */
export const {
  achievementClasses, appDetailsClasses, appDetailsHeaderClasses, basicAppDetailsSectionStylerClasses,
  gamepadContextMenuClasses, gamepadDialogClasses, gamepadSliderClasses, gamepadTabbedPageClasses,
  libraryAssetImageClasses, mainMenuAppRunningClasses, playSectionClasses, quickAccessControlsClasses,
  quickAccessMenuClasses, scrollPanelClasses, staticClasses,
} = new Proxy({}, {
  get: (_, map: string) => new Proxy({}, { get: (__, key) => (typeof key === "string" && /^\w+$/.test(key) ? `bs-${map}-${key}` : undefined) }),
}) as Record<string, Record<string, string>>;

/** Not provided yet (§5.6): calling one throws ENOTSUP. */
export const {
  afterPatch, beforePatch, callOriginal, classMap, createModuleMapping, createPortal, createReactTreePatcher,
  fakeRenderComponent, findSP, getFocusNavController, getGamepadNavigationTrees, getReactRoot, openFilePicker,
  removeHookStubs, replacePatch, wrapReactType,
} = Object.fromEntries(UNSUPPORTED.map((n) => [n, unsupported(n)])) as Record<(typeof UNSUPPORTED)[number], (...args: unknown[]) => never>;

/** Steam's modules are not in the sandbox (§5.6): a search of them finds nothing. */
export const {
  findClass, findClassModule, findModule, findModuleByExport, findModuleChild, findModuleDetailsByExport,
  findModuleExport, findVar,
} = Object.fromEntries(FINDS_NOTHING.map((n) => [n, () => undefined])) as Record<(typeof FINDS_NOTHING)[number], (...args: unknown[]) => undefined>;

/**
 * The first object in `tree`, depth first, that `filter` accepts (§5.6): `tree` itself, then the values of the keys
 * `opts.walkable` names (every key by default; every item of an array) but those in `opts.ignore`. Each object is
 * visited once, and the search keeps its own stack, so a long chain of siblings cannot overflow the runtime's.
 */
export function findInTree(tree: unknown, filter: (node: any) => boolean, opts: { walkable?: string[] | null; ignore?: string[] } = {}): any {
  const seen = new Set<object>();
  const stack: unknown[] = [tree];
  while (stack.length > 0) {
    const node = stack.pop();
    if (node === null || typeof node !== "object" || seen.has(node)) continue;
    seen.add(node);
    if (!Array.isArray(node) && filter(node)) return node;
    const keys = Array.isArray(node) ? Object.keys(node) : (opts.walkable ?? Object.keys(node)).filter((k) => !opts.ignore?.includes(k));
    for (let i = keys.length - 1; i >= 0; i--) stack.push((node as Record<string, unknown>)[keys[i]!]);
  }
  return undefined;
}

/** {@link findInTree} through a React element's or fiber's `props`, `children`, `child` and `sibling`. */
export const findInReactTree = (node: unknown, filter: (node: any) => boolean): any =>
  findInTree(node, filter, { walkable: ["props", "children", "child", "sibling"] });

type Modal = { id?: string; closed?: boolean; root?: Root; el?: unknown; close(): Promise<unknown>; cancel(): void };
/** Set by the loader: the surface instance the user last used (a modal's parent, with its format), the modal, the Quick Access tab. */
export const state = {
  active: undefined as { surface: string; id: string; inst: number; format?: string } | undefined,
  modal: undefined as Modal | undefined,
  quickAccess: false,
  watchers: new Set<() => void>(),
};

export const definePlugin = <T>(fn: T) => fn;
export const sleep = (ms: number) => new Promise<void>((done) => setTimeout(done, ms));
export const joinClassNames = (...names: unknown[]) => names.filter(Boolean).join(" ");

/** `callable(name)(...args)` and `call(name, ...args)`: the backend's method, through `backend.call` (§5.5). */
export const call = (method: string, ...args: unknown[]) => broker("backend.call", { method, args });
export const callable = (method: string) => (...args: unknown[]) => call(method, ...args);

/** Listeners of the backend's events (`backend.event`), by event name. */
export const listeners = new Map<string, Set<(...args: any[]) => unknown>>();
export function addEventListener(event: string, listener: (...args: any[]) => unknown) {
  (listeners.get(event) ?? listeners.set(event, new Set()).get(event)!).add(listener);
  return listener;
}
export const removeEventListener = (event: string, listener: (...args: any[]) => unknown) => void listeners.get(event)?.delete(listener);

export const toaster = {
  toast: (t: Record<string, any>) =>
    bg(
      broker("toasts.show", {
        title: (text(t.title) || bridge().manifest.name).slice(0, 64),
        ...opt("body", text(t.body).slice(0, 300)),
        ...opt("durationMs", t.duration && Math.min(10_000, Math.max(1_000, t.duration))),
      }),
    ),
};

/** A URL as a browser sends it: hostd takes visible ASCII only, and plugins put names with spaces in. */
const encoded = (url: unknown) => `${url}`.trim().replace(/[^\x21-\x7e]+/g, encodeURIComponent);

/** `fetchNoCors`, and the global `fetch`: `net.fetch` (§5.4) with a minimal Response. */
export async function fetchNoCors(url: unknown, init: Record<string, any> = {}) {
  const r = await broker("net.fetch", { url: encoded(url), ...opt("method", init.method), ...opt("headers", init.headers), ...opt("body", init.body !== undefined && `${init.body}`) });
  const bytes = () => (r.bodyEncoding === "base64" ? Uint8Array.from(atob(r.body), (c) => c.charCodeAt(0)) : new TextEncoder().encode(r.body));
  const body = async (): Promise<string> => (r.bodyEncoding === "base64" ? new TextDecoder().decode(bytes()) : r.body);
  return {
    ok: r.status >= 200 && r.status < 300,
    status: r.status as number,
    url: `${url}`,
    headers: { get: (name: string): string | null => r.headers[name.toLowerCase()] ?? null },
    text: body,
    json: async () => JSON.parse(await body()),
    arrayBuffer: async () => bytes().buffer,
  };
}

/**
 * `Navigate` asks the host for a declared route or a reviewed Steam page, `NavigateBack` closes the plugin's open
 * page and `CloseSideMenus` Steam's side menus; any other method does nothing (§5.6). Router's data reads as no game
 * running.
 */
export const Navigation = new Proxy(
  {
    Navigate: (path: unknown) => bg(broker("ui.navigate", { path: `${path}` })),
    NavigateBack: () => bg(broker("ui.navigate", { back: true })),
    CloseSideMenus: () => bg(broker("ui.navigate", { closeSideMenus: true })),
    NavigateToExternalWeb: (url: unknown) => bg(broker("ui.openUrl", { url: encoded(url) })),
    RunningApps: [],
    MainRunningApp: undefined,
    WindowStore: undefined,
  } as Record<string, any>,
  { get: (t, name: string) => (name in t ? t[name] : noop) },
);
/** decky-frontend-lib's older name for it. */
export const Router = Navigation;

/** The values of the route path's `:name` segments (§5.6): the route ctx's `params`. */
export const RouteParams = createContext({} as Record<string, string>);
export const useParams = <T = Record<string, string>>() => useContext(RouteParams) as T;

/** Components added with `routerHook.addRoute`, by path: the `contributes.routes` entry with that path (§5.6). */
export const routes = new Map<string, unknown>();
export const routerHook = {
  addRoute: (path: string, component: unknown) => void routes.set(path, component),
  removeRoute: (path: string) => void routes.delete(path),
  /** The game page's patch is accepted and not run: a fork draws its game-page content with `gamePageSections` (§5.6). */
  addPatch(path: string, patch: unknown) {
    if (path !== "/library/app/:appid") unsupported(`routerHook.addPatch("${path}")`)();
    return patch;
  },
  removePatch: noop,
  addGlobalComponent: unsupported("routerHook.addGlobalComponent"),
  removeGlobalComponent: unsupported("routerHook.removeGlobalComponent"),
};

async function settled(run: () => Promise<unknown>) {
  try {
    return { success: true, result: await run() };
  } catch (e) {
    return { success: false, result: (e as Error).message };
  }
}

/** The ServerAPI a decky-frontend-lib plugin's definePlugin callback gets. */
export const serverAPI = {
  callPluginMethod: (method: string, kwargs: unknown) => settled(() => broker("backend.call", { method, kwargs })),
  fetchNoCors: (url: unknown, init?: Record<string, any>) =>
    settled(async () => {
      const r = await fetchNoCors(url, init);
      return { status: r.status, body: await r.text() };
    }),
  toaster,
  routerHook,
  openFilePicker,
  executeInTab: unsupported("executeInTab"),
  injectCssIntoTab: unsupported("injectCssIntoTab"),
  removeCssFromTab: unsupported("removeCssFromTab"),
};

/** Whether the plugin's Quick Access tab is open. */
export const useQuickAccessVisible = (): boolean =>
  useSyncExternalStore(
    (watch: () => void) => (state.watchers.add(watch), () => state.watchers.delete(watch)),
    () => state.quickAccess,
  );

/** The callbacks of live registrations by handle; those that came before their handle, while a registration is pending. */
const registrations = new Map<number, (...args: unknown[]) => unknown>();
const early = new Map<number, unknown[][]>();
let pending = 0;

/** Steam's older sleep and wake registrations, outside the L2 contract, and the listed entries that answer them (§5.6). */
const OLDER: Record<string, string> = {
  "System.RegisterForOnSuspendRequest": "User.RegisterForPrepareForSystemSuspendProgress",
  "System.RegisterForOnResumeFromSuspend": "User.RegisterForResumeSuspendedGamesProgress",
};

/** A `Register*` method (§7.2): its callback (the function argument) stays here, and `{unregister()}` comes back at once. */
function register(method: string, args: unknown[]) {
  let callback = args.find((a) => typeof a === "function") as (...a: unknown[]) => unknown;
  if (OLDER[method]) {
    // Once a sleep or wake, without arguments: on the entry's first progress since one in state Invalid (0) or Complete (1).
    const older = callback;
    let first = true;
    method = OLDER[method]!;
    callback = (p: any) => {
      if (first) older();
      first = !(p?.state > 1);
    };
  }
  let handle: number | undefined;
  let ended = false;
  pending++;
  const done = broker("steam.call", { method, args: args.filter((a) => typeof a !== "function") }).then((r) => {
    handle = r.handle as number;
    if (ended) return broker("steam.unregister", { handle });
    registrations.set(handle, callback);
    return early.get(handle)?.forEach((a) => callback(...a));
  });
  bg(done.finally(() => --pending || early.clear()));
  return {
    unregister() {
      ended = true;
      if (handle !== undefined && registrations.delete(handle)) bg(broker("steam.unregister", { handle }));
    },
  };
}

/** `steam.callback` (§7.2): runs the registration's callback; one that beat its handle waits for it. */
export async function steamCallback({ handle, args }: { handle: number; args: unknown[] }) {
  const callback = registrations.get(handle);
  if (callback) await callback(...args);
  else if (pending) early.set(handle, [...(early.get(handle) ?? []), args]);
}

/** The host's kinds of artwork by Steam's library asset type: capsule, hero, logo, wide capsule, icon. */
const ARTWORK = ["grid", "hero", "logo", "wide", "icon"];
let images = 0;
/** The artwork calls run one after another: hostd keeps one record of what they replaced. */
let artwork: Promise<unknown> = Promise.resolve();
const inTurn = (run: () => Promise<unknown>) => (artwork = artwork.catch(noop).then(run));
/** What a SteamClient method asks of the host in place of `steam.call` (§5.6). */
const HOST: Record<string, (...args: any[]) => Promise<unknown>> = {
  "Apps.SetCustomArtworkForApp": (appid: number, data: string, _format: string, type: number) => inTurn(async () => {
    const path = `artwork/${++images}.png`; // hostd reads the format from the bytes
    try {
      // §5.2's inline rule; a multiple of 4 keeps each piece whole base64
      for (let at = 0; !at || at < data.length; at += 768 << 10) await broker("fs.write", { path, data: data.slice(at, at + (768 << 10)), encoding: "base64", append: at > 0 });
      return await broker("steam.artwork.set", { appid, kind: ARTWORK[type], path });
    } finally {
      bg(broker("fs.delete", { path }));
    }
  }),
  "Apps.ClearCustomArtworkForApp": (appid: number, type: number) => inTurn(() => broker("steam.artwork.reset", { appid, kind: ARTWORK[type] })),
};

/**
 * SteamClient (§7.2): `steam.call`, which the host refuses (EPERM) for every method not on the plugin-callable list;
 * the two artwork methods are the host's `steam.artwork.*`; `Apps.RegisterForAppDetails` reads
 * `steam.apps.details`; another `Register*` method registers its callback (an EPERM is logged); Steam's older sleep and wake ones register the
 * entries that answer them.
 */
export const SteamClient = new Proxy({}, {
  get: (_, ns) => new Proxy({}, {
    get: (__, m) => (...args: unknown[]) => (m === "RegisterForAppDetails" ? (_: string, a: any[]) => appDetails(a[0], a[1]) : /^Register/.test(String(m)) ? register : (method: string, a: unknown[]) => HOST[method]?.(...a) ?? broker("steam.call", { method, args: a }))(`${String(ns)}.${String(m)}`, args),
  }),
}) as Record<string, Record<string, (...args: unknown[]) => any>>;

/** The first ModalRoot, ConfirmModal or Menu in a modal. */
const dialog = (i: Root | Inst): Inst | undefined => i.children.map((c) => (/^(ModalRoot|ConfirmModal|Menu)$/.test(c.type) ? c : dialog(c))).find(Boolean);

/**
 * `showModal`: the element (with `closeModal`) in a second React root, opened with `ui.modal.open` on the
 * surface the user last used and updated with modal trees. A plugin has one modal (§5.3), so it closes the first.
 * A modal that fails closes, since it has no render to fail.
 */
export function showModal(element: unknown) {
  const { format, ...parent } = state.active ?? ({} as { format?: string });
  const after = state.modal?.close() ?? Promise.resolve();
  const modal: Modal = { close, cancel };
  const withClose = (e: unknown) => (isValidElement(e) ? cloneElement(e, { closeModal: close }) : e);
  const root = (modal.root = mount((modal.el = withClose(element)), (r) => {
    if (modal.closed) return;
    if (r.error !== undefined) queueMicrotask(close);
    else if (modal.id) bridge().pushTree("modal", modal.id, r.tree);
  }, close, format));
  const opened: Promise<string | undefined> = after.then(async () => {
    if (modal.closed) return undefined;
    const tree = root.tree;
    modal.id = (await broker("ui.modal.open", { ...parent, tree })).modalId as string;
    root.at = { surface: "modal", id: modal.id };
    if (root.tree !== tree) bridge().pushTree("modal", modal.id, root.tree);
    return modal.id;
  });
  opened.catch((e) => {
    console.error(e);
    void close();
  });
  function close(): Promise<unknown> {
    if (!modal.closed) {
      modal.closed = true;
      if (state.modal === modal) state.modal = undefined;
      unmount(root);
    }
    return opened.then((id) => id && broker("ui.modal.close", { modalId: id })).catch(noop);
  }
  /** The host closed it (B, or its surface closing): its ModalRoot's or ConfirmModal's Escape handler runs, as their Cancel does. */
  function cancel() {
    const p = dialog(root)?.props;
    try {
      (p?.onEscKeypress ?? p?.onCancel)?.();
    } finally {
      void close();
    }
  }
  state.modal = modal;
  return { Close: () => void close(), Update: (e: unknown) => update(root, withClose(e)) };
}

/**
 * `showContextMenu`: its `Menu` opened as the plugin's one modal (§5.6), which shim-l3 shows through Steam's context
 * menu and other renderers as a modal. A `MenuItem`'s press runs its `onSelected`, then closes it; the host closing it
 * (B, a tap outside) runs the `Menu`'s `onCancel`.
 */
export function showContextMenu(menu: unknown, _parent?: unknown) {
  const shown = showModal(menu);
  state.modal!.root!.menu = shown.Close;
  return shown;
}
