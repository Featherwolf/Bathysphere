// SPDX-License-Identifier: GPL-2.0-or-later
// Mentions in comments are not touchpoints: SteamClient.Apps.Foo() querySelector(".a") eval(x)
/* __reactFiber, webpackChunksteamui, appDetailsClasses.Header */
import { call } from "./adapter";

const url = "ws://127.0.0.1:33771/api/ws"; // a URL with // inside a string is not a comment
const re = /\/\/ not a comment, "quoted"/; call("Downloads.QueueAppUpdate", 1);
export const launch = () => call("Apps.RunGame", "1", "", -1, 100);
export const msg = `template with // and /* inside ${url} */`;
export { re };
