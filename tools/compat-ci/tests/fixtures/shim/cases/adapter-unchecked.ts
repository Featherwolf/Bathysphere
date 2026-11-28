// SPDX-License-Identifier: GPL-2.0-or-later
// @layer L2-adapter
// An adapter whose dynamic access is not tied to any contract key.
export const fn = (ns: string, m: string) => (globalThis as any).SteamClient?.[ns]?.[m];
