// SPDX-License-Identifier: GPL-2.0-or-later
// Shared types for the Bathysphere review pipeline.

export type Severity = "critical" | "high" | "medium" | "low" | "info";

export const SEVERITIES: readonly Severity[] = ["critical", "high", "medium", "low", "info"];

export const SEV_RANK: Readonly<Record<Severity, number>> = { critical: 4, high: 3, medium: 2, low: 1, info: 0 };

export function sevAtLeast(s: Severity, min: Severity): boolean {
  return SEV_RANK[s] >= SEV_RANK[min];
}

export function maxSeverity(list: readonly { severity: Severity }[]): Severity | "none" {
  let best: Severity | "none" = "none";
  for (const f of list) if (best === "none" || SEV_RANK[f.severity] > SEV_RANK[best]) best = f.severity;
  return best;
}

export function isSeverity(v: unknown): v is Severity {
  return typeof v === "string" && (SEVERITIES as readonly string[]).includes(v);
}

/** A location inside the package. `line` is 1-based; 0 means "the whole file". */
export interface Loc {
  file: string;
  line: number;
  column?: number;
}

/** One deterministic finding. */
export interface Finding {
  id: string;
  rule: string;
  severity: Severity;
  category: string;
  file: string;
  line: number;
  column?: number;
  message: string;
  /** Source line or value the finding is about (already trimmed and length-limited). */
  evidence: string;
  /** Extra machine-derived detail, e.g. what an obfuscated expression evaluates to. */
  detail?: string;
  /** Updates only: the line is unchanged since the previously approved version. */
  unchanged?: boolean;
  related?: (Loc & { note: string })[];
}

/** Findings before ids are assigned. */
export type RawFinding = Omit<Finding, "id">;

export type InputKind = "dir" | "bpk";

export interface PackageEntry {
  path: string;
  type: "file" | "dir" | "symlink" | "hardlink" | "other";
  size: number;
  linkTarget?: string;
}

export interface LoadedPackage {
  source: { path: string; kind: InputKind; sha256?: string; compressedBytes?: number };
  /** Regular files by normalized package path. */
  files: Map<string, Buffer>;
  entries: PackageEntry[];
  /** Problems found while reading/extracting (§3.1 rules). */
  problems: RawFinding[];
  /** Directory inputs only: paths skipped on purpose (node_modules, .git). */
  skipped: string[];
}

export type SourceKind =
  | "secrets"
  | "steam.user"
  | "steam.apps.list"
  | "steam.apps"
  | "storage"
  | "system.info"
  | "system"
  | "fs"
  | "net"
  | "settings"
  | "user-input"
  | "secret-input";

export interface DataFlow {
  sources: SourceKind[];
  sink: string;
  file: string;
  line: number;
  sourceLocs: (Loc & { kind: SourceKind })[];
  userInitiated: boolean;
  /**
   * Implicit flow: the data does not enter the request, it decides whether (branch) or how often (loop)
   * the request is sent, which leaks it just as well, one bit or one item at a time.
   */
  implicit?: "branch" | "loop";
}

export interface PermissionRow {
  permission: string;
  declared: boolean;
  used: boolean;
  /** Evidence is only in code that is never reached (uncalled functions, unreferenced objects). */
  onlyInDeadCode: boolean;
  evidence: (Loc & { method: string; kind: string; dead: boolean })[];
  methods: readonly string[];
  layer: string;
}

export interface HostRow {
  host: string;
  declared: boolean;
  referenced: (Loc & { context: "fetch" | "code" | "doc" })[];
  notes: string[];
}

export interface FileDiff {
  file: string;
  status: "added" | "removed" | "modified" | "unchanged";
  added: number;
  removed: number;
  /** 1-based line numbers in the new file that were added or changed. */
  changedLines?: number[];
  binary?: boolean;
}

export interface DiffSummary {
  previousVersion: string | null;
  addedPermissions: string[];
  removedPermissions: string[];
  addedHosts: string[];
  removedHosts: string[];
  addedContributions: string[];
  removedContributions: string[];
  robustnessChange: string | null;
  backgroundChange: string | null;
  changelogMentions: Record<string, boolean>;
  files: FileDiff[];
}

export interface ManifestSummary {
  id: string | null;
  name: string | null;
  version: string | null;
  api: string | null;
  license: string | null;
  permissions: string[];
  network: string[];
  contributes: Record<string, string[]>;
  background: boolean;
  layers: string[];
  robustness: string | null;
  valid: boolean;
  schemaChecked: boolean;
}

export interface CheckReport {
  schema: "bathys-review/check@1";
  tool: { name: string; version: string };
  generatedAt: string;
  /** contentSha256: digest of the package's files (path + content), the same for a directory and its .bpk. */
  input: { path: string; kind: InputKind; sha256?: string; contentSha256: string };
  previous?: { path: string; kind: InputKind; sha256?: string; version: string | null };
  manifest: ManifestSummary;
  permissions: PermissionRow[];
  network: HostRow[];
  computedFetches: (Loc & { expression: string })[];
  dataFlows: DataFlow[];
  diff: DiffSummary | null;
  stats: { files: number; bytes: number; codeLines: number; parsedJs: boolean; skipped: string[] };
  findings: Finding[];
  maxSeverity: Severity | "none";
  route: "deep-review" | "standard-review" | "fast-lane";
  routeReasons: string[];
}
