// SPDX-License-Identifier: GPL-2.0-or-later
interface HapticBase {
    TriggerHapticPulse(controllerIndex: number, eHapticType: number, nIntensity: number): void;
}

export interface Input extends HapticBase {
    SetControllerRumble(controllerIndex: number, strength: number): void;
}
