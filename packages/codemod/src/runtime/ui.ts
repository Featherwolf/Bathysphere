// SPDX-License-Identifier: MIT
// Copyright (c) 2026 The Bathysphere contributors. From @bathysphere/codemod (MIT).
// Stand-ins for @decky/ui (and decky-frontend-lib v3) in a converted plugin. Components draw the closest
// Bathysphere nodes (SPEC §6.1); Steam internals (webpack lookups, patches, CSS class maps, the router)
// do nothing in Bathysphere, because plugin code never runs inside Steam (SPEC §0). bathys-codemod already
// rewrote the common components in your JSX to Bathysphere nodes; these keep the rest working.
import { Button, Callout, Card, Column, Field as BField, List, ListItem, Progress, Row, Section, Select, Slider, Tabs as BTabs, Text, TextField as BTextField, Toggle as BToggle } from "@bathysphere/sdk";
import {
  closeModal,
  currentRoutePath,
  deckyDefinition,
  features,
  h,
  inputEvent,
  isVNode,
  matchRoute,
  navigate,
  optionChange,
  options,
  optionValue,
  progress,
  routeParams,
  showModalTree,
  tabContent,
  tabsOf,
  text,
  unsupported,
  useState,
  valueLabel,
  warnOnce,
  cloneElement,
  notches,
  ignore,
  type VNode,
} from "./compat";
import { legacyServerApi } from "./api";
import { Router as SteamRouter } from "./steam";

type P = Record<string, any>;

const caption = (v: unknown): VNode | null => (v === undefined || v === null || v === "" ? null : h(Text, { variant: "caption", wrap: true }, text(v)));

// --- layout ------------------------------------------------------------------------------------

export function PanelSection(p: P): VNode {
  return h(Section, { title: p.title === undefined ? undefined : text(p.title) }, p.spinner ? h(Progress, { value: null }) : null, p.children);
}

export function PanelSectionRow(p: P): unknown {
  return p.children;
}

export function Focusable(p: P): VNode {
  const horizontal = p["flow-children"] === "horizontal" || p["flow-children"] === "row" || p.style?.display === "flex" && p.style?.flexDirection !== "column";
  const onClick = p.onActivate ?? p.onClick ?? p.onOKButton;
  if (typeof onClick === "function") return h(Card, { onClick: () => onClick({}) }, p.children);
  return h(horizontal ? Row : Column, { gap: 2 }, p.children);
}

export const FocusRing = (p: P): unknown => p.children;
export const FooterLegend = (p: P): unknown => p.children;
export const ScrollPanel = (p: P): unknown => p.children;
export const ScrollPanelGroup = (p: P): unknown => p.children;
export const ScrollableWindow = (p: P): unknown => p.children;
export const ErrorBoundary = (p: P): unknown => p.children;
export const Panel = (p: P): unknown => p.children;
export const ControlsList = (p: P): VNode => h(Row, { gap: 2, wrap: true }, p.children);
export const SimpleModal = (p: P): unknown => p.children;
export const ModalPosition = (p: P): unknown => p.children;
export const ModalRoot = (p: P): unknown => p.children;
export const DialogBody = (p: P): VNode => h(Column, { gap: 2 }, p.children);
export const DialogBodyText = (p: P): VNode => h(Text, { wrap: true }, text(p.children));
export const DialogControlsSection = (p: P): VNode => h(Section, {}, p.children);
export const DialogControlsSectionHeader = (p: P): VNode => h(Text, { variant: "heading" }, text(p.children, " "));
export const DialogHeader = (p: P): VNode => h(Text, { variant: "heading" }, text(p.children, " "));
export const DialogSubHeader = (p: P): VNode => h(Text, { variant: "caption" }, text(p.children, " "));
export const DialogLabel = (p: P): VNode => h(Text, { variant: "caption" }, text(p.children, " "));
export const DialogFooter = (p: P): VNode => h(Row, { gap: 2 }, p.children);
export const Marquee = (p: P): VNode => h(Text, {}, text(p.children, " "));

// --- controls ----------------------------------------------------------------------------------

