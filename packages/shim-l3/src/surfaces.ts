// SPDX-License-Identifier: GPL-2.0-or-later
// @layer L3
// Surface instances drawn by the in-Steam renderer, and everything they say to hostd (§7.1, §8.2):
// `surface.open {plugin, surface, id, ctx} -> {inst, tree}`, `surface.close`, `ui.event`,
// `link.open`, `dialog.answer`, modal closes (`surface.close {surface: "modal", id: modalId}`),
// `copy.done {plugin}` for a host Copy (clipboard.ts), and the pushes for them: `surface.tree`,
// `modal.open`/`modal.closed`, `dialog.open`/`dialog.closed`.
// Modals and host dialogs are drawn by the surface's renderer as its own layers (over the slot or
// tab they belong to). Plugin instructions (`plugin.instructions`) are fetched once per plugin.
// (Phase D) An element tree (§6.8) is drawn by the element kit instead, a `Target` per instance and
// per modal (render/elements.ts), with the `rev` of each tree; its modals open through Steam's
// modal manager in the main window; hostd's `styles` and `ref` pushes reach them.
import type { HostDialog, InstructionData, RendererEvent } from "@bathysphere/renderer";
import { writeClipboard } from "./clipboard";
import type { Host } from "./host";
import type { Media } from "./media";
import type { Elements } from "./elements";
import { RendererBridge } from "./render/bridge";
import { closeLayersIn, closeLayersOf, Target, type ElementKit } from "./render/elements";
import { pausedTree, placeholderTree, type TextFieldInfo } from "./render/preprocess";
import { get, isObject, Log } from "./util";

export interface Mount {
  plugin: string;
  pluginName: string;
  point: "gamePage" | "quickAccessTab" | "contextMenu" | "route";
  id: string;
  title: string;
  icon?: string;
}

export type SurfaceKind = "gamePageSection" | "quickAccessTab" | "route";

/** Parse an `l3.mounts` push strictly; null when it is not one. */
export function parseMounts(p: unknown): Mount[] | null {
  if (!isObject(p) || !Array.isArray(p["points"]) || Object.keys(p).length !== 1) return null;
  const out: Mount[] = [];
  for (const m of p["points"].slice(0, 512)) {
    if (!isObject(m)) return null;
    const { plugin, pluginName, point, id, title, icon } = m as Record<string, unknown>;
    if (typeof plugin !== "string" || typeof pluginName !== "string" || typeof id !== "string" || typeof title !== "string") return null;
    if (point !== "gamePage" && point !== "quickAccessTab" && point !== "contextMenu" && point !== "route") return null;
    if (icon !== undefined && typeof icon !== "string") return null;
    if (Object.keys(m).some((k) => !["plugin", "pluginName", "point", "id", "title", "icon"].includes(k))) return null;
    out.push(icon === undefined ? { plugin, pluginName, point, id, title } : { plugin, pluginName, point, id, title, icon });
  }
  return out;
}

export interface SurfaceDeps {
  host: Host;
  media: Media;
  log: Log;
  tokens(): Record<string, string>;
  textEntry?(field: TextFieldInfo, done: (v: string | null) => void): boolean;
  /** Write the clipboard for a host Copy (tests replace it); default writeClipboard. */
  writeClipboard?(doc: Document, text: string): Promise<boolean>;
  /** The element kit, once the `elements` point is up (§7.3). */
  elements?(): { kit: ElementKit; E: Elements } | null;
  /** Steam's main window, where element-tree modals open. */
  mainWindow?(): Window | null;
  /** The instance's host dialog drawn in its element-tree modal `modalId`, when it is there. */
  dialogLayer?(s: SurfaceInstance, modalId: string): unknown;
}

/** One surface instance (a game-page section for one app, a Quick Access tab, or a route page). */
export class SurfaceInstance {
  readonly bridge: RendererBridge;
  inst: number | null = null;
  private tree: unknown = null;
  private state: "idle" | "opening" | "open" | "closed" = "idle";
  paused = false;
  readonly modals = new Set<string>();
  readonly dialogs = new Set<string>();
  lastActive = 0;
  /** The element tree's target while the newest tree is one (§6.8). */
  target: Target | null = null;
  /** Element-tree modals: their targets and how to close them. */
  readonly elementModals = new Map<string, { t: Target; close: (() => void) | null }>();
  /** The element-tree modal a host dialog of the instance is drawn in (on top, the modal's own parts hidden). */
  dialogIn: string | null = null;
  /** Kept open, its view hidden, while Quick Access is hidden for its element-tree modals. */
  away = false;
  /** The last element-tree modal closed. */
  onModalsClosed: (() => void) | null = null;
  private readonly subs = new Set<() => void>();

