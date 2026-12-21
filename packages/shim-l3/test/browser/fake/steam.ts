// SPDX-License-Identifier: GPL-2.0-or-later
// A fake SharedJSContext page of a webpack-era Steam client for shim-l3's browser tests: real
// React 19.1.1 (the version Steam ships), a webpack 5 style module registry on
// `webpackChunksteamui` whose factories hold the components (so `String(factory)` and the
// components' `toString()` carry the anchor pack's markers, as in Steam), a Steam-like focus
// engine (nav.ts), a library game page with Play, the AppDetailsContainer anchor and tabs, the
// Quick Access menu with its tabs host, the library app context menu and a modal manager.
// With `window.__fakeEra = "vite"` the same app runs as a Vite-era page (see VITE below).
// Test controls are on `window.__fake` (this page's own global; shim-l3 adds nothing).
import * as React from "react";
import * as ReactDOM from "react-dom";
import * as ReactDOMClient from "react-dom/client";
import { attachNode, FocusNavNode, FocusNavTree, type Press } from "./nav";

type Factory = (module: { exports: Record<string, unknown> }, exports: Record<string, unknown>, require: Req) => void;
type Req = ((id: string) => Record<string, unknown>) & { m: Record<string, Factory>; c: Record<string, { exports: Record<string, unknown> }> };

const tree = new FocusNavTree(document);
const W = window as unknown as Record<string, unknown>;
/**
 * `window.__fakeEra = "vite"` (set by the page before this script): no webpack registry; the
 * modules are handed to the page's ES module chunks instead (vite.test.ts serves them), which
 * export them the way a Vite build's chunks do.
 */
const VITE = W["__fakeEra"] === "vite";
// how many times this bundle ran in this window (a second run means something re-executed it)
W["__fakeRuns"] = ((W["__fakeRuns"] as number) ?? 0) + 1;
W["__fakeNavTree"] = tree;

// webpack's export helper: enumerable getters, like n.d(t, {Z: () => X})
const d = (exports: Record<string, unknown>, defs: Record<string, () => unknown>): void => {
  for (const [k, g] of Object.entries(defs)) Object.defineProperty(exports, k, { enumerable: true, get: g });
};
W["__fakeD"] = d;

/** The Quick Access view's document when it is an iframe (made on first use when `make`). */
function qamFrameDoc(make: boolean): Document | null {
  let f = document.getElementById("qam-frame") as HTMLIFrameElement | null;
  if (!f && make) f = document.body.appendChild(Object.assign(document.createElement("iframe"), { id: "qam-frame" }));
  return f?.contentDocument ?? null;
}

