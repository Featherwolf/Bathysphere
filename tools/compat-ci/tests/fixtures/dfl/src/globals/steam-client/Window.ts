// SPDX-License-Identifier: GPL-2.0-or-later
export interface Window {
    BringToFront(forceOS?: boolean): void;
    SetWindowIcon(icon: string, cb?: (x: number) => number): void;
}
