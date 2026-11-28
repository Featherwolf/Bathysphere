// SPDX-License-Identifier: MIT
/** Node renderers for every §6.1 node type (media and rich text live in media.ts and richtext.ts). */
import { isFocusableNode } from "@bathysphere/sdk";
import type { StopSpec } from "./focus.js";
import { iconSvg } from "./icons.js";
import type * as N from "./nodes.js";
import type { DeliveredNode } from "./nodes.js";
import { codeBanners } from "./shell.js";
import type { SettingDescriptor } from "./types.js";
import { BaseView, ChildList, controlled, css, h, iconEl, stateOf, type Ctx, type TabsLike, type View } from "./view.js";
export { iconEl } from "./view.js";
import { GalleryView, ImageView, VideoView } from "./media.js";
import { RichTextView } from "./richtext.js";

const MODAL_TYPES = new Set(["panel"]);

/** Build the view of a node. */
export function mount(ctx: Ctx, node: DeliveredNode, path: string): View {
  switch (node.type) {
    case "panel":
      return new PanelView(ctx, node, path);
    case "section":
      return new SectionView(ctx, node, path);
    case "row":
    case "column":
      return new FlexView(ctx, node, path);
    case "list":
      return new ListView(ctx, node, path);
    case "tabs":
      return new TabsView(ctx, node, path);
    case "card":
      return new CardView(ctx, node, path);
    case "text":
      return new TextView(ctx, node, path);
    case "image":
      return new ImageView(ctx, node, path);
    case "divider":
      return new SimpleView(ctx, node, path, h(ctx.doc, "hr", { class: "bs-divider", role: "separator" }));
    case "spacer":
      return new SimpleView(ctx, node, path, h(ctx.doc, "div", { class: "bs-spacer", "aria-hidden": "true" }));
    case "progress":
      return new ProgressView(ctx, node, path);
    case "badge":
      return new BadgeView(ctx, node, path);
    case "button":
      return new ButtonView(ctx, node, path);
    case "toggle":
      return new ToggleView(ctx, node, path);
    case "slider":
      return new SliderView(ctx, node, path);
    case "select":
      return new SelectView(ctx, node, path);
    case "textField":
      return new TextFieldView(ctx, node, path);
    case "listItem":
      return new ListItemView(ctx, node, path);
    case "code":
      return new CodeView(ctx, node, path);
    case "callout":
      return new CalloutView(ctx, node, path);
    case "instructions":
      return new InstructionsView(ctx, node, path);
    case "setting":
      return new SettingView(ctx, node, path);
    case "video":
      return new VideoView(ctx, node, path);
    case "richText":
      return new RichTextView(ctx, node, path);
    case "mediaGallery":
      return new GalleryView(ctx, node, path);
    case "chips":
      return new ChipsView(ctx, node, path);
    case "skeleton":
      return new SkeletonView(ctx, node, path);
    case "tags":
      return new TagsView(ctx, node, path);
    case "field":
      return new FieldView(ctx, node, path);
    default:
      return new FallbackView(ctx, node as DeliveredNode, path);
  }
}

function toneAttr(t: N.Tone | undefined): string | undefined {
  return t && t !== "neutral" ? t : undefined;
}

// ---------------------------------------------------------------------------------------------
// containers

export class PanelView extends BaseView<N.PanelNode> {
  readonly el: HTMLElement;
  private title: HTMLElement;
  private kids: ChildList;

  constructor(ctx: Ctx, node: N.PanelNode, path: string) {
    super(ctx, node, path);
    this.el = h(this.doc, "div", { class: "bs-panel", role: "region" });
    this.title = h(this.doc, "h1", { class: "bs-panel-title" });
    this.el.appendChild(this.title);
    this.kids = new ChildList(this.el, ctx, mount, () => this.title);
    this.apply(node);
  }

  private apply(node: N.PanelNode): void {
    this.node = node;
    this.title.textContent = node.title ?? "";
    if (node.title) {
      this.title.removeAttribute("hidden");
      this.el.setAttribute("aria-label", node.title);
    } else {
      this.title.setAttribute("hidden", "");
      this.el.removeAttribute("aria-label");
    }
    this.kids.sync(node.children, this.path);
  }

  override update(node: DeliveredNode, path: string): boolean {
    if (!MODAL_TYPES.has(node.type)) return false;
    this.path = path;
    this.apply(node as N.PanelNode);
    return true;
  }

  override destroy(): void {
    this.kids.destroy();
    super.destroy();
  }
}

export class SectionView extends BaseView<N.SectionNode> {
  readonly el: HTMLElement;
  private head: HTMLElement;
  private titleEl: HTMLElement;
  private subEl: HTMLElement;
  private body: HTMLElement;
  private kids: ChildList;
  private open: { get(): boolean; set(v: boolean): void };
  private collapsible: boolean;

