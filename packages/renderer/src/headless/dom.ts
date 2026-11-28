// SPDX-License-Identifier: MIT
/**
 * A small in-memory DOM for the headless renderer (tests, fake hosts, Node). It implements only
 * what the renderer's views use: elements, text nodes, attributes, classList, CSSOM style,
 * events with bubbling, focus and blur. There is no layout, no networking and no HTML parser
 * (nothing here can turn a string into nodes). Media elements cannot play, so every video is its
 * poster, exactly as in a renderer that cannot play video (§6.5).
 */

const HTML_NS = "http://www.w3.org/1999/xhtml";

export interface HEventInit {
  bubbles?: boolean;
  cancelable?: boolean;
}

export class HEvent {
  readonly type: string;
  readonly bubbles: boolean;
  readonly cancelable: boolean;
  target: HNode | null = null;
  currentTarget: HNode | null = null;
  defaultPrevented = false;
  private stopped = false;
  [k: string]: unknown;

  constructor(type: string, init: HEventInit = {}) {
    this.type = type;
    this.bubbles = init.bubbles === true;
    this.cancelable = init.cancelable === true;
  }

  preventDefault(): void {
    if (this.cancelable) this.defaultPrevented = true;
  }

  stopPropagation(): void {
    this.stopped = true;
  }

  stopImmediatePropagation(): void {
    this.stopped = true;
  }

  get propagationStopped(): boolean {
    return this.stopped;
  }
}

type Listener = (e: HEvent) => void;

export abstract class HNode {
  parentNode: HElement | null = null;
  abstract readonly nodeType: number;
  private listeners = new Map<string, Listener[]>();

  constructor(readonly ownerDocument: HDocument) {}

  get parentElement(): HElement | null {
    return this.parentNode;
  }

  get isConnected(): boolean {
    let n: HNode | null = this;
    while (n.parentNode) n = n.parentNode;
    return n === this.ownerDocument.documentElement;
  }

  get nextSibling(): HNode | null {
    const p = this.parentNode;
    if (!p) return null;
    return p.childNodes[p.childNodes.indexOf(this) + 1] ?? null;
  }

  get previousSibling(): HNode | null {
    const p = this.parentNode;
    if (!p) return null;
    return p.childNodes[p.childNodes.indexOf(this) - 1] ?? null;
  }

  abstract get textContent(): string;
  abstract set textContent(v: string);

  remove(): void {
    this.parentNode?.removeChild(this);
  }

  addEventListener(type: string, fn: Listener | null): void {
    if (!fn) return;
    const l = this.listeners.get(type) ?? [];
    if (!l.includes(fn)) l.push(fn);
    this.listeners.set(type, l);
  }

  removeEventListener(type: string, fn: Listener | null): void {
    const l = this.listeners.get(type);
    if (!l || !fn) return;
    const i = l.indexOf(fn);
    if (i >= 0) l.splice(i, 1);
  }

  dispatchEvent(e: HEvent): boolean {
    e.target = this;
    for (let n: HNode | null = this; n; n = n.parentNode) {
      e.currentTarget = n;
      for (const fn of [...(n.listeners.get(e.type) ?? [])]) fn(e);
      if (!e.bubbles || e.propagationStopped) break;
    }
    return !e.defaultPrevented;
  }

  contains(other: HNode | null): boolean {
    for (let n: HNode | null = other; n; n = n.parentNode) if (n === this) return true;
    return false;
  }
}

export class HText extends HNode {
  readonly nodeType = 3;
  constructor(
    doc: HDocument,
    public data: string,
  ) {
    super(doc);
  }

  get textContent(): string {
    return this.data;
  }

  set textContent(v: string) {
    this.data = String(v);
  }

  get nodeValue(): string {
    return this.data;
  }
}

class HClassList {
  constructor(private el: HElement) {}

  private get list(): string[] {
    return (this.el.getAttribute("class") ?? "").split(/\s+/).filter(Boolean);
  }

