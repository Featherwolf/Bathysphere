// SPDX-License-Identifier: MIT
/**
 * What each Decky construct becomes in Bathysphere: the JSX rules bathys-codemod applies to @decky/ui
 * components, the names the compatibility runtime (src/runtime, copied into the converted plugin)
 * provides for each module, react-icons -> SPEC §6.7 icon names, SteamClient methods, browser
 * globals, and the Steam internals that are L3-only.
 */
import { loadPluginCallable } from "./callable.js";

export type Confidence = "high" | "medium" | "low" | "none";

// ------------------------------------------------------------------------------------------------
// Runtime exports (checked against src/runtime in the tests)

/** Names src/decky/ui.ts exports (stand-ins for @decky/ui and decky-frontend-lib). */
export const UI_EXPORTS: readonly string[] = [
  "PanelSection", "PanelSectionRow", "Focusable", "FocusRing", "FooterLegend", "ScrollPanel", "ScrollPanelGroup",
  "ScrollableWindow", "ErrorBoundary", "Panel", "ControlsList", "SimpleModal", "ModalPosition", "ModalRoot",
  "DialogBody", "DialogBodyText", "DialogControlsSection", "DialogControlsSectionHeader", "DialogHeader",
  "DialogSubHeader", "DialogLabel", "DialogFooter", "Marquee", "ButtonItem", "DialogButton", "DialogButtonPrimary",
  "DialogButtonSecondary", "Button", "ToggleField", "Toggle", "DialogCheckbox", "SliderField", "DropdownItem",
  "Dropdown", "TextField", "Field", "Spinner", "SteamSpinner", "ProgressBar", "ProgressBarWithInfo",
  "ProgressBarItem", "Tabs", "SidebarNavigation", "Carousel", "Menu", "MenuGroup", "MenuItem", "MenuSeparator",
  "showContextMenu", "ReorderableList", "ColorPickerModal", "SuspensefulImage", "ConfirmModal", "showModal",
  "Navigation", "Router", "NavigationStore", "useParams", "useQuickAccessVisible", "staticClasses",
  "quickAccessMenuClasses", "quickAccessControlsClasses", "gamepadDialogClasses", "gamepadSliderClasses",
  "gamepadContextMenuClasses", "gamepadTabbedPageClasses", "gamepadUIClasses", "scrollPanelClasses",
  "scrollClasses", "playSectionClasses", "appDetailsClasses", "appDetailsHeaderClasses", "appActionButtonClasses",
  "basicAppDetailsSectionStylerClasses", "achievementClasses", "mainMenuAppRunningClasses", "updaterFieldClasses",
  "focusRingClasses", "footerClasses", "libraryAssetImageClasses", "appDetailsSectionClasses",
  "gamepadLibraryClasses", "toggleFieldClasses", "panelSectionClasses", "joinClassNames", "classMap",
  "webpackCache", "CommonUIModule", "IconsModule", "ReactRouter", "findModule", "findModuleChild",
  "findModuleExport", "findModuleByExport", "findModuleDetailsByExport", "findClass", "findClassModule",
  "findClassByName", "findSP", "findInReactTree", "findInTree", "getReactRoot", "getReactInstance",
  "fakeRenderComponent", "wrapReactType", "wrapReactClass", "createReactTreePatcher", "injectFCTrampoline",
  "getGamepadNavigationTrees", "getFocusNavController", "afterPatch", "beforePatch", "replacePatch",
  "callOriginal", "sleep", "GamepadButton", "definePlugin", "serverApi", "Millennium", "openExternal", "navigate",
];

/** Type names ui.ts exports (erased). */
export const UI_TYPES: readonly string[] = ["ServerAPI", "DropdownOption", "SingleDropdownOption", "NotchLabel", "Tab", "SidebarNavigationPage"];

/** Names src/decky/api.ts exports (stand-ins for @decky/api). */
export const API_EXPORTS: readonly string[] = [
  "definePlugin", "callable", "call", "toaster", "addEventListener", "removeEventListener", "emitBackendEvent",
  "routerHook", "fetchNoCors", "getExternalResourceURL", "openFilePicker", "openFilePickerV2", "executeInTab",
  "injectCssIntoTab", "removeCssFromTab", "useQuickAccessVisible", "FileSelectionType", "emit", "legacyServerApi",
];

/** Names src/decky/compat.ts exports that stand in for `react` (and `react-dom`). */
export const REACT_EXPORTS: readonly string[] = [
  "Fragment", "cloneElement", "isValidElement", "Children", "createContext", "createRef", "memo", "forwardRef",
  "lazy", "StrictMode", "Suspense", "startTransition", "Component", "PureComponent", "useState", "useReducer",
  "useEffect", "useLayoutEffect", "useInsertionEffect", "useMemo", "useCallback", "useRef", "useContext", "useId",
  "useImperativeHandle", "useDebugValue", "useTransition", "useDeferredValue", "useSyncExternalStore", "React",
];

export const REACT_DOM_EXPORTS: readonly string[] = ["createPortal", "flushSync", "render", "createRoot", "hydrateRoot", "findDOMNode", "unmountComponentAtNode", "ReactDOM"];

