// SPDX-License-Identifier: MIT
/**
 * The entry of a `bathys-plugin build --decky` bundle (SPEC §5.6). `start` answers the host's invokes
 * for the plugin a fork's `definePlugin` callback returns: `activate` runs the callback (with a ServerAPI,
 * for decky-frontend-lib plugins); `render` of a new instance mounts `content` (the Quick Access tab
 * `main`, under `titleView` when that holds a component), the component of its id in the plugin's `gamePageSections` or `storePageSections` (a game-page or store-page section, with its ctx as
 * props) or the component `routerHook.addRoute` gave a declared route (its ctx `params` are `useParams`, a
 * new render with other params draws again), as element trees when the render has `format: "elements"` (§6.8),
 * and its first tree answers `render`, later ones are pushed; `layout` reaches its records (§6.8 rule 11);
 * `menu` runs the function of its id in the plugin's `libraryContextMenu`;
 * `surface.closed` unmounts it (a modal's runs its cancel handler first); `deactivate` unmounts everything
 * and calls `onDismount`; `backend.event` reaches the listeners of `addEventListener`, and `steam.callback`
 * the callback of a `SteamClient` registration.
 */
import "./globals.js";
import { cloneElement, createElement, Fragment, isValidElement } from "react";
import { know, loadLibrary } from "./library.js";
import { drawAgain } from "./texts.js";
import { listeners, RouteParams, routes, serverAPI, state, steamCallback } from "./index.js";
import { bg, bridge, broker, fail, handlers, laid, mount, opt, unmount, update, type Root } from "./renderer.js";

type Ref = { surface: string; id: string; inst: number; ctx?: Record<string, any>; format?: string };
const ref = ({ surface, id, inst }: Ref) => ({ surface, id, inst });

/** A copy of an element and the elements in its children, which React all draws again. */
const fresh = (n: any): any =>
  Array.isArray(n) ? n.map(fresh) : isValidElement(n) ? cloneElement(n, (n.props as any).children === undefined ? undefined : { children: fresh((n.props as any).children) }) : n;

/** Does it hold a component, which may be pressed? A title in plain elements is the host's to draw. */
const live = (n: any): boolean => (Array.isArray(n) ? n.some(live) : isValidElement(n) && ((typeof n.type !== "string" && n.type !== Fragment) || live((n.props as any).children)));

export function start(definePlugin: (api: typeof serverAPI) => any) {
  let plugin: any;
  /** Open surface instances; `sent` once the host has a root's first tree. */
  const roots = new Map<number, Root & { sent?: boolean; params?: string; el?: unknown }>();
  drawAgain.run = () => {
    roots.forEach((r) => update(r, fresh(r.el)));
    if (state.modal?.root) update(state.modal.root, fresh(state.modal.el));
  };
  const quickAccess = (open: boolean) => {
    state.quickAccess = open;
    state.watchers.forEach((w) => w());
  };
  const close = (inst: number) => {
    const r = roots.get(inst);
    roots.delete(inst);
    if (r) unmount(Object.assign(r, { sent: false }));
  };
  const content = ({ surface, id, ctx }: Ref) => {
    if (surface === "quickAccessTab" && id === "main") return live(plugin.titleView) ? createElement(Fragment, null, createElement("div", { style: { padding: "0 16px 8px" } }, plugin.titleView), plugin.content) : plugin.content;
    const sections = surface === "gamePageSection" ? plugin.gamePageSections : surface === "storePageSection" ? plugin.storePageSections : undefined;
    const section = sections?.[id];
    if (section) return createElement(section, ctx);
    const path = bridge().manifest.contributes?.routes?.find((r: { id: string }) => r.id === id)?.path;
    const component = surface === "route" && routes.get(path);
    if (!component) throw fail("EINVAL", `this plugin draws no ${surface} "${id}"`);
    return createElement(RouteParams.Provider, { value: ctx?.params ?? {} }, createElement(component));
  };
  const invokes: Record<string, (p: any) => unknown> = {
    activate() {
      plugin = definePlugin(serverAPI);
      return {};
    },
    render(p: Ref) {
      const { surface, id, inst } = (state.active = { ...ref(p), ...opt("format", p.format) });
      let r = roots.get(inst);
      if (!r) {
        bg(loadLibrary());
        // the page may be of a game that is not installed, which the library does not list
        if ((surface === "gamePageSection" || surface === "storePageSection") && p.ctx) know(p.ctx as Parameters<typeof know>[0]);
        if (surface === "quickAccessTab") quickAccess(true);
        const el = content(p);
        r = mount(el, (root: Root & { sent?: boolean }) => {
          if (!root.sent) return;
          if (root.error === undefined) return bridge().pushTree(surface, id, root.tree, inst);
          // Dropped: the host renders again (ui.refresh), and that render fails with EPLUGIN.
          root.sent = false;
          bg(broker("ui.refresh", { surface, id, inst }));
        }, undefined, p.format);
        r.at = { surface, id, inst };
        r.el = el;
        roots.set(inst, r);
      } else if (surface === "route" && JSON.stringify(p.ctx?.params ?? {}) !== r.params) {
        r.sent = false;
        update(r, (r.el = content(p)));
      }
      if (surface === "route") r.params = JSON.stringify(p.ctx?.params ?? {});
      if (r.error !== undefined) throw fail("EPLUGIN", r.error instanceof Error ? r.error.message : `${r.error}`);
      r.sent = true;
      return r.tree;
    },
    async "ui.event"(p) {
      if (p.surface !== "modal") state.active = { ...ref(p), ...opt("format", roots.get(p.inst)?.format) };
      await handlers.get(p.handler)?.(p.value);
      return {};
    },
    async menu({ id, ctx }) {
      const run = plugin.libraryContextMenu?.[id];
      if (!run) throw fail("EINVAL", `this plugin has no menu entry "${id}"`);
      await run(ctx);
      return {};
    },
    layout(p) {
      const r = p.surface === "modal" ? (state.modal?.id === p.id ? state.modal?.root : undefined) : roots.get(p.inst);
      if (r) laid(r, p);
      return {};
    },
    "surface.closed"(p) {
      if (p.surface === "modal") {
        if (state.modal?.id === p.id) state.modal!.cancel();
      } else {
        close(p.inst);
        if (p.surface === "quickAccessTab") quickAccess(false);
      }
      return {};
    },
    "backend.event"(p) {
      listeners.get(p.event)?.forEach((l) => l(...p.args));
      return {};
    },
    async "steam.callback"(p) {
      await steamCallback(p);
      return {};
    },
    async deactivate() {
      bg(state.modal?.close() ?? Promise.resolve());
      [...roots.keys()].forEach(close);
      await plugin?.onDismount?.();
      return {};
    },
  };
  bridge().onInvoke((method: string, params: unknown) => {
    const run = invokes[method];
    if (!run) throw fail("EINVAL", `unknown invoke ${method}`);
    return run(params);
  });
}
