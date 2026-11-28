// SPDX-License-Identifier: MIT
/** The §11.2 hardware knobs (from bathys-proto's table): permission, lease, host confirm. */
import { PROTO_TABLES } from "../tables.js";

export type KnobName = (typeof PROTO_TABLES.knobs)[number]["name"];

export const KNOBS: ReadonlyArray<{ name: KnobName; permission: string; leased: boolean; confirm: boolean }> = PROTO_TABLES.knobs;

export function isLeasedKnob(name: string): boolean {
  return KNOBS.some((k) => k.name === name && k.leased);
}

export function knobPermission(name: string): string | undefined {
  return KNOBS.find((k) => k.name === name)?.permission;
}

/** `system.*.set` method → knob. */
export const SET_METHOD_KNOB: Readonly<Record<string, KnobName>> = {
  "system.tdp.set": "tdp",
  "system.gpu.set": "gpu",
  "system.gpu.powerProfile.set": "gpuPowerProfile",
  "system.profile.set": "profile",
  "system.cpuBoost.set": "cpuBoost",
  "system.chargeLimit.set": "chargeLimit",
  "system.cpuGovernor.set": "governor",
  "system.energy.set": "energy",
  "system.boost.set": "boost",
  "system.epp.set": "epp",
  "system.cpuLimits.set": "cpuLimits",
  "system.socBalance.set": "socBalance",
  "system.gpu.range.set": "gpuRange",
  "system.fan.set": "fan",
  "system.chargeBehaviour.set": "chargeBehaviour",
};

/** The `system.*.set` methods (§5.3). */
export const SYSTEM_SET_METHODS: readonly string[] = [...Object.keys(SET_METHOD_KNOB), "system.profiles.set"];
