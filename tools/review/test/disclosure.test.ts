// SPDX-License-Identifier: GPL-2.0-or-later
// README disclosure scan: which sentences count as a claim that the plugin works offline.

import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { readmeDisclosure } from "../src/check.js";

describe("readmeDisclosure offline claims", () => {
  it("finds claims that the plugin sends nothing or needs no network", () => {
    for (const line of [
      "This plugin works offline.",
      "It works entirely offline and nothing is sent.",
      "Nothing is ever sent anywhere.",
      "It uses no network.",
      "The plugin needs no network at all.",
      "No network access: everything stays on your device.",
      "It makes no network requests.",
      "Your data never leaves your device.",
      "No data is collected.",
      "Fully local.",
    ]) {
      assert.notEqual(readmeDisclosure(`# Plugin\n\n${line}\n`).offlineClaim, null, line);
    }
  });

  it("does not read a failure condition or a toggle description as a claim", () => {
    for (const line of [
      "When the lookup itself fails (no network, Steam's search down), the panel says it couldn't check.",
      "With no network, the panel shows the cached copy.",
      "If there is no network connection, it retries a minute later.",
      "No network access is used only when the toggle is off.",
    ]) {
      assert.equal(readmeDisclosure(`# Plugin\n\n${line}\n`).offlineClaim, null, line);
    }
  });

  it("reports the line of the first claim", () => {
    assert.equal(readmeDisclosure("# Plugin\n\nIt shows game art.\n\nIt works offline.\n").offlineClaim, 5);
  });
});