  private set list(v: string[]) {
    this.el.setAttribute("class", v.join(" "));
  }

  add(...names: string[]): void {
    const l = this.list;
    for (const n of names) if (!l.includes(n)) l.push(n);
    this.list = l;
  }

  remove(...names: string[]): void {
    this.list = this.list.filter((c) => !names.includes(c));
  }

  contains(name: string): boolean {
    return this.list.includes(name);
  }

  toggle(name: string, force?: boolean): boolean {
    const on = force ?? !this.contains(name);
    if (on) this.add(name);
    else this.remove(name);
    return on;
  }

  get length(): number {
    return this.list.length;
  }
}

class HStyle {
  private props = new Map<string, string>();

  setProperty(name: string, value: string | null): void {
    if (value === null || value === "") this.props.delete(name);
    else this.props.set(name, String(value));
  }

  removeProperty(name: string): string {
    const v = this.props.get(name) ?? "";
    this.props.delete(name);
    return v;
  }

  getPropertyValue(name: string): string {
    return this.props.get(name) ?? "";
  }

  get cssText(): string {
    return [...this.props].map(([k, v]) => `${k}: ${v}`).join("; ");
  }
}

export class HElement extends HNode {
  readonly nodeType = 1;
  readonly childNodes: HNode[] = [];
  readonly localName: string;
  readonly tagName: string;
  readonly namespaceURI: string;
  readonly style = new HStyle();
  readonly classList: HClassList;
  private attrs = new Map<string, string>();

  constructor(doc: HDocument, name: string, ns: string = HTML_NS) {
    super(doc);
    this.namespaceURI = ns;
    this.localName = ns === HTML_NS ? name.toLowerCase() : name;
    this.tagName = ns === HTML_NS ? name.toUpperCase() : name;
    this.classList = new HClassList(this);
  }

  // attributes
  setAttribute(name: string, value: string): void {
    this.attrs.set(name.toLowerCase(), String(value));
    this.ownerDocument.mutated();
  }

  getAttribute(name: string): string | null {
    return this.attrs.get(name.toLowerCase()) ?? null;
  }

  hasAttribute(name: string): boolean {
    return this.attrs.has(name.toLowerCase());
  }

  removeAttribute(name: string): void {
    if (this.attrs.delete(name.toLowerCase())) this.ownerDocument.mutated();
  }

  toggleAttribute(name: string, force?: boolean): boolean {
    const on = force ?? !this.hasAttribute(name);
    if (on) {
      if (!this.hasAttribute(name)) this.setAttribute(name, "");
    } else this.removeAttribute(name);
    return on;
  }

  get attributes(): { name: string; value: string }[] {
    return [...this.attrs].map(([name, value]) => ({ name, value }));
  }

  get className(): string {
    return this.getAttribute("class") ?? "";
  }

  set className(v: string) {
    this.setAttribute("class", v);
  }

  get id(): string {
    return this.getAttribute("id") ?? "";
  }

  set id(v: string) {
    this.setAttribute("id", v);
  }

  get hidden(): boolean {
    return this.hasAttribute("hidden");
  }

  // tree
  get children(): HElement[] {
    return this.childNodes.filter((n): n is HElement => n instanceof HElement);
  }

  get childElementCount(): number {
    return this.children.length;
  }

  get firstChild(): HNode | null {
    return this.childNodes[0] ?? null;
  }

  get lastChild(): HNode | null {
    return this.childNodes[this.childNodes.length - 1] ?? null;
  }

  get firstElementChild(): HElement | null {
    return this.children[0] ?? null;
  }

  get lastElementChild(): HElement | null {
    const c = this.children;
    return c[c.length - 1] ?? null;
  }

  get nextElementSibling(): HElement | null {
    const p = this.parentNode;
    if (!p) return null;
    const c = p.children;
    return c[c.indexOf(this) + 1] ?? null;
  }

