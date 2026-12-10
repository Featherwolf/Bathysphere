// SPDX-License-Identifier: GPL-2.0-or-later
// @layer L3
// Surface instances drawn by the in-Steam renderer, and everything they say to hostd (§7.1, §8.2):
// `surface.open {plugin, surface, id, ctx} -> {inst, tree}`, `surface.close`, `ui.event`,
// `link.open`, `dialog.answer`, modal closes (`surface.close {surface: "modal", id: modalId}`),
// `copy.done {plugin}` for a host Copy (clipboard.ts), and the pushes for them: `surface.tree`,
// `modal.open`/`modal.closed`, `dialog.open`/`dialog.closed`.
// Modals and host dialogs are drawn by the surface's renderer as its own layers (over the slot or
// tab they belong to). Plugin instructions (`plugin.instructions`) are fetched once per plugin.
import type { HostDialog, InstructionData, RendererEvent } from "@bathysphere/renderer";
import { writeClipboard } from "./clipboard";
import type { Host } from "./host";
import type { Media } from "./media";
import { RendererBridge } from "./render/bridge";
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

  constructor(
    private readonly set: Surfaces,
    readonly mount: Mount,
    readonly surface: SurfaceKind,
    readonly ctx: { appid?: number },
    private readonly doc: Document,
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
      this.bridge.setTree(tree, true);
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
  }

  /** The error boundary tripped or the renderer failed: pause only this surface. */
  pause(why: string): void {
    if (this.paused) return;
    this.paused = true;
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

  onTree(tree: unknown): void {
    if (this.state !== "open" || this.paused) return;
    this.tree = tree;
    this.bridge.setTree(tree, false);
  }

  /** Media or instructions arrived: draw again. */
  refresh(): void {
    if (this.state === "open" && this.tree !== null && !this.paused) this.bridge.refresh(this.tree);
  }

  private event(e: RendererEvent): void {
    if (this.state !== "open" || this.inst === null) return;
    this.lastActive = Date.now();
    const host = this.set.deps.host;
    const base = (modalId?: string): Record<string, unknown> =>
      modalId ? { plugin: this.mount.plugin, surface: "modal", id: modalId } : { plugin: this.mount.plugin, surface: this.surface, id: this.mount.id, inst: this.inst };
    const fire = (op: string, p: Record<string, unknown>): void => {
      void host.request(op, p).catch((err) => this.set.deps.log.add(`${op} failed: ${String(get(err, "code") ?? err)}`));
    };
    switch (e.kind) {
      case "ui.event":
        fire("ui.event", { ...base(e.modalId), handler: e.handler, ...(e.value !== undefined ? { value: e.value } : {}) });
        break;
      case "ui.setting":
        fire("ui.setting", { ...base(e.modalId), key: e.key, value: e.value });
        break;
      case "link.open":
        fire("link.open", { ...base(e.modalId), href: e.href });
        break;
      case "dialog.answer":
        this.dialogs.delete(e.dialogId);
        fire("dialog.answer", { dialogId: e.dialogId, value: e.value });
        break;
      case "modal.close":
        this.modals.delete(e.modalId);
        fire("surface.close", { plugin: this.mount.plugin, surface: "modal", id: e.modalId });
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

  constructor(readonly deps: SurfaceDeps) {
    const h = deps.host;
    h.on("surface.tree", (p) => {
      const { plugin, surface, id, inst, tree } = p as Record<string, unknown>;
      if (surface === "modal") {
        for (const s of this.all) if (s.mount.plugin === plugin && typeof id === "string" && s.modals.has(id)) s.bridge.updateModal(id, tree);
        return;
      }
      for (const s of this.all) if (s.mount.plugin === plugin && s.surface === surface && s.mount.id === id && s.inst === inst) s.onTree(tree);
    });
    h.on("modal.open", (p) => {
      const { plugin, pluginName, modalId, surface, id, inst, tree } = p as Record<string, unknown>;
      if (typeof modalId !== "string") return;
      for (const s of this.all) {
        if (s.mount.plugin === plugin && s.surface === surface && s.mount.id === id && s.inst === inst) {
          s.modals.add(modalId);
          s.bridge.openModal(modalId, tree, typeof pluginName === "string" ? pluginName : s.mount.pluginName);
        }
      }
    });
    h.on("modal.closed", (p) => {
      const { plugin, modalId } = p as Record<string, unknown>;
      for (const s of this.all) {
        if (s.mount.plugin === plugin && typeof modalId === "string" && s.modals.has(modalId)) {
          s.modals.delete(modalId);
          s.bridge.closeModal(modalId);
        }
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
      target.dialogs.add(d.dialogId);
      const { plugin: _p, ...dialog } = d as unknown as Record<string, unknown>;
      target.bridge.openDialog(dialog as unknown as HostDialog);
    });
    h.on("dialog.closed", (p) => {
      const id = (p as Record<string, unknown>)["dialogId"];
      for (const s of this.all) {
        if (typeof id === "string" && s.dialogs.has(id)) {
          s.dialogs.delete(id);
          s.bridge.closeDialog(id);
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

  refreshPlugin(plugin: string): void {
    for (const s of this.all) if (s.mount.plugin === plugin) s.refresh();
  }

  closeAll(): void {
    for (const s of [...this.all]) s.close();
  }

  list(): SurfaceInstance[] {
    return [...this.all];
  }
}