/** Type names compat.ts exports for `react` imports (erased). */
export const REACT_TYPES: readonly string[] = [
  "FC", "VFC", "FunctionComponent", "ComponentType", "ReactNode", "ReactElement", "ReactChild", "JSXElement",
  "CSSProperties", "PropsWithChildren", "Dispatch", "SetStateAction", "MutableRefObject", "RefObject", "Ref",
  "ComponentProps", "HTMLAttributes", "ChangeEvent", "SyntheticEvent", "MouseEvent", "KeyboardEvent", "FocusEvent",
  "ReactPortal", "Context",
];

/** Names src/decky/dom.ts exports. */
export const DOM_EXPORTS: readonly string[] = [
  "dkLocalStorage", "dkSessionStorage", "dkRequestAnimationFrame", "dkCancelAnimationFrame", "dkMutationObserver",
  "dkResizeObserver", "dkIntersectionObserver", "dkAbortController", "dkIntl", "dkDocument", "dkNavigator",
  "dkLocation", "dkWindow", "dkPerformance", "dkSteamClient", "dkSteamGlobals", "dkEvent", "dkCustomEvent",
  "dkEventTarget",
];

// ------------------------------------------------------------------------------------------------
// @decky/ui components rewritten in JSX

/**
 * How one Decky prop becomes Bathysphere props:
 * - `to`: the Bathysphere prop name (the same value);
 * - `tpl`: an expression for the new value: `$` is this prop's expression, `@name` another Decky
 *   prop's expression (`undefined` when absent);
 * - `caption`: drawn as a caption text before or after the control;
 * - `drop`: no equivalent (the reason goes into the report);
 * - `use`: read by another rule's template, not passed on.
 */
export type PropRule =
  | { to: string; tpl?: string }
  | { caption: "before" | "after" }
  | { drop: string }
  | { use: true };

export interface ComponentRule {
  /** The Bathysphere component (`B.<to>`), or null to unwrap (keep only the children). */
  to: string | null;
  props: Readonly<Record<string, PropRule>>;
  /** Props added when the Decky element lacks them: name -> expression template. */
  required?: Readonly<Record<string, string>>;
  /** Children handling: keep them (default), or replace the element's children. */
  children?: "keep" | "drop";
  /** An expression rendered as the first child (`spinner` of PanelSection). */
  prepend?: string;
  /** Children for an element Decky draws from props (Tabs). */
  content?: string;
  /** When the Decky prop (key) is present, add `attr={tpl}` (first present key wins per attr). */
  extraWhen?: Readonly<Record<string, { attr: string; tpl: string }>>;
  /** A control Decky leaves uncontrolled without `prop`: the codemod keeps its value (keyed by site). */
  uncontrolled?: { prop: string; onChange: string };
  confidence: Confidence;
  note: string;
}

const LAYOUT_DROPS: Record<string, PropRule> = {
  layout: { drop: "Bathysphere lays controls out itself" },
  bottomSeparator: { drop: "no separators between rows" },
  highlightOnFocus: { drop: "the host draws focus" },
  childrenContainerWidth: { drop: "Bathysphere lays controls out itself" },
  childrenLayout: { drop: "Bathysphere lays controls out itself" },
  indentLevel: { drop: "no indentation" },
  tooltip: { drop: "no tooltips; use details for longer help" },
  explainer: { drop: "no explainers; use details" },
  explainerTitle: { drop: "no explainers; use details" },
  icon: { drop: "a Decky icon is a React element; Bathysphere icons are names (SPEC §6.7)" },
  className: { drop: "no CSS classes" },
  style: { drop: "no inline styles" },
  focusable: { drop: "focus follows the node type" },
  noFocusRing: { drop: "the host draws focus" },
  onFocus: { drop: "no focus events" },
  onBlur: { drop: "no focus events" },
  onGamepadFocus: { drop: "no focus events" },
  onGamepadBlur: { drop: "no focus events" },
  onSecondaryButton: { drop: "map it to actions.secondary by hand" },
  onSecondaryActionDescription: { drop: "map it to actions.secondary by hand" },
  onOptionsButton: { drop: "map it to actions.options by hand" },
  onOptionsActionDescription: { drop: "map it to actions.options by hand" },
  onMenuButton: { drop: "the Menu button is host-reserved" },
  onCancelButton: { drop: "B is host-reserved" },
  actionDescriptionMap: { drop: "use actionLabel" },
  "aria-label": { drop: "renderers label nodes from their text" },
};

