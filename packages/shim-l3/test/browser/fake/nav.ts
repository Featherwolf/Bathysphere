// SPDX-License-Identifier: GPL-2.0-or-later
// A model of Steam's gamepad focus navigation for the fake SharedJSContext page, built to the
// facts in EnhancedGV's nav bridge and the steam-focus research notes (prototype A's nav.tsx
// extended):
//  - every Focusable registers a FocusNavNode whose PARENT comes from a React context; the
//    Focusable re-provides the context with its own node (Provider > wrapper(node) > div);
//  - sibling ORDER is live DOM document order, re-sorted on every press;
//  - input arrives as bubbling CustomEvents on the focused node's element: vgp_onbuttondown,
//    then the logical vgp_onok / vgp_oncancel / vgp_onsecondaryaction / vgp_onoptions /
//    vgp_ondirection; a logical handler CONSUMES the event unless it returns exactly false;
//    containers try internal navigation as the direction event bubbles past them;
//  - the engine moves REAL DOM focus to the focused node's element, and real DOM focus on a node
//    element moves nav focus to it (TransferFocus(BROWSER));
//  - onGamepadFocus / onGamepadBlur fire on the leaves that gain and lose focus.

export const GamepadButton = {
  OK: 1,
  CANCEL: 2,
  SECONDARY: 3,
  OPTIONS: 4,
  BUMPER_LEFT: 5,
  BUMPER_RIGHT: 6,
  DIR_UP: 9,
  DIR_DOWN: 10,
  DIR_LEFT: 11,
  DIR_RIGHT: 12,
} as const;

export type Press = "UP" | "DOWN" | "LEFT" | "RIGHT" | "A" | "B" | "X" | "Y" | "LB" | "RB";
const CODE: Record<Press, number> = { A: 1, B: 2, X: 3, Y: 4, LB: 5, RB: 6, UP: 9, DOWN: 10, LEFT: 11, RIGHT: 12 };
const LOGICAL: Record<number, string> = { 1: "vgp_onok", 2: "vgp_oncancel", 3: "vgp_onsecondaryaction", 4: "vgp_onoptions", 9: "vgp_ondirection", 10: "vgp_ondirection", 11: "vgp_ondirection", 12: "vgp_ondirection" };

export type Props = Record<string, unknown>;

export class FocusNavNode {
  m_Parent: FocusNavNode | null;
  m_rgChildren: FocusNavNode[] = [];
  m_element: HTMLElement | null = null;
  m_bMounted = false;
  m_Properties: Props;
  m_ActiveChild: FocusNavNode | null = null;
  constructor(
    readonly m_Tree: FocusNavTree,
    parent: FocusNavNode | null,
    props: Props,
  ) {
    this.m_Parent = parent;
    this.m_Properties = props;
  }
  AddChild(c: FocusNavNode): void {
    if (!this.m_rgChildren.includes(c)) this.m_rgChildren.push(c);
  }
  RemoveChild(c: FocusNavNode): void {
    this.m_rgChildren = this.m_rgChildren.filter((x) => x !== c);
  }
  sorted(): FocusNavNode[] {
    return this.m_rgChildren
      .filter((c) => c.m_element && c.m_element.isConnected)
      .sort((a, b) => (a.m_element!.compareDocumentPosition(b.m_element!) & Node.DOCUMENT_POSITION_FOLLOWING ? -1 : 1));
  }
  get leaf(): boolean {
    const p = this.m_Properties;
    return p["focusable"] === true || typeof p["onActivate"] === "function" || typeof p["onOKButton"] === "function";
  }
  takesFocus(): boolean {
    const p = this.m_Properties;
    if (typeof p["fnCanTakeFocus"] === "function" && !(p["fnCanTakeFocus"] as (n: FocusNavNode) => boolean)(this)) return false;
    const el = this.m_element;
    if (!el || !el.isConnected || el.offsetParent === null) return false;
    if (this.leaf) return true;
    return this.sorted().some((c) => c.takesFocus());
  }
  contains(n: FocusNavNode | null): boolean {
    for (let x = n; x; x = x.m_Parent) if (x === this) return true;
    return false;
  }
  get layout(): string {
    return String(this.m_Properties["flow-children"] ?? "column");
  }
}

