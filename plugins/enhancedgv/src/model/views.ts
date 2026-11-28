// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: BSD-3-Clause
/**
 * Which open views show what. Each render records its dependencies (`game:<appid>` for a game's
 * resolution, `ref:<refKey>` for its data, `chips:<appid>` for review filters); when something lands,
 * the views that depend on it are re-rendered with their own `ctx.refresh()`, at most once per
 * 150 ms. A refresh that reports the view closed removes it.
 */
import { currentPlugin } from "@bathysphere/sdk";

type Refresh = () => Promise<boolean>;

interface View {
  deps: ReadonlySet<string>;
  refresh: Refresh;
}

const DEBOUNCE_MS = 150;
const views = new Map<string, View>();
const pending = new Set<string>();
let timer: ReturnType<typeof setTimeout> | undefined;

export const dep = {
  game: (appid: number) => `game:${appid}`,
  ref: (key: string) => `ref:${key}`,
  chips: (appid: number) => `chips:${appid}`,
};

export function track(viewId: string, deps: Iterable<string>, refresh: Refresh): void {
  views.set(viewId, { deps: new Set(deps), refresh });
}

function flush(): void {
  timer = undefined;
  const ids = [...pending];
  pending.clear();
  for (const id of ids) {
    const v = views.get(id);
    if (!v) continue;
    void v.refresh().then((pushed) => {
      if (!pushed && views.get(id) === v && !isOpen(id)) views.delete(id);
    });
  }
}

/** Schedules a refresh of every view that depends on `key`. */
export function notify(key: string): void {
  for (const [id, v] of views) if (v.deps.has(key)) pending.add(id);
  if (pending.size && timer === undefined) timer = setTimeout(flush, DEBOUNCE_MS);
}

/** Schedules a refresh of every tracked view. */
export function notifyAll(): void {
  for (const id of views.keys()) pending.add(id);
  if (pending.size && timer === undefined) timer = setTimeout(flush, DEBOUNCE_MS);
}

/** View ids are `<surface>:<inst>` or `modal:<n>`; a surface view is open while the SDK lists its instance. */
function isOpen(viewId: string): boolean {
  const [surface, inst] = viewId.split(":");
  if (surface === "modal") return false;
  return currentPlugin()?.openSurfaces().some((s) => s.surface === surface && String(s.inst) === inst) ?? false;
}