const modules: Record<string, Factory> = {
  // React's module: the exports object Steam renders with
  "17000": (m) => {
    const R = React as unknown as Record<string, unknown>;
    void [R.createElement, R.useState, R.useEffect, R.forwardRef, R.memo, R.__CLIENT_INTERNALS_DO_NOT_USE_OR_WARN_USERS_THEY_CANNOT_UPGRADE];
    m.exports = R;
  },
  // react-dom
  "17001": (m) => {
    const D = ReactDOM as unknown as Record<string, unknown>;
    void [D.createPortal, D.flushSync, D.__DOM_INTERNALS_DO_NOT_USE_OR_WARN_USERS_THEY_CANNOT_UPGRADE];
    m.exports = D;
  },
  // react-dom/client
  "17002": (m) => {
    const C = ReactDOMClient as unknown as Record<string, unknown>;
    void [C.createRoot, C.hydrateRoot];
    m.exports = C;
  },
  // Valve's Focusable (the Panel variant) and the nav context
  "20001": (m, exports, n) => {
    const R = n("17000") as unknown as typeof React;
    const NavContext = R.createContext<FocusNavNode | null>(null);
    function Inner(props: { node: FocusNavNode; elProps: Record<string, unknown>; outer?: React.Ref<HTMLDivElement>; children?: React.ReactNode }): React.ReactElement {
      const ref = R.useRef<HTMLDivElement | null>(null);
      R.useImperativeHandle(props.outer, () => ref.current!, []);
      R.useLayoutEffect(() => {
        const node = props.node;
        node.m_element = ref.current;
        node.m_Parent?.AddChild(node);
        node.m_bMounted = true;
        const detach = attachNode(node);
        return () => {
          detach();
          node.m_Parent?.RemoveChild(node);
          node.m_bMounted = false;
          if (tree.focused === node) tree.focused = null;
        };
      }, [props.node]);
      return R.createElement("div", { ref, ...props.elProps }, props.children);
    }
    // as Steam's, a forwardRef to its element, which takes the element props it does not use itself
    const Focusable = R.forwardRef(function Focusable(props: Record<string, unknown>, outer: React.Ref<HTMLDivElement>): React.ReactElement {
      const { children, className, focusClassName, focusWithinClassName, onActivate, onCancel, ...rest } = props;
      void focusClassName;
      void focusWithinClassName;
      const flow = props["flow-children"];
      const parent = R.useContext(NavContext) ?? tree.root;
      const nodeRef = R.useRef<FocusNavNode | null>(null);
      if (!nodeRef.current || nodeRef.current.m_Parent !== parent) nodeRef.current = new FocusNavNode(tree, parent, props);
      const node = nodeRef.current;
      node.m_Properties = { ...props, onActivate, onCancel };
      const leaf = node.leaf;
      const elProps: Record<string, unknown> = { className, "data-flow": flow, "data-label": rest["data-label"] };
      for (const [k, v] of Object.entries(rest)) if (k === "style" || k === "role" || /^on(Click|Focus|Blur|Mouse|Pointer)/.test(k)) elProps[k] = v;
      if (leaf) elProps["tabIndex"] = 0;
      return R.createElement(NavContext.Provider, { value: node }, R.createElement(Inner, { node, elProps, outer }, children as React.ReactNode));
    });
    d(exports, { M: () => Focusable, ctx: () => NavContext });
  },
  // DialogButton
  "20002": (m, exports, n) => {
    const R = n("17000") as unknown as typeof React;
    const F = n("20001")["M"] as React.FC<Record<string, unknown>>;
    const DialogButton = R.forwardRef(function DialogButton(props: { onClick?: (e?: unknown) => void; onOKButton?: () => void; children?: React.ReactNode; disabled?: boolean; className?: string; style?: unknown; "data-label"?: string }, ref): React.ReactElement {
      const cls = ["DialogButton", "_DialogLayout", "Secondary", props.className ?? ""].join(" ").trim();
      return R.createElement(F, { ref, className: cls, style: props.style, focusable: true, onActivate: () => (props.onOKButton ?? props.onClick)?.(), onClick: props.onClick, "data-label": props["data-label"] ?? `button:${String(props.children)}` }, props.children);
    });
    d(exports, { En: () => DialogButton });
  },
  // ModalRoot (GenericDialog)
  "20003": (m, exports, n) => {
    const R = n("17000") as unknown as typeof React;
    const F = n("20001")["M"] as React.FC<Record<string, unknown>>;
    const Pos = n("60001")["pos"] as React.FC<Record<string, unknown>>;
    function ModalRoot(props: { closeModal?: () => void; onCancel?: () => unknown; onOK?: () => unknown; children?: React.ReactNode }): React.ReactElement {
      if (!props.closeModal && !props.onCancel) throw new Error(`Either closeModal or onCancel should be passed to GenericDialog. Classes: x`);
      const esc = (): void => void ((props.onCancel && props.onCancel()) || (props.closeModal && props.closeModal()));
      return R.createElement(Pos, { onEscKeypress: esc }, R.createElement("div", { className: "ModalRoot", "data-props": Object.keys(props).sort().join(" ") }, R.createElement(F, { "flow-children": "column", "data-label": "modal" }, props.children)));
    }
    d(exports, { Dt: () => ModalRoot });
  },
  // showModal
  "20004": (m, exports, n) => {
    const R = n("17000") as unknown as typeof React;
    const C = n("17002") as unknown as typeof ReactDOMClient;
    function showModal(el: React.ReactElement, win: Window, title?: string, opts?: { bHideMainWindowForPopouts?: boolean }): { Close(): void } {
      const manager = { ShowLegacyPopupModal: null as unknown, bDisableBackgroundDismiss: (el.props as Record<string, unknown>)["bDisableBackgroundDismiss"] };
      void manager;
      void title;
      void opts?.bHideMainWindowForPopouts;
      const layer = win.document.createElement("div");
      layer.className = "fake-modal-layer";
      win.document.body.appendChild(layer);
      const root = C.createRoot(layer);
      const hid = state.qamVisible;
      const close = (): void => {
        openModals.delete(close);
        root.unmount();
        layer.remove();
        // Steam shows the Quick Access it hid again after the modal closes
        if (hid && state.qamBack) setTimeout(() => fake.qam(true), 100);
      };
      openModals.add(close);
      root.render(R.cloneElement(el, { closeModal: close } as Record<string, unknown>));
      // Steam hides Quick Access when a modal or a menu opens
      if (state.qamVisible) fake.qam(false);
      return { Close: close };
    }
    d(exports, { Sr: () => showModal });
  },
  // TextField
  "20005": (m, exports, n) => {
    const R = n("17000") as unknown as typeof React;
    const F = n("20001")["M"] as React.FC<Record<string, unknown>>;
    class TextField extends R.Component<{ label?: string; value?: string; onChange?: (e: { target: { value: string } }) => void; focusOnMount?: boolean }> {
      static validateUrl(s: string): boolean {
        return /^https?:/.test(s);
      }
      static validateEmail(s: string): boolean {
        return s.includes("@");
      }
      private ref = R.createRef<HTMLInputElement>();
      override componentDidMount(): void {
        if (this.props.focusOnMount) this.ref.current?.focus();
      }
      override render(): React.ReactNode {
        return R.createElement(
          F,
          { focusable: true, className: "TextField", "data-label": `textfield:${this.props.label ?? ""}` },
          R.createElement("label", null, this.props.label),
          R.createElement("input", { ref: this.ref, className: "fake-text-input", ...(this.props.value !== undefined ? { value: this.props.value } : { defaultValue: (this.props as { defaultValue?: string }).defaultValue }), onChange: (e: React.ChangeEvent<HTMLInputElement>) => this.props.onChange?.({ target: { value: e.target.value } }) }),
        );
      }
    }
    d(exports, { vn: () => TextField });
  },
  // Steam's dialog components the element look draws (each holds the markers of its lookup in the shipped
  // packs' `elements` point), its modal position and confirm dialog, its spinner and marquee, and two class maps.
  // Left out, so they draw as a div with their children: SliderField, SidebarNavigation,
  // ScrollPanelGroup, SteamSpinner and the progress bars.
  "60001": (m, exports, n) => {
    const R = n("17000") as unknown as typeof React;
    const F = n("20001")["M"] as React.FC<Record<string, unknown>>;
    const Btn = n("20002")["En"] as React.FC<Record<string, unknown>>;
    const gpd = n("60002") as Record<string, string>;
    const ModalCtx = R.createContext<Record<string, unknown>>({});
    // the gamepad modal position: B on anything in it, and a tap on its backdrop, go to onEscKeypress
    function GamepadPos(props: { onEscKeypress?: () => void; children?: React.ReactNode }): React.ReactElement {
      const esc = props.onEscKeypress;
      return R.createElement(
        "div",
        { className: "fake-modal-position", onClick: (e: React.MouseEvent) => e.target === e.currentTarget && esc?.() },
        R.createElement(F, { className: "fake-modal-dialog", "flow-children": "column", onCancelButton: () => esc?.(), "data-label": "modal-position" }, props.children),
      );
    }
    function ModalPos(props: Record<string, unknown>): React.ReactElement {
      const C = (R.useContext(ModalCtx).ModalPosition as React.FC<Record<string, unknown>> | undefined) ?? GamepadPos;
      return R.createElement(C, props);
    }
    const Field = R.forwardRef(function Field(props: Record<string, unknown>, ref): React.ReactElement {
      const { label, description, children, className, style, onActivate, focusable, iconLocation, scrollIntoViewWhenChildFocused, spacingBetweenLabelAndChild, childrenLayout } = props;
      void [iconLocation, scrollIntoViewWhenChildFocused, spacingBetweenLabelAndChild];
      // a Steam component that throws on what it is given (the tests' stand-in for one)
      if (label === "throw") throw new Error("a Steam component failed");
      return R.createElement(
        F,
        { ref, className: ["fake-field", gpd["Field"], childrenLayout === "below" ? "fake-below" : "", className].filter(Boolean).join(" "), style, focusable: !!focusable || !!onActivate, onActivate, "data-label": `field:${typeof label === "string" ? label : ""}` },
        label ? R.createElement("div", { className: gpd["FieldLabel"] }, label as React.ReactNode) : null,
        description ? R.createElement("div", { className: gpd["FieldDescription"] }, description as React.ReactNode) : null,
        R.createElement("div", { className: gpd["FieldChildrenInner"] }, children as React.ReactNode),
      );
    });
    function Toggle(props: { value?: boolean; onChange?: (v: boolean) => void; disabled?: boolean }): React.ReactElement {
      const kind = "ToggleControl";
      return R.createElement(F, { className: `fake-toggle ${props.value ? "On" : ""}`, role: "checkbox", focusable: true, onActivate: () => !props.disabled && props.onChange?.(!props.value), "data-label": `toggle:${kind}` }, props.value ? "On" : "Off");
    }
    const ToggleField = R.forwardRef(function ToggleField(props: Record<string, unknown>, ref): React.ReactElement {
      const kind = "ToggleField";
      void kind;
      return R.createElement(Field, { ref, label: props["label"], description: props["description"], className: props["className"], style: props["style"] }, R.createElement(Toggle, { value: props["checked"] as boolean, onChange: props["onChange"] as (v: boolean) => void, disabled: props["disabled"] as boolean }));
    });
    class DialogCheckbox extends R.Component<Record<string, unknown>> {
      override render(): React.ReactNode {
        return R.createElement(F, { className: "DialogCheckbox", focusable: true, onActivate: () => (this.props["onChange"] as (v: boolean) => void)?.(!this.props["checked"]) }, this.props["label"] as React.ReactNode);
      }
    }
    // the dialog drop-down: a button that opens its menu of rgOptions; choosing one calls onChange with it
    class Dropdown extends R.Component<Record<string, unknown>, { open: boolean }> {
      override state = { open: false };
      ShowMenu(): void {
        if ((this.props["onMenuWillOpen"] as ((f: () => void) => unknown) | undefined)?.(() => undefined) === false) return;
        this.setState({ open: true });
      }
      override render(): React.ReactNode {
        const opts = (this.props["rgOptions"] as { data: unknown; label: React.ReactNode }[]) ?? [];
        const sel = opts.find((o) => o.data === this.props["selectedOption"]);
        const menu = R.createElement(
          F,
          { className: "fake-dropdown-menu", "flow-children": "column" },
          opts.map((o, i) => R.createElement(F, { key: i, focusable: true, onActivate: () => (this.setState({ open: false }), (this.props["onChange"] as (o: unknown) => void)?.(o)), "data-label": `option:${i}` }, o.label)),
        );
        // with `__menuInFrame`, Steam draws the menu in a window of its own (here the frame's document)
        const other = W["__menuInFrame"] ? qamFrameDoc(true) : null;
        return R.createElement(
          "div",
          { className: "fake-dropdown" },
          R.createElement(F, { focusable: true, onActivate: () => this.ShowMenu(), "data-label": "dropdown" }, sel ? sel.label : (this.props["strDefaultLabel"] as string) ?? ""),
          this.state.open ? (other ? (n("17001") as unknown as typeof ReactDOM).createPortal(menu, other.body) : menu) : null,
        );
      }
    }
    function DropdownItem(props: Record<string, unknown>): React.ReactElement {
      const kind = "DropDownField";
      void kind;
      const { label, description, ...rest } = props;
      return R.createElement(Field, { label, description }, R.createElement(Dropdown, rest));
    }
    const Primary = R.forwardRef(function Primary(props: Record<string, unknown>, ref): React.ReactElement {
      const cls = ["DialogButton", "_DialogLayout", "Primary"].join(" ");
      return R.createElement(F, { ref, className: cls, focusable: true, onActivate: () => (props["onClick"] as () => void)?.(), "data-label": `primary:${String(props["children"])}` }, props["children"] as React.ReactNode);
    });
    function DialogHeader(props: { children?: React.ReactNode; setHeaderId?: unknown }): React.ReactElement {
      void props.setHeaderId;
      return R.createElement("div", { className: "DialogHeader", role: "heading" }, props.children);
    }
    // as Steam's: B and Cancel run onGamepadCancel, else onCancel, then closeModal; OK runs onOK, then closeModal. As on
    // the stable client 10397658, it reads no strGamepadCancelDescription.
    function ConfirmModal(props: Record<string, unknown>): React.ReactElement {
      const { strTitle, strDescription, strOKButtonText, strCancelButtonText, onGamepadCancel, bProgressDialog, children } = props;
      void bProgressDialog;
      const then = (f: unknown) => (): void => {
        if (typeof f === "function") f();
        (props["closeModal"] as (() => void) | undefined)?.();
      };
      const Root = n("20003")["Dt"] as React.FC<Record<string, unknown>>;
      return R.createElement(
        Root,
        { closeModal: props["closeModal"], onCancel: props["onCancel"] },
        R.createElement("div", { className: "DialogHeader", "data-props": Object.keys(props).sort().join(" ") }, strTitle as React.ReactNode),
        R.createElement(
          F,
          { "flow-children": "column", onCancelButton: then(onGamepadCancel ?? props["onCancel"]), "data-label": "confirm" },
          R.createElement("div", { className: "DialogBodyText" }, strDescription as React.ReactNode),
          children as React.ReactNode,
          R.createElement(Primary, { onClick: then(props["onOK"]) }, (strOKButtonText as string) ?? "Confirm"),
          R.createElement(Btn, { onClick: then(props["onCancel"]), "data-label": "confirm-cancel" }, (strCancelButtonText as string) ?? "Cancel"),
        ),
      );
    }
    // Steam's spinner icon (its markers: one of its path's numbers, and its `Spinner` prop)
    function Spinner(props: Record<string, unknown>): React.ReactElement {
      void props["Spinner"];
      return R.createElement("svg", { className: "fake-spinner", viewBox: "0 0 36 36", width: 12, height: 12 }, R.createElement("path", { d: "M18 10C17.4696 10 16.9609 9.78929 16.5858 9.41421" }));
    }
    // Steam's marquee (its markers: its fadeLength and resetOnPause props); here its first output is a portal
    function Marquee(props: { fadeLength?: number; resetOnPause?: boolean; children?: React.ReactNode }): React.ReactElement {
      void [props.fadeLength, props.resetOnPause];
      const echo = (n("17001") as unknown as typeof ReactDOM).createPortal(R.createElement("span", { className: "fake-marquee-echo" }), document.body);
      return R.createElement(R.Fragment, null, echo, R.createElement("div", { className: "fake-marquee" }, props.children));
    }
    d(exports, { pos: () => ModalPos, fld: () => Field, tgl: () => Toggle, tgf: () => ToggleField, chk: () => DialogCheckbox, dd: () => Dropdown, ddi: () => DropdownItem, pri: () => Primary, hdr: () => DialogHeader, cm: () => ConfirmModal, spn: () => Spinner, mq: () => Marquee });
  },
  // Steam's tabbed page, in a MobX observer that hides its code (a Vite build exports it beside many others)
  "60004": (m, exports, n) => {
    const R = n("17000") as unknown as typeof React;
    const F = n("20001")["M"] as React.FC<Record<string, unknown>>;
    type Tab = { id: string; title: React.ReactNode; content: React.ReactNode; feature?: number; bTitleAlreadyLocalized?: boolean; renderTabAddon?: () => React.ReactNode; tabAddonPosition?: string };
    const observer = <P extends object>(render: (p: P) => React.ReactElement) => R.memo((p: P) => render(p));
    const BIsFeatureBlocked = (f: number) => f < 0;
    const Page = (props: { tabs: Tab[]; activeTab: string; onShowTab: (id: string) => void; cancelSkipTabHeader?: boolean }): React.ReactElement => {
      const tabs = props.tabs.filter((t) => !t.feature || !BIsFeatureBlocked(t.feature));
      void [props.cancelSkipTabHeader, tabs[0]?.renderTabAddon, tabs[0]?.tabAddonPosition];
      const on = tabs.find((t) => t.id === props.activeTab) ?? tabs[0]!;
      // a title not marked as translated is looked up as a string
      const title = (t: Tab) => (t.bTitleAlreadyLocalized ? t.title : (t.title as string).charAt(0) === "#" ? "translated" : t.title);
      return R.createElement(
        "div",
        { className: "fake-tabs" },
        tabs.map((t) => R.createElement(F, { key: t.id, focusable: true, "data-label": `tab:${t.id}`, onActivate: () => props.onShowTab(t.id) }, title(t))),
        R.createElement("div", { className: "fake-tab-content" }, on.id, on.content),
      );
    };
    d(exports, { xC: () => Tabs, ctx: () => Ctx, V: () => Count });
    const Tabs = observer(Page);
    const Ctx = R.createContext(null);
    function Count(): null {
      return null;
    }
  },
  // the gamepad dialog's and the Quick Access controls' class maps
  "60002": (m) => {
    m.exports = { Field: "_fakeField", FieldLabel: "_fakeFieldLabel", FieldDescription: "_fakeFieldDescription", FieldChildrenInner: "_fakeFieldChildren", ActiveAndUnfocused: "_fakeAAU", DropDownControlButtonContents: "_fakeDDC" };
  },
  "60003": (m) => {
    m.exports = { PanelSection: "_fakePanelSection", PanelSectionTitle: "_fakePanelSectionTitle", PanelSectionRow: "_fakePanelSectionRow", BatterySectionContainer: "_fakeBattery" };
  },
  // the game page's class map
  // (a Vite build names CSS-module classes by hash: the vite pack's values)
  "20006": (m) => {
    m.exports = VITE
      ? { AppDetailsContainer: "hKFZHHtKR24-", AppDetailsRoot: "FxbXgQP6ze4-", PlaySection: "_fakePlaySection", HeaderLoaded: "_fakeHeaderLoaded" }
      : { AppDetailsContainer: "_fakeAppDetailsContainer", AppDetailsRoot: "_fakeAppDetailsRoot", PlaySection: "_fakePlaySection", HeaderLoaded: "_fakeHeaderLoaded" };
  },
  // the Quick Access menu's class map
  "20007": (m) => {
    m.exports = VITE
      ? { QuickAccessMenu: "_fakeQam", Title: "_fakeQamTitle", Container: "z-7owsLBLxU-", ViewPlaceholder: "_fakeQamPlaceholder" }
      : { QuickAccessMenu: "_fakeQam", Title: "_fakeQamTitle", Container: "_fakeQamContainer", ViewPlaceholder: "_fakeQamPlaceholder" };
  },
  // Steam's modal manager root: a memo, around the Quick Access menu's content and other windows'
  // (here one that re-renders on its own, through window.__fake.tick())
  "20008": (m, exports, n) => {
    const R = n("17000") as unknown as typeof React;
    const ModalManagerRoot = R.memo(function ModalManagerRootImpl(props: { children?: React.ReactNode }) {
      return R.createElement(R.Fragment, null, props.children);
    });
    function OtherWindow(): React.ReactElement {
      const [n, set] = R.useState(0);
      W["__fakeTick"] = () => set((x) => x + 1);
      return R.createElement(ModalManagerRoot, null, R.createElement("span", { hidden: true }, String(n)));
    }
    d(exports, { root: () => ModalManagerRoot, other: () => OtherWindow });
  },
  // the Quick Access menu
  "30001": (m, exports, n) => {
    const R = n("17000") as unknown as typeof React;
    const F = n("20001")["M"] as React.FC<Record<string, unknown>>;
    const ModalManagerRoot = n("20008")["root"] as React.FC<{ children?: React.ReactNode }>;
    const qcls = n("20007") as Record<string, string>;
    function TabPanel(props: { panel: React.ReactNode; title: React.ReactNode; bActive: boolean; tabKey: string }): React.ReactElement {
      return R.createElement(
        "div",
        { className: `quickaccess_content_${props.tabKey}`, "data-tab-key": props.tabKey, hidden: !props.bActive, id: `quickaccess_tab_${props.tabKey}` },
        // as Steam: the title drawn as given (its own tabs give theirs in its Title class)
        R.createElement("div", { className: "qam-header" }, typeof props.title === "string" ? R.createElement("div", { className: qcls["Title"] }, props.title) : props.title),
        props.bActive ? props.panel : null,
      );
    }
    // as in Steam, each tab's panel is drawn through a memo of its own
    const TabSlot = R.memo(function TabSlotImpl(props: Parameters<typeof TabPanel>[0]) {
      return R.createElement(TabPanel, props);
    });
    type QamTab = { key: string; title: React.ReactNode; tab?: React.ReactNode; panel: React.ReactNode };
    function TabButtons(props: { tabs: QamTab[]; activeTab: string; setActive: (k: string) => void }): React.ReactElement {
      return R.createElement(
        F,
        { "flow-children": "column", className: "qam-tabs", "data-label": "qam-tabs" },
        props.tabs.map((t) => R.createElement(F, { key: t.key, focusable: true, onActivate: () => props.setActive(t.key), "data-label": `qamtab:${t.key}`, className: "qam-tab" }, t.tab ?? null, t.title)),
      );
    }
    function TabPanels(props: { tabs: QamTab[]; activeTab: string }): React.ReactElement {
      return R.createElement(
        F,
        { "flow-children": "column", className: "qam-panel", "data-label": "qam-panel" },
        props.tabs.map((t) => R.createElement(TabSlot, { key: t.key, tabKey: t.key, panel: t.panel, title: t.title, bActive: t.key === props.activeTab })),
      );
    }
    // As in Steam: the menu body builds its tab list itself (one memoized array, built again when
    // what it depends on changes, here whether the menu is shown), takes the stored tab only if the
    // list holds it (else the first), and hands both to the tab buttons and the panels, all inside
    // the modal manager's root.
    function MenuBody(props: { visible: boolean; activeTab: string; setActive: (k: string) => void; onFocusNavDeactivated?: () => void }): React.ReactElement {
      void props.onFocusNavDeactivated;
      const tabs = R.useMemo<QamTab[]>(
        () => [
          { key: "notifications", title: "Notifications", panel: R.createElement(F, { focusable: true, "data-label": "notif-item" }, "No notifications") },
          { key: "settings", title: "Quick Settings", panel: R.createElement(F, { focusable: true, "data-label": "qs-item" }, "Brightness") },
        ],
        [props.visible],
      );
      const activeTab = tabs.some((t) => t.key === props.activeTab) ? props.activeTab : tabs[0]!.key;
      return R.createElement(
        ModalManagerRoot,
        null,
        R.createElement(
          F,
          { className: ["QuickAccess-Menu", "quick-access-menu"].join(" "), "flow-children": "row", "data-label": "qam" },
          R.createElement(TabButtons, { tabs, activeTab, setActive: props.setActive }),
          R.createElement(TabPanels, { tabs, activeTab }),
        ),
      );
    }
    const RD = n("17001") as unknown as typeof ReactDOM;
    // The menu's own view (Steam: a browser view, a document of its own), which the renderer draws
    // the body into: a div here, or with `__qamInFrame` set before the page loads, an iframe's.
    const view = (): HTMLElement => {
      const doc = W["__qamInFrame"] ? qamFrameDoc(true)! : document;
      return doc.getElementById("qam-view") ?? doc.body.appendChild(Object.assign(doc.createElement("div"), { id: "qam-view" }));
    };
    // With `qamStore` (as on the device): the renderer's props stay the same, and what it draws follows the menu
    // through a store, so opening the menu draws the body again without the renderer.
    function Shown(props: { children: React.ReactElement<{ visible: boolean; activeTab: string }> }): React.ReactElement {
      const [, force] = R.useReducer((x: number) => x + 1, 0);
      R.useEffect(() => (qamListeners.add(force), () => void qamListeners.delete(force)), []);
      const { qamVisible: visible, qamTab: activeTab } = state;
      return R.createElement("div", { style: { display: visible ? "block" : "none" } }, R.cloneElement(props.children, { visible, activeTab }));
    }
    const BrowserView = R.memo(function QuickAccessMenuBrowserViewImpl(props: { visible: boolean; activeTab: string; setActive: (k: string) => void; store?: boolean }) {
      const name = "QuickAccessMenuBrowserView";
      const body = R.createElement(MenuBody, { visible: props.visible, activeTab: props.activeTab, setActive: props.setActive, onFocusNavDeactivated: () => undefined });
      return R.createElement(
        "div",
        { className: qcls["Container"], "data-name": name },
        RD.createPortal(props.store ? R.createElement(Shown, null, body) : R.createElement("div", { style: { display: props.visible ? "block" : "none" } }, body), view()),
      );
    });
    const Embedded = R.memo(function QuickAccessMenuEmbeddedImpl() {
      return R.createElement("div", { "data-name": "QuickAccessMenuEmbedded" });
    });
    // Another loader that started with Steam, as measured with Decky running: it replaces the
    // renderer memo's `type` with a function (without the renderer's marker) that calls Steam's
    // renderer (kept since its start) or, chain-safe, the `type` it found, and gives the body's
    // element, found by its function, a stand-in of its own, which calls the body and adds the
    // loader's tab (key 999) to the first tab list in its output. Unpatching puts Steam's back.
    type El = { props?: Record<string, unknown>; children?: unknown; type?: unknown };
    const first = (x: unknown, ok: (e: El) => boolean): El | null => {
      if (Array.isArray(x)) return x.reduce<El | null>((f, y) => f ?? first(y, ok), null);
      if (!x || typeof x !== "object") return null;
      const e = x as El;
      return e.props && ok(e) ? e : first(e.props ? e.props["children"] : e.children, ok);
    };
    const steamRenderer = (BrowserView as unknown as { type: (p: unknown) => unknown }).type;
    const otherBody = (props: Parameters<typeof MenuBody>[0]): React.ReactElement => {
      const out = MenuBody(props);
      const list = first(out, (e) => Array.isArray(e.props!["tabs"]))?.props!["tabs"] as QamTab[] | undefined;
      if (list && !list.some((t) => (t.key as unknown) === 999)) list.push({ key: 999 as unknown as string, title: "Loader", panel: R.createElement(F, { focusable: true, "data-label": "loader-item" }, "Loader") });
      return out;
    };
    W["__fakeOtherLoader"] = (mode: "steam" | "current" | "off"): void => {
      const memo = BrowserView as unknown as { type: (p: unknown) => unknown };
      const inner = mode === "current" ? memo.type : steamRenderer;
      memo.type = mode === "off" ? steamRenderer : (p: unknown) => {
        const out = inner(p);
        const body = first(out, (e) => e.type === MenuBody);
        if (body) body.type = otherBody;
        return out;
      };
    };
    d(exports, { Gt: () => BrowserView, pZ: () => Embedded });
  },
  // the library game page
  "40001": (m, exports, n) => {
    const R = n("17000") as unknown as typeof React;
    const F = n("20001")["M"] as React.FC<Record<string, unknown>>;
    const cls = n("20006") as Record<string, string>;
    function Tabs(props: { fnOnCancelFromTabHeader: () => void }): React.ReactElement {
      void props.fnOnCancelFromTabHeader;
      return R.createElement(
        F,
        { "flow-children": "row", className: "tabs", "data-label": "tabs" },
        ["Activity", "Achievements", "Notes"].map((t) => R.createElement(F, { key: t, focusable: true, className: "tab", "data-label": `tab:${t}` }, t)),
      );
    }
    function AppOverview(props: { overview: { appid: number }; anchorMode: string; noAnchorProp: boolean }): React.ReactElement {
      const marker = "AppDetailsTabsActive";
      const appName = `App ${props.overview.appid}`;
      const header = R.createElement(
        "div",
        { className: `${cls["PlaySection"]} header` },
        R.createElement(
          F,
          { "flow-children": "row", className: "play-row", "data-label": "header", FocusActionButton: undefined, ScrollToTop: undefined },
          R.createElement(F, { focusable: true, className: "play", "data-label": "play", onActivate: () => undefined }, `▶ Play ${appName}`),
          R.createElement(F, { focusable: true, className: "gear", "data-label": "settings", onActivate: () => undefined }, "⚙"),
        ),
      );
      const tabsProps = props.noAnchorProp ? { other: () => undefined } : { fnOnCancelFromTabHeader: () => undefined };
      const container = R.createElement(
        "div",
        { className: `${cls["AppDetailsContainer"]} ${props.anchorMode}`, "data-marker": marker },
        R.createElement(Tabs as React.FC<Record<string, unknown>>, tabsProps),
        R.createElement(
          F,
          { "flow-children": "column", className: "content", "data-label": "content" },
          [1, 2, 3, 4].map((i) => R.createElement(F, { key: i, focusable: true, className: "item", "data-label": `item:${i}` }, `Activity item ${i}`)),
        ),
      );
      return R.createElement(F, { "flow-children": "column", className: cls["AppDetailsRoot"], "data-label": "page" }, header, container);
    }
    d(exports, { page: () => AppOverview });
  },
  // the library app context menu and Steam's menu item class
  "40002": (m, exports, n) => {
    const R = n("17000") as unknown as typeof React;
    const F = n("20001")["M"] as React.FC<Record<string, unknown>>;
    // the menu instance a context menu's items hide (Steam's context-menu context)
    const MenuContext = R.createContext<{ ForceHide(): void } | null>(null);
    class MenuItem extends R.Component<{ onSelected?: () => void; disabled?: boolean; bInteractableItem?: boolean; children?: React.ReactNode }> {
      static override contextType = MenuContext;
      OnOKButton(): void {
        this.OnClick();
      }
      OnMouseEnter(): void {}
      OnClick(): void {
        if (this.props.disabled) return;
        this.props.onSelected?.();
        // as Steam's: a chosen item hides its menu
        if (!this.props.bInteractableItem) (this.context as { ForceHide(): void } | null)?.ForceHide();
      }
      Focus(): void {}
      override render(): React.ReactNode {
        // as Steam's, which reads its menu's context to draw
        if (!this.context) throw new TypeError("Cannot read properties of null (reading 'presentation')");
        return R.createElement(F, { focusable: !this.props.disabled, className: "contextMenuItem", onActivate: () => this.OnOKButton(), "data-label": `menu:${String(this.props.children)}` }, this.props.children);
      }
    }
    // Steam's context menu: B cancels it (its onCancel, then hides it)
    class ContextMenuView extends R.Component<{ label?: React.ReactNode; cancelText?: React.ReactNode; labelId?: string; onCancel?: () => void; children?: React.ReactNode }> {
      static override contextType = MenuContext;
      HideIfSubmenu(): boolean {
        return false;
      }
      override render(): React.ReactNode {
        const { label, cancelText, labelId, onCancel, children } = this.props;
        const hide = (): boolean => (onCancel?.(), (this.context as { ForceHide(): void } | null)?.ForceHide(), true);
        return R.createElement(F, { "flow-children": "column", className: "fakeContextMenu", role: "menu", "aria-labelledby": labelId, onCancelButton: hide, "data-label": "context-menu" }, label ? R.createElement("div", { id: labelId, className: "fakeMenuLabel" }, label) : null, children, cancelText ? R.createElement("div", { className: "fakeMenuCancel" }, cancelText) : null);
      }
    }
    function Menu(props: Record<string, unknown>): React.ReactElement {
      const labelId = R.useId();
      return R.createElement(ContextMenuView, { labelId, ...props });
    }
    class LibraryAppContextMenu extends R.Component<{ overview: { appid: number }; additionalActions?: React.ReactNode }> {
      GetOnSelectFunctionForAppActions(): () => void {
        return () => undefined;
      }
      AddToNewCollection(): void {}
      override componentDidMount(): void {
        (window as unknown as { __menu?: { forceUpdate(): void } }).__menu = this;
      }
      override render(): React.ReactNode {
        return R.createElement(
          F,
          { "flow-children": "column", className: "contextMenu", "data-label": "menu" },
          [
            R.createElement(MenuItem, { key: "play", onSelected: this.GetOnSelectFunctionForAppActions() }, "Play"),
            R.createElement(MenuItem, { key: "coll", onSelected: () => this.AddToNewCollection() }, "Add to collection"),
            (this.props as { additionalActions?: React.ReactNode }).additionalActions,
          ],
        );
      }
    }
    // as Steam's, a MobX observer: the first render fixes the menu's own render for the later ones
    const draw = LibraryAppContextMenu.prototype.render;
    LibraryAppContextMenu.prototype.render = function () {
      Object.defineProperty(this, "render", { configurable: false, writable: false, value: () => draw.call(this) });
      return this.render();
    };
    // the menu is opened through this component, the only one of the two a real build exports
    function LibraryMenuOpener(props: { overview: { appid: number } }): React.ReactElement {
      const navigator = R.useContext(MenuContext);
      return R.createElement(LibraryAppContextMenu, { navigator, instance: null, ...props } as { overview: { appid: number } });
    }
    d(exports, { c: () => MenuItem, menu: () => LibraryMenuOpener, o: () => Menu, ctx: () => MenuContext });
  },
  // Steam's showContextMenu: a menu instance from the window's context-menu manager, drawn in a layer of its own
  "40003": (m, exports, n) => {
    const R = n("17000") as unknown as typeof React;
    const C = n("17002") as unknown as typeof ReactDOMClient;
    const Ctx = n("40002")["ctx"] as React.Context<{ ForceHide(): void } | null>;
    const manager = {
      GetContextMenuManagerFromWindow(win: Window) {
        return {
          CreateContextMenuInstance(el: React.ReactElement, _target: unknown, _x?: number, _y?: number, opts?: { bCreateHidden?: boolean }) {
            let onHide: (() => void) | null = null;
            let layer: HTMLElement | null = null;
            let root: ReturnType<typeof C.createRoot> | null = null;
            const inst = {
              SetOnHideCallback(f: () => void): void {
                onHide = f;
              },
              Show(): void {
                if (layer) return;
                layer = win.document.createElement("div");
                layer.className = "fake-context-menu-layer";
                win.document.body.appendChild(layer);
                root = C.createRoot(layer);
                root.render(R.createElement(Ctx.Provider, { value: inst }, el));
              },
              Hide(): void {
                if (!layer) return;
                const l = layer;
                layer = null;
                setTimeout(() => {
                  root?.unmount();
                  l.remove();
                }, 0);
                onHide?.();
              },
              ForceHide(): void {
                inst.Hide();
              },
            };
            void opts?.bCreateHidden;
            return inst;
          },
        };
      },
    };
    function showContextMenu(el: React.ReactElement, target: Element | Event, opts?: { bRootContextMenu?: boolean; bCreateHidden?: boolean }) {
      const owner = (target as Element).ownerDocument?.defaultView ?? window;
      const inst = manager.GetContextMenuManagerFromWindow(owner).CreateContextMenuInstance(el, target, undefined, undefined, opts);
      inst.Show();
      if (opts?.bCreateHidden && !opts?.bRootContextMenu) inst.Hide();
      if (state.qamVisible) fake.qam(false);
      return inst;
    }
    d(exports, { n: () => showContextMenu });
  },
  // react-router's context and Steam's top-level route switch: the page of the first route
  // matching the location in a container element, nothing for a path it does not know
  "50001": (m, exports, n) => {
    const R = n("17000") as unknown as typeof React;
    const RouterContext = R.createContext<{ location: { pathname: string } }>({ location: { pathname: "/" } });
    function TopLevelSwitch(props: { children: React.ReactElement<{ path: string; noTransitionZoom?: boolean; children: React.ReactNode }>[] }): React.ReactElement {
      const location = R.useContext(RouterContext).location;
      const hit = props.children.find((c) => location.pathname.startsWith(c.props.path));
      const reduce = "accessibility_reduce_motion";
      const childrenClasses = { base: hit?.props.noTransitionZoom ? "NoTransitionZoom" : "TopLevelTransition", reduce };
      const page = hit ? { navKey: hit.props.path, computedMatch: { path: hit.props.path }, childrenClasses } : null;
      return R.createElement("div", { className: "TopLevelTransitionSwitch" }, page ? R.createElement("div", { key: page.navKey, className: page.childrenClasses.base }, hit!.props.children) : null);
    }
    d(exports, { A4: () => TopLevelSwitch, router: () => RouterContext });
  },
  // Steam's home screen: the recent-games section (a memo, as MobX observers are) draws the row, a function
  // component that hands its games to the carousel, which draws a card per game and under it the label fnGetLabel
  // gives (it throws for the label "throw", to stand for a carousel that cannot take ours)
  "50002": (m, exports, n) => {
    const R = n("17000") as unknown as typeof React;
    const F = (n("20001") as Record<string, unknown>)["M"] as React.FC<Record<string, unknown>>;
    type Label = { label: React.ReactNode; strLabelText: string };
    function Carousel(props: { games: number[]; fnGetLabel?: (appid: number, i: number, last: string) => Label }): React.ReactElement {
      return R.createElement(F, { "flow-children": "row", "data-label": "recent" }, props.games.map((appid, i) => {
        const l = props.fnGetLabel?.(appid, i, "");
        if (l?.strLabelText === "throw") throw new Error("the carousel failed");
        return R.createElement("div", { key: appid, "data-card": appid }, R.createElement(F, { focusable: true }, `game ${appid}`), l?.label ?? null);
      }));
    }
    const Row = (e: { autoFocus?: boolean; onItemFocus?: unknown; games: number[]; showFeaturedItem?: boolean }): React.ReactElement =>
      R.createElement(Carousel, { "aria-label": "#LibraryHome_RecentGames", name: "#LibraryHome_RecentGames", games: e.games, autoFocus: e.autoFocus, onItemFocus: e.onItemFocus, overscan: e.games.length, showFeaturedItem: e.showFeaturedItem } as never);
    const Section = R.memo(function RecentGames(p: { games: number[] }) {
      return R.createElement("div", { className: "home-recent" }, R.createElement(Row, { games: p.games, autoFocus: false, onItemFocus: () => undefined, showFeaturedItem: true }));
    });
    d(exports, { home: () => Section });
  },
};

