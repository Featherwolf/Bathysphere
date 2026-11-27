// SPDX-License-Identifier: GPL-2.0-or-later
declare const GamepadButton: Record<string, number>;
export function listen(el: HTMLElement, cb: (b: number) => void) {
  el.addEventListener("vgp_onbuttondown", (e: Event) => cb((e as CustomEvent).detail?.button));
  el.addEventListener("vgp_onmadeup", () => cb(GamepadButton.DIR_UP));
  el.addEventListener("vgp_oncancel", () => cb(GamepadButton.NOT_A_BUTTON));
  el.dispatchEvent(new CustomEvent("vgp_onok"));
}
