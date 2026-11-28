// SPDX-License-Identifier: BSD-3-Clause
// Dry-run test plugin: a panel that shows and stores one note. No imports (SPEC §3.1).
const bridge = globalThis.__bathys;
const call = (method, params) => bridge.call(method, params ?? {});

let note = "";

export async function activate() {
  note = (await call("storage.get", { key: "note" })) ?? "";
}

export function render() {
  return {
    type: "panel",
    children: [{ type: "text", key: "note", text: note === "" ? "No note yet." : note }],
  };
}