  constructor(ctx: Ctx, node: N.SectionNode, path: string) {
    super(ctx, node, path);
    const doc = this.doc;
    this.collapsible = node.collapsible === true;
    const uid = `bs-sec-${Math.random().toString(36).slice(2, 10)}`;
    this.el = h(doc, "section", { class: "bs-section", role: "group" });
    this.titleEl = h(doc, "h2", { class: "bs-section-title", id: `${uid}-t` });
    this.subEl = h(doc, "p", { class: "bs-section-sub" });
    const titles = h(doc, "div", { class: "bs-section-titles" }, this.titleEl, this.subEl);
    this.body = h(doc, "div", { class: "bs-section-body", id: `${uid}-b` });
    this.open = stateOf(ctx, `open:${this.id}`, () => node.defaultOpen !== false);
    if (this.collapsible) {
      const chevron = iconSvg(doc, "chevron-down");
      if (chevron) chevron.classList.add("bs-chevron");
      this.head = h(doc, "div", { class: "bs-section-head", role: "button", "aria-controls": `${uid}-b` }, titles, chevron);
      this.stop(this.head, {
        id: `${this.id}/header`,
        type: "section",
        label: () => this.node.title ?? "",
        a: () => (this.open.get() ? this.s.collapse : this.s.expand),
        onA: () => this.toggle(),
      });
    } else {
      this.head = h(doc, "div", { class: "bs-section-head-static" }, titles);
    }
    this.el.append(this.head, this.body);
    this.kids = new ChildList(this.body, ctx, mount);
    this.apply(node);
  }

  private toggle(): void {
    const next = !this.open.get();
    this.open.set(next);
    this.apply(this.node);
    this.ctx.fire(this.node.onToggle, next);
    if (this.node.key !== undefined) this.ctx.emit({ kind: "section.toggle", key: this.node.key, open: next });
    this.ctx.core.refreshLegend();
  }

  private apply(node: N.SectionNode): void {
    this.node = node;
    this.titleEl.textContent = node.title ?? "";
    this.subEl.textContent = node.subtitle ?? "";
    this.titleEl.toggleAttribute("hidden", !node.title);
    this.subEl.toggleAttribute("hidden", !node.subtitle);
    this.head.toggleAttribute("hidden", !this.collapsible && !node.title && !node.subtitle);
    if (node.title) this.el.setAttribute("aria-labelledby", this.titleEl.id);
    else this.el.removeAttribute("aria-labelledby");
    const open = !this.collapsible || this.open.get();
    if (this.collapsible) this.head.setAttribute("aria-expanded", String(open));
    this.body.toggleAttribute("hidden", !open);
    // Closed sections draw no children; their children are not focusable (§6.2).
    this.kids.sync(open ? node.children : [], this.path);
  }

  override update(node: DeliveredNode, path: string): boolean {
    const n = node as N.SectionNode;
    if ((n.collapsible === true) !== this.collapsible || this.idFor(n, path) !== this.id) return false;
    this.path = path;
    this.apply(n);
    return true;
  }

  override destroy(): void {
    this.kids.destroy();
    super.destroy();
  }
}

export class FlexView extends BaseView<N.RowNode | N.ColumnNode> {
  readonly el: HTMLElement;
  private kids: ChildList;

  constructor(ctx: Ctx, node: N.RowNode | N.ColumnNode, path: string) {
    super(ctx, node, path);
    this.el = h(this.doc, "div", { class: node.type === "row" ? "bs-row" : "bs-col", "data-bs-flow": node.type === "row" ? "row" : "column" });
    this.kids = new ChildList(this.el, ctx, mount);
    this.apply(node);
  }

  private apply(node: N.RowNode | N.ColumnNode): void {
    this.node = node;
    const set = (k: string, v: string | undefined): void => (v === undefined ? this.el.removeAttribute(k) : this.el.setAttribute(k, v));
    set("data-gap", node.gap === undefined ? undefined : String(node.gap));
    set("data-align", node.align);
    set("data-wrap", node.type === "row" && node.wrap ? "" : undefined);
    this.kids.sync(node.children, this.path);
  }

  override update(node: DeliveredNode, path: string): boolean {
    if (node.type !== this.node.type) return false;
    this.path = path;
    this.apply(node as N.RowNode | N.ColumnNode);
    return true;
  }

  override destroy(): void {
    this.kids.destroy();
    super.destroy();
  }
}

export class ListView extends BaseView<N.ListNode> {
  readonly el: HTMLElement;
  private kids: ChildList;

  constructor(ctx: Ctx, node: N.ListNode, path: string) {
    super(ctx, node, path);
    this.el = h(this.doc, "div", { class: "bs-list", role: "list" });
    this.kids = new ChildList(this.el, ctx, mount);
    this.kids.sync(node.children, path);
  }

  override update(node: DeliveredNode, path: string): boolean {
    this.node = node as N.ListNode;
    this.path = path;
    this.kids.sync(this.node.children, path);
    return true;
  }

  override destroy(): void {
    this.kids.destroy();
    super.destroy();
  }
}

export class TabsView extends BaseView<N.TabsNode> implements TabsLike {
  readonly el: HTMLElement;
  private strip: HTMLElement;
  private panel: HTMLElement;
  private kids: ChildList;
  private tabStops: (() => void)[] = [];
  private value!: ReturnType<typeof controlled<string>>;

  constructor(ctx: Ctx, node: N.TabsNode, path: string) {
    super(ctx, node, path);
    const doc = this.doc;
    this.el = h(doc, "div", { class: "bs-tabs" });
    this.strip = h(doc, "div", { class: "bs-tablist", role: "tablist", "data-bs-flow": "row" });
    this.panel = h(doc, "div", { class: "bs-tabpanel", role: "tabpanel" });
    this.el.append(this.strip, this.panel);
    this.kids = new ChildList(this.panel, ctx, mount);
    ctx.core.tabs.add(this);
    this.disposers.push(() => ctx.core.tabs.delete(this));
    this.apply(node);
  }

  private apply(node: N.TabsNode): void {
    this.node = node;
    this.value = controlled(this.ctx, this.id, node.value);
    this.drawStrip();
    this.kids.sync(node.children, this.path);
  }