export class FocusNavTree {
  readonly root: FocusNavNode;
  focused: FocusNavNode | null = null;
  readonly log: string[] = [];
  constructor(readonly doc: Document) {
    this.root = new FocusNavNode(this, null, { "flow-children": "column" });
    this.root.m_element = doc.body;
    this.root.m_bMounted = true;
    doc.addEventListener("focusin", (e) => {
      const n = this.nodeOf(e.target as Element);
      if (n && n !== this.focused && n.leaf) this.setFocused(n, false);
    });
  }
  private all(n: FocusNavNode = this.root, out: FocusNavNode[] = []): FocusNavNode[] {
    out.push(n);
    for (const c of n.m_rgChildren) this.all(c, out);
    return out;
  }
  nodeOf(el: Element | null): FocusNavNode | null {
    if (!el) return null;
    return this.all().find((n) => n.m_element === el) ?? null;
  }
  label(n: FocusNavNode | null = this.focused): string | null {
    return n ? String(n.m_Properties["data-label"] ?? n.m_element?.getAttribute("data-label") ?? n.m_element?.className ?? "?") : null;
  }
  private setFocused(n: FocusNavNode, move: boolean): void {
    const prev = this.focused;
    if (prev === n) return;
    this.focused = n;
    for (let x: FocusNavNode | null = n; x?.m_Parent; x = x.m_Parent) x.m_Parent.m_ActiveChild = x;
    if (prev) call(prev, "onGamepadBlur");
    if (move && n.m_element && n.m_element.ownerDocument.activeElement !== n.m_element) n.m_element.focus({ preventScroll: true });
    const sh = n.m_Properties["fnScrollIntoViewHandler"];
    let handled = false;
    if (typeof sh === "function") handled = (sh as (n: FocusNavNode) => unknown)(n) !== false;
    if (!handled) n.m_element?.scrollIntoView({ block: "nearest" });
    call(n, "onGamepadFocus");
    this.log.push(`focus ${this.label(n)}`);
  }
  focus(n: FocusNavNode): void {
    this.setFocused(n, true);
  }
  entry(n: FocusNavNode, dir: number): FocusNavNode | null {
    if (!n.takesFocus()) return null;
    if (n.leaf) return n;
    const kids = n.sorted().filter((c) => c.takesFocus());
    if (!kids.length) return null;
    // Steam re-enters a container at its last active child (no navEntryPreferPosition here)
    if (n.m_ActiveChild && kids.includes(n.m_ActiveChild)) return this.entry(n.m_ActiveChild, dir);
    const back = dir === GamepadButton.DIR_UP || dir === GamepadButton.DIR_LEFT;
    return this.entry(back ? kids[kids.length - 1]! : kids[0]!, dir);
  }
  /** Container `n` moves focus away from its child holding `from` in direction `dir`; true when it moved. */
  internal(n: FocusNavNode, from: FocusNavNode, dir: number): boolean {
    const vertical = dir === GamepadButton.DIR_UP || dir === GamepadButton.DIR_DOWN;
    const layout = n.layout;
    if ((layout === "column") !== vertical) return false;
    const kids = n.sorted();
    let i = kids.findIndex((c) => c.contains(from));
    if (i < 0) return false;
    const step = dir === GamepadButton.DIR_DOWN || dir === GamepadButton.DIR_RIGHT ? 1 : -1;
    for (i += step; i >= 0 && i < kids.length; i += step) {
      const leaf = this.entry(kids[i]!, dir);
      if (leaf) {
        this.focus(leaf);
        return true;
      }
    }
    return false;
  }
  press(p: Press, repeat = false): { consumed: boolean } {
    const button = CODE[p];
    if (!this.focused || !this.focused.m_element?.isConnected) {
      const first = this.entry(this.root, GamepadButton.DIR_DOWN);
      if (first) this.focus(first);
      return { consumed: true };
    }
    const target = this.focused.m_element!;
    const detail = { button, is_repeat: repeat, source: 1 };
    const down = new CustomEvent("vgp_onbuttondown", { bubbles: true, cancelable: true, detail });
    let stopped = false;
    const origStop = down.stopPropagation.bind(down);
    down.stopPropagation = () => {
      stopped = true;
      origStop();
    };
    target.dispatchEvent(down);
    if (stopped) return { consumed: true };
    const name = LOGICAL[button];
    if (!name) return { consumed: false };
    const ev = new CustomEvent(name, { bubbles: true, cancelable: true, detail });
    const consumed = !target.dispatchEvent(ev);
    this.log.push(`press ${p}${consumed ? "" : " (not consumed)"}`);
    return { consumed };
  }
}

function call(n: FocusNavNode, name: string): void {
  const f = n.m_Properties[name];
  if (typeof f === "function") {
    try {
      (f as (e: unknown) => unknown)({ detail: {} });
    } catch {
      // ignore
    }
  }
}

/** The logical handler props, wrapped with Steam's rule: anything but `false` consumes. */
export const HANDLERS: Record<string, string> = {
  vgp_onok: "onOKButton",
  vgp_oncancel: "onCancelButton",
  vgp_onsecondaryaction: "onSecondaryButton",
  vgp_onoptions: "onOptionsButton",
  vgp_ondirection: "onGamepadDirection",
};

/** Attach a node's DOM listeners (what Valve's RegisterNavigationItem does). */
export function attachNode(node: FocusNavNode): () => void {
  const el = node.m_element!;
  const tree = node.m_Tree;
  const listeners: [string, (e: Event) => void][] = [];
  for (const [ev, prop] of Object.entries(HANDLERS)) {
    const f = (e: Event): void => {
      const ce = e as CustomEvent<{ button: number }>;
      let h = node.m_Properties[prop];
      if (prop === "onOKButton" && typeof h !== "function") h = node.m_Properties["onActivate"];
      if (prop === "onCancelButton" && typeof h !== "function") h = node.m_Properties["onCancel"];
      if (typeof h === "function" && (e.target === el || prop === "onGamepadDirection" || prop === "onCancelButton")) {
        const r = (h as (e: unknown) => unknown)(ce);
        if (r !== false) {
          e.stopPropagation();
          e.preventDefault();
          return;
        }
      }
      if (ev === "vgp_ondirection" && !node.leaf && tree.focused && node.contains(tree.focused)) {
        if (tree.internal(node, tree.focused, ce.detail.button)) {
          e.stopPropagation();
          e.preventDefault();
        }
      }
    };
    el.addEventListener(ev, f);
    listeners.push([ev, f]);
  }
  const bd = (e: Event): void => {
    const h = node.m_Properties["onButtonDown"];
    if (typeof h === "function" && e.target === el) (h as (e: unknown) => unknown)(e);
  };
  el.addEventListener("vgp_onbuttondown", bd);
  listeners.push(["vgp_onbuttondown", bd]);
  return () => {
    for (const [ev, f] of listeners) el.removeEventListener(ev, f);
  };
}
