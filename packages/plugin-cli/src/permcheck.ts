// SPDX-License-Identifier: MIT
/**
 * Permissions the manifest requests vs the broker calls the code makes (SPEC §3.3, §5.2, §5.3).
 * Both directions are warnings: a call whose permission is missing fails at run time with
 * `EPERM`; a permission nothing uses is still shown to the user in the consent prompt.
 */
import type { Diagnostic } from "./diagnostics.js";
import type { ProtoTables } from "./proto.js";
import type { Use } from "./usage.js";

export interface PermissionUse {
  permission: string;
  declared: boolean;
  used: boolean;
  evidence: { method: string; via: string; file: string; line: number; column?: number }[];
}

/**
 * Permissions used by other methods besides their own: `files.plugin` for `net.fetch` `saveTo` and
 * artwork from `files/` (§3.3 notes). The permissions that widen other methods' results come from
 * bathys-proto's `caps::WIDENS` (`tables.widens`, `steam.shortcuts.read` and `system.power.advanced`);
 * the copy below is only for an older validator module without that table.
 */
const USED_BY: Readonly<Record<string, string[]>> = {
  "files.plugin": ["net.fetch", "steam.artwork.set"],
};
const WIDENS_FALLBACK: ReadonlyArray<{ permission: string; methods: string[] }> = [
  { permission: "steam.shortcuts.read", methods: ["steam.apps.list", "steam.apps.details"] },
  { permission: "system.power.advanced", methods: ["system.sensors.read"] },
];

/** A declared permission counts as used when one of these methods is called (never the other way round). */
export function impliedBy(tables: ProtoTables): Record<string, string[]> {
  const out: Record<string, string[]> = { ...USED_BY };
  for (const w of tables.widens ?? WIDENS_FALLBACK) out[w.permission] = [...(out[w.permission] ?? []), ...w.methods];
  return out;
}

export function permissionTable(declared: readonly string[], uses: readonly Use[], tables: ProtoTables, manifestEvents: readonly string[] = []): PermissionUse[] {
  const methodPerm = new Map(tables.methods.map((m) => [m.name, m.permission]));
  const eventPerm = new Map(tables.events.map((e) => [e.name, e.permission]));
  const rows = new Map<string, PermissionUse>();
  const row = (p: string) => {
    let r = rows.get(p);
    if (!r) {
      r = { permission: p, declared: declared.includes(p), used: false, evidence: [] };
      rows.set(p, r);
    }
    return r;
  };
  for (const p of declared) row(p);
  const usedMethods = new Set<string>();
  for (const u of uses) {
    let perm: string | null | undefined;
    if (u.method.startsWith("event:")) perm = eventPerm.get(u.method.slice(6));
    else {
      perm = methodPerm.get(u.method);
      usedMethods.add(u.method);
    }
    if (!perm) continue;
    const r = row(perm);
    r.used = true;
    r.evidence.push({ method: u.method, via: u.via, file: u.file, line: u.line, column: u.column });
  }
  // Events the manifest lists are used by definition (bathys-proto checks their permissions).
  for (const e of manifestEvents) {
    const perm = eventPerm.get(e);
    if (perm) {
      const r = row(perm);
      r.used = true;
      r.evidence.push({ method: `event:${e}`, via: `manifest events "${e}"`, file: "manifest.json", line: 0 });
    }
  }
  for (const [perm, methods] of Object.entries(impliedBy(tables))) {
    const r = rows.get(perm);
    if (r && !r.used && methods.some((m) => usedMethods.has(m))) r.used = true;
  }
  return [...rows.values()].sort((a, b) => a.permission.localeCompare(b.permission));
}

export function permissionDiagnostics(rows: readonly PermissionUse[], source: string): Diagnostic[] {
  const out: Diagnostic[] = [];
  for (const r of rows) {
    // An event listener without its permission is dropped by the SDK before events.subscribe (with
    // only a log line), so the listener never runs: say so instead of "fails with EPERM".
    const events = r.evidence.filter((e) => e.method.startsWith("event:") && e.file !== "manifest.json");
    if (r.used && !r.declared && events.length > 0) {
      const e = events[0]!;
      const more = events.length > 1 ? ` (and ${events.length - 1} more)` : "";
      out.push({
        severity: "warning",
        code: "events.permission-missing",
        file: e.file,
        ...(e.line > 0 ? { line: e.line } : {}),
        ...(e.column !== undefined && e.line > 0 ? { column: e.column } : {}),
        message: `${e.via}${more} listens for an event that needs permission "${r.permission}", which manifest.json does not request: the SDK leaves it out of events.subscribe, so the listener never runs (${source})`,
      });
      if (r.evidence.length === events.length) continue;
    }
    if (r.used && !r.declared) {
      const e = r.evidence.find((x) => !x.method.startsWith("event:")) ?? r.evidence[0]!;
      const more = r.evidence.length > 1 ? ` (and ${r.evidence.length - 1} more)` : "";
      out.push({
        severity: "warning",
        code: "permissions.missing",
        file: e.file,
        ...(e.line > 0 ? { line: e.line } : {}),
        ...(e.column !== undefined && e.line > 0 ? { column: e.column } : {}),
        message: `${e.via}${more} needs permission "${r.permission}", which manifest.json does not request; the call fails with EPERM (${source})`,
      });
    } else if (r.declared && !r.used) {
      out.push({
        severity: "warning",
        code: "permissions.unused",
        file: "manifest.json",
        message: `permission "${r.permission}" is requested but no call that needs it was found; users still see it in the consent prompt (${source})`,
      });
    }
  }
  return out;
}
