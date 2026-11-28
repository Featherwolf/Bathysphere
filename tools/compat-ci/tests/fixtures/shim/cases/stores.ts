// SPDX-License-Identifier: GPL-2.0-or-later
declare const LocalizationManager: { LocalizeString(s: string): string };
export const overview = (appid: number) => (window as any).appStore?.GetAppOverviewByAppID?.(appid);
export const running = () => (window as any).SteamUIStore?.MainRunningApp ?? null;
export const notifications = () => (window as any).NotificationStore;
export const here = () => window.location.href;
export const label = () => LocalizationManager.LocalizeString("#Library_Title");