  private drawStrip(): void {
    for (const d of this.tabStops.splice(0)) d();
    this.strip.replaceChildren();
    const doc = this.doc;
    const lb = h(doc, "span", { class: "bs-tabs-hint", "aria-hidden": "true" }, h(doc, "span", { class: "bs-glyph", "data-shoulder": "" }, "LB"));
    this.strip.appendChild(lb);
    for (const t of this.node.tabs) {
      const selected = t.id === this.value.local;
      const tab = h(doc, "div", { class: "bs-tab", role: "tab", "aria-selected": String(selected) }, t.label);
      this.strip.appendChild(tab);
      this.tabStops.push(
        this.ctx.core.focus.register(tab, {
          id: `${this.id}/tab:${t.id}`,
          type: "tab",
          a: () => (t.id === this.value.local ? null : this.s.select),
          onA: () => this.choose(t.id),
        }),
      );
    }
    const rb = h(doc, "span", { class: "bs-tabs-hint", "aria-hidden": "true" }, h(doc, "span", { class: "bs-glyph", "data-shoulder": "" }, "RB"));
    this.strip.appendChild(rb);
    const sel = this.node.tabs.find((t) => t.id === this.value.local);
    if (sel) this.panel.setAttribute("aria-label", sel.label);
  }

  private choose(id: string): void {
    if (id === this.value.local) return;
    const hadFocus = this.el.contains(this.ctx.core.focus.focused);
    const onStrip = this.strip.contains(this.ctx.core.focus.focused);
    this.value.set(id);
    this.drawStrip();
    if (hadFocus && onStrip) {
      const el = this.ctx.core.focus.elById(`${this.id}/tab:${id}`);
      if (el) this.ctx.core.focus.focus(el, { anchor: true });
    }
    this.ctx.fire(this.node.onChange, id);
    this.ctx.core.refreshLegend();
  }

  /** LB/RB (Q/E): previous or next tab. */
  step(delta: number): void {
    const i = this.node.tabs.findIndex((t) => t.id === this.value.local);
    const next = this.node.tabs[i + delta];
    if (next) this.choose(next.id);
  }

  override update(node: DeliveredNode, path: string): boolean {
    this.path = path;
    this.apply(node as N.TabsNode);
    return true;
  }

  override destroy(): void {
    for (const d of this.tabStops.splice(0)) d();
    this.kids.destroy();
    super.destroy();
  }
}

export class CardView extends BaseView<N.CardNode> {
  readonly el: HTMLElement;
  private body: HTMLElement;
  private kids: ChildList;
  private interactive: boolean;

  constructor(ctx: Ctx, node: N.CardNode, path: string) {
    super(ctx, node, path);
    const doc = this.doc;
    this.interactive = node.onClick !== undefined || node.actions !== undefined || node.details !== undefined;
    this.el = h(doc, "div", { class: "bs-card" });
    this.body = h(doc, "div", { class: "bs-card-body" });
    this.el.appendChild(this.body);
    this.kids = new ChildList(this.body, ctx, mount);
    if (this.interactive) {
      this.stop(this.el, {
        id: this.id,
        type: "card",
        a: () => (this.node.onClick ? (this.node.actionLabel ?? this.s.select) : null),
        onA: () => this.ctx.fire(this.node.onClick),
        ...this.xy(() => this.node),
      });
    }
    this.apply(node);
  }

  private apply(node: N.CardNode): void {
    this.node = node;
    const t = toneAttr(node.tone);
    if (t) this.el.setAttribute("data-tone", t);
    else this.el.removeAttribute("data-tone");
    if (node.onClick) this.el.setAttribute("role", "button");
    else if (this.interactive) this.el.setAttribute("role", "group");
    else this.el.removeAttribute("role");
    if (node.clampLines) {
      this.body.classList.add("bs-clamp");
      css(this.body, "--bs-lines", String(node.clampLines));
    } else {
      this.body.classList.remove("bs-clamp");
      css(this.body, "--bs-lines", null);
    }
    this.kids.sync(node.children, this.path);
  }

  override update(node: DeliveredNode, path: string): boolean {
    const n = node as N.CardNode;
    const interactive = n.onClick !== undefined || n.actions !== undefined || n.details !== undefined;
    if (interactive !== this.interactive || this.idFor(n, path) !== this.id) return false;
    this.path = path;
    this.apply(n);
    return true;
  }

  override destroy(): void {
    this.kids.destroy();
    super.destroy();
  }
}

// ---------------------------------------------------------------------------------------------
// leaves

class SimpleView<T extends DeliveredNode> extends BaseView<T> {
  constructor(
    ctx: Ctx,
    node: T,
    path: string,
    readonly el: Element,
  ) {
    super(ctx, node, path);
  }

  override update(node: DeliveredNode, path: string): boolean {
    this.node = node as T;
    this.path = path;
    return true;
  }
}

export class TextView extends BaseView<N.TextNode> {
  readonly el: HTMLElement;

  constructor(ctx: Ctx, node: N.TextNode, path: string) {
    super(ctx, node, path);
    const v = node.variant ?? "body";
    const tag = v === "heading" ? "h3" : "p";
    const cls = ["bs-text", v !== "body" ? `bs-v-${v}` : "", node.tone && node.tone !== "neutral" ? `bs-tone-${node.tone}` : ""].filter(Boolean).join(" ");
    this.el = h(this.doc, tag, { class: cls, "data-nowrap": node.wrap === false }, iconEl(ctx, node.icon), node.text);
    if (node.focusStop) this.stop(this.el, { id: this.id, type: "text", readable: true });
  }
}

