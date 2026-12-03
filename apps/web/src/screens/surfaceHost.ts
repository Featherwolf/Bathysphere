// SPDX-License-Identifier: GPL-2.0-or-later
/**
 * One plugin surface instance in the browser (SPEC §5.2, §6, §8.2): `surface.open` → draw the
 * delivered tree with @bathysphere/renderer → forward what the user does (`ui.event`,
 * `ui.setting`, `link.open`, `dialog.answer`, `surface.close` for a modal) → apply the instance's
 * pushes (`surface.tree`, `modal.open/closed`, `dialog.open/closed`) → `surface.close` on leave.
 *
 * After a reconnect the old instance is gone with its connection, so the surface is opened
 * again (a new `inst`) and its modals and dialogs are dropped.
 */
import { createRenderer, type InstructionData, type Renderer, type RendererEvent, type SettingDescriptor } from "@bathysphere/renderer";
import { type App, errorText } from "../app.js";
import { HostError } from "../api/client.js";
import type { DialogOpenPush, ModalClosedPush, ModalOpenPush, PluginEntry, SurfaceKind, SurfaceOpenResult, SurfaceTreePush } from "../api/protocol.js";
import { canPlayVideo, mediaResolver } from "../model/media.js";
import { button, h, mount, notice, spinner } from "../ui/dom.js";
import { autoFocus, onWidthClass, rendererTheme } from "./rendererOpts.js";

export interface SurfaceSpec {
  plugin: PluginEntry;
  surface: SurfaceKind;
  id: string;
  /** Required for game-page sections (`ctx {appid}`). */
  appid: number | null;
}

export interface SurfaceHooks {
  settings: (key: string) => SettingDescriptor | undefined;
  onSettingChanged: (key: string, value: unknown) => void;
}

export function instructionData(p: PluginEntry, id: string): InstructionData | undefined {
  const i = p.contributes.instructions?.find((x) => x.id === id);
  if (!i) return undefined;
  return {
    title: i.title,
    admin: i.admin,
    steps: i.steps.map((s) => {
      const step: InstructionData["steps"][number] = { text: s.text, runsCode: s.runsCode };
      if (s.command !== undefined) step.command = s.command;
      if (s.url !== undefined) step.url = s.url;
      if (s.sha256 !== undefined) step.sha256 = s.sha256;
      return step;
    }),
  };
}

/** Copy into this browser's clipboard (the device the user is holding). */
export async function copyText(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    const ta = document.createElement("textarea");
    ta.value = text;
    ta.setAttribute("readonly", "");
    ta.className = "sr-only";
    document.body.appendChild(ta);
    ta.select();
    let ok = false;
    try {
      ok = document.execCommand("copy");
    } catch {
      ok = false;
    }
    ta.remove();
    return ok;
  }
}

/**
 * A host Copy button was pressed (a `code` node or a Run-this-yourself step, §6.2; D-COPY-PATH):
 * write `text` into this browser's clipboard, then report the copy with `copy.done {plugin}`, which
 * starts hostd's 60 s `clipboard.write` lockout (§5.3) so no plugin can replace the copied text
 * right away. It is reported even when the browser refused the write: the user then copies the text
 * by hand. hostd only starts the lockout and the plugin is not told, so a refused `copy.done`
 * (`ERATE` after more than 4 in a second, a plugin uninstalled meanwhile) is not shown.
 */
export async function hostCopy(app: App, pluginId: string, text: string): Promise<void> {
  const ok = await copyText(text);
  if (!ok) app.toast({ title: "Copy did not work in this browser", body: "Select the text and copy it yourself.", tone: "bad" });
  try {
    await app.client.call("copy.done", { plugin: pluginId });
  } catch (e) {
    console.info("copy.done was not accepted", e);
  }
}

function isHttpsUrl(u: string | undefined): u is string {
  if (!u) return false;
  try {
    return new URL(u).protocol === "https:";
  } catch {
    return false;
  }
}

export class SurfaceHost {
  readonly el: HTMLElement;
  private readonly frame: HTMLElement;
  private readonly status: HTMLElement;
  private renderer: Renderer | null = null;
  private inst: number | null = null;
  private gen = 0;
  private readonly modals = new Set<string>();
  private readonly dialogs = new Map<string, DialogOpenPush>();
  private readonly unsubs: (() => void)[] = [];
  private destroyed = false;

