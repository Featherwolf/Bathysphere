// SPDX-License-Identifier: MIT
// The library when library.test.ts imports the globals module after this one.
import { host } from "./helpers.js";

(globalThis as any).__bathys.manifest.permissions = ["steam.apps.read"];
host.answers["steam.apps.list"] = () => [
  { appid: 570, name: "Dota 2", installed: true, sizeOnDisk: 9, lastPlayed: 5, playtimeMinutes: 7 },
  { appid: 3000000000, name: "My Game", installed: true },
];
