// SPDX-License-Identifier: GPL-2.0-or-later
import { Unregisterable } from "./shared";

export interface Apps {
    /**
     * Runs a game. A doc comment with a fake signature: NotAMethod(x).
     */
    RunGame(gameId: string, launchOptions: string, param2: number, param3: number): void;

    /*
    DownloadMovie(e) {
        return SteamClient.CommunityItems.DownloadItemAsset(e);
    }
    */

    ScanForInstalledNonSteamApps(): Promise<unknown[]>;

    SetAppHidden(appId: number, value: boolean): void;

    ContinueGameAction(gameActionId: number, actionType: string): void;

    RaiseWindowForGame(gameId: string): Promise<number>;

    SetAppLaunchOptions(appId: number, launchOptions: string): void;

    RegisterForAppDetails(
        appId: number,
        callback: (details: { strDisplayName: string }) => void,
    ): Unregisterable;

    RegisterForMessages<T extends string>(accountName: T, callback: (msg: T) => void): Unregisterable;

    OnShortcutChanged?: (appId: number) => void;

    NotUsedByValve(): void;
}