// a webpack 5 runtime: __webpack_require__ with .m and .c, and the JSONP chunk array
const cache: Req["c"] = {};
const req = ((id: string) => {
  const c = cache[id];
  if (c) return c.exports;
  const mod = { exports: {} as Record<string, unknown> };
  cache[id] = mod;
  modules[id]!(mod, mod.exports, req);
  return mod.exports;
}) as Req;
req.m = modules;
req.c = cache;
const chunks: unknown[] = [];
Object.defineProperty(chunks, "push", {
  value(data: [unknown[], Record<string, Factory>, ((r: Req) => void)?]): number {
    const [, more, runtime] = data;
    Object.assign(modules, more);
    if (runtime) runtime(req);
    return Array.prototype.push.call(chunks, data);
  },
});
if (VITE) W["__fakeVite"] = { req, modules };
else W["webpackChunksteamui"] = chunks;

// ---------------------------------------------------------------------------------------- the app
interface AppState {
  path: string;
  gen: number;
  qamVisible: boolean;
  qamTab: string;
  menuFor: number | null;
  anchorMode: string;
  overviewAppid: number | null;
  noAnchorProp: boolean;
  coverSlot: boolean;
  qamGen: number;
  /** The menu renderer's props stay the same and the body follows the menu through a store, as on the device. */
  qamStore?: boolean;
  /** A modal that hid Quick Access shows it again 100 ms after it closes, as on the device. */
  qamBack?: boolean;
}
/** The Quick Access store's listeners (`qamStore`), and its one `setActive`. */
const qamListeners = new Set<() => void>();
const qamSetActive = (k: string): void => fake.qam(true, k);
// react-router's history under Steam's basename /routes; B on a node that leaves it unused goes
// back, as the root of Steam's focus tree does
const routeListeners = new Set<() => void>();
const hist = {
  location: { pathname: location.pathname.replace(/^\/routes/, "") || "/" },
  depth: 0,
  push(p: string): void {
    history.pushState({}, "", `/routes${p}`);
    hist.depth++;
    moved();
  },
  goBack(): void {
    hist.depth--;
    history.back();
  },
  listen(f: () => void): () => void {
    routeListeners.add(f);
    return () => routeListeners.delete(f);
  },
};
function moved(): void {
  state.path = location.pathname;
  hist.location = { pathname: location.pathname.replace(/^\/routes/, "") || "/" };
  for (const f of routeListeners) f();
  rerender();
}
addEventListener("popstate", moved);
document.addEventListener("vgp_oncancel", (e) => {
  if (hist.depth <= 0) return;
  e.preventDefault();
  hist.goBack();
});
const state: AppState = { path: location.pathname, gen: 0, qamVisible: false, qamTab: "notifications", menuFor: null, anchorMode: "", overviewAppid: null, noAnchorProp: false, coverSlot: false, qamGen: 0 };
let rerender: () => void = () => undefined;

