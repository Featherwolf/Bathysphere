// SPDX-License-Identifier: MIT
/**
 * Event listeners (`host.events.on`). `events.subscribe` replaces the plugin's runtime
 * subscription set (SPEC §5.2), so the SDK always sends the whole set it wants: the names that have
 * listeners plus those passed to `host.events.subscribe`. Changes are batched per microtask.
 *
 * The SDK leaves out (and logs a warning for) names the host would refuse, so one mistake does not
 * block the rest: unknown names, names whose permission (§5.2 table) the manifest does not request,
 * and `gamePage.opened` when the plugin does not declare L2 (§3.3).
 *
 * Events arrive as `event {name, payload}` invokes, which `definePlugin`'s dispatcher routes here.
 */
import { log, peekBridge } from "./bridge.js";
import { HostError, toHostError } from "./errors.js";
import { isRecord } from "./internal/json.js";
import { declaredLayers } from "./layers.js";
import type { EventMap, EventName } from "./types.js";
import { EVENT_NAMES, EVENT_PERMISSIONS } from "./types.js";

export type EventListener<P = unknown> = (payload: P) => void | Promise<void>;
export type Unsubscribe = () => void;

const listeners = new Map<string, Set<EventListener>>();
/** Names passed to `subscribe()`: wanted even without listeners. */
const explicit = new Set<string>();
/** The set the host confirmed in the last successful `events.subscribe` (sorted). */
let confirmed: string[] = [];
let flushScheduled = false;
let inflight: Promise<void> = Promise.resolve();
let dispatcherDefined = false;
const warned = new Set<string>();

/** @internal Called by `definePlugin`: from now on `event` invokes are routed to listeners. */
export function markDispatcherDefined(): void {
  dispatcherDefined = true;
}

function checkName(name: unknown): asserts name is string {
  if (typeof name !== "string" || name === "") throw new TypeError("event name must be a non-empty string");
}

/** Is `name` one of the §5.2 event names? */
export function isEventName(name: unknown): name is EventName {
  return typeof name === "string" && (EVENT_NAMES as readonly string[]).includes(name);
}

function warnOnce(key: string, message: string): void {
  if (warned.has(key)) return;
  warned.add(key);
  log.warn(message);
}

/**
 * Why the host would refuse `name` for this plugin, or `undefined`. Without a manifest (tests,
 * unusual hosts) only unknown names are refused.
 */
export function eventProblem(name: string): string | undefined {
  if (!isEventName(name)) return `"${name}" is not an event name (SPEC §5.2: ${EVENT_NAMES.join(", ")})`;
  const manifest = peekBridge()?.manifest;
  if (!isRecord(manifest)) return undefined;
  const perm = EVENT_PERMISSIONS[name];
  const perms: unknown[] = Array.isArray(manifest.permissions) ? manifest.permissions : [];
  if (perm !== null && !perms.includes(perm)) {
    return `event "${name}" needs permission "${perm}", which the manifest does not request`;
  }
  if (name === "gamePage.opened" && !declaredLayers(manifest).l2) {
    return `event "gamePage.opened" needs L2 declared (a gamePageSections, quickAccessTabs, libraryContextMenu or routes contribution, an L2 permission, or "gamePage.opened" in manifest events)`;
  }
  return undefined;
}

/** The names this plugin wants, without the ones the host would refuse (each warned once). */
function effectiveSet(): string[] {
  const names = new Set<string>([...listeners.keys(), ...explicit]);
  const out: string[] = [];
  for (const n of names) {
    const problem = eventProblem(n);
    if (problem) warnOnce(n, `host.events: left out of events.subscribe: ${problem}`);
    else out.push(n);
  }
  return out.sort();
}

function sameSet(a: readonly string[], b: readonly string[]): boolean {
  return a.length === b.length && a.every((x, i) => x === b[i]);
}

async function sendSubscribe(): Promise<void> {
  const names = effectiveSet();
  const bridge = peekBridge();
  if (!bridge) throw toHostError({ code: "ENOTSUP", message: "events.subscribe: no Bathysphere runtime bridge" }, "events.subscribe");
  try {
    await bridge.call("events.subscribe", { names });
  } catch (err) {
    throw toHostError(err, "events.subscribe");
  }
  confirmed = names;
}

