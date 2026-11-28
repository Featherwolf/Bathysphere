// SPDX-License-Identifier: GPL-2.0-or-later
// Steam's real UI files from a SteamTracking clone (BATHYS_STEAMTRACKING), read through git
// plumbing (ls-tree, cat-file) as data. Network fetches are blocked (GIT_ALLOW_PROTOCOL=file), so a
// partial clone never faults blobs in from a test; a missing blob means "not available".
import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";

export const CLONE = process.env["BATHYS_STEAMTRACKING"] ?? "";
export const GIT_ENV = { ...process.env, GIT_ALLOW_PROTOCOL: "file", GIT_TERMINAL_PROMPT: "0", GIT_OPTIONAL_LOCKS: "0" };
const GIT = ["-c", "core.fsmonitor=false", "-c", "core.pager=cat", "--no-pager", "-C", CLONE];

/** Every JS and CSS file under ClientExtracted/steamui at `rev`, as text; null when not available. */
export function steamui(rev: string): Map<string, string> | null {
  if (!CLONE || !existsSync(CLONE)) return null;
  const ls = spawnSync("git", [...GIT, "ls-tree", "-r", "-z", rev, "ClientExtracted/steamui/"], { env: GIT_ENV, encoding: "utf8", maxBuffer: 64 << 20 });
  if (ls.status !== 0) return null;
  const entries: { sha: string; path: string }[] = [];
  for (const rec of ls.stdout.split("\0")) {
    const m = /^\d+ blob ([0-9a-f]{40})\t(.+)$/.exec(rec);
    if (!m) continue;
    const path = m[2]!.slice("ClientExtracted/steamui/".length);
    // compat-ci facts.is_ui_js / is_ui_css
    const js = /\.m?js$/.test(path) && !/(^|\/)localization\//.test(path) && !path.endsWith("licenses.js");
    if (js || path.endsWith(".css")) entries.push({ sha: m[1]!, path });
  }
  const cat = spawnSync("git", [...GIT, "cat-file", "--batch"], { env: GIT_ENV, input: entries.map((e) => e.sha).join("\n") + "\n", maxBuffer: 512 << 20 });
  if (cat.status !== 0) return null;
  const out = new Map<string, string>();
  const buf = cat.stdout;
  let at = 0;
  for (const e of entries) {
    const nl = buf.indexOf(10, at);
    const head = buf.subarray(at, nl).toString();
    const m = /^([0-9a-f]{40}) blob (\d+)$/.exec(head);
    if (!m) return null; // "<sha> missing": the clone lacks the blob
    const size = Number(m[2]);
    out.set(e.path, buf.subarray(nl + 1, nl + 1 + size).toString("utf8"));
    at = nl + 1 + size + 1;
  }
  return out;
}