function App(): React.ReactElement {
  const [, force] = React.useReducer((x: number) => x + 1, 0);
  rerender = force;
  const F = req("20001")["M"] as React.FC<Record<string, unknown>>;
  const AppOverview = req("40001")["page"] as React.FC<Record<string, unknown>>;
  const BrowserView = req("30001")["Gt"] as React.FC<Record<string, unknown>>;
  const Menu = req("40002")["menu"] as React.ComponentClass<Record<string, unknown>>;
  const MenuContext = req("40002")["ctx"] as React.Context<{ ForceHide(): void } | null>;
  const { A4: Switch, router: Router } = req("50001") as { A4: React.FC<Record<string, unknown>>; router: React.Context<unknown> };
  const m = /\/library\/app\/(\d+)/.exec(state.path);
  const appid = m ? Number(m[1]) : null;
  const gamePage = React.createElement(
    "div",
    { className: "page-scroll", key: `page:${state.gen}` },
    React.createElement(AppOverview, { overview: { appid: state.overviewAppid ?? appid }, anchorMode: state.anchorMode, noAnchorProp: state.noAnchorProp }),
  );
  const Recent = req("50002")["home"] as React.FC<{ games: number[] }>;
  const home = React.createElement(F, { "flow-children": "column", className: "home", "data-label": "home" }, React.createElement(F, { focusable: true, "data-label": "home-item" }, "Home"), React.createElement(Recent, { games: [570, 620] }));
  const main = React.createElement(
    F,
    { "flow-children": "column", className: "AppDetailsMain", "data-label": "main" },
    React.createElement(
      Router.Provider,
      { value: { history: hist, location: hist.location } },
      React.createElement(Switch, null, React.createElement("route", { path: "/library/app/" }, gamePage), React.createElement("route", { path: "/library", noTransitionZoom: true }, home)),
    ),
  );
  return React.createElement(
    "div",
    // Steam's top bar and footer lie over its pages, which keep clear of them through these variables
    { className: "GamepadMode BasicUI fake-steam", style: { "--basicui-header-height": "48px", "--gamepadui-current-footer-height": "48px" } },
    main,
    React.createElement("div", { className: "fake-header" }),
    React.createElement("div", { className: "fake-footer" }),
    React.createElement(req("20008")["other"] as React.FC),
    React.createElement(
      BrowserView,
      state.qamStore
        ? { key: state.qamGen, store: true, visible: false, activeTab: "", setActive: qamSetActive }
        : { key: state.qamGen, visible: state.qamVisible, activeTab: state.qamTab, setActive: (k: string) => fake.qam(true, k) },
    ),
    state.menuFor !== null ? React.createElement("div", { className: "menu-layer" }, React.createElement(MenuContext.Provider, { value: { ForceHide() {} } }, React.createElement(Menu, { overview: { appid: state.menuFor } }))) : null,
    state.coverSlot ? React.createElement("div", { className: "cover" }) : null,
  );
}

