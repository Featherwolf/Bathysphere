// SPDX-License-Identifier: GPL-2.0-or-later
// @layer L3
// The Steam side of the in-Steam renderer: React components made with Steam's React and
// Steam's components from the pack (`renderer.focusable`, `renderer.dialogButton`,
// `renderer.textField`, `renderer.modalRoot`, `renderer.showModal`).
//
// - SlotFocus: one Steam Focusable per surface, holding the renderer's element; Steam's button
//   handlers go to the bridge, which answers synchronously whether the press was consumed
//   (Steam's handlers consume unless they return exactly false). Its action descriptions are
//   the renderer's legend; its scroll handler centres the renderer's focused stop.
// - Boundary: the per-sub-slot error boundary (§7.3): a trip pauses only that plugin's sub-slot.
// - TextEntry: Steam's TextField in a Steam modal (ModalRoot through showModal), so the on-screen
//   keyboard works for plugin text fields (§7.3).
// - SurfaceView: a surface's view, SlotFocus for a §6 tree or, for an element tree (§6.8), the
//   element kit's mount in a Steam Focusable container (its Focusables join Steam's focus tree under
//   it; B that the tree leaves unused goes to `onBack`), with SlotFocus over it while a host dialog
//   of the instance is open.
import { GAMEPAD } from "../constants";
import { focusFirstStop } from "../focusutil";
import type { SurfaceInstance } from "../surfaces";
import type { ElementKit } from "./elements";
import type { SteamReact, El } from "../react";
import { get, isBag } from "../util";
import type { TextFieldInfo } from "./preprocess";
import type { Dir, RendererBridge } from "./bridge";

export interface SteamComponents {
  Focusable: unknown;
  DialogButton?: unknown;
  TextField?: unknown;
  ModalRoot?: unknown;
  showModal?: unknown;
}

const DIRS: Record<number, Dir> = {
  [GAMEPAD.DIR_UP]: "up",
  [GAMEPAD.DIR_DOWN]: "down",
  [GAMEPAD.DIR_LEFT]: "left",
  [GAMEPAD.DIR_RIGHT]: "right",
};

/** The element that had focus before the latest focus move, per document. */
const trackers = new WeakMap<Document, { prev: Element | null }>();
export function trackFocus(doc: Document): { prev: Element | null } {
  let t = trackers.get(doc);
  if (!t) {
    const state = { prev: null as Element | null };
    doc.addEventListener(
      "focusin",
      (e) => {
        const rt = (e as FocusEvent).relatedTarget;
        state.prev = rt && isBag(rt) && get(rt, "nodeType") === 1 ? (rt as unknown as Element) : null;
      },
      true,
    );
    trackers.set(doc, state);
    t = state;
  }
  return t;
}

export interface SlotKit {
  SlotFocus: unknown;
  SurfaceView: unknown;
  Boundary: unknown;
  dialogIn(surface: SurfaceInstance, modalId: string): El | null;
  openTextEntry(win: Window, field: TextFieldInfo, done: (v: string | null) => void, strings?: { ok: string; cancel: string }): boolean;
}

/** The error boundary, a class component of Steam's React: on an error it draws nothing and calls `onError`. */
export function errorBoundary(R: SteamReact): unknown {
  const Base = R.Component as unknown as new (props: Record<string, unknown>) => { props: Record<string, unknown>; state: Record<string, unknown> };
  return class Boundary extends Base {
    constructor(props: Record<string, unknown>) {
      super(props);
      this.state = { failed: false };
    }
    static getDerivedStateFromError(): Record<string, unknown> {
      return { failed: true };
    }
    componentDidCatch(e: unknown): void {
      const f = this.props["onError"];
      if (typeof f === "function") {
        try {
          f(e);
        } catch {
          // ignore
        }
      }
    }
    render(): unknown {
      return this.state["failed"] ? null : (this.props["children"] ?? null);
    }
  };
}