  constructor(
    private readonly app: App,
    private spec: SurfaceSpec,
    private readonly hooks: SurfaceHooks,
  ) {
    this.status = h("div", { class: "surface-status", attrs: { "data-testid": "surface-status" } });
    this.frame = h("div", { class: "surface-frame", attrs: { "data-testid": "surface", "data-surface": `${spec.surface}:${spec.id}` } });
    this.el = h("div", { class: "surface" }, this.status, this.frame);
    const c = app.client;
    this.unsubs.push(
      c.on("surface.tree", (p) => this.onTree(p as unknown as SurfaceTreePush)),
      c.on("modal.open", (p) => this.onModalOpen(p as unknown as ModalOpenPush)),
      c.on("modal.closed", (p) => this.onModalClosed(p as unknown as ModalClosedPush)),
      c.on("dialog.open", (p) => this.onDialogOpen(p as unknown as DialogOpenPush)),
      c.on("dialog.closed", (p) => this.onDialogClosed(String(p["dialogId"] ?? ""))),
      app.onTheme((t) => this.renderer?.setTheme(rendererTheme(t))),
      onWidthClass(() => this.renderer?.setTheme(rendererTheme(app.theme()))),
    );
  }

  /** The plugin entry changed (granted permissions, name): keep the newest. */
  setPlugin(p: PluginEntry): void {
    this.spec = { ...this.spec, plugin: p };
  }

  get instance(): number | null {
    return this.inst;
  }

  /** Open (or, after a reconnect, re-open) the instance. */
  async open(): Promise<void> {
    if (this.destroyed) return;
    const gen = ++this.gen;
    const { plugin, surface, id, appid } = this.spec;
    this.inst = null;
    this.modals.clear();
    this.dialogs.clear();
    mount(this.status, spinner("Opening…"));
    const ctx = surface === "gamePageSection" ? { appid } : {};
    try {
      const r = await this.app.client.call<SurfaceOpenResult>("surface.open", { plugin: plugin.id, surface, id, ctx });
      if (gen !== this.gen || this.destroyed) {
        void this.app.client.call("surface.close", { plugin: plugin.id, surface, id, inst: r.inst }).catch(() => undefined);
        return;
      }
      this.inst = r.inst;
      mount(this.status);
      this.ensureRenderer().render(r.tree);
    } catch (e) {
      if (gen !== this.gen || this.destroyed) return;
      this.renderer?.destroy();
      this.renderer = null;
      mount(this.frame);
      mount(
        this.status,
        notice(
          "bad",
          `Could not open ${this.title()}`,
          h("p", null, errorText(e)),
          e instanceof HostError && e.code === "EDISCONNECTED" ? null : button("Try again", () => void this.open(), { testid: "surface-retry" }),
        ),
      );
    }
  }

  /** Close the instance and stop drawing. */
  destroy(): void {
    if (this.destroyed) return;
    this.destroyed = true;
    this.gen++;
    for (const u of this.unsubs.splice(0)) u();
    const { plugin, surface, id } = this.spec;
    if (this.inst !== null && this.app.client.current.kind === "open") {
      void this.app.client.call("surface.close", { plugin: plugin.id, surface, id, inst: this.inst }).catch(() => undefined);
    }
    this.inst = null;
    this.renderer?.destroy();
    this.renderer = null;
  }

  /** The renderer, for tests and the page (`test` API). */
  get view(): Renderer | null {
    return this.renderer;
  }

  private title(): string {
    const p = this.spec.plugin;
    return p.surfaces.find((s) => s.surface === this.spec.surface && s.id === this.spec.id)?.title ?? p.name;
  }

  private ensureRenderer(): Renderer {
    if (this.renderer) return this.renderer;
    const p = this.spec.plugin;
    this.renderer = createRenderer(this.frame, {
      onEvent: (e) => this.onEvent(e),
      onClose: () => this.app.navigate("#/plugins"),
      theme: rendererTheme(this.app.theme()),
      autoFocus: autoFocus(),
      input: { keyboard: this.frame, gamepad: true, pointer: true },
      pluginName: p.name,
      media: mediaResolver(p.id),
      // §8.1: assets and media need the token; the renderer draws them from blob: URLs it revokes
      // when it is destroyed.
      mediaFetch: this.app.mediaFetch,
      canPlayVideo,
      linksEnabled: p.granted.includes("ui.openUrl"),
      settings: (key) => this.hooks.settings(key),
      instructions: (iid) => instructionData(this.spec.plugin, iid),
    });
    return this.renderer;
  }