export const COMPONENT_RULES: Readonly<Record<string, ComponentRule>> = {
  PanelSection: {
    to: "Section",
    props: { title: { to: "title" }, spinner: { use: true }, ...LAYOUT_DROPS },
    prepend: "(@spinner) && <B.Progress value={null} />",
    confidence: "high",
    note: "a section; `spinner` becomes a busy progress bar at its top",
  },
  PanelSectionRow: {
    to: null,
    props: { ...LAYOUT_DROPS },
    confidence: "high",
    note: "rows are implicit: its children go straight into the section",
  },
  ButtonItem: {
    to: "Button",
    props: {
      onClick: { to: "onClick" },
      disabled: { to: "disabled" },
      label: { caption: "before" },
      description: { caption: "after" },
      ...LAYOUT_DROPS,
    },
    required: { onClick: "() => undefined" },
    confidence: "high",
    note: "a button labelled with its children; Decky's `label` and `description` become caption texts",
  },
  DialogButton: {
    to: "Button",
    props: { onClick: { to: "onClick" }, onOKButton: { to: "onClick" }, disabled: { to: "disabled" }, ...LAYOUT_DROPS },
    required: { onClick: "() => undefined" },
    confidence: "high",
    note: "a button labelled with its children",
  },
  ToggleField: {
    to: "Toggle",
    props: {
      label: { to: "label" },
      description: { to: "description" },
      checked: { to: "value" },
      disabled: { to: "disabled" },
      onChange: { to: "onChange" },
      ...LAYOUT_DROPS,
    },
    required: { label: '"Option"', value: "dk.uncontrolledValue(%id, false)" },
    uncontrolled: { prop: "checked", onChange: "onChange" },
    confidence: "high",
    note: "a toggle: `checked` → `value`",
  },
  DialogCheckbox: {
    to: "Toggle",
    props: {
      label: { to: "label" },
      description: { to: "description" },
      checked: { to: "value" },
      disabled: { to: "disabled" },
      onChange: { to: "onChange" },
      controlled: { drop: "Bathysphere controls are always controlled" },
      color: { drop: "no colours" },
      highlightColor: { drop: "no colours" },
      onClick: { drop: "use onChange" },
      ...LAYOUT_DROPS,
    },
    required: { label: '"Option"', value: "dk.uncontrolledValue(%id, false)" },
    uncontrolled: { prop: "checked", onChange: "onChange" },
    confidence: "medium",
    note: "a toggle (Bathysphere has no checkbox); without `checked` the codemod keeps the value for it",
  },
  SliderField: {
    to: "Slider",
    props: {
      label: { to: "label" },
      value: { to: "value" },
      min: { to: "min" },
      max: { to: "max" },
      step: { to: "step" },
      onChange: { to: "onChange" },
      notchLabels: { to: "notches", tpl: "dk.notches($, @min|0, @max|100, @notchCount)" },
      notchCount: { use: true },
      valueSuffix: { use: true },
      showValue: { use: true },
      notchTicksVisible: { drop: "notches are drawn when given" },
      editableValue: { drop: "values change with the D-pad by `step`" },
      validValues: { drop: "values are min..max by step" },
      resetValue: { drop: "no reset gesture" },
      minimumDpadGranularity: { drop: "the D-pad moves by `step`" },
      description: { caption: "after" },
      disabled: { drop: "a slider cannot be disabled in Bathysphere; leave it out or show a text instead" },
      ...LAYOUT_DROPS,
    },
    required: { label: '"Value"', min: "0", max: "100", step: "1", onChange: "() => undefined" },
    extraWhen: {
      valueSuffix: { attr: "valueLabel", tpl: "dk.valueLabel(@value, @valueSuffix, @showValue|true)" },
      showValue: { attr: "valueLabel", tpl: "dk.valueLabel(@value, @valueSuffix, @showValue)" },
    },
    confidence: "high",
    note: "a slider; `notchLabels` → `notches`, `showValue`/`valueSuffix` → `valueLabel`",
  },
  DropdownItem: {
    to: "Select",
    props: {
      label: { to: "label" },
      rgOptions: { to: "options", tpl: "dk.options($)" },
      selectedOption: { to: "value", tpl: "dk.optionValue(@rgOptions, $)" },
      onChange: { to: "onChange", tpl: "dk.optionChange(@rgOptions, $)" },
      menuLabel: { use: true },
      strDefaultLabel: { use: true },
      description: { caption: "after" },
      disabled: { drop: "a select cannot be disabled in Bathysphere" },
      onMenuWillOpen: { drop: "the host draws the popup" },
      onMenuOpened: { drop: "the host draws the popup" },
      renderButtonValue: { drop: "the host draws the value" },
      contextMenuPositionOptions: { drop: "the host draws the popup" },
      ...LAYOUT_DROPS,
    },
    required: { label: 'dk.text(@menuLabel|@strDefaultLabel, "Choose")', options: "dk.options(@rgOptions)", value: "dk.optionValue(@rgOptions, @selectedOption)", onChange: "() => undefined" },
    confidence: "high",
    note: "a select; options keep Decky's `data` (non-string data is matched by position)",
  },
  Dropdown: {
    to: "Select",
    props: {
      rgOptions: { to: "options", tpl: "dk.options($)" },
      selectedOption: { to: "value", tpl: "dk.optionValue(@rgOptions, $)" },
      onChange: { to: "onChange", tpl: "dk.optionChange(@rgOptions, $)" },
      menuLabel: { use: true },
      strDefaultLabel: { use: true },
      disabled: { drop: "a select cannot be disabled in Bathysphere" },
      onMenuWillOpen: { drop: "the host draws the popup" },
      onMenuOpened: { drop: "the host draws the popup" },
      renderButtonValue: { drop: "the host draws the value" },
      contextMenuPositionOptions: { drop: "the host draws the popup" },
      ...LAYOUT_DROPS,
    },
    required: { label: 'dk.text(@menuLabel|@strDefaultLabel, "Choose")', options: "dk.options(@rgOptions)", value: "dk.optionValue(@rgOptions, @selectedOption)", onChange: "() => undefined" },
    confidence: "high",
    note: "a select (Decky's bare Dropdown has no label: the menu label is used)",
  },
  TextField: {
    to: "TextField",
    props: {
      label: { to: "label" },
      value: { to: "value" },
      placeholder: { to: "placeholder" },
      onChange: { to: "onChange", tpl: "dk.inputEvent($)" },
      bIsPassword: { to: "secret" },
      description: { caption: "after" },
      disabled: { drop: "a text field cannot be disabled in Bathysphere" },
      mustBeNumeric: { drop: "validate the value in onChange/onSubmit" },
      mustBeURL: { drop: "validate the value in onChange/onSubmit" },
      mustBeEmail: { drop: "validate the value in onChange/onSubmit" },
      rangeMin: { drop: "validate the value in onChange/onSubmit" },
      rangeMax: { drop: "validate the value in onChange/onSubmit" },
      bShowClearAction: { drop: "the host draws the field" },
      bShowCopyAction: { drop: "the host draws the field" },
      bAlwaysShowClearAction: { drop: "the host draws the field" },
      requiredLabel: { drop: "no required marker" },
      focusOnMount: { drop: "the host decides focus" },
      inlineControls: { drop: "put controls next to the field in a row" },
      onKeyDown: { drop: "no key events; use onSubmit (A/Enter)" },
      onKeyUp: { drop: "no key events; use onSubmit (A/Enter)" },
      onInput: { drop: "use onChange" },
      ...LAYOUT_DROPS,
    },
    required: { label: 'dk.text(@placeholder, "Text")', value: '""' },
    confidence: "high",
    note: "a text field; Decky's onChange(event) is adapted to onChange(value)",
  },
  Spinner: { to: "Progress", props: {}, required: { value: "null" }, children: "drop", confidence: "high", note: "a busy progress bar" },
  SteamSpinner: { to: "Progress", props: {}, required: { value: "null" }, children: "drop", confidence: "high", note: "a busy progress bar" },
  ProgressBar: {
    to: "Progress",
    props: { nProgress: { to: "value", tpl: "dk.progress($, @indeterminate)" }, indeterminate: { use: true }, nTransitionSec: { drop: "no animation timing" }, ...LAYOUT_DROPS },
    required: { value: "dk.progress(@nProgress, @indeterminate)" },
    children: "drop",
    confidence: "high",
    note: "progress: Decky's 0–100 → 0–1, indeterminate → busy",
  },
  ProgressBarWithInfo: {
    to: "Progress",
    props: {
      nProgress: { to: "value", tpl: "dk.progress($, @indeterminate)" },
      indeterminate: { use: true },
      label: { to: "label" },
      sOperationText: { use: true },
      description: { caption: "after" },
      rtEstimatedCompletionTime: { drop: "no time estimate; put it in the label" },
      nTransitionSec: { drop: "no animation timing" },
      ...LAYOUT_DROPS,
    },
    required: { value: "dk.progress(@nProgress, @indeterminate)", label: "dk.text(@sOperationText) || undefined" },
    children: "drop",
    confidence: "high",
    note: "progress with a label",
  },
  Tabs: {
    to: "Tabs",
    props: {
      tabs: { to: "tabs", tpl: "dk.tabsOf($)" },
      activeTab: { to: "value", tpl: "String($)" },
      onShowTab: { to: "onChange" },
      autoFocusContents: { drop: "the host decides focus" },
      ...LAYOUT_DROPS,
    },
    required: { tabs: "dk.tabsOf(@tabs)", value: "String(@activeTab)", onChange: "() => undefined" },
    content: "dk.tabContent(@tabs, @activeTab)",
    children: "drop",
    confidence: "medium",
    note: "tabs: the active tab's `content` becomes the children; `renderTabAddon` is not drawn",
  },
  Focusable: {
    to: "Column",
    props: {
      "flow-children": { drop: "rows and columns set the direction" },
      focusClassName: { drop: "no CSS classes" },
      focusWithinClassName: { drop: "no CSS classes" },
      onActivate: { drop: "only cards and controls take A; see the report" },
      onCancel: { drop: "B is host-reserved" },
      ...LAYOUT_DROPS,
    },
    confidence: "medium",
    note: "a column (a row with flow-children=\"horizontal\"); focus moves between the controls inside it",
  },
  Field: {
    to: "Row",
    props: { label: { use: true }, description: { caption: "after" }, onActivate: { drop: "only cards and controls take A" }, onClick: { drop: "only cards and controls take A" }, inlineWrap: { drop: "Bathysphere lays rows out" }, spacingBetweenLabelAndChild: { drop: "no spacing control" }, padding: { drop: "no padding control" }, verticalAlignment: { drop: "rows align centre" }, disabled: { drop: "fields are not focusable" }, ...LAYOUT_DROPS },
    prepend: "(@label) !== undefined && <B.Text>{dk.text(@label)}</B.Text>",
    confidence: "medium",
    note: "a field: a label and a value (a row with the label first when it holds controls)",
  },
};

