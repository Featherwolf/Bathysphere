// SPDX-License-Identifier: GPL-2.0-or-later
/** Hash routes of the web UI (`#/plugins`, `#/plugin/<id>/<tab>/<appid>`, `#/store/<id>` …). */

export type Route =
  | { name: "plugins" }
  | { name: "plugin"; id: string; tab: string | null; appid: number | null }
  | { name: "store"; id: string | null }
  | { name: "updates" }
  | { name: "settings" }
  | { name: "health" }
  | { name: "pair" };

export function parseRoute(hash: string): Route {
  const parts = hash
    .replace(/^#\/?/, "")
    .split("/")
    .filter((s) => s.length > 0)
    .map((s) => {
      try {
        return decodeURIComponent(s);
      } catch {
        return "";
      }
    });
  switch (parts[0]) {
    case "plugin": {
      if (!parts[1]) return { name: "plugins" };
      const appid = parts[3] && /^[1-9][0-9]{0,9}$/.test(parts[3]) && Number(parts[3]) <= 0xffffffff ? Number(parts[3]) : null;
      return { name: "plugin", id: parts[1], tab: parts[2] ?? null, appid };
    }
    case "store":
      return { name: "store", id: parts[1] ?? null };
    case "updates":
      return { name: "updates" };
    case "settings":
      return { name: "settings" };
    case "health":
      return { name: "health" };
    case "pair":
      return { name: "pair" };
    default:
      return { name: "plugins" };
  }
}

export function href(...parts: (string | number)[]): string {
  return `#/${parts.map((p) => encodeURIComponent(String(p))).join("/")}`;
}