function scheduleFlush(): void {
  if (flushScheduled) return;
  flushScheduled = true;
  inflight = inflight.then(async () => {
    // Let synchronous `on()` / unsubscribe calls in the same tick join this batch.
    await Promise.resolve();
    flushScheduled = false;
    if (sameSet(effectiveSet(), confirmed)) return;
    if (!dispatcherDefined) {
      log.warn("host.events.on: definePlugin() has not been called, so events will not be delivered");
    }
    try {
      await sendSubscribe();
    } catch (err) {
      log.error(`events.subscribe failed: ${err instanceof Error ? err.message : String(err)}`);
    }
  });
}

/**
 * Calls `listener` with the payload of every `name` event. The subscription is sent to the host
 * lazily (next microtask). Returns a function that removes the listener; when the last listener of
 * a name goes, the SDK drops the name from the subscription.
 */
export function on<K extends keyof EventMap>(name: K, listener: EventListener<EventMap[K]>): Unsubscribe;
export function on(name: string, listener: EventListener<unknown>): Unsubscribe;
export function on(name: string, listener: EventListener<never>): Unsubscribe {
  checkName(name);
  if (typeof listener !== "function") throw new TypeError("event listener must be a function");
  // Wrap so the same function can be added twice and removed independently.
  const entry: EventListener = (payload) => (listener as EventListener)(payload);
  let set = listeners.get(name);
  if (!set) {
    set = new Set();
    listeners.set(name, set);
  }
  set.add(entry);
  scheduleFlush();
  let active = true;
  return () => {
    if (!active) return;
    active = false;
    const s = listeners.get(name);
    if (s) {
      s.delete(entry);
      if (s.size === 0) {
        listeners.delete(name);
        scheduleFlush();
      }
    }
  };
}

/** Like {@link on}, but the listener runs at most once. */
export function once<K extends keyof EventMap>(name: K, listener: EventListener<EventMap[K]>): Unsubscribe;
export function once(name: string, listener: EventListener<unknown>): Unsubscribe;
export function once(name: string, listener: EventListener<never>): Unsubscribe {
  const off = on(name, (payload: unknown) => {
    off();
    return (listener as EventListener)(payload);
  });
  return off;
}

/**
 * Explicit `events.subscribe`: keeps `names` in the subscription (also without listeners) and sends
 * the whole set now. Usually not needed: `on()` subscribes by itself. Unknown names reject with
 * `EINVAL` and nothing is sent; names the manifest lacks the permission for are left out with a
 * warning.
 */
export async function subscribe(names: readonly string[]): Promise<void> {
  if (!Array.isArray(names)) throw new HostError("EINVAL", "events.subscribe: names must be an array", { method: "events.subscribe" });
  for (const n of names) {
    if (typeof n !== "string" || !isEventName(n)) {
      throw new HostError("EINVAL", `events.subscribe: ${typeof n === "string" ? `unknown event "${n}"` : "names must be strings"}`, {
        method: "events.subscribe",
      });
    }
  }
  for (const n of names) explicit.add(n);
  const run = inflight.then(sendSubscribe);
  inflight = run.catch(() => undefined);
  await run;
}

/** @internal Number of listeners for `name` (for tests and diagnostics). */
export function listenerCount(name: string): number {
  return listeners.get(name)?.size ?? 0;
}

/**
 * @internal Delivers an event to its listeners, each run through `run` (which converts plugin
 * errors). All listeners run; the first failure is rethrown after they finish.
 */
export async function dispatchEvent(
  name: string,
  payload: unknown,
  run: (fn: () => unknown, what: string) => Promise<unknown>,
): Promise<number> {
  const set = listeners.get(name);
  if (!set || set.size === 0) return 0;
  const results = await Promise.allSettled([...set].map((l) => run(() => l(payload), `event listener for "${name}"`)));
  const failed = results.find((r): r is PromiseRejectedResult => r.status === "rejected");
  if (failed) throw failed.reason;
  return results.length;
}

/** @internal Resolves once pending subscription calls have been sent and answered. */
export async function settleSubscriptions(): Promise<void> {
  for (let i = 0; i < 4; i++) {
    await inflight;
    await Promise.resolve();
  }
}

/** @internal Forget all listeners and subscriptions (tests). */
export function resetEvents(): void {
  listeners.clear();
  explicit.clear();
  warned.clear();
  confirmed = [];
  flushScheduled = false;
  inflight = Promise.resolve();
}
