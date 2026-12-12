// SPDX-License-Identifier: GPL-2.0-or-later
// @layer L3
// The Steam input values shim-l3 relies on, and the resolver self-test that they match the L2
// contract (§7.3: "GamepadButton values and vgp_* names match the contract").
import { CONTRACT } from "../../shim/src/contract.generated";

/** The attribute of an element-tree mount's host element (§6.8 rule 10); host scans of Steam's page skip what is inside one. */
export const MOUNT_ATTR = "data-bathysphere-l3-mount";

/** The GamepadButton values the in-Steam renderer handles. */
export const GAMEPAD = {
  OK: 1,
  CANCEL: 2,
  SECONDARY: 3,
  OPTIONS: 4,
  BUMPER_LEFT: 5,
  BUMPER_RIGHT: 6,
  DIR_UP: 9,
  DIR_DOWN: 10,
  DIR_LEFT: 11,
  DIR_RIGHT: 12,
} as const;

/**
 * The `vgp_*` events behind the Focusable handlers shim-l3 passes (onGamepadDirection,
 * onOKButton, onCancelButton, onSecondaryButton, onOptionsButton, onButtonDown, onGamepadFocus,
 * onGamepadBlur).
 */
export const VGP_USED = ["vgp_ondirection", "vgp_onok", "vgp_oncancel", "vgp_onsecondaryaction", "vgp_onoptions", "vgp_onbuttondown", "vgp_onfocus", "vgp_onblur"] as const;

/** Null when every value and name matches the contract, else what differs. */
export function inputContractProblem(contract: { GAMEPAD_BUTTON: Record<string, number>; VGP_EVENTS: readonly string[] } = CONTRACT): string | null {
  const bad: string[] = [];
  for (const [k, v] of Object.entries(GAMEPAD)) if (contract.GAMEPAD_BUTTON[k] !== v) bad.push(`GamepadButton.${k}`);
  for (const e of VGP_USED) if (!contract.VGP_EVENTS.includes(e)) bad.push(e);
  return bad.length ? `input values differ from the contract: ${bad.join(", ")}` : null;
}