  private head(modalId?: string): Record<string, unknown> {
    const { plugin, surface, id } = this.spec;
    return modalId ? { plugin: plugin.id, surface: "modal", id: modalId } : { plugin: plugin.id, surface, id, inst: this.inst };
  }

  private send(op: string, p: Record<string, unknown>): Promise<unknown> {
    return this.app.client.call(op, p).catch((e: unknown) => {
      if (e instanceof HostError && e.code === "EDISCONNECTED") return undefined;
      this.app.fail(`${this.spec.plugin.name}: that did not work`, e);
      return undefined;
    });
  }

  private onEvent(e: RendererEvent): void {
    if (this.inst === null && !("modalId" in e && e.modalId)) return;
    switch (e.kind) {
      case "ui.event": {
        const p = { ...this.head(e.modalId), handler: e.handler, ...(e.value !== undefined ? { value: e.value } : {}) };
        void this.send("ui.event", p);
        return;
      }
      case "ui.setting":
        void this.app.client.call("ui.setting", { ...this.head(e.modalId), key: e.key, value: e.value }).then(
          () => this.hooks.onSettingChanged(e.key, e.value),
          (err: unknown) => this.app.fail("The setting was not changed", err),
        );
        return;
      case "link.open":
        void this.send("link.open", { ...this.head(e.modalId), href: e.href });
        return;
      case "copy":
        void hostCopy(this.app, this.spec.plugin.id, e.text);
        return;
      case "dialog.answer": {
        const d = this.dialogs.get(e.dialogId);
        this.dialogs.delete(e.dialogId);
        // §5.3: on the web UI the openUrl sheet's second button is "Open in new tab".
        if (d?.kind === "openUrl" && e.value === true && isHttpsUrl(d.url)) window.open(d.url, "_blank", "noopener,noreferrer");
        void this.send("dialog.answer", { dialogId: e.dialogId, value: e.value });
        return;
      }
      case "modal.close":
        this.modals.delete(e.modalId);
        void this.send("surface.close", this.head(e.modalId));
        return;
      case "section.toggle":
        return;
    }
  }

  private onTree(p: SurfaceTreePush): void {
    const r = this.renderer;
    if (!r || p.plugin !== this.spec.plugin.id) return;
    if (p.surface === "modal") {
      if (this.modals.has(p.id)) r.updateModal(p.id, p.tree);
      return;
    }
    if (p.surface === this.spec.surface && p.id === this.spec.id && p.inst === this.inst && this.inst !== null) r.update(p.tree);
  }

  private onModalOpen(m: ModalOpenPush): void {
    const r = this.renderer;
    if (!r || m.plugin !== this.spec.plugin.id || m.surface !== this.spec.surface || m.id !== this.spec.id || m.inst !== this.inst) return;
    this.modals.add(m.modalId);
    r.openModal(m.modalId, m.tree, m.pluginName);
  }

  private onModalClosed(m: ModalClosedPush): void {
    if (m.plugin !== this.spec.plugin.id || !this.modals.has(m.modalId)) return;
    this.modals.delete(m.modalId);
    this.renderer?.closeModal(m.modalId);
  }

  private onDialogOpen(d: DialogOpenPush): void {
    // Dialogs go to the connection that last acted for the plugin and still shows one of its
    // surfaces (§5.3); hardware confirms only ever go to Home and the overlay.
    const r = this.renderer;
    if (!r || d.plugin !== this.spec.plugin.id || d.kind === "hardware" || typeof d.dialogId !== "string") return;
    this.dialogs.set(d.dialogId, d);
    const dialog: Parameters<Renderer["openDialog"]>[0] = { dialogId: d.dialogId, kind: d.kind, title: d.title, pluginName: d.pluginName };
    for (const k of ["body", "lines", "ok", "cancel", "destructive", "url", "domain", "confirm"] as const) {
      if (d[k] !== undefined) (dialog as unknown as Record<string, unknown>)[k] = d[k];
    }
    // Over one of this instance's modals; a dialog over a modal this page does not know is drawn
    // over the surface rather than dropped, so it can still be answered.
    if (d.over !== undefined && this.modals.has(d.over)) dialog.over = d.over;
    r.openDialog(dialog);
  }

  private onDialogClosed(dialogId: string): void {
    if (!this.dialogs.has(dialogId)) return;
    this.dialogs.delete(dialogId);
    this.renderer?.closeDialog(dialogId);
  }
}
