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
  /** manifest.json findings: JSON Pointer (RFC 6901) of the value the finding is about. */
  pointer?: string;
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
  | "secret-input"
  // v1.1 sources
  | "steam.launchOptions"
  | "steam.shortcuts"
  | "steam.gamefiles"
  | "steam.shim"
  | "fs.home"
  | "fs.system"
  | "env"
  | "system.software";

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
  /** Media sinks only: the URL's host is a member of a declared host group (@steam-media). */
  mediaGroup?: boolean;
  /** Media sinks only: the URL's host is a declared media host for its rule (hostd fetches it; otherwise it draws a placeholder). */
  mediaDeclared?: boolean;
  /** Remote-control sinks: the network data is read in the sink's own function (not only through shared state). */
  direct?: boolean;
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
  referenced: (Loc & { context: "fetch" | "code" | "doc" | "media" })[];
  notes: string[];
  /** v1.1: where the host is declared (`network` entry, `media` hostname, or a member of a declared media group). */
  source?: "network" | "media" | "media-group";
  /** v1.1: the setting toggle that gates the host (`network[].when`). */
  when?: string;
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
  /** v1.1: consent fields (§3.2, bathys-proto ConsentField wire names) that differ from the approved version. */
  changedConsentFields: string[];
  changelogMentions: Record<string, boolean>;
  /** Hardware write methods (system.*.set, launchOptions.set, profiles.clear) live code calls now and the approved version never called. */
  addedHardwareWrites?: string[];
  files: FileDiff[];
}

/** One `network` entry (§3.2): a hostname, optionally with the reason shown at consent and a gating toggle. */
export interface NetworkEntry {
  host: string;
  reason?: string;
  when?: string;
}

export interface InstructionSummary {
  id: string;
  title: string;
  admin: boolean;
  steps: { text: string; command?: string; url?: string; sha256?: string; runsCode: boolean; adminReason: string | null }[];
}

export interface ManifestSummary {
  id: string | null;
  name: string | null;
  version: string | null;
  api: string | null;
  license: string | null;
  permissions: string[];
  /** The `network` hosts (strings; object entries contribute their `host`). */
  network: string[];
  contributes: Record<string, string[]>;
  background: boolean;
  layers: string[];
  robustness: string | null;
  valid: boolean;
  schemaChecked: boolean;
  // v1.1 consent fields (§3.2). Absent fields are empty.
  networkEntries: NetworkEntry[];
  media: { images: string[]; video: string[]; hosts: string[] };
  events: string[];
  launchOptions: { vars: { name: string; values: string }[]; args: string[] } | null;
  homeRead: string[];
  envRead: string[];
  userUnits: string[];
  systemRead: string[];
  /** Each valid root action (§12) as `title: its type's description with the values filled in`. */
  actions: string[];
  instructions: InstructionSummary[];
  /** `network` hosts plus distinct non-group `media` hosts (bathys-proto `contacted_hosts`): what net.fetch may reach. */
  contactedHosts: string[];
  settings: { key: string; type: string; label: string; default: unknown }[];
  /** bathys-proto (wasm) also validated the manifest: true = ok, false = refused, null = not available. */
  protoChecked: boolean | null;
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