export function ButtonItem(p: P): unknown {
  const content = p.children ?? p.label;
  return [
    p.children !== undefined && p.label !== undefined ? caption(p.label) : null,
    h(Button, { label: text(content, "Button"), onClick: p.onClick, disabled: !!p.disabled }),
    caption(p.description),
  ];
}

export function DialogButton(p: P): VNode {
  return h(Button, { label: text(p.children ?? p.label ?? p["aria-label"], "Button"), onClick: p.onClick ?? p.onOKButton, disabled: !!p.disabled });
}
export const DialogButtonPrimary = (p: P): VNode => h(Button, { label: text(p.children, "OK"), onClick: p.onClick, disabled: !!p.disabled, variant: "primary" });
export const DialogButtonSecondary = DialogButton;
export { DialogButton as Button };

export function ToggleField(p: P): VNode {
  return h(BToggle, { label: text(p.label, "Option"), description: p.description === undefined ? undefined : text(p.description), value: !!p.checked, disabled: !!p.disabled, onChange: p.onChange });
}

export function Toggle(p: P): VNode {
  return h(BToggle, { label: text(p.label ?? p["aria-label"], "Option"), value: !!p.value, disabled: !!p.disabled, onChange: p.onChange });
}

export function DialogCheckbox(p: P): VNode {
  const [own, setOwn] = useState<boolean>(!!p.checked);
  const controlled = p.checked !== undefined && p.controlled !== false;
  const value = controlled ? !!p.checked : own;
  return h(BToggle, {
    label: text(p.label, "Option"),
    description: p.description === undefined ? undefined : text(p.description),
    value,
    disabled: !!p.disabled,
    onChange: (v: boolean) => {
      setOwn(v);
      return p.onChange?.(v);
    },
  });
}

export function SliderField(p: P): unknown {
  const min = typeof p.min === "number" ? p.min : 0;
  const max = typeof p.max === "number" ? p.max : 100;
  return [
    h(Slider, {
      label: text(p.label, "Value"),
      min,
      max,
      step: typeof p.step === "number" ? p.step : 1,
      value: typeof p.value === "number" ? p.value : min,
      valueLabel: valueLabel(p.value, p.valueSuffix, p.showValue !== false && p.valueSuffix !== undefined),
      notches: notches(p.notchLabels, min, max, p.notchCount),
      onChange: p.disabled ? () => undefined : p.onChange,
    }),
    caption(p.description),
  ];
}

export function DropdownItem(p: P): unknown {
  return [
    h(Select, {
      label: text(p.label ?? p.menuLabel ?? p.strDefaultLabel, "Choose"),
      options: options(p.rgOptions),
      value: optionValue(p.rgOptions, p.selectedOption),
      onChange: p.disabled ? () => undefined : optionChange(p.rgOptions, p.onChange),
    }),
    caption(p.description),
  ];
}
export const Dropdown = DropdownItem;

export function TextField(p: P): unknown {
  return [
    h(BTextField, {
      label: text(p.label ?? p.placeholder, "Text"),
      value: typeof p.value === "string" ? p.value : p.value === undefined ? "" : String(p.value),
      placeholder: typeof p.placeholder === "string" ? p.placeholder : undefined,
      secret: !!p.bIsPassword,
      onChange: inputEvent(p.onChange),
    }),
    caption(p.description),
  ];
}

export function Field(p: P): unknown {
  const kids = p.children;
  const simple = typeof kids === "string" || typeof kids === "number";
  const label = text(p.label, "");
  if (simple || kids === undefined || kids === null) {
    return [label ? h(BField, { label, value: kids === undefined || kids === null ? undefined : String(kids) }) : null, caption(p.description)];
  }
  return [h(Row, { gap: 2, align: "center" }, label ? h(Text, {}, label) : null, kids), caption(p.description)];
}

export const Spinner = (): VNode => h(Progress, { value: null });
export const SteamSpinner = (p: P): VNode => h(Progress, { value: null, label: p.children === undefined ? undefined : text(p.children) });
export const ProgressBar = (p: P): VNode => h(Progress, { value: progress(p.nProgress, p.indeterminate) });
export function ProgressBarWithInfo(p: P): unknown {
  return [h(Progress, { value: progress(p.nProgress, p.indeterminate), label: text(p.label ?? p.sOperationText, "") || undefined }), caption(p.description)];
}
export const ProgressBarItem = ProgressBarWithInfo;