/** Field without element children: a Bathysphere `field` node. */
export const FIELD_TEXT_RULE: ComponentRule = {
  to: "Field",
  props: { ...COMPONENT_RULES.Field!.props, label: { to: "label", tpl: 'dk.text($, "Value")' }, description: { caption: "after" } },
  required: { label: '"Value"' },
  children: "drop",
  confidence: "high",
  note: "a field: label and value",
};

/** Field without children: its label as a text (Decky draws a label-only row). */
export const FIELD_LABEL_RULE: ComponentRule = {
  to: "Text",
  props: { ...COMPONENT_RULES.Field!.props, label: { to: "text", tpl: 'dk.text($, " ")' }, description: { caption: "after" } },
  required: { text: '" "' },
  children: "drop",
  confidence: "high",
  note: "a label-only field: a text",
};

/** Components the runtime draws (not rewritten in JSX), with what they become. */
export const RUNTIME_COMPONENTS: Readonly<Record<string, { mapping: string; confidence: Confidence }>> = {
  Toggle: { mapping: "toggle (a bare Decky toggle has no label: \"Option\" is shown)", confidence: "medium" },
  Button: { mapping: "button", confidence: "high" },
  DialogButtonPrimary: { mapping: "button (primary)", confidence: "high" },
  DialogButtonSecondary: { mapping: "button", confidence: "high" },
  ProgressBarItem: { mapping: "progress", confidence: "high" },
  SidebarNavigation: { mapping: "tabs (one per page; the route of each page is not used)", confidence: "medium" },
  Carousel: { mapping: "a wrapping row of its items", confidence: "low" },
  Marquee: { mapping: "text", confidence: "medium" },
  Menu: { mapping: "a column of buttons (showContextMenu opens it in a modal)", confidence: "low" },
  MenuGroup: { mapping: "a section of buttons", confidence: "low" },
  MenuItem: { mapping: "button (closes the menu modal)", confidence: "low" },
  MenuSeparator: { mapping: "nothing", confidence: "low" },
  ReorderableList: { mapping: "a list (reordering is not available)", confidence: "low" },
  ColorPickerModal: { mapping: "not supported: a warning callout", confidence: "none" },
  ConfirmModal: { mapping: "a section with OK and Cancel buttons (inside a modal)", confidence: "medium" },
  ModalRoot: { mapping: "its children (the modal is the Bathysphere modal)", confidence: "medium" },
  SimpleModal: { mapping: "its children", confidence: "medium" },
  ModalPosition: { mapping: "its children", confidence: "medium" },
  DialogBody: { mapping: "column", confidence: "medium" },
  DialogBodyText: { mapping: "text", confidence: "medium" },
  DialogControlsSection: { mapping: "section", confidence: "medium" },
  DialogControlsSectionHeader: { mapping: "heading text", confidence: "medium" },
  DialogHeader: { mapping: "heading text", confidence: "medium" },
  DialogSubHeader: { mapping: "caption text", confidence: "medium" },
  DialogLabel: { mapping: "caption text", confidence: "medium" },
  DialogFooter: { mapping: "row", confidence: "medium" },
  ScrollPanel: { mapping: "its children (surfaces scroll by themselves)", confidence: "high" },
  ScrollPanelGroup: { mapping: "its children (surfaces scroll by themselves)", confidence: "high" },
  ScrollableWindow: { mapping: "its children", confidence: "high" },
  FocusRing: { mapping: "its children (the host draws focus)", confidence: "high" },
  FooterLegend: { mapping: "its children (the host draws the legend; use actionLabel)", confidence: "medium" },
  ErrorBoundary: { mapping: "its children (the compatibility runtime has its own error boundaries)", confidence: "high" },
  Panel: { mapping: "its children", confidence: "medium" },
  ControlsList: { mapping: "a wrapping row", confidence: "medium" },
  SuspensefulImage: { mapping: "image (asset:, https: or data: sources only)", confidence: "medium" },
};