  constructor(
    private readonly set: Surfaces,
    readonly mount: Mount,
    readonly surface: SurfaceKind,
    readonly ctx: { appid?: number },
    readonly doc: Document,
    private readonly onPause: (why: string) => void,
  ) {
    const deps = set.deps;
    this.bridge = new RendererBridge(doc, {
      pluginName: mount.pluginName,
      media: (ref) => deps.media.resolve(mount.plugin, ref),
      canPlayVideo: (url) => deps.media.canPlayVideo(url),
      instructions: (id) => set.instruction(mount.plugin, id),
      onEvent: (e) => this.event(e),
      ...(deps.textEntry ? { textEntry: deps.textEntry } : {}),
      tokens: deps.tokens(),
      onError: () => this.pause("the renderer failed"),
    });
    this.bridge.show(placeholderTree(mount.title), true);
  }

  get open(): boolean {
    return this.state === "open" || this.state === "opening";
  }

  /** `surface.open`; the placeholder stays until the tree arrives. */
  async start(): Promise<void> {
    if (this.state !== "idle" || this.paused) return;
    this.state = "opening";
    this.set.deps.media.retain(this.mount.plugin);
    try {
      const v = await this.set.deps.host.request("surface.open", { plugin: this.mount.plugin, surface: this.surface, id: this.mount.id, ctx: this.ctx });
      const inst = get(v, "inst");
      const tree = get(v, "tree");
      if (typeof inst !== "number" || !Number.isSafeInteger(inst)) throw new Error("bad surface.open result");
      if (this.state !== "opening") {
        // closed while opening: tell hostd we are done with it
        void this.set.deps.host.request("surface.close", { plugin: this.mount.plugin, surface: this.surface, id: this.mount.id, inst }).catch(() => {});
        return;
      }
      this.inst = inst;
      this.state = "open";
      this.tree = tree;
      this.draw(tree, get(v, "rev"), true);
    } catch (e) {
      this.set.deps.log.add(`surface.open ${this.mount.plugin}/${this.mount.id} failed: ${String(get(e, "code") ?? e)}`);
      if (this.state === "opening") {
        this.state = "closed";
        this.set.deps.media.release(this.mount.plugin);
      }
    }
  }

  /** `surface.close` (and the renderer is torn down). */
  close(): void {
    const was = this.state;
    this.state = "closed";
    if (was === "open" && this.inst !== null) {
      void this.set.deps.host.request("surface.close", { plugin: this.mount.plugin, surface: this.surface, id: this.mount.id, inst: this.inst }).catch(() => {});
    }
    if (was === "open" || was === "opening") this.set.deps.media.release(this.mount.plugin);
    this.set.forget(this);
    this.bridge.destroy();
    this.target?.close();
    for (const id of [...this.elementModals.keys()]) this.closeElementModal(id);
  }

  /** The error boundary tripped or the renderer failed: pause only this surface. */
  pause(why: string): void {
    if (this.paused) return;
    this.paused = true;
    this.target?.closeLayer(false);
    try {
      this.bridge.show(pausedTree(this.mount.title), true);
    } catch {
      // ignore
    }
    if (this.state === "open" && this.inst !== null) {
      void this.set.deps.host.request("surface.close", { plugin: this.mount.plugin, surface: this.surface, id: this.mount.id, inst: this.inst }).catch(() => {});
    }
    if (this.state === "open" || this.state === "opening") this.set.deps.media.release(this.mount.plugin);
    this.state = "closed";
    this.onPause(why);
  }

  onTree(tree: unknown, rev: unknown): void {
    if (this.state !== "open" || this.paused) return;
    this.tree = tree;
    this.draw(tree, rev, false);
  }

  /** A tree: an element tree goes to its target (the view switches to it), a §6 one to the bridge. */
  private draw(tree: unknown, rev: unknown, reset: boolean): void {
    const el = isObject(tree) && tree["type"] === "elements" ? this.set.deps.elements?.() : null;
    const was = this.target;
    this.target ??= el ? this.newTarget(this.doc, this.surface !== "quickAccessTab", (op, p) => this.send(op, p)) : null;
    if (!this.target?.set(tree, rev)) {
      this.target?.close();
      this.target = null;
      this.bridge.setTree(tree, reset);
    } else if (was !== this.target) this.bridge.setTree({ type: "panel", children: [] }, true); // only its host dialogs show
    if (was !== this.target) this.notify();
  }