export class ProgressView extends BaseView<N.ProgressNode> {
  readonly el: HTMLElement;

  constructor(ctx: Ctx, node: N.ProgressNode, path: string) {
    super(ctx, node, path);
    const doc = this.doc;
    const busy = node.value === null;
    const pct = busy ? 0 : Math.round(Math.max(0, Math.min(1, node.value as number)) * 1000) / 10;
    const bar = h(doc, "div", { class: "bs-progress-bar" });
    if (!busy) css(bar, "--bs-value", `${pct}%`);
    this.el = h(
      doc,
      "div",
      {
        class: "bs-progress",
        role: "progressbar",
        "aria-valuemin": busy ? undefined : 0,
        "aria-valuemax": busy ? undefined : 100,
        "aria-valuenow": busy ? undefined : pct,
        "aria-busy": busy ? "true" : undefined,
        "aria-label": node.label ?? (busy ? ctx.core.strings.loading : undefined),
        "data-busy": busy,
        "data-tone": toneAttr(node.tone),
      },
      node.label ? h(doc, "span", { class: "bs-progress-label" }, node.label) : null,
      h(doc, "div", { class: "bs-progress-track" }, bar),
    );
  }
}

export class BadgeView extends BaseView<N.BadgeNode> {
  readonly el: HTMLElement;

  constructor(ctx: Ctx, node: N.BadgeNode, path: string) {
    super(ctx, node, path);
    this.el = h(this.doc, "span", { class: "bs-badge", "data-tone": toneAttr(node.tone) }, iconEl(ctx, node.icon), node.text);
  }
}

export class ButtonView extends BaseView<N.ButtonNode> {
  readonly el: HTMLElement;

  constructor(ctx: Ctx, node: N.ButtonNode, path: string) {
    super(ctx, node, path);
    this.el = h(
      this.doc,
      "div",
      { class: "bs-btn", role: "button", "data-variant": node.variant ?? "secondary", "aria-disabled": node.disabled ? "true" : undefined },
      iconEl(ctx, node.icon),
      h(this.doc, "span", null, node.label),
    );
    if (!node.disabled) {
      this.stop(this.el, {
        id: this.id,
        type: "button",
        a: () => node.actionLabel ?? this.s.select,
        onA: () => ctx.fire(node.onClick),
        ...this.xy(() => node),
      });
    }
  }
}

export class ToggleView extends BaseView<N.ToggleNode> {
  readonly el: HTMLElement;
  private value: ReturnType<typeof controlled<boolean>>;

  constructor(ctx: Ctx, node: N.ToggleNode, path: string) {
    super(ctx, node, path);
    const doc = this.doc;
    this.value = controlled(ctx, this.id, node.value);
    this.el = h(
      doc,
      "div",
      { class: "bs-ctl bs-toggle", role: "switch", "aria-checked": String(this.value.local), "aria-disabled": node.disabled ? "true" : undefined, "aria-label": node.label },
      h(doc, "div", { class: "bs-ctl-text" }, h(doc, "span", { class: "bs-ctl-label" }, node.label), node.description ? h(doc, "span", { class: "bs-ctl-desc" }, node.description) : null),
      h(doc, "span", { class: "bs-switch", "aria-hidden": "true" }),
    );
    this.stop(this.el, {
      id: this.id,
      type: "toggle",
      a: () => (node.disabled ? null : (node.actionLabel ?? this.s.toggle)),
      onA: () => {
        if (node.disabled) return;
        const v = !this.value.local;
        this.value.set(v);
        this.el.setAttribute("aria-checked", String(v));
        ctx.fire(node.onChange, v);
      },
      ...this.xy(() => node),
    });
  }
}

/** Round to the slider's step grid (no float drift). */
export function stepValue(node: { min: number; max: number; step: number }, value: number, delta: number): number {
  const { min, max, step } = node;
  const idx = Math.round((value - min) / step) + delta;
  const maxIdx = Math.floor((max - min) / step + 1e-9);
  const clamped = Math.max(0, Math.min(maxIdx, idx));
  let v = min + clamped * step;
  if (delta > 0 && clamped === maxIdx && v < max && idx > maxIdx) v = max;
  if (delta > 0 && idx > maxIdx) v = max;
  const decimals = Math.min(10, Math.max(decimalsOf(step), decimalsOf(min)));
  return Math.max(min, Math.min(max, Number(v.toFixed(decimals))));
}

function decimalsOf(n: number): number {
  const s = String(n);
  if (s.includes("e-")) return Number(s.split("e-")[1]);
  const i = s.indexOf(".");
  return i < 0 ? 0 : s.length - i - 1;
}

export class SliderView extends BaseView<N.SliderNode> {
  readonly el: HTMLElement;
  private value: ReturnType<typeof controlled<number>>;
  private valueEl: HTMLElement;
  private track: HTMLElement;
  private fill: HTMLElement;
  private knob: HTMLElement;
  private notches: HTMLElement;
  private labelEl: HTMLElement;