// ------------------------------------------------------------------------------------------------
// Steam internals

/** @decky/ui names that look into or patch Steam's own code: L3-only, nothing in Bathysphere. */
export const L3_FUNCTIONS: ReadonlySet<string> = new Set([
  "findModule", "findModuleChild", "findModuleExport", "findModuleByExport", "findModuleDetailsByExport", "findClass",
  "findClassModule", "findClassByName", "findSP", "findInReactTree", "findInTree", "getReactRoot", "getReactInstance",
  "fakeRenderComponent", "wrapReactType", "wrapReactClass", "createReactTreePatcher", "injectFCTrampoline",
  "afterPatch", "beforePatch", "replacePatch", "getGamepadNavigationTrees", "getFocusNavController", "webpackCache",
  "classMap", "CommonUIModule", "IconsModule", "ReactRouter",
]);

export const PATCH_FUNCTIONS: ReadonlySet<string> = new Set(["afterPatch", "beforePatch", "replacePatch", "wrapReactType", "wrapReactClass", "createReactTreePatcher", "injectFCTrampoline"]);

// ------------------------------------------------------------------------------------------------
// SteamClient

export interface SteamMapping {
  mapping: string;
  confidence: Confidence;
  permission?: string;
  feature?: string;
}

/** Methods on the plugin-callable allowlist (SPEC §7.2) and their permission: the list hostd compiles in, loaded from
 * bathys-proto's export (src/callable.ts). */
