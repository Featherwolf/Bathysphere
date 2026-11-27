// SPDX-License-Identifier: GPL-2.0-or-later
// Same interface name as the top-level UI namespace: must not be merged into it.
export interface UI {
    CloseGameWindow(appId: number, windowId: number): void;
}
