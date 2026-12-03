// SPDX-License-Identifier: GPL-2.0-or-later
/**
 * Who may use which hostd op (SPEC §8.2 "Access", `bathys_proto::api::op_access` and
 * `check_access`). The web UI is never a trusted client: it is `local` (the token on
 * 127.0.0.1:33771), `remote` (a paired phone on the LAN port) or `unpaired` (the LAN port before
 * pairing). The client refuses an op this table denies without sending it, and the screens hide
 * the controls; hostd enforces the same table, so this is a second line only.
 */

export type ClientClass = "local" | "remote" | "unpaired";
export type Access = "any" | "trusted" | "notRemote" | "trustedNotRemote" | "pairing";

/** The ops of §8.2 in order, with their access class. A unit test compares this with `api.rs`. */
export const OP_ACCESS: Readonly<Record<string, Access>> = {
  hello: "any",
  health: "any",
  "plugins.list": "any",
  "plugin.enable": "notRemote",
  "plugin.disable": "any",
  "plugin.uninstall": "notRemote",
  "plugin.rollback": "trustedNotRemote",
  "plugin.settings.get": "any",
  "plugin.settings.set": "any",
  "plugin.logs": "any",
  "install.start": "notRemote",
  "consent.answer": "trusted",
  "consent.pending": "trusted",
  "update.check": "any",
  "update.apply": "notRemote",
  "store.catalog": "any",
  "store.search": "any",
  "surface.open": "any",
  "surface.close": "any",
  "ui.event": "any",
  "ui.setting": "any",
  "link.open": "any",
  "copy.done": "any",
  "dialog.answer": "any",
  "command.run": "any",
  "menu.run": "any",
  "settings.get": "any",
  "settings.set": "notRemote",
  "safemode.set": "trusted",
  "overlay.toggle": "any",
  "overlay.show": "any",
  "overlay.hide": "any",
  "steam.restart": "trusted",
  "remote.pair.start": "trusted",
  "remote.pair.complete": "pairing",
  "remote.devices": "notRemote",
  "remote.revoke": "trusted",
  "doctor.run": "trusted",
  "doctor.status": "trusted",
  "doctor.answer": "trusted",
  "hardware.state": "any",
  "hardware.release": "trusted",
  "hardware.takeControl": "trusted",
  "hardware.lease.move": "trusted",
  "hardware.confirm.reset": "trusted",
  "actions.list": "trusted",
  "actions.forget": "trusted",
};

/** Host settings only trusted clients may change (§4; `HostSettings::key_requires_trusted`). */
export function settingRequiresTrusted(key: string): boolean {
  return (
    key === "catalogUrl" ||
    key.startsWith("layers.") ||
    key.startsWith("web.") ||
    key.startsWith("remote.") ||
    key === "developerMode" ||
    key === "overlay.chord"
  );
}

/** The host settings of §4 that `settings.get` returns, in §4 order. */
export const HOST_SETTING_KEYS = [
  "catalogUrl",
  "autoUpdate",
  "layers.l2",
  "layers.l3",
  "web.enabled",
  "remote.enabled",
  "developerMode",
  "overlay.chord",
] as const;

/**
 * Why `cls` may not send `op` with params `p`, or `null` when it may (the same decisions as
 * `check_access` for an untrusted client).
 */
export function denial(op: string, cls: ClientClass, p: Record<string, unknown>): string | null {
  const access = OP_ACCESS[op];
  if (access === undefined) return `unknown op ${op}`;
  if (cls === "unpaired") return access === "pairing" ? null : "this device is not paired yet";
  if (access === "pairing") return "only for pairing a new device";
  if (access === "trusted" || access === "trustedNotRemote") {
    return "only Bathysphere Home, the overlay or the CLI on the handheld can do this";
  }
  if (access === "notRemote" && cls === "remote") return "not available on a paired phone";
  if (op === "settings.set") {
    const key = p["key"];
    if (typeof key === "string" && settingRequiresTrusted(key)) return "change this in Bathysphere Home";
  }
  if (op === "install.start" && p["source"] !== "catalog") return "local packages install only from the handheld";
  return null;
}

export function may(op: string, cls: ClientClass, p: Record<string, unknown> = {}): boolean {
  return denial(op, cls, p) === null;
}