  newTarget(doc: Document, mainOnly: boolean, send: Target["send"], modalId?: string): Target {
    const hidden = (): boolean => (modalId === undefined ? this.away : this.bridge.layered && this.dialogIn === modalId);
    const t = new Target(this.mount.plugin, doc, mainOnly, (ref) => this.set.deps.media.resolve(this.mount.plugin, ref), send, () => this.bridge.layered, hidden);
    const icon = this.mount.icon;
    t.bar = { name: this.mount.pluginName, icon: () => (icon ? this.set.deps.media.resolve(this.mount.plugin, icon) : null) };
    return t;
  }

  /** Hide the view (it takes no focus) or show it again. */
  setAway(v: boolean): void {
    if (this.away === v) return;
    this.away = v;
    this.bridge.setVisible(!v);
    this.notify();
  }

  /** Is the host dialog drawn in an open element-tree modal (else over the instance's own view)? */
  dialogInModal(): boolean {
    return this.dialogIn !== null && this.elementModals.has(this.dialogIn);
  }

  /** The surface view follows a switch between the bridge and an element tree. */
  subscribe(f: () => void): () => void {
    this.subs.add(f);
    return () => this.subs.delete(f);
  }

  notify(): void {
    for (const f of [...this.subs]) f();
    for (const m of this.elementModals.values()) m.t.notify();
  }

  /** What a target or the renderer says to hostd, for this instance or `modalId`. */
  send(op: string, p: Record<string, unknown>, modalId?: string): void {
    if (this.state !== "open" || this.inst === null) return;
    this.lastActive = Date.now();
    const base = modalId ? { plugin: this.mount.plugin, surface: "modal", id: modalId } : { plugin: this.mount.plugin, surface: this.surface, id: this.mount.id, inst: this.inst };
    void this.set.deps.host.request(op, { ...base, ...p }).catch((err) => this.set.deps.log.add(`${op} failed: ${String(get(err, "code") ?? err)}`));
  }

  /** `modal.open` of an element tree: Steam's modal manager in the main window (§6.8 rule 9). */
  openElementModal(modalId: string, tree: unknown, rev: unknown, pluginName: string): boolean {
    const el = this.set.deps.elements?.();
    const win = this.set.deps.mainWindow?.();
    if (!el || !win) return false;
    const t = this.newTarget(win.document, this.surface !== "quickAccessTab", (op, p) => this.send(op, p, modalId), modalId);
    if (!t.set(tree, rev)) return false;
    const icon = this.mount.icon;
    const bar = { name: pluginName, icon: () => (icon ? this.set.deps.media.resolve(this.mount.plugin, icon) : null) };
    // B, a tap outside, Escape and Cancel close it at once through hostd
    const dismiss = (): void => {
      if (!this.elementModals.has(modalId)) return;
      this.closeElementModal(modalId);
      this.modals.delete(modalId);
      this.send("surface.close", {}, modalId);
    };
    const entry: { t: Target; close: (() => void) | null } = { t, close: null };
    // a host layer open in the window closes first: none is ever over a modal (§6.8 rule 10)
    closeLayersIn(win);
    this.elementModals.set(modalId, entry);
    // a host dialog already open stays on top: it moves into the newest modal (hostd opens none over one, §5.3)
    if (this.bridge.layered) this.dialogIn = modalId;
    entry.close = el.kit.openModal(win, t, bar, dismiss, () => this.set.deps.dialogLayer?.(this, modalId) ?? null);
    if (!entry.close) {
      this.elementModals.delete(modalId);
      return false;
    }
    this.notify();
    return true;
  }

  closeElementModal(modalId: string): void {
    const m = this.elementModals.get(modalId);
    if (!m) return;
    this.elementModals.delete(modalId);
    m.t.close();
    m.close?.();
    // a host dialog drawn in it goes back over the instance
    if (this.dialogIn === modalId) this.notify();
    if (!this.elementModals.size) this.onModalsClosed?.();
  }

  /** Media or instructions arrived: draw again. */
  refresh(): void {
    if (this.state !== "open" || this.tree === null || this.paused) return;
    if (this.target) this.target.notify();
    else this.bridge.refresh(this.tree);
    for (const m of this.elementModals.values()) m.t.notify();
  }