export function Tabs(p: P): VNode {
  return h(BTabs, { tabs: tabsOf(p.tabs), value: String(p.activeTab ?? ""), onChange: p.onShowTab }, tabContent(p.tabs, p.activeTab));
}

interface SidebarPage {
  title?: unknown;
  content?: unknown;
  route?: string;
  identifier?: string;
  hideTitle?: boolean;
  visible?: boolean;
}

export function SidebarNavigation(p: P): unknown {
  const pages = (Array.isArray(p.pages) ? p.pages : []).filter((x: unknown): x is SidebarPage => typeof x === "object" && x !== null && (x as SidebarPage).visible !== false);
  const ids = pages.map((pg: SidebarPage, i: number) => String(pg.identifier ?? pg.route ?? i));
  const fromRoute = pages.findIndex((pg: SidebarPage) => pg.route !== undefined && currentRoutePath().startsWith(pg.route));
  const [sel, setSel] = useState<string>(p.page !== undefined ? String(p.page) : ids[Math.max(0, fromRoute)] ?? "0");
  if (pages.length === 0) return null;
  const idx = Math.max(0, ids.indexOf(sel));
  return [
    p.title !== undefined && p.showTitle !== false ? h(Text, { variant: "heading" }, text(p.title)) : null,
    h(BTabs, { tabs: pages.map((pg: SidebarPage, i: number) => ({ id: ids[i]!, label: text(pg.title, ids[i]!) })), value: ids[idx]!, onChange: (v: string) => setSel(v) }, pages[idx]?.content ?? null),
  ];
}

export function Carousel(p: P): VNode {
  const n = typeof p.nNumItems === "number" ? p.nNumItems : 0;
  const items = typeof p.fnItem === "function" ? Array.from({ length: Math.min(n, 64) }, (_v, i) => p.fnItem(i)) : p.children;
  return h(Row, { gap: 2, wrap: true }, items);
}

export function Menu(p: P): VNode {
  return h(Column, { gap: 1 }, p.label === undefined ? null : h(Text, { variant: "heading" }, text(p.label)), p.children);
}
export const MenuGroup = (p: P): VNode => h(Section, { title: p.label === undefined ? undefined : text(p.label) }, p.children);
export function MenuItem(p: P): VNode {
  return h(Button, {
    label: text(p.children ?? p.label, "Item"),
    disabled: !!p.disabled,
    onClick: () => {
      const r = (p.onSelected ?? p.onClick)?.({});
      void closeModal();
      return r;
    },
  });
}
export const MenuSeparator = (): null => null;

export function showContextMenu(menu: unknown): void {
  void showModalTree(undefined, () => menu).catch(ignore);
}

export function ReorderableList(p: P): VNode {
  const entries = Array.isArray(p.entries) ? p.entries : [];
  return h(
    List,
    {},
    entries.map((e: { label?: unknown; data?: unknown; position?: number }, i: number) => h(ListItem, { key: String(e.position ?? i), label: text(e.label, String(i + 1)) })),
  );
}

export function ColorPickerModal(): VNode {
  return h(Callout, { tone: "warn", title: "Not available" }, "A colour picker is not available in Bathysphere; use sliders or a select.");
}

export function SuspensefulImage(p: P): VNode {
  return h("img", p);
}

export function ConfirmModal(p: P): unknown {
  const ok = (): void => {
    void Promise.resolve(p.onOK?.()).finally(() => (p.closeModal ?? closeModal)());
  };
  const cancel = (): void => {
    void Promise.resolve(p.onCancel?.()).finally(() => (p.closeModal ?? closeModal)());
  };
  return h(
    Section,
    { title: p.strTitle === undefined ? undefined : text(p.strTitle) },
    p.strDescription === undefined ? null : h(Text, { wrap: true }, text(p.strDescription)),
    p.children,
    h(
      Row,
      { gap: 2 },
      h(Button, { label: text(p.strOKButtonText, "OK"), variant: p.bDestructiveWarning ? "danger" : "primary", disabled: !!p.bOKDisabled, onClick: ok }),
      p.bAlertDialog ? null : h(Button, { label: text(p.strCancelButtonText, "Cancel"), disabled: !!p.bCancelDisabled, onClick: cancel }),
    ),
  );
}

