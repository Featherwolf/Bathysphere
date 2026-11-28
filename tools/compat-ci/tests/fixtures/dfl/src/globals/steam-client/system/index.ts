// SPDX-License-Identifier: GPL-2.0-or-later
import { UI } from "./UI";

export interface System {
    UI: UI;
    CopyFile(target: string, destination: string): Promise<boolean>;
}