export const PLUGIN_CALLABLE: Readonly<Record<string, string>> = Object.fromEntries(
  Object.entries(loadPluginCallable().methods).map(([k, v]) => [k, v.permission]),
);
const LISTED_REGISTRATIONS = new Set(Object.entries(loadPluginCallable().methods).filter(([, v]) => v.kind === "register").map(([k]) => k));

export const STEAM_CLIENT: Readonly<Record<string, SteamMapping>> = {
  "Apps.RegisterForAppDetails": { mapping: "host.steam.apps.details(appid) once, adapted to Steam's field names (unAppID, strDisplayName, iInstallFolder, …); later changes are not reported", confidence: "medium", permission: "steam.apps.read", feature: "steam-apps" },
  "GameSessions.RegisterForAppLifetimeNotifications": { mapping: "events app.started / app.stopped (SPEC §5.2)", confidence: "medium", permission: "steam.apps.read", feature: "steam-apps" },
  "System.RegisterForOnSuspendRequest": { mapping: "event session.suspend (no permission)", confidence: "high" },
  "System.RegisterForOnResumeFromSuspend": { mapping: "event session.resume (no permission)", confidence: "high" },
  "Apps.RunGame": { mapping: "host.steam.apps.launch(appid) (user-initiated only, 1 per 30 s)", confidence: "medium", permission: "steam.apps.launch", feature: "steam-launch" },
  "Apps.SetAppLaunchOptions": { mapping: "host.steam.apps.launchOptions.set(appid, {vars, args}): only manifest-declared vars from the host's allowlist (SPEC §3.2 launchOptions); port by hand", confidence: "low", permission: "steam.apps.launchOptions" },
  "Apps.GetLaunchOptionsForApp": { mapping: "host.steam.apps.launchOptions.get(appid) (permission steam.apps.launchOptions); port by hand", confidence: "low", permission: "steam.apps.launchOptions" },
  "Apps.GetAllShortcuts": { mapping: "host.steam.apps.list() with permission steam.shortcuts.read; port by hand", confidence: "low" },
  "Apps.GetShortcutData": { mapping: "host.steam.apps.details(appid).shortcut with permission steam.shortcuts.read; port by hand", confidence: "low" },
  "URL.ExecuteSteamURL": { mapping: "never available to plugins (SPEC §7.2)", confidence: "none" },
  "Browser.OpenDevTools": { mapping: "never available to plugins (SPEC §7.2)", confidence: "none" },
};

export function steamMapping(method: string): SteamMapping {
  const m = STEAM_CLIENT[method];
  if (m) return m;
  const perm = PLUGIN_CALLABLE[method];
  const short = method.split(".").pop() ?? method;
  if (perm && LISTED_REGISTRATIONS.has(method)) return { mapping: "a reviewed registration: its callbacks reach plugins built with `bathys-plugin build --decky` (SPEC §5.6), not converted ones", confidence: "none" };
  if (perm && !/^(Get|Is|Has|BIs|BHas|BCan)[A-Z]/.test(short)) return { mapping: `host.steam.call("${method}", …), a reviewed write: declare it in the manifest's steamWrites (L2; permissions steam.shim and ${perm}; after a press or from an open surface)`, confidence: "medium", permission: perm, feature: "steam-call" };
  if (perm) return { mapping: `host.steam.call("${method}") through the plugin-callable allowlist (L2; permissions steam.shim and ${perm})`, confidence: "medium", permission: perm, feature: "steam-call" };
  if (/^(Register|Unregister)/.test(short)) return { mapping: "no equivalent: Steam's callbacks do not reach plugins (the stand-in returns a no-op registration)", confidence: "none" };
  if (/^(Get|Is|Has|BIs|BHas|BCan)[A-Z]/.test(short)) return { mapping: "not on the plugin-callable allowlist (SPEC §7.2); read the data from a broker method (§5.3) or ask for an allowlist entry", confidence: "none" };
  return { mapping: "no equivalent: writes to Steam become typed broker methods only (SPEC §7.2); the stand-in rejects with ENOTSUP", confidence: "none" };
}

