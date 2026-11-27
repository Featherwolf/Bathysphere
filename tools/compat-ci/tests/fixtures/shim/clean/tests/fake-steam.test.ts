// SPDX-License-Identifier: GPL-2.0-or-later
// Tests run in node with a fake SteamClient; they are never injected into Steam.
(globalThis as any).SteamClient = { Apps: { RunGame: () => undefined } };
export const sanity = () => SteamClient.Apps.RunGame("1", "", -1, 100);