  constructor(ctx: Ctx, node: N.SliderNode, path: string) {
    super(ctx, node, path);
    const doc = this.doc;
    this.value = controlled(ctx, this.id, node.value);
    this.labelEl = h(doc, "span", { class: "bs-ctl-label" });
    this.valueEl = h(doc, "span", { class: "bs-ctl-value" });
    this.fill = h(doc, "div", { class: "bs-fill" });
    this.knob = h(doc, "div", { class: "bs-knob" });
    this.track = h(doc, "div", { class: "bs-track" }, this.fill, this.knob);
    this.notches = h(doc, "div", { class: "bs-notches", "aria-hidden": "true" });
    this.el = h(doc, "div", { class: "bs-ctl bs-slider", role: "slider" }, h(doc, "div", { class: "bs-slider-head" }, this.labelEl, this.valueEl), this.track, this.notches);
    this.stop(this.el, {
      id: this.id,
      type: "slider",
      a: () => null,
      extra: () => [{ button: "dpad", label: this.s.adjust }],
      onDir: (dir) => {
        if (dir !== "left" && dir !== "right") return false;
        this.change(stepValue(this.node, this.value.local, dir === "right" ? 1 : -1));
        return true;
      },
      ...this.xy(() => this.node),
    });
    const onPointer = (e: PointerEvent): void => {
      const r = this.track.getBoundingClientRect();
      if (r.width <= 0) return;
      const t = Math.max(0, Math.min(1, (e.clientX - r.left) / r.width));
      const n = this.node;
      const raw = n.min + t * (n.max - n.min);
      this.change(stepValue(n, raw, 0));
    };
    const down = (e: Event): void => {
      const pe = e as PointerEvent;
      ctx.core.focus.focus(this.el, { scroll: false, anchor: true });
      onPointer(pe);
      const move = (m: Event): void => onPointer(m as PointerEvent);
      const up = (): void => {
        doc.removeEventListener("pointermove", move);
        doc.removeEventListener("pointerup", up);
      };
      doc.addEventListener("pointermove", move);
      doc.addEventListener("pointerup", up);
    };
    this.track.addEventListener("pointerdown", down);
    this.disposers.push(() => this.track.removeEventListener("pointerdown", down));
    this.apply(node);
  }

  private change(v: number): void {
    if (v === this.value.local) return;
    this.value.set(v);
    this.paint();
    this.ctx.fire(this.node.onChange, v);
  }

  private apply(node: N.SliderNode): void {
    this.node = node;
    this.value = controlled(this.ctx, this.id, node.value);
    this.labelEl.textContent = node.label;
    this.el.setAttribute("aria-label", node.label);
    this.el.setAttribute("aria-valuemin", String(node.min));
    this.el.setAttribute("aria-valuemax", String(node.max));
    this.notches.replaceChildren();
    for (const n of node.notches ?? []) {
      const at = ((n.value - node.min) / (node.max - node.min)) * 100;
      const el = h(this.doc, "span", { class: "bs-notch" }, n.label);
      css(el, "--bs-at", `${at}%`);
      this.notches.appendChild(el);
    }
    this.notches.toggleAttribute("hidden", !node.notches?.length);
    this.paint();
  }

  private paint(): void {
    const n = this.node;
    const v = this.value.local;
    const pct = n.max > n.min ? ((v - n.min) / (n.max - n.min)) * 100 : 0;
    css(this.track, "--bs-value", `${Math.max(0, Math.min(100, pct))}%`);
    // valueLabel describes the tree's value; while a change is in flight show the number.
    const text = n.valueLabel !== undefined && v === n.value ? n.valueLabel : String(v);
    this.valueEl.textContent = text;
    this.el.setAttribute("aria-valuenow", String(v));
    this.el.setAttribute("aria-valuetext", text);
  }

  override update(node: DeliveredNode, path: string): boolean {
    if (this.idFor(node, path) !== this.id) return false;
    this.path = path;
    this.apply(node as N.SliderNode);
    return true;
  }
}

export class SelectView extends BaseView<N.SelectNode> {
  readonly el: HTMLElement;
  private value: ReturnType<typeof controlled<string>>;
  private valueEl: HTMLElement;

  constructor(ctx: Ctx, node: N.SelectNode, path: string) {
    super(ctx, node, path);
    const doc = this.doc;
    this.value = controlled(ctx, this.id, node.value);
    this.valueEl = h(doc, "span", { class: "bs-select-value" });
    this.el = h(
      doc,
      "div",
      { class: "bs-ctl bs-select", role: "button", "aria-haspopup": "listbox", "aria-expanded": "false" },
      h(doc, "div", { class: "bs-ctl-text" }, h(doc, "span", { class: "bs-ctl-label" }, node.label)),
      this.valueEl,
    );
    this.paint();
    this.stop(this.el, {
      id: this.id,
      type: "select",
      a: () => node.actionLabel ?? this.s.choose,
      onA: () => {
        this.el.setAttribute("aria-expanded", "true");
        ctx.core.openSelect(
          node.label,
          node.options,
          this.value.local,
          (v) => {
            this.el.setAttribute("aria-expanded", "false");
            if (v === this.value.local) return;
            this.value.set(v);
            this.paint();
            ctx.fire(node.onChange, v);
          },
          this.el,
        );
      },
      ...this.xy(() => node),
    });
  }

  private paint(): void {
    const node = this.node;
    const current = node.options.find((o) => o.value === this.value.local) ?? node.options[0];
    this.valueEl.replaceChildren(current?.label ?? "");
    const chevron = iconSvg(this.doc, "chevron-down");
    if (chevron) this.valueEl.appendChild(chevron);
    this.el.setAttribute("aria-label", `${node.label}: ${current?.label ?? ""}`);
  }
}

export class TextFieldView extends BaseView<N.TextFieldNode> {
  readonly el: HTMLElement;
  private input: HTMLInputElement;
  private labelEl: HTMLElement;
  private value: ReturnType<typeof controlled<string>>;
  /** For a `setting` text: committed on submit or when editing ends. */
  private committed: string;

