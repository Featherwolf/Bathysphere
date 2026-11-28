// SPDX-License-Identifier: BSD-3-Clause
// The plugin's `system.profiles` rules. Bathysphere stores them and applies them itself when a game
// starts or stops and when the charger is plugged or unplugged, also while this plugin is stopped
// (SPEC §11.8). Rules may set only leased knobs (here `energy` and `boost`), never the TDP: Steam
// owns the TDP, and no plugin may change it automatically.
import type { HardwareRule, HardwareRuleSet } from "@bathysphere/sdk";

export type Power = "ac" | "battery";

export const powerRuleId = (power: Power): string => `power-${power}`;
export const gameRuleId = (appid: number): string => `game-${appid}`;

/** The energy profile a charger rule sets, or null when there is no such rule. */
export function powerEnergy(rules: readonly HardwareRule[], power: Power): string | null {
  const r = rules.find((x) => x.id === powerRuleId(power));
  return r?.set.energy ?? null;
}

/** What a game's rule sets: an energy profile and a boost limit in W (null = left alone). */
export interface GameChoice {
  energy: string | null;
  boostW: number | null;
}

export function gameChoice(rules: readonly HardwareRule[], appid: number): GameChoice | null {
  const r = rules.find((x) => x.id === gameRuleId(appid));
  if (!r) return null;
  const boost = r.set.boost;
  return { energy: r.set.energy ?? null, boostW: boost?.mode === "manual" && typeof boost.watts === "number" ? boost.watts : null };
}

function replace(rules: readonly HardwareRule[], id: string, rule: HardwareRule | null): HardwareRule[] {
  const rest = rules.filter((r) => r.id !== id);
  const next = rule ? [...rest, rule] : rest;
  // A stable order: charger rules first, then games by appid. Bathysphere's precedence depends on
  // each rule's `when`, not on the order.
  const rank = (r: HardwareRule) => (r.when.app === undefined ? 0 : 1);
  return next.sort((a, b) => rank(a) - rank(b) || (a.when.app ?? 0) - (b.when.app ?? 0) || a.id.localeCompare(b.id));
}

/** The rules with the charger rule for `power` set to `energy`, or removed when it is null. */
export function withPowerRule(rules: readonly HardwareRule[], power: Power, energy: string | null): HardwareRule[] {
  return replace(rules, powerRuleId(power), energy === null ? null : { id: powerRuleId(power), when: { power }, set: { energy } });
}

/** The rules with `appid`'s rule set to `choice`, or removed when it sets nothing. */
export function withGameRule(rules: readonly HardwareRule[], appid: number, choice: GameChoice | null): HardwareRule[] {
  const set: HardwareRuleSet = {};
  if (choice?.energy != null) set.energy = choice.energy;
  if (choice?.boostW != null) set.boost = { mode: "manual", watts: choice.boostW };
  const rule = Object.keys(set).length > 0 ? { id: gameRuleId(appid), when: { app: appid }, set } : null;
  return replace(rules, gameRuleId(appid), rule);
}

/** Boost limits to offer between `min` and `max`: both ends and every multiple of 5 W between. */
export function boostSteps(min: number, max: number): number[] {
  const out = new Set<number>([min, max]);
  for (let w = Math.ceil(min / 5) * 5; w < max; w += 5) out.add(w);
  return [...out].filter((w) => w >= min && w <= max).sort((a, b) => a - b).slice(0, 60);
}

/** A rule id as the user reads it. */
export function ruleLabel(id: string | null, gameName: (appid: number) => string): string {
  if (id === null) return "None";
  if (id === powerRuleId("battery")) return "On battery";
  if (id === powerRuleId("ac")) return "On AC power";
  const m = /^game-([0-9]+)$/.exec(id);
  return m ? `While ${gameName(Number(m[1]))} runs` : id;
}