/** How to take down each open modal, as Steam's modal manager can (navigation, a reset), without its callbacks. */
const openModals = new Set<() => void>();
const fake = {
  /** Take every open modal down. */
  dropModals(): void {
    for (const close of [...openModals]) close();
  },
  navigate(path: string): void {
    history.pushState({}, "", path);
    hist.depth++;
    moved();
  },
  rebuild(): void {
    state.gen++;
    rerender();
  },
  set(patch: Partial<AppState>): void {
    Object.assign(state, patch);
    rerender();
  },
  qam(visible: boolean, tab?: string): void {
    state.qamVisible = visible;
    if (tab) state.qamTab = tab;
    rerender();
    for (const f of qamListeners) f();
  },
  qamShown(): boolean {
    return state.qamVisible;
  },
  /**
   * Another loader wraps the Quick Access renderer: Steam's own, kept from its start ("steam"), or
   * the one it finds ("current"), and the menu is made anew; or it unpatches ("off"), and the menu
   * on screen is left as it is.
   */
  otherLoader(mode: "steam" | "current" | "off" = "steam"): void {
    req("30001");
    (W["__fakeOtherLoader"] as (m: string) => void)(mode);
    if (mode !== "off") state.qamGen++;
    rerender();
  },
  /** Another window's modal manager root renders, on its own. */
  tick(): void {
    (W["__fakeTick"] as () => void)();
  },
  press(p: Press): boolean {
    return tree.press(p).consumed;
  },
  focused(): string | null {
    return tree.label();
  },
  focusLabel(label: string): boolean {
    const sel = `[data-label="${label}"]`;
    const el = (document.querySelector(sel) ?? qamFrameDoc(false)?.querySelector(sel) ?? null) as HTMLElement | null;
    const node = tree.nodeOf(el);
    if (!node) return false;
    tree.focus(node);
    return true;
  },
  /** The label of the focused renderer stop inside shim-l3's slot, if any. */
  slotStop(): string | null {
    const el = document.querySelector("[data-bathysphere-l3-focused] .bs-focused");
    return el ? (el.getAttribute("data-bs-stop") ?? null) : null;
  },
  log(): string[] {
    return tree.log.slice(-60);
  },
  activeIsSlot(): boolean {
    return !!document.activeElement?.closest("[data-bathysphere-l3-gamepage]");
  },
  /** The open library menu draws again, as when Steam's data for it changes. */
  redrawMenu(): void {
    (window as unknown as { __menu?: { forceUpdate(): void } }).__menu?.forceUpdate();
  },
  selectMenu(label: string): boolean {
    const el = document.querySelector(`[data-label="menu:${label}"]`) as HTMLElement | null;
    const node = tree.nodeOf(el);
    if (!node) return false;
    tree.focus(node);
    tree.press("A");
    return true;
  },
};
W["__fake"] = fake;
W["__fakeReq"] = req;

// Steam's SteamUIStore global: CloseSideMenus closes the side menus (here the Quick Access menu). Shaped as on the
// stable client 10397658, which has no BWindowInstanceSupportsKeyboard.
class SteamUIStore {
  closes = 0;
  CloseSideMenus(): void {
    this.closes++;
    fake.qam(false);
  }
  OpenPowerMenu(): void {}
}
W["SteamUIStore"] = new SteamUIStore();

const root = ReactDOMClient.createRoot(document.getElementById("root")!);
root.render(React.createElement(App));