/** Decky `Router`/`Navigation` members. */
export const ROUTER_MEMBERS: Readonly<Record<string, SteamMapping>> = {
  Navigate: { mapping: "a route the plugin registered opens as a modal over the current surface; Steam's own pages cannot be opened", confidence: "medium" },
  NavigateToExternalWeb: { mapping: "host.ui.openUrl(url): the host's open-URL sheet (https only, within 2 s of a press)", confidence: "high", permission: "ui.openUrl", feature: "openurl" },
  NavigateToSteamWeb: { mapping: "host.ui.openUrl on store.steampowered.com", confidence: "medium", permission: "ui.openUrl", feature: "openurl" },
  NavigateBack: { mapping: "closes the compatibility modal, else nothing (B is host-reserved)", confidence: "medium" },
  CloseSideMenus: { mapping: "nothing: Bathysphere surfaces are not Steam's side menus", confidence: "high" },
  OpenSideMenu: { mapping: "nothing", confidence: "none" },
  OpenQuickAccessMenu: { mapping: "nothing: plugins cannot open Steam's menus", confidence: "none" },
  OpenMainMenu: { mapping: "nothing: plugins cannot open Steam's menus", confidence: "none" },
  MainRunningApp: { mapping: "host.steam.apps.current(), cached and kept fresh from app.started/app.stopped ({appid, display_name})", confidence: "medium", permission: "steam.apps.read", feature: "steam-apps" },
  RunningApps: { mapping: "event steam.apps.running ({appids})", confidence: "medium", permission: "steam.apps.read", feature: "steam-apps" },
};

// ------------------------------------------------------------------------------------------------
// Browser globals

export interface GlobalMapping {
  /** Replacement identifier (exported by dom.ts). */
  to: string;
  mapping: string;
  confidence: Confidence;
  permission?: string;
  feature?: string;
}

export const BROWSER_GLOBALS: Readonly<Record<string, GlobalMapping>> = {
  window: { to: "dkWindow", mapping: "a stand-in `window`: the runtime's globals and the stand-ins below; DOM members are undefined", confidence: "low" },
  document: { to: "dkDocument", mapping: "a stand-in `document`: queries find nothing, created elements are never drawn", confidence: "none" },
  localStorage: { to: "dkLocalStorage", mapping: "kept in memory and saved to host.storage (one key)", confidence: "high", permission: "storage", feature: "storage" },
  sessionStorage: { to: "dkSessionStorage", mapping: "kept in memory for the sandbox's life", confidence: "high" },
  navigator: { to: "dkNavigator", mapping: "a stand-in `navigator` (clipboard.writeText → host.clipboard.write)", confidence: "low" },
  location: { to: "dkLocation", mapping: "a fixed stand-in `location`", confidence: "low" },
  SteamClient: { to: "dkSteamClient", mapping: "a stand-in SteamClient: the methods listed under Steam client map to broker calls; others reject with ENOTSUP", confidence: "low" },
  requestAnimationFrame: { to: "dkRequestAnimationFrame", mapping: "a 16 ms timer", confidence: "medium" },
  cancelAnimationFrame: { to: "dkCancelAnimationFrame", mapping: "clearTimeout", confidence: "medium" },
  MutationObserver: { to: "dkMutationObserver", mapping: "observes nothing (there is no DOM)", confidence: "none" },
  ResizeObserver: { to: "dkResizeObserver", mapping: "observes nothing (there is no DOM)", confidence: "none" },
  IntersectionObserver: { to: "dkIntersectionObserver", mapping: "observes nothing (there is no DOM)", confidence: "none" },
  AbortController: { to: "dkAbortController", mapping: "a stand-in: requests cannot be cancelled, they time out", confidence: "low" },
  Intl: { to: "dkIntl", mapping: "a tiny stand-in (the runtime has no Intl): use the `date` and `number` UI props, which the host formats in the user's locale", confidence: "low" },
  performance: { to: "dkPerformance", mapping: "performance.now() = Date.now()", confidence: "medium" },
  CustomEvent: { to: "dkCustomEvent", mapping: "a plain event object", confidence: "medium" },
  EventTarget: { to: "dkEventTarget", mapping: "a small event bus", confidence: "medium" },
};

/** Steam's globals on `window` (stores): read as empty objects. */
export const STEAM_GLOBALS: ReadonlySet<string> = new Set([
  "SteamUIStore", "uiStore", "settingsStore", "appStore", "collectionStore", "appDetailsStore", "g_PopupManager",
  "LocalizationManager", "friendStore", "appAchievementProgressCache", "securitystore", "FocusNavController",
  "GamepadNavTree", "DeckyPluginLoader", "DFL", "SP_REACT", "SP_REACTDOM",
]);

// ------------------------------------------------------------------------------------------------
// react-icons -> SPEC §6.7 icon names

