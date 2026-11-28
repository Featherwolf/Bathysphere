// SPDX-License-Identifier: MIT
/** Diagnostics shared by every command: what went wrong, where, and how bad it is. */

export type Severity = "error" | "warning" | "info";

export interface Diagnostic {
  severity: Severity;
  /** Stable machine-readable id, e.g. `manifest.pattern`, `package.asset-type`, `permissions.unused`. */
  code: string;
  message: string;
  /** File the diagnostic is about, relative to the project (or package) root. */
  file?: string;
  /** JSON Pointer inside `file` (manifests). */
  pointer?: string;
  line?: number;
  column?: number;
}

/** An error that ends a command with a message (exit code 1), not a stack trace. */
export class CliError extends Error {
  constructor(
    message: string,
    readonly diagnostics: Diagnostic[] = [],
    readonly exitCode = 1,
  ) {
    super(message);
    this.name = "CliError";
  }
}

/** Wrong arguments (exit code 2). */
export class UsageError extends CliError {
  constructor(message: string) {
    super(message, [], 2);
    this.name = "UsageError";
  }
}

export function hasErrors(list: readonly Diagnostic[]): boolean {
  return list.some((d) => d.severity === "error");
}

/** `file:line:col` or `file#/pointer`. */
export function location(d: Diagnostic): string {
  if (!d.file) return d.pointer !== undefined ? `#${d.pointer}` : "";
  if (d.line !== undefined) return `${d.file}:${d.line}${d.column !== undefined ? `:${d.column}` : ""}`;
  if (d.pointer !== undefined) return `${d.file}#${d.pointer === "" ? "/" : d.pointer}`;
  return d.file;
}

/** One line per diagnostic, errors first, in the order found otherwise. */
export function formatDiagnostics(list: readonly Diagnostic[]): string {
  const rank: Record<Severity, number> = { error: 0, warning: 1, info: 2 };
  const sorted = list.map((d, i) => ({ d, i })).sort((a, b) => rank[a.d.severity] - rank[b.d.severity] || a.i - b.i);
  return sorted
    .map(({ d }) => {
      const where = location(d);
      return `${d.severity}${where ? ` ${where}` : ""}: ${d.message} [${d.code}]`;
    })
    .join("\n");
}

export function countLine(list: readonly Diagnostic[]): string {
  const n = (s: Severity) => list.filter((d) => d.severity === s).length;
  const e = n("error");
  const w = n("warning");
  return `${e} error${e === 1 ? "" : "s"}, ${w} warning${w === 1 ? "" : "s"}`;
}

/** Human-readable byte size (KiB/MiB as SPEC conventions define them). */
export function formatBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KiB`;
  return `${(n / 1024 / 1024).toFixed(2)} MiB`;
}