// --- modals and navigation --------------------------------------------------------------------

/** Decky's `showModal(element)`: a Bathysphere modal over the surface the user is on. */
export function showModal(modal: unknown, _parent?: unknown, props?: { strTitle?: string }): { Close: () => void; ClosedPromise: Promise<void>; Update: (m: unknown) => void } {
  let current = modal;
  let close: () => Promise<void> = async () => undefined;
  let resolveClosed: () => void = () => undefined;
  const closed = new Promise<void>((r) => (resolveClosed = r));
  void showModalTree(props?.strTitle, (c) => {
    close = c;
    return isVNode(current) ? cloneElement(current, { closeModal: () => void c() }) : current;
  })
    .then((m) => {
      if (!m) resolveClosed();
    })
    .catch(ignore);
  return {
    Close: () => void close().then(resolveClosed, resolveClosed),
    ClosedPromise: closed,
    Update: (m: unknown) => {
      current = m;
    },
  };
}

export const Navigation = SteamRouter;
export const Router = SteamRouter;
export const NavigationStore = SteamRouter;

export function useParams<T = Record<string, string>>(): T {
  const path = currentRoutePath();
  const r = matchRoute(path);
  return (r ? routeParams(r.path, path) : {}) as T;
}

export function useQuickAccessVisible(): boolean {
  return true;
}

// --- Steam internals: nothing to find, nothing to patch ------------------------------------------

function classes(name: string): Record<string, string> {
  return new Proxy({} as Record<string, string>, {
    get(_t, prop) {
      if (typeof prop === "symbol") return undefined;
      warnOnce(`classes:${name}`, `${name}: Steam's CSS classes do not exist in Bathysphere (renderers style nodes themselves)`);
      return "";
    },
  });
}

export const staticClasses = classes("staticClasses");
export const quickAccessMenuClasses = classes("quickAccessMenuClasses");
export const quickAccessControlsClasses = classes("quickAccessControlsClasses");
export const gamepadDialogClasses = classes("gamepadDialogClasses");
export const gamepadSliderClasses = classes("gamepadSliderClasses");
export const gamepadContextMenuClasses = classes("gamepadContextMenuClasses");
export const gamepadTabbedPageClasses = classes("gamepadTabbedPageClasses");
export const gamepadUIClasses = classes("gamepadUIClasses");
export const scrollPanelClasses = classes("scrollPanelClasses");
export const scrollClasses = classes("scrollClasses");
export const playSectionClasses = classes("playSectionClasses");
export const appDetailsClasses = classes("appDetailsClasses");
export const appDetailsHeaderClasses = classes("appDetailsHeaderClasses");
export const appActionButtonClasses = classes("appActionButtonClasses");
export const basicAppDetailsSectionStylerClasses = classes("basicAppDetailsSectionStylerClasses");
export const achievementClasses = classes("achievementClasses");
export const mainMenuAppRunningClasses = classes("mainMenuAppRunningClasses");
export const updaterFieldClasses = classes("updaterFieldClasses");
export const focusRingClasses = classes("focusRingClasses");
export const footerClasses = classes("footerClasses");
export const libraryAssetImageClasses = classes("libraryAssetImageClasses");
export const appDetailsSectionClasses = classes("appDetailsSectionClasses");
export const gamepadLibraryClasses = classes("gamepadLibraryClasses");
export const toggleFieldClasses = classes("toggleFieldClasses");
export const panelSectionClasses = classes("panelSectionClasses");

export function joinClassNames(...names: unknown[]): string {
  return names.filter((n) => typeof n === "string" && n !== "").join(" ");
}

export const classMap: unknown[] = [];
export const webpackCache: Record<string, unknown> = {};
export const CommonUIModule: Record<string, unknown> = {};
export const IconsModule: Record<string, unknown> = {};
export const ReactRouter: Record<string, unknown> = {};

