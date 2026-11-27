// SPDX-License-Identifier: GPL-2.0-or-later
// Synthetic @decky/ui-style typings for tests.
import { Apps } from "./App";
import { Downloads } from "./Downloads";
import { Input as InputApi } from "./Input";
import { System } from "./system";
import { UI } from "./UI";
import { URL } from "./URL";
import { Window } from "./Window";

export interface SteamClient {
    Apps: Apps;
    Downloads: Downloads;
    Input: InputApi;
    System: System;
    UI: UI;
    URL: URL;
    Window: Window;
}