/** Focus a host dialog's first stop in the next frame, once Steam's Focusables around it have registered. */
const focusSoon = (el: Element | null): void => void el?.ownerDocument.defaultView?.requestAnimationFrame(() => focusFirstStop(el));

export function slotKit(R: SteamReact, C: SteamComponents, elements: () => ElementKit | null = () => null): SlotKit {
  const useState = R.hook<(i: unknown) => [unknown, (v: unknown) => void]>("useState");
  const useLayoutEffect = R.hook<(f: () => unknown, d: unknown[]) => void>("useLayoutEffect");
  const useRef = R.hook<(i: unknown) => { current: unknown }>("useRef");

  function SlotFocus(props: { bridge: RendererBridge; onNode?: (el: Element | null) => void; onBack?: () => void; className?: string }): El {
    const { bridge } = props;
    const holder = useRef(null);
    const [legend, setLegend] = useState(() => bridge.legend()) as [Record<string, string | undefined>, (v: unknown) => void];
    useLayoutEffect(() => {
      const h = holder.current as HTMLElement | null;
      if (!h) return undefined;
      h.appendChild(bridge.el);
      bridge.adopt(h.ownerDocument);
      const node = h.parentElement ?? h;
      const tracker = trackFocus(h.ownerDocument);
      const onIn = (): void => bridge.enter(tracker.prev);
      const onOut = (e: Event): void => {
        const to = (e as FocusEvent).relatedTarget as Node | null;
        if (!to || !node.contains(to)) bridge.leave();
      };
      node.addEventListener("focusin", onIn);
      node.addEventListener("focusout", onOut);
      props.onNode?.(node);
      const off = bridge.onLegend((l) => setLegend(l));
      return () => {
        off();
        node.removeEventListener("focusin", onIn);
        node.removeEventListener("focusout", onOut);
        if (bridge.el.parentNode === h) h.removeChild(bridge.el);
        props.onNode?.(null);
      };
    }, [bridge]);
    const tracker = (): Element | null => {
      const h = holder.current as HTMLElement | null;
      return h ? trackFocus(h.ownerDocument).prev : null;
    };
    return R.h(
      C.Focusable,
      {
        className: props.className ?? "bathysphere-l3-slot",
        focusable: true,
        noFocusRing: true,
        onGamepadDirection: (e: unknown) => {
          const d = DIRS[Number(get(get(e, "detail"), "button"))];
          if (!d) {
            bridge.oddButtons++;
            return false;
          }
          // (a host dialog, a layer, takes every direction: Steam's focus stays in it)
          return bridge.direction(d);
        },
        onOKButton: () => bridge.button("a"),
        // a B the renderer leaves unused goes to `onBack` when there is one (the Quick Access list)
        onCancelButton: () => bridge.button("b") || (props.onBack ? (props.onBack(), true) : false),
        onSecondaryButton: () => bridge.button("x"),
        onOptionsButton: () => bridge.button("y"),
        onButtonDown: (e: unknown) => {
          const b = Number(get(get(e, "detail"), "button"));
          if ((b === GAMEPAD.BUMPER_LEFT || b === GAMEPAD.BUMPER_RIGHT) && bridge.button(b === GAMEPAD.BUMPER_LEFT ? "lb" : "rb")) {
            const sp = get(e, "stopPropagation");
            if (typeof sp === "function") Reflect.apply(sp, e, []);
          }
        },
        onGamepadFocus: () => bridge.enter(tracker()),
        onGamepadBlur: () => bridge.leave(),
        onOKActionDescription: legend.a,
        onCancelActionDescription: legend.b,
        onSecondaryActionDescription: legend.x,
        onOptionsActionDescription: legend.y,
        fnScrollIntoViewHandler: () => bridge.centre(),
        fnCanTakeFocus: () => bridge.canTakeFocus(),
      },
      R.h("div", { ref: holder, className: "bathysphere-l3-holder" }),
    );
  }

  function SurfaceView(props: { surface: SurfaceInstance; onNode?: (el: Element | null) => void; onBack?: () => void; className?: string }): El {
    const { surface, onBack } = props;
    const [, force] = useState(0) as [number, (f: (n: number) => number) => void];
    useLayoutEffect(() => surface.subscribe(() => force((n) => n + 1)), [surface]);
    // the placeholder has Steam's focus when the element tree replaces it: focus moves into the tree
    const handOver = useRef(null) as { current: boolean | null };
    const kit = elements();
    if (!surface.target || !kit) {
      handOver.current = null;
      return R.h(SlotFocus, { ...props, bridge: surface.bridge });
    }
    handOver.current ??= surface.bridge.focused;
    const node = (el: Element | null): void => {
      props.onNode?.(el);
      // in the next frame, once Steam's Focusables in it have registered
      if (el && handOver.current) el.ownerDocument.defaultView?.requestAnimationFrame(() => focusFirstStop(el));
      if (el) handOver.current = false;
    };
    return R.h(
      R.Fragment,
      null,
      R.h(
        C.Focusable,
        { className: props.className ?? "bathysphere-l3-slot", "flow-children": "column", ref: node, ...(onBack ? { onCancelButton: () => (onBack(), true) } : {}) },
        R.h(kit.View, { t: surface.target }),
      ),
      // a host dialog (openUrl, confirm, details) of an element-tree instance: the renderer's, over it (or in its modal)
      surface.bridge.layered && !surface.dialogInModal()
        ? R.h(SlotFocus, { bridge: surface.bridge, className: "bathysphere-l3-slot bathysphere-l3-dialog", onNode: focusSoon })
        : null,
    );
  }

  const Boundary = errorBoundary(R);

  function openTextEntry(win: Window, field: TextFieldInfo, done: (v: string | null) => void, strings = { ok: "OK", cancel: "Cancel" }): boolean {
    const { ModalRoot, TextField, DialogButton, showModal } = C;
    if (!ModalRoot || !TextField || !DialogButton || typeof showModal !== "function") return false;
    function TextEntry(props: { closeModal?: () => void }): El {
      const [v, setV] = useState(field.value) as [string, (v: unknown) => void];
      const finished = useRef(false);
      const finish = (ok: boolean): boolean => {
        if (finished.current) return true;
        finished.current = true;
        done(ok ? v : null);
        props.closeModal?.();
        return true;
      };
      return R.h(
        ModalRoot,
        { closeModal: props.closeModal, onCancel: () => finish(false), onOK: () => void finish(true), bCloseAfterOK: false },
        R.h(TextField, {
          label: field.label,
          value: v,
          focusOnMount: true,
          bShowClearAction: true,
          ...(field.placeholder ? { placeholder: field.placeholder } : {}),
          onChange: (e: unknown) => setV(String(get(get(e, "target"), "value") ?? "")),
        }),
        R.h(
          "div",
          { className: "bathysphere-l3-buttons" },
          R.h(DialogButton, { onClick: () => finish(false) }, strings.cancel),
          R.h(DialogButton, { onClick: () => finish(true) }, strings.ok),
        ),
      );
    }
    try {
      Reflect.apply(showModal as (...a: unknown[]) => unknown, null, [R.h(TextEntry, {}), win]);
      return true;
    } catch {
      return false;
    }
  }

  /** The instance's host dialog in its element-tree modal `modalId`, first after the bar (§6.8 rule 12). */
  function dialogIn(surface: SurfaceInstance, modalId: string): El | null {
    if (!surface.bridge.layered || surface.dialogIn !== modalId) return null;
    return R.h(SlotFocus, { key: "layer", bridge: surface.bridge, className: "bathysphere-l3-modal-dialog", onNode: focusSoon });
  }

  return { SlotFocus, SurfaceView, Boundary, openTextEntry, dialogIn };
}
