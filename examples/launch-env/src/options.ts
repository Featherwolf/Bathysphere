// SPDX-License-Identifier: BSD-3-Clause
// The launch options this plugin manages, and the change between what Steam has and what the
// user picked. Bathysphere parses and rewrites the launch-options string itself (SPEC §5.3); the
// plugin only names declared variables and arguments, so it never builds a command line.
import type { LaunchOptionsChange } from "@bathysphere/sdk";

/** The manifest's `launchOptions.vars`, and what each value means to the layer. */
export const VARS = {
  XESS: { label: "XeSS upscaling", on: "1" },
  XESS_FG: { label: "Frame generation", on: "1" },
  XESS_LOG: { label: "Layer log" },
} as const;
export type VarName = keyof typeof VARS;
export const VAR_NAMES = Object.keys(VARS) as VarName[];
/** The manifest's one declared argument. */
export const DX12 = "-dx12";

export const LOG_LEVELS = [
  { value: "off", label: "Off" },
  { value: "1", label: "Errors" },
  { value: "2", label: "Everything" },
] as const;

/** What the user picked: a value per variable (null = not set) and whether `-dx12` is there. */
export interface Choice {
  vars: Record<VarName, string | null>;
  dx12: boolean;
}

/** The choice that matches what Steam has now (`launchOptions.get().managed`). */
export function choiceFrom(managed: { vars: Record<string, string>; args: string[] }): Choice {
  const vars = {} as Record<VarName, string | null>;
  for (const name of VAR_NAMES) vars[name] = managed.vars[name] ?? null;
  return { vars, dx12: managed.args.includes(DX12) };
}

/** The `launchOptions.set` change from `from` to `to`, or null when there is nothing to change. */
export function changeBetween(from: Choice, to: Choice): LaunchOptionsChange | null {
  const vars: Record<string, string | null> = {};
  for (const name of VAR_NAMES) if (from.vars[name] !== to.vars[name]) vars[name] = to.vars[name];
  const change: LaunchOptionsChange = {};
  if (Object.keys(vars).length > 0) change.vars = vars;
  if (from.dx12 !== to.dx12) change.args = to.dx12 ? { add: [DX12] } : { remove: [DX12] };
  return change.vars || change.args ? change : null;
}

/** One plain line per change, for the confirm dialog. */
export function describe(change: LaunchOptionsChange): string[] {
  const lines: string[] = [];
  for (const [name, v] of Object.entries(change.vars ?? {})) lines.push(v === null ? `Remove ${name}` : `Set ${name}=${v}`);
  for (const a of change.args?.add ?? []) lines.push(`Add ${a}`);
  for (const a of change.args?.remove ?? []) lines.push(`Remove ${a}`);
  return lines;
}

/** Everything this plugin manages removed. */
export function cleared(): Choice {
  const vars = {} as Record<VarName, string | null>;
  for (const name of VAR_NAMES) vars[name] = null;
  return { vars, dx12: false };
}

/** Text for display: control characters as spaces, at most `max` characters. */
export function shown(text: string, max: number): string {
  const flat = text.replace(/[\u0000-\u001f\u007f-\u009f]+/g, " ");
  const chars = [...flat];
  return chars.length > max ? `${chars.slice(0, max - 1).join("")}…` : flat;
}
