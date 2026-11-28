// SPDX-License-Identifier: GPL-2.0-or-later
export function findClassModule(filter: (module: any) => boolean): Record<string, string> | void {
    return filter({}) ? {} : undefined;
}