const ICON_KEYWORDS: ReadonlyArray<readonly [RegExp, string]> = [
  [/eye(slash|off|close|invisible|hide)|visibilityoff|hidden/, "eye-off"],
  [/eye|visib|view|show/, "eye"],
  [/unlock|lockopen/, "unlock"],
  [/lock|secure|shield/, "lock"],
  [/thumbs?down|dislike/, "thumbs-down"],
  [/thumbs?up|like/, "thumbs-up"],
  [/volume(off|mute|x|slash)|mute|soundoff|speakerslash/, "mute"],
  [/volume|sound|speaker|audio|music/, "volume"],
  [/externallink|openinnew|launch|popout|share/, "external-link"],
  [/chevronleft|arrowleft|angleleft|caretleft|navigatebefore|back/, "chevron-left"],
  [/chevronright|arrowright|angleright|caretright|navigatenext|forward/, "chevron-right"],
  [/chevronup|arrowup|angleup|caretup|expandless/, "chevron-up"],
  [/chevrondown|arrowdown|angledown|caretdown|expandmore/, "chevron-down"],
  [/download|clouddown/, "download"],
  [/upload|cloudup/, "upload"],
  [/trash|delete|bin|eraser|broom/, "trash"],
  [/plus|add|new/, "add"],
  [/minus|remove|subtract/, "remove"],
  [/check|tick|done|ok/, "check"],
  [/close|times|xmark|cancel|clear/, "close"],
  [/copy|clone|duplicate|clipboard/, "copy"],
  [/refresh|sync|redo|undo|rotate|replay|cached|autorenew|update|restore|history|loop|repeat/, "refresh"],
  [/settings|cog|gear|sliders|tune|wrench|tool|equalizer|adjust/, "settings"],
  [/info/, "info"],
  [/warning|exclamation|alert|caution/, "warning"],
  [/error|ban|bug|skull|stop(circle)?sign/, "error"],
  [/help|question|support|lifering/, "help"],
  [/search|magnif|find|zoom/, "search"],
  [/filter|funnel|sort/, "filter"],
  [/edit|pen|pencil|create|write/, "edit"],
  [/terminal|console|code|command/, "terminal"],
  [/folder|directory/, "folder"],
  [/file|document|page|note|text/, "file"],
  [/image|photo|picture|camera|gallery|palette|paint/, "image"],
  [/video|film|movie|youtube|camcorder/, "video"],
  [/pause/, "pause"],
  [/stop/, "stop"],
  [/play/, "play"],
  [/fullscreen|expand|maximize|arrowsalt/, "fullscreen"],
  [/star|favorite|bookmark/, "star"],
  [/clock|time|timer|hourglass|stopwatch|alarm|schedule/, "clock"],
  [/calendar|event|date/, "calendar"],
  [/news|rss|feed|megaphone|bullhorn/, "news"],
  [/globe|world|earth|language|translate|web|wifi|network|signal/, "globe"],
  [/home|house/, "home"],
  [/gamepad|game|controller|joystick|steam|playstation|xbox|dice|puzzle|chess/, "gamepad"],
  [/battery/, "battery"],
  [/bolt|flash|lightning|power|plug|charg|energy|zap/, "bolt"],
  [/cpu|microchip|memory|chip|processor|server|rocket|tachometer|speed|gauge|dashboard/, "cpu"],
  [/gpu|display|monitor|desktop|tv|screen|brightness|sun|moon|contrast|lightbulb/, "gpu"],
  [/fan|wind|air|snowflake|temperaturelow/, "fan"],
  [/thermometer|temperature|fire|heat|flame/, "thermometer"],
  [/link|chain|anchor/, "link"],
];

const ICON_PREFIX = /^(Fa6?|Md|Io5?|Bi|Ai|Bs|Fi|Gi|Go|Gr|Hi2?|Im|Ri|Si|Ti|Vsc|Wi|Cg|Tb|Lu|Pi|Fc|Di|Lia|Rx|Sl|Ci)(Reg|Solid|Outline|Fill|Filled|Round|Rounded|Sharp|Two[Tt]one)?/;

/** The SPEC §6.7 icon name closest to a react-icons component name, if any. */
export function iconFor(name: string): string | undefined {
  const base = name.replace(ICON_PREFIX, "").replace(/(Outline|Fill|Filled|Sharp|Round|Rounded|Alt|Solid|Circle|Square|Box|2|3)+$/g, "").toLowerCase();
  if (!base) return undefined;
  for (const [re, icon] of ICON_KEYWORDS) if (re.test(base)) return icon;
  return undefined;
}

// ------------------------------------------------------------------------------------------------
// Contributions for L3-only constructs

export type Contribution = "gamePageSections" | "quickAccessTabs" | "libraryContextMenu";

/** The closest Bathysphere contribution for an L3 construct, from the strings around it. */
export function closestContribution(context: string): Contribution | undefined {
  if (/\/library\/app\/|AppDetails|appDetails|appid|gameDetail|GamePage|gamePage|basicAppDetailsSection|appDetailsClasses|PlaySection|playSection/.test(context)) return "gamePageSections";
  if (/ContextMenu|contextMenu|LibraryContextMenu|MenuItem/.test(context)) return "libraryContextMenu";
  if (/QuickAccess|quickAccess|\bqam\b|QAM|TabMaster|qamTabs/.test(context)) return "quickAccessTabs";
  return undefined;
}