  constructor(
    ctx: Ctx,
    node: N.TextFieldNode,
    path: string,
    private commitOnBlur = false,
  ) {
    super(ctx, node, path);
    const doc = this.doc;
    this.value = controlled(ctx, this.id, node.value);
    this.committed = node.value;
    const uid = `bs-tf-${Math.random().toString(36).slice(2, 10)}`;
    this.labelEl = h(doc, "label", { class: "bs-ctl-label", for: uid }, node.label);
    this.input = h(doc, "input", { id: uid, type: node.secret ? "password" : "text", autocomplete: "off", spellcheck: node.secret ? "false" : undefined, enterkeyhint: "done" });
    this.input.value = this.value.local;
    this.el = h(doc, "div", { class: "bs-ctl bs-tf" }, this.labelEl, this.input);
    this.stop(this.el, {
      id: this.id,
      type: "textField",
      label: () => this.node.label,
      a: () => (this.editing ? this.s.done : this.s.edit),
      onA: () => (this.editing ? this.submit() : this.beginEdit()),
      onB: () => {
        if (!this.editing) return false;
        this.endEdit();
        return true;
      },
      pointer: false,
    });
    const onInput = (): void => {
      const v = this.input.value;
      this.value.set(v);
      if (this.node.onChange) ctx.fire(this.node.onChange, v);
    };
    const onFocus = (): void => {
      const f = ctx.core.focus;
      if (f.focused !== this.el) f.focus(this.el, { scroll: false, anchor: true });
      f.editing = this.el;
      this.el.setAttribute("data-editing", "");
      ctx.core.refreshLegend();
    };
    const onBlur = (): void => {
      const f = ctx.core.focus;
      if (f.editing === this.el) f.editing = null;
      this.el.removeAttribute("data-editing");
      if (this.commitOnBlur) this.commit();
      ctx.core.refreshLegend();
    };
    const onClick = (e: Event): void => {
      if (e.target !== this.input) this.beginEdit();
    };
    this.input.addEventListener("input", onInput);
    this.input.addEventListener("focus", onFocus);
    this.input.addEventListener("blur", onBlur);
    this.el.addEventListener("click", onClick);
    this.disposers.push(() => {
      this.input.removeEventListener("input", onInput);
      this.input.removeEventListener("focus", onFocus);
      this.input.removeEventListener("blur", onBlur);
      this.el.removeEventListener("click", onClick);
      if (ctx.core.focus.editing === this.el) ctx.core.focus.editing = null;
    });
    this.apply(node);
  }

  get editing(): boolean {
    return this.ctx.core.focus.editing === this.el;
  }

  /** The input element (for the core's keyboard routing). */
  get inputEl(): HTMLInputElement {
    return this.input;
  }

  beginEdit(): void {
    const f = this.ctx.core.focus;
    f.focus(this.el, { anchor: true });
    f.editing = this.el;
    this.el.setAttribute("data-editing", "");
    if (typeof this.input.focus === "function") this.input.focus({ preventScroll: true });
    this.ctx.core.refreshLegend();
  }

  endEdit(): void {
    const f = this.ctx.core.focus;
    if (f.editing === this.el) f.editing = null;
    this.el.removeAttribute("data-editing");
    if (typeof this.input.blur === "function") this.input.blur();
    if (this.commitOnBlur) this.commit();
    const html = this.el as HTMLElement;
    if (typeof html.focus === "function" && f.domFocus) html.focus({ preventScroll: true });
    this.ctx.core.refreshLegend();
  }

  private commit(): void {
    const v = this.input.value;
    if (v === this.committed) return;
    this.committed = v;
    if (this.node.onSubmit) this.ctx.fire(this.node.onSubmit, v);
  }

  submit(): void {
    const v = this.input.value;
    if (this.commitOnBlur) this.commit();
    else if (this.node.onSubmit) this.ctx.fire(this.node.onSubmit, v);
    this.endEdit();
  }

  private apply(node: N.TextFieldNode): void {
    this.node = node;
    this.value = controlled(this.ctx, this.id, node.value);
    // A setting being edited keeps what the user typed: it is sent when editing ends.
    const keep = this.commitOnBlur && this.editing;
    if (!keep) this.committed = node.value;
    this.labelEl.textContent = node.label;
    this.input.type = node.secret ? "password" : "text";
    if (node.placeholder !== undefined) this.input.placeholder = node.placeholder;
    else this.input.removeAttribute("placeholder");
    if (!keep && this.input.value !== this.value.local) this.input.value = this.value.local;
  }

  override update(node: DeliveredNode, path: string): boolean {
    if (this.idFor(node, path) !== this.id) return false;
    this.path = path;
    this.apply(node as N.TextFieldNode);
    return true;
  }
}

export class ListItemView extends BaseView<N.ListItemNode> {
  readonly el: HTMLElement;

  constructor(ctx: Ctx, node: N.ListItemNode, path: string) {
    super(ctx, node, path);
    const doc = this.doc;
    const interactive = node.onClick !== undefined || node.details !== undefined || node.actions !== undefined;
    this.el = h(
      doc,
      "div",
      { class: "bs-li", role: node.onClick ? "button" : "listitem", "data-tone": toneAttr(node.tone) },
      iconEl(ctx, node.icon),
      h(doc, "div", { class: "bs-ctl-text" }, h(doc, "span", { class: "bs-ctl-label" }, node.label), node.description ? h(doc, "span", { class: "bs-ctl-desc" }, node.description) : null),
      node.trailing ? h(doc, "span", { class: "bs-li-trailing" }, node.trailing) : null,
    );
    if (interactive) {
      this.stop(this.el, {
        id: this.id,
        type: "listItem",
        a: () => (node.onClick ? (node.actionLabel ?? this.s.select) : null),
        onA: () => ctx.fire(node.onClick),
        ...this.xy(() => node),
      });
    }
  }
}

