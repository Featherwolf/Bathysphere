// SPDX-License-Identifier: GPL-2.0-or-later
/*
 * @layer L3
 * Quarantined L3 point: everything here may break on a Steam update.
 */
import { findModuleChild, appDetailsClasses } from "@decky/ui";

export const header = appDetailsClasses.Header;
export const mod = findModuleChild((m: any) => m.default);
export const fiber = (el: any) => el.__reactFiber$abc?.return?.memoizedProps;
export const node = document.querySelector(".gamepadhome_Root");
export const hashed = "_3xkLvtNgoFrIOhDY1bEsXn";
export const internal = () => SteamClient.Apps.InternalOnly(1, 2);
export const notif = (window as any).NotificationStore;
export const contractCall = () => SteamClient.Apps.RunGame("1", "", -1, 100);