  get previousElementSibling(): HElement | null {
    const p = this.parentNode;
    if (!p) return null;
    const c = p.children;
    return c[c.indexOf(this) - 1] ?? null;
  }

  private adopt(n: HNode): void {
    if (n.ownerDocument !== this.ownerDocument) throw new Error("wrong document");
    for (let x: HNode | null = this; x; x = x.parentNode) if (x === n) throw new Error("HierarchyRequestError");
    n.parentNode?.removeChild(n);
  }

  appendChild<T extends HNode>(n: T): T {
    this.adopt(n);
    this.childNodes.push(n);
    n.parentNode = this;
    this.ownerDocument.mutated();
    return n;
  }

  insertBefore<T extends HNode>(n: T, ref: HNode | null): T {
    if (ref === null) return this.appendChild(n);
    if (ref === n) return n;
    this.adopt(n);
    const i = this.childNodes.indexOf(ref);
    if (i < 0) throw new Error("NotFoundError");
    this.childNodes.splice(i, 0, n);
    n.parentNode = this;
    this.ownerDocument.mutated();
    return n;
  }

  removeChild<T extends HNode>(n: T): T {
    const i = this.childNodes.indexOf(n);
    if (i < 0) throw new Error("NotFoundError");
    this.childNodes.splice(i, 1);
    n.parentNode = null;
    this.ownerDocument.lost(n);
    this.ownerDocument.mutated();
    return n;
  }

  replaceChild<T extends HNode>(n: HNode, old: T): T {
    if (n === old) return old;
    this.insertBefore(n, old);
    this.removeChild(old);
    return old;
  }

  private toNodes(items: (HNode | string)[]): HNode[] {
    return items.map((x) => (typeof x === "string" ? this.ownerDocument.createTextNode(x) : x));
  }

  append(...items: (HNode | string)[]): void {
    for (const n of this.toNodes(items)) this.appendChild(n);
  }

  replaceChildren(...items: (HNode | string)[]): void {
    const nodes = this.toNodes(items);
    for (const c of [...this.childNodes]) this.removeChild(c);
    for (const n of nodes) this.appendChild(n);
  }

  get textContent(): string {
    return this.childNodes.map((c) => c.textContent).join("");
  }

  set textContent(v: string) {
    for (const c of [...this.childNodes]) this.removeChild(c);
    if (v !== "") this.appendChild(this.ownerDocument.createTextNode(String(v)));
  }

  // focus and geometry
  focus(_opts?: { preventScroll?: boolean }): void {
    this.ownerDocument.setActive(this);
  }

  blur(): void {
    if (this.ownerDocument.activeElement === this) this.ownerDocument.setActive(null);
  }

  getBoundingClientRect(): { left: number; top: number; right: number; bottom: number; width: number; height: number; x: number; y: number } {
    const r = this.ownerDocument.rectOf(this);
    return { ...r, width: r.right - r.left, height: r.bottom - r.top, x: r.left, y: r.top };
  }

  scrollIntoView(_opts?: unknown): void {
    /* no layout */
  }

  get isContentEditable(): boolean {
    return false;
  }

  compareDocumentPosition(other: HNode): number {
    const order = this.ownerDocument.order();
    const a = order.indexOf(this);
    const b = order.indexOf(other);
    if (a < 0 || b < 0) return 1;
    return b > a ? 4 : 2;
  }
}

/** `<input>`: value and type as properties. */
export class HInput extends HElement {
  value = "";
  get type(): string {
    return this.getAttribute("type") ?? "text";
  }
  set type(v: string) {
    this.setAttribute("type", v);
  }
  get placeholder(): string {
    return this.getAttribute("placeholder") ?? "";
  }
  set placeholder(v: string) {
    this.setAttribute("placeholder", v);
  }
}

export interface HRect {
  left: number;
  top: number;
  right: number;
  bottom: number;
}

