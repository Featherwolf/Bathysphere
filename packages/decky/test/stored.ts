// SPDX-License-Identifier: MIT
// What storage.* holds when globals.test.ts imports the globals module after this one.
import { host } from "./helpers.js";

const stored: Record<string, string> = { theme: "dark", count: "3" };
host.answers["storage.keys"] = () => Object.keys(stored);
host.answers["storage.get"] = (p) => stored[p.key];
