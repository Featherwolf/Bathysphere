// SPDX-License-Identifier: GPL-2.0-or-later
// L2 file calling SteamClient directly instead of through the adapter.
export function launch(appid: number) {
  SteamClient.Apps.RunGame(String(appid), "", -1, 100);
}