export class CodeView extends BaseView<N.CodeNode> {
  readonly el: HTMLElement;

  constructor(ctx: Ctx, node: N.CodeNode, path: string) {
    super(ctx, node, path);
    const doc = this.doc;
    const banners = codeBanners(node.text);
    const pre = h(doc, "pre", null, h(doc, "code", null, node.text));
    this.el = h(
      doc,
      "div",
      { class: "bs-code" },
      banners.admin ? h(doc, "div", { class: "bs-banner", role: "note" }, iconSvg(doc, "lock"), this.s.admin) : null,
      banners.runsCode ? h(doc, "div", { class: "bs-banner", role: "note" }, iconSvg(doc, "warning"), this.s.runsCode) : null,
      pre,
    );
    if (node.copy !== false) {
      const btn = h(doc, "div", { class: "bs-btn", role: "button", "aria-label": `${this.s.copy}` }, iconSvg(doc, "copy"), h(doc, "span", null, this.s.copy));
      this.el.appendChild(btn);
      this.stop(btn, { id: `${this.id}/copy`, type: "code", a: () => this.s.copy, onA: () => ctx.core.copy(node.text, ctx) });
    }
  }
}

export class CalloutView extends BaseView<N.CalloutNode> {
  readonly el: HTMLElement;

  constructor(ctx: Ctx, node: N.CalloutNode, path: string) {
    super(ctx, node, path);
    const doc = this.doc;
    const tone = node.tone ?? "neutral";
    const icon = { neutral: "info", good: "check", warn: "warning", bad: "error" }[tone];
    this.el = h(
      doc,
      "div",
      { class: "bs-callout", role: "note", "data-tone": tone },
      iconSvg(doc, icon),
      h(doc, "div", { class: "bs-callout-body" }, node.title ? h(doc, "span", { class: "bs-callout-title" }, node.title) : null, h(doc, "span", { class: "bs-callout-text" }, node.text)),
    );
    if (node.focusStop) this.stop(this.el, { id: this.id, type: "callout", readable: true });
  }
}

export class InstructionsView extends BaseView<N.InstructionsNode> {
  readonly el: HTMLElement;

  constructor(ctx: Ctx, node: N.InstructionsNode, path: string) {
    super(ctx, node, path);
    const doc = this.doc;
    const data = ctx.core.instruction(node.id);
    if (!data) {
      this.el = h(doc, "p", { class: "bs-hostline" }, this.s.notAvailable);
      this.stop(this.el, { id: this.id, type: "instructions", readable: true });
      return;
    }
    this.el = h(
      doc,
      "div",
      { class: "bs-btn", role: "button", "aria-haspopup": "dialog", "data-variant": "secondary" },
      iconSvg(doc, data.admin ? "lock" : "terminal"),
      h(doc, "span", null, data.title),
      data.admin ? h(doc, "span", { class: "bs-mark" }, this.s.admin) : null,
    );
    this.stop(this.el, { id: this.id, type: "instructions", a: () => this.s.open, onA: () => ctx.core.openInstructions(node.id, node.steps, ctx, this.el) });
  }
}

/**
 * The control a `setting` node draws: the one hostd delivered with the node (label, control,
 * current value), else the host's `settings` option (renderers whose host reads the manifest
 * itself), else none.
 */
export function settingDescriptor(node: N.SettingNode, fallback: (key: string) => SettingDescriptor | undefined): SettingDescriptor | undefined {
  const { control, label, value } = node;
  if (control === undefined || label === undefined) return fallback(node.key);
  switch (control) {
    case "toggle":
      return typeof value === "boolean" ? { type: "toggle", label, value } : undefined;
    case "slider":
      return typeof value === "number" && typeof node.min === "number" && typeof node.max === "number" && typeof node.step === "number"
        ? { type: "slider", label, value, min: node.min, max: node.max, step: node.step }
        : undefined;
    case "select":
      return typeof value === "string" && Array.isArray(node.options) ? { type: "select", label, value, options: node.options } : undefined;
    case "text":
      return typeof value === "string" ? { type: "text", label, value } : undefined;
    default:
      return undefined;
  }
}

/** The control node a setting's view draws (its handler is never sent: a change is `ui.setting`). */
function settingControl(desc: SettingDescriptor, key: string): DeliveredNode {
  const SETTING = "h:0";
  switch (desc.type) {
    case "toggle":
      return { type: "toggle", key, label: desc.label, value: desc.value, onChange: SETTING };
    case "slider":
      return { type: "slider", key, label: desc.label, value: desc.value, min: desc.min, max: desc.max, step: desc.step, onChange: SETTING };
    case "select":
      return { type: "select", key, label: desc.label, value: desc.value, options: desc.options, onChange: SETTING };
    default:
      return { type: "textField", key, label: desc.label, value: desc.value, onSubmit: SETTING };
  }
}

export class SettingView extends BaseView<N.SettingNode> {
  readonly el: Element;
  private inner: View | null = null;

