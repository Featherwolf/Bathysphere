// SPDX-License-Identifier: GPL-2.0-or-later
// A deliberately bad shim file: what the lint must catch.
import { findModuleChild, basicAppDetailsSectionStylerClasses } from "@decky/ui";
export const c = basicAppDetailsSectionStylerClasses.AppDetailsContainer;
export const m = findModuleChild((x: any) => x.toString().includes("QuickAccess"));
export const n = (window as any).SteamClient.Apps.SomethingPrivate(1);
export const t = "Downloads.NotARealMethod";
