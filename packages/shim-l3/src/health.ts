// SPDX-License-Identifier: GPL-2.0-or-later
// @layer L3
// `l3.health {point, ok, reason?}` (§7.1, §7.3): one entry per point, sent when it changes.
// Points: `resolver`, `gamePage`, `quickAccessTab`, `contextMenu`, `media`, `route`, `elements`. hostd pauses a point
// that reports ok:false (its mounts leave `l3.mounts`, its surfaces fall back to L1); a failed
// resolver pauses every point. A point that failed stays failed for this injection.
import type { Host } from "./host";
import { clip } from "./util";

export type HealthPoint = "resolver" | "gamePage" | "quickAccessTab" | "contextMenu" | "media" | "route" | "elements" | "homeSuggestion";
export const HEALTH_POINTS: readonly HealthPoint[] = ["resolver", "gamePage", "quickAccessTab", "contextMenu", "media", "route", "elements", "homeSuggestion"];

export interface PointState {
  ok: boolean;
  reason?: string;
}

export class Health {
  private readonly states = new Map<HealthPoint, PointState>();
  readonly sent: { point: HealthPoint; ok: boolean; reason?: string }[] = [];

  constructor(private readonly host: Host | null) {}

  get(point: HealthPoint): PointState | undefined {
    return this.states.get(point);
  }

  /** Is the point failed for good (it reported ok:false)? */
  failed(point: HealthPoint): boolean {
    return this.states.get(point)?.ok === false;
  }

  /**
   * Report a point. A failure is final for this injection: a later ok for the same point is
   * ignored (hostd re-enables points only with a new injection).
   */
  set(point: HealthPoint, ok: boolean, reason?: string): void {
    const prev = this.states.get(point);
    if (prev && prev.ok === false) return;
    const r = reason === undefined || reason === "" ? undefined : clip(reason, 300);
    if (prev && prev.ok === ok && prev.reason === r) return;
    const st: PointState = r === undefined ? { ok } : { ok, reason: r };
    this.states.set(point, st);
    const msg: { point: HealthPoint; ok: boolean; reason?: string } = { point, ok, ...(r !== undefined ? { reason: r } : {}) };
    this.sent.push(msg);
    if (this.sent.length > 200) this.sent.shift();
    this.host?.send("l3.health", msg);
  }

  snapshot(): Record<string, PointState> {
    const o: Record<string, PointState> = {};
    for (const [k, v] of this.states) o[k] = { ...v };
    return o;
  }
}