/**
 * The document. Geometry is a synthetic box layout good enough for spatial navigation without a
 * browser: elements with `data-bs-flow="row"` lay their children out side by side, all others stack
 * them; a leaf is one 40 px line; hidden subtrees take no space.
 */
export class HDocument {
  readonly documentElement: HElement;
  readonly body: HElement;
  activeElement: HElement | null = null;
  readonly defaultView = null;
  readonly visibilityState = "visible";
  private version = 0;
  private layoutVersion = -1;
  private rects = new Map<HNode, HRect>();
  private orderCache: HNode[] = [];
  width = 1280;

  constructor() {
    this.documentElement = new HElement(this, "html");
    this.body = new HElement(this, "body");
    this.documentElement.appendChild(this.body);
  }

  createElement(tag: string): HElement {
    return tag.toLowerCase() === "input" ? new HInput(this, tag) : new HElement(this, tag);
  }

  createElementNS(ns: string, tag: string): HElement {
    return new HElement(this, tag, ns);
  }

  createTextNode(s: string): HText {
    return new HText(this, String(s));
  }

  addEventListener(): void {
    /* no document events */
  }

  removeEventListener(): void {
    /* no document events */
  }

  /** Focus moved (fires blur and focus on the elements, like a browser). */
  setActive(el: HElement | null): void {
    const prev = this.activeElement;
    if (prev === el) return;
    this.activeElement = el;
    if (prev) prev.dispatchEvent(new HEvent("blur"));
    if (el) el.dispatchEvent(new HEvent("focus"));
  }

  /** A node left the tree: if it held focus, focus goes back to the body. */
  lost(n: HNode): void {
    if (this.activeElement && n.contains(this.activeElement)) this.activeElement = null;
  }

  mutated(): void {
    this.version++;
  }

  order(): HNode[] {
    this.layout();
    return this.orderCache;
  }

  rectOf(el: HNode): HRect {
    this.layout();
    return this.rects.get(el) ?? { left: 0, top: 0, right: 0, bottom: 0 };
  }

  private layout(): void {
    if (this.layoutVersion === this.version) return;
    this.layoutVersion = this.version;
    this.rects.clear();
    this.orderCache = [];
    const LINE = 40;
    const place = (n: HNode, x: number, y: number, w: number): number => {
      this.orderCache.push(n);
      if (!(n instanceof HElement)) return 0;
      if (n.hasAttribute("hidden")) {
        this.rects.set(n, { left: x, top: y, right: x, bottom: y });
        for (const c of n.children) zero(c, x, y);
        return 0;
      }
      const kids = n.children;
      let height = 0;
      if (kids.length === 0) height = LINE;
      else if (n.getAttribute("data-bs-flow") === "row") {
        const cw = w / kids.length;
        kids.forEach((c, i) => {
          height = Math.max(height, place(c, x + i * cw, y, cw));
        });
      } else {
        let cy = y;
        for (const c of kids) cy += place(c, x, cy, w);
        height = cy - y;
      }
      this.rects.set(n, { left: x, top: y, right: x + w, bottom: y + height });
      return height;
    };
    const zero = (n: HElement, x: number, y: number): void => {
      this.orderCache.push(n);
      this.rects.set(n, { left: x, top: y, right: x, bottom: y });
      for (const c of n.children) zero(c, x, y);
    };
    place(this.documentElement, 0, 0, this.width);
  }

  /** A readable serialisation (for test failure messages; not HTML that anything parses). */
  serialize(n: HNode = this.body, indent = ""): string {
    if (n instanceof HText) return n.data.trim() ? `${indent}"${n.data}"\n` : "";
    if (!(n instanceof HElement)) return "";
    const attrs = n.attributes.map((a) => (a.value === "" ? ` ${a.name}` : ` ${a.name}="${a.value}"`)).join("");
    return `${indent}<${n.localName}${attrs}>\n${n.childNodes.map((c) => this.serialize(c, indent + "  ")).join("")}`;
  }
}