  private event(e: RendererEvent): void {
    if (this.state !== "open" || this.inst === null) return;
    this.lastActive = Date.now();
    const fire = (op: string, p: Record<string, unknown>): void => {
      void this.set.deps.host.request(op, p).catch((err) => this.set.deps.log.add(`${op} failed: ${String(get(err, "code") ?? err)}`));
    };
    switch (e.kind) {
      case "ui.event":
        this.send("ui.event", { handler: e.handler, ...(e.value !== undefined ? { value: e.value } : {}) }, e.modalId);
        break;
      case "ui.setting":
        this.send("ui.setting", { key: e.key, value: e.value }, e.modalId);
        break;
      case "link.open":
        this.send("link.open", { href: e.href }, e.modalId);
        break;
      case "dialog.answer":
        this.dialogs.delete(e.dialogId);
        fire("dialog.answer", { dialogId: e.dialogId, value: e.value });
        this.notify();
        break;
      case "modal.close":
        this.modals.delete(e.modalId);
        this.send("surface.close", {}, e.modalId);
        break;
      case "copy": {
        // A host Copy button (D-COPY-PATH): report it before the text lands, so hostd refuses
        // plugins' clipboard.write for the next 60 s (§5.3); the renderer showed "Copied".
        fire("copy.done", { plugin: this.mount.plugin });
        const write = this.set.deps.writeClipboard ?? writeClipboard;
        void write(this.doc, e.text)
          .catch(() => false)
          .then((ok) => {
            if (!ok) this.set.deps.log.add(`copy for ${this.mount.plugin}: the clipboard refused the text`);
          });
        break;
      }
      case "section.toggle":
        break;
    }
  }
}

/** Every surface instance of this injection, and the pushes that reach them. */
export class Surfaces {
  private readonly all = new Set<SurfaceInstance>();
  private readonly instructions = new Map<string, InstructionData[] | "pending" | "failed">();
  /** Plugins to draw again at the next refresh, with the media references that arrived (`null`: any). */
  private readonly due = new Map<string, Set<string> | null>();
  private dueTimer: ReturnType<typeof setTimeout> | null = null;

  constructor(readonly deps: SurfaceDeps) {
    const h = deps.host;
    // no host layer opens over a host dialog or an element-tree modal of any instance in its document
    Target.blockedIn = (doc) => [...this.all].some((s) => s.doc === doc && (s.bridge.layered || s.elementModals.size > 0));
    h.on("surface.tree", (p) => {
      const { plugin, surface, id, inst, tree, rev } = p as Record<string, unknown>;
      if (surface === "modal") {
        for (const s of this.all) {
          if (s.mount.plugin !== plugin || typeof id !== "string" || !s.modals.has(id)) continue;
          const m = s.elementModals.get(id);
          if (m) m.t.set(tree, rev);
          else s.bridge.updateModal(id, tree);
        }
        return;
      }
      for (const s of this.all) if (s.mount.plugin === plugin && s.surface === surface && s.mount.id === id && s.inst === inst) s.onTree(tree, rev);
    });
    h.on("modal.open", (p) => {
      const { plugin, pluginName, modalId, surface, id, inst, tree, rev } = p as Record<string, unknown>;
      if (typeof modalId !== "string") return;
      for (const s of this.all) {
        if (s.mount.plugin === plugin && s.surface === surface && s.mount.id === id && s.inst === inst) {
          s.modals.add(modalId);
          const name = typeof pluginName === "string" ? pluginName : s.mount.pluginName;
          // (a §6 modal too: a host layer open in Steam's main window closes before it)
          if (!s.openElementModal(modalId, tree, rev, name)) {
            closeLayersIn(deps.mainWindow?.());
            s.bridge.openModal(modalId, tree, name);
          }
        }
      }
    });
    h.on("modal.closed", (p) => {
      const { plugin, modalId } = p as Record<string, unknown>;
      for (const s of this.all) {
        if (s.mount.plugin === plugin && typeof modalId === "string" && s.modals.has(modalId)) {
          s.modals.delete(modalId);
          s.closeElementModal(modalId);
          s.bridge.closeModal(modalId);
        }
      }
    });
    // (Phase D) a plugin's checked CSS (§6.9), and `ui.ref` on a node of its element trees (§5.3)
    h.on("styles", (p) => {
      const { plugin, sheets } = p as Record<string, unknown>;
      if (typeof plugin === "string" && Array.isArray(sheets) && sheets.every((x) => typeof x === "string")) deps.elements?.()?.E.styles.set(plugin, sheets as string[]);
    });
    h.on("ref", (p) => {
      const { plugin, surface, id, inst } = p as Record<string, unknown>;
      for (const s of this.all) {
        if (s.mount.plugin !== plugin) continue;
        const t = surface === "modal" ? (typeof id === "string" ? s.elementModals.get(id)?.t : undefined) : s.surface === surface && s.mount.id === id && s.inst === inst ? s.target : undefined;
        const why = t?.ref(p);
        if (why) deps.log.add(`ref ${String(get(p, "op"))} for ${String(plugin)}: ${why}`);
      }
    });
    h.on("dialog.open", (p) => {
      const d = p as unknown as HostDialog & { plugin?: unknown };
      if (typeof d.dialogId !== "string") return;
      const mine = [...this.all].filter((s) => s.mount.plugin === d.plugin && s.open && !s.paused);
      const target =
        (d.over ? mine.find((s) => s.modals.has(d.over!)) : undefined) ?? mine.find((s) => s.bridge.focused) ?? mine.sort((a, b) => b.lastActive - a.lastActive)[0];
      // Nothing to draw it on: answered as its Cancel (§8.2), so hostd finishes it and the plugin's clock runs again.
      if (!target) {
        void h.request("dialog.answer", { dialogId: d.dialogId, value: d.kind === "details" ? null : false }).catch((e) => deps.log.add(`dialog.answer failed: ${String(get(e, "code") ?? e)}`));
        return;
      }
      // a host layer of the plugin, or in the dialog's window, closes first: none is ever over a host dialog (§6.8 rule 10)
      closeLayersOf(String(d.plugin));
      closeLayersIn(target.doc.defaultView);
      target.dialogs.add(d.dialogId);
      // over an element-tree modal: drawn in it, on top (§6.8 rule 12)
      target.dialogIn = d.over && target.elementModals.has(d.over) ? d.over : null;
      const { plugin: _p, ...dialog } = d as unknown as Record<string, unknown>;
      target.bridge.openDialog(dialog as unknown as HostDialog);
      target.notify();
    });
    h.on("dialog.closed", (p) => {
      const id = (p as Record<string, unknown>)["dialogId"];
      for (const s of this.all) {
        if (typeof id === "string" && s.dialogs.has(id)) {
          s.dialogs.delete(id);
          s.bridge.closeDialog(id);
          s.notify();
        }
      }
    });
  }