const l3 = (name: string): any => unsupported(name, "Steam internals are L3-only; see the L3 section of BATHYSPHERE-PORT.md");

/** Webpack lookups find nothing. `findModule` returns an empty object so `const {X} = findModule(…)` still works (X is undefined). */
export const findModule = (..._args: unknown[]): Record<string, unknown> => {
  warnOnce("findModule", "findModule(): Steam's webpack modules are L3-only; it returns an empty object (see the L3 section of BATHYSPHERE-PORT.md)");
  return {};
};
export const findModuleChild = l3("findModuleChild");
export const findModuleExport = l3("findModuleExport");
export const findModuleByExport = l3("findModuleByExport");
export const findModuleDetailsByExport = (): [undefined, undefined] => [undefined, undefined];
export const findClass = l3("findClass");
export const findClassModule = (..._args: unknown[]): Record<string, string> => {
  warnOnce("findClassModule", "findClassModule(): Steam's CSS class maps are L3-only; it returns an empty object");
  return {};
};
export const findClassByName = l3("findClassByName");
export const findSP = l3("findSP");
export const findInReactTree = l3("findInReactTree");
export const findInTree = l3("findInTree");
export const getReactRoot = l3("getReactRoot");
export const getReactInstance = l3("getReactInstance");
export const fakeRenderComponent = l3("fakeRenderComponent");
export const wrapReactType = l3("wrapReactType");
export const wrapReactClass = l3("wrapReactClass");
export const createReactTreePatcher = l3("createReactTreePatcher");
export const injectFCTrampoline = l3("injectFCTrampoline");
export const getGamepadNavigationTrees = (): unknown[] => [];
export const getFocusNavController = l3("getFocusNavController");

interface Patch {
  unpatch(): void;
  original?: unknown;
}

function patcher(kind: string): (obj: unknown, prop: string, handler: unknown) => Patch {
  return (_obj, prop) => {
    warnOnce(`patch:${kind}:${String(prop)}`, `${kind}(…, "${String(prop)}"): patching Steam's code is L3-only and does nothing in Bathysphere`);
    return { unpatch() {} };
  };
}
export const afterPatch = patcher("afterPatch");
export const beforePatch = patcher("beforePatch");
export const replacePatch = patcher("replacePatch");
export const callOriginal = Symbol("callOriginal");

export function sleep(ms: number): Promise<void> {
  return new Promise((r) => setTimeout(r, ms));
}

export const GamepadButton = {
  INVALID: 0,
  OK: 1,
  CANCEL: 2,
  SECONDARY: 3,
  OPTIONS: 4,
  BUMPER_LEFT: 5,
  BUMPER_RIGHT: 6,
  TRIGGER_LEFT: 7,
  TRIGGER_RIGHT: 8,
  DIR_UP: 9,
  DIR_DOWN: 10,
  DIR_LEFT: 11,
  DIR_RIGHT: 12,
  SELECT: 13,
  START: 14,
} as const;

// --- decky-frontend-lib v3 ----------------------------------------------------------------------

/** v3 `definePlugin((serverApi) => …)`. */
export function definePlugin(fn: unknown): unknown {
  return deckyDefinition(fn);
}

export { legacyServerApi as serverApi };

/** The v3 `ServerAPI` type (converted files are not type-checked). */
export type ServerAPI = typeof legacyServerApi;
export type DropdownOption = { data: unknown; label: unknown; options?: DropdownOption[] };
export type SingleDropdownOption = DropdownOption;
export type NotchLabel = { notchIndex: number; label: string; value?: number };
export type Tab = { id: string; title: string; content: unknown };
export type SidebarNavigationPage = SidebarPage;

/** Some plugins read `window.SP_REACT` through @decky/ui; there is no React here. */
export const Millennium = undefined;

/** An external URL opens through the host's open-URL sheet (permission ui.openUrl). */
export function openExternal(url: string): void {
  if (features.openUrl) void features.openUrl(url).catch(ignore);
  else warnOnce("openUrl", `opening ${url} needs permission ui.openUrl (features/openurl.ts)`);
}

export { navigate };
