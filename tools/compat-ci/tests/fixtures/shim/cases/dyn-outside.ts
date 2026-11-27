// SPDX-License-Identifier: GPL-2.0-or-later
// Dynamic SteamClient access outside the adapter.
const sc = (globalThis as any).SteamClient;
export const run = () => sc["Apps"]["RunGame"]("1", "", -1, 100);
export const other = () => (SteamClient as any)["Downloads"];
