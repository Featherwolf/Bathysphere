// SPDX-License-Identifier: MIT
// Copyright (c) 2026 The Bathysphere contributors. From @bathysphere/codemod (MIT).
// Stand-ins for @decky/api (and the v3 `serverAPI` object) in a converted plugin. bathys-codemod rewrote the
// call sites it understood (callable/call -> ./backend, toaster.toast -> host.toasts.show, fetchNoCors ->
// host.net.fetch); these keep everything else loading. Python backend calls reject with ENOTSUP: Bathysphere
// does not run Python backends (BATHYSPHERE-PORT.md says what to do instead).
import { HostError } from "@bathysphere/sdk";
import { backendLegacyMethod, backendMethod, deckyDefinition, features, ignore, routes, setServerApi, toast, unsupported, warnOnce, fetchInit } from "./compat";

/** Decky's `definePlugin(() => ({name, titleView, content, icon, onDismount}))`. */
export function definePlugin(fn: unknown): unknown {
  return deckyDefinition(fn);
}

/** `callable("method")`: a Python backend method (a stub; see ./backend). */
export function callable<A extends unknown[] = unknown[], R = unknown>(name: string): (...args: A) => Promise<R> {
  return backendMethod<A, R>(name);
}

/** `call("method", ...args)`: a Python backend call (a stub; see ./backend). */
export function call<A extends unknown[] = unknown[], R = unknown>(name: string, ...args: A): Promise<R> {
  return backendMethod<A, R>(name)(...args);
}

export const toaster = {
  toast(t: unknown): void {
    if (!features.toast) {
      warnOnce("toast", "toaster.toast needs permission notifications (features/toasts.ts)");
      return;
    }
    void features.toast(toast(t)).catch(ignore);
  },
  dismissToast(): void {},
};

const backendListeners = new Map<string, Set<unknown>>();

/** Events the Python backend emitted (`decky.emit`). There is no backend, so they never arrive. */
export function addEventListener(event: string, listener: unknown): unknown {
  warnOnce(`event:${event}`, `addEventListener("${event}"): backend events never arrive (the Python backend does not run)`);
  let set = backendListeners.get(event);
  if (!set) backendListeners.set(event, (set = new Set()));
  set.add(listener);
  return listener;
}

export function removeEventListener(event: string, listener: unknown): void {
  backendListeners.get(event)?.delete(listener);
}

/** Lets ported code (or a test) deliver what the backend used to emit. */
export function emitBackendEvent(event: string, ...args: unknown[]): void {
  for (const l of backendListeners.get(event) ?? []) {
    try {
      (l as (...a: unknown[]) => unknown)(...args);
    } catch (e) {
      warnOnce(`emit:${event}`, `a listener of "${event}" threw: ${String(e)}`);
    }
  }
}

export const routerHook = {
  addRoute(path: string, component: unknown, props?: { exact?: boolean }): void {
    routes.set(path, { path, component, exact: props?.exact !== false });
  },
  removeRoute(path: string): void {
    routes.delete(path);
  },
  addPatch(path: string): unknown {
    warnOnce(`patch:${path}`, `routerHook.addPatch("${path}"): patching Steam's pages is L3-only and does nothing here (see BATHYSPHERE-PORT.md)`);
    return { path };
  },
  removePatch(): void {},
  addGlobalComponent(name: string): void {
    warnOnce(`global:${name}`, `routerHook.addGlobalComponent("${name}"): components inside Steam are L3-only and are not mounted`);
  },
  removeGlobalComponent(): void {},
  async waitForUnlock(): Promise<void> {},
  routes: [] as unknown[],
};

/** `fetchNoCors(url, init)` → `host.net.fetch` (permission network; hosts from the manifest). */
export async function fetchNoCors(url: unknown, init?: unknown): Promise<unknown> {
  if (!features.fetch) throw new HostError("ENOTSUP", "fetchNoCors needs permission network (features/net.ts) and the host in manifest network");
  return features.fetch(String(url), fetchInit(init));
}

export function getExternalResourceURL(url: string): string {
  return url;
}

export async function openFilePicker(): Promise<never> {
  throw new HostError("ENOTSUP", "openFilePicker: Bathysphere has no file picker; plugins only see their own files (host.fs)");
}
export const openFilePickerV2 = openFilePicker;

export async function executeInTab(): Promise<never> {
  throw new HostError("ENOTSUP", "executeInTab: plugins cannot run code inside Steam (L3-only, not supported)");
}

export async function injectCssIntoTab(): Promise<never> {
  throw new HostError("ENOTSUP", "injectCssIntoTab: plugins cannot style Steam (not supported)");
}

export async function removeCssFromTab(): Promise<void> {}

export function useQuickAccessVisible(): boolean {
  return true;
}

export const FileSelectionType = { FILE: 0, FOLDER: 1 } as const;

export const emit = unsupported("emit", "the backend side of Decky's events does not exist");

/** decky-frontend-lib v3's `serverAPI`, handed to `definePlugin((serverApi) => …)`. */
export const legacyServerApi = {
  callPluginMethod(name: string, args?: unknown): Promise<{ success: boolean; result: unknown }> {
    return backendLegacyMethod(name)(args);
  },
  async callServerMethod(name: string, args?: Record<string, unknown>): Promise<{ success: boolean; result: unknown }> {
    if (name === "http_request" && args && typeof args.url === "string" && features.fetch) {
      try {
        const init = fetchInit({ method: args.method, headers: args.headers, body: args.data ?? args.body });
        const res = (await features.fetch(args.url, init)) as { status: number; text(): Promise<string>; headers: unknown };
        return { success: true, result: { status: res.status, body: await res.text(), headers: res.headers } };
      } catch (e) {
        return { success: false, result: String(e) };
      }
    }
    return { success: false, result: `server method ${name} is not available in Bathysphere` };
  },
  async fetchNoCors(url: string, init?: unknown): Promise<{ success: boolean; result: unknown }> {
    try {
      const res = (await fetchNoCors(url, init)) as { status: number; text(): Promise<string>; headers: unknown };
      return { success: true, result: { status: res.status, body: await res.text(), headers: res.headers } };
    } catch (e) {
      return { success: false, result: String(e) };
    }
  },
  routerHook,
  toaster,
  openFilePicker,
  openFilePickerV2,
  executeInTab,
  injectCssIntoTab,
  removeCssFromTab,
};

setServerApi(legacyServerApi);