  constructor(ctx: Ctx, node: N.SettingNode, path: string) {
    super(ctx, node, path);
    const desc = settingDescriptor(node, (k) => ctx.core.setting(k));
    if (!desc) {
      this.el = h(this.doc, "p", { class: "bs-hostline" }, this.s.notAvailable);
      this.stop(this.el, { id: this.id, type: "setting", readable: true });
      return;
    }
    // The host draws the setting's control; a change is a `ui.setting`, never a plugin handler.
    const sctx: Ctx = {
      core: ctx.core,
      doc: ctx.doc,
      modalId: ctx.modalId,
      stopId: this.id,
      emit: (e) => ctx.emit(e),
      fire: (_h, value) => ctx.emit({ kind: "ui.setting", key: node.key, value, ...(ctx.modalId ? { modalId: ctx.modalId } : {}) }),
    };
    const synth = settingControl(desc, node.key);
    const spath = `${path}#setting`;
    this.inner = synth.type === "textField" ? new TextFieldView(sctx, synth, spath, true) : mount(sctx, synth, spath);
    this.el = this.inner.el;
  }

  /**
   * The same setting with the same kind of control: update the control in place, so a slider
   * drag or a text edit in progress goes on when hostd delivers the tree again (it does after
   * every change).
   */
  override update(node: DeliveredNode, path: string): boolean {
    const n = node as N.SettingNode;
    if (!this.inner || n.key !== this.node.key) return false;
    const desc = settingDescriptor(n, (k) => this.ctx.core.setting(k));
    if (!desc) return false;
    const synth = settingControl(desc, n.key);
    if (synth.type !== this.inner.type || !this.inner.update(synth, `${path}#setting`)) return false;
    this.node = n;
    this.path = path;
    return true;
  }

  override destroy(): void {
    this.inner?.destroy();
    super.destroy();
  }
}

export class ChipsView extends BaseView<N.ChipsNode> {
  readonly el: HTMLElement;
  private value: ReturnType<typeof controlled<string>>;
  private chipStops: (() => void)[] = [];

  constructor(ctx: Ctx, node: N.ChipsNode, path: string) {
    super(ctx, node, path);
    this.value = controlled(ctx, this.id, node.value);
    this.el = h(this.doc, "div", { class: "bs-chips", role: "radiogroup", "data-bs-flow": "row" });
    this.draw();
  }

  private draw(): void {
    for (const d of this.chipStops.splice(0)) d();
    this.el.replaceChildren();
    for (const o of this.node.options) {
      const checked = o.value === this.value.local;
      const chip = h(this.doc, "div", { class: "bs-chip", role: "radio", "aria-checked": String(checked) }, checked ? iconSvg(this.doc, "check") : null, o.label);
      this.el.appendChild(chip);
      this.chipStops.push(
        this.ctx.core.focus.register(chip, {
          id: `${this.id}/chip:${o.value}`,
          type: "chip",
          a: () => (o.value === this.value.local ? null : this.s.select),
          onA: () => this.choose(o.value),
        }),
      );
    }
  }

  private choose(v: string): void {
    if (v === this.value.local) return;
    // The host shows the new selection at once and then sends onChange (§6.2).
    const focusedId = this.ctx.core.focus.focusedId;
    this.value.set(v);
    this.draw();
    if (focusedId) {
      const el = this.ctx.core.focus.elById(focusedId);
      if (el) this.ctx.core.focus.focus(el, { scroll: false });
    }
    this.ctx.fire(this.node.onChange, v);
  }

  override destroy(): void {
    for (const d of this.chipStops.splice(0)) d();
    super.destroy();
  }
}

export class SkeletonView extends BaseView<N.SkeletonNode> {
  readonly el: HTMLElement;

  constructor(ctx: Ctx, node: N.SkeletonNode, path: string) {
    super(ctx, node, path);
    const n = node.shape === "hero" ? 1 : (node.count ?? 3);
    this.el = h(this.doc, "div", { class: "bs-skel", "data-shape": node.shape, role: "status", "aria-busy": "true", "aria-label": this.s.loading });
    const heights = [62, 38, 80, 50, 92, 44, 70, 30, 86, 56, 40, 74];
    for (let i = 0; i < n; i++) {
      const bar = h(this.doc, "i");
      if (node.shape === "bars") css(bar, "--bs-h", `${heights[i % heights.length]}%`);
      this.el.appendChild(bar);
    }
  }
}

export class TagsView extends BaseView<N.TagsNode> {
  readonly el: HTMLElement;

  constructor(ctx: Ctx, node: N.TagsNode, path: string) {
    super(ctx, node, path);
    this.el = h(this.doc, "ul", { class: "bs-tags", role: "list" }, ...node.items.map((t) => h(this.doc, "li", { class: "bs-tag" }, t)));
  }
}

export class FieldView extends BaseView<N.FieldNode> {
  readonly el: HTMLElement;

  constructor(ctx: Ctx, node: N.FieldNode, path: string) {
    super(ctx, node, path);
    const doc = this.doc;
    this.el = h(doc, "div", { class: "bs-kv", role: "group", "aria-label": node.label }, h(doc, "span", { class: "bs-kv-label" }, node.label), h(doc, "span", { class: "bs-kv-value" }, node.value ?? ""));
  }
}

/** A node this renderer cannot draw: the host line "Not available here", still a stop if the node was one (§6.5). */
export class FallbackView extends BaseView<DeliveredNode> {
  readonly el: HTMLElement;

  constructor(ctx: Ctx, node: DeliveredNode, path: string) {
    super(ctx, node, path);
    this.el = h(this.doc, "p", { class: "bs-hostline" }, this.s.notAvailable);
    if (isFocusableNode(node)) this.stop(this.el, { id: this.id, type: String(node.type), readable: true } satisfies StopSpec);
  }
}