  create(mount: Mount, surface: SurfaceKind, ctx: { appid?: number }, doc: Document, onPause: (why: string) => void): SurfaceInstance {
    const s = new SurfaceInstance(this, mount, surface, ctx, doc, onPause);
    this.all.add(s);
    return s;
  }

  forget(s: SurfaceInstance): void {
    this.all.delete(s);
  }

  /** A plugin's instruction for an `instructions` node (fetched once, then drawn on refresh). */
  instruction(plugin: string, id: string): InstructionData | undefined {
    const c = this.instructions.get(plugin);
    if (Array.isArray(c)) {
      const it = c.find((x) => (x as unknown as { id?: unknown }).id === id);
      return it;
    }
    if (c === undefined) {
      this.instructions.set(plugin, "pending");
      this.deps.host
        .request("plugin.instructions", { plugin })
        .then((v) => {
          this.instructions.set(plugin, Array.isArray(v) ? (v as InstructionData[]) : "failed");
          this.refreshPlugin(plugin);
        })
        .catch(() => this.instructions.set(plugin, "failed"));
    }
    return undefined;
  }

  /**
   * Draw a plugin's surfaces again (media or instructions arrived), at most once a frame; its CSS
   * is written again only when it names a media reference that arrived.
   */
  refreshPlugin(plugin: string, ref?: string): void {
    const refs = this.due.has(plugin) ? this.due.get(plugin)! : new Set<string>();
    this.due.set(plugin, ref === undefined || refs === null ? null : refs.add(ref));
    this.dueTimer ??= setTimeout(() => {
      this.dueTimer = null;
      const due = [...this.due];
      this.due.clear();
      for (const [p, refs] of due) {
        for (const s of this.all) if (s.mount.plugin === p) s.refresh();
        this.deps.elements?.()?.E.styles.refresh(p, refs);
      }
    }, 16);
  }

  closeAll(): void {
    if (this.dueTimer !== null) clearTimeout(this.dueTimer);
    this.dueTimer = null;
    for (const s of [...this.all]) s.close();
  }

  list(): SurfaceInstance[] {
    return [...this.all];
  }
}
