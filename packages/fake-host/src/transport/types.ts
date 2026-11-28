// SPDX-License-Identifier: MIT
/** What the fake host needs from a sandbox: send lines, receive lines, learn how it ended. */

export type Mode = "native" | "vm";

export interface SandboxExit {
  /** Process (or worker) exit code; `null` when it was killed by a signal or terminated. */
  code: number | null;
  signal: string | null;
  /**
   * `shutdown` (clean), `protocol`, `load`, `oom` and `internal` (the runtime's crash kinds),
   * `trap` (the vm watchdog: no progress for too long), `killed` (the host stopped it) or `exit`
   * (anything else).
   */
  kind: "shutdown" | "protocol" | "load" | "oom" | "internal" | "trap" | "killed" | "exit";
  message: string;
  /** Everything the sandbox wrote to stderr (native mode), one entry per line. */
  stderr: string[];
}

export interface Transport {
  readonly mode: Mode;
  /** Host → runtime: one line (no `\n`). */
  send(line: string): void;
  /** Runtime → host lines; `bytes` is the line's UTF-8 size. A framing problem arrives as `error`. */
  onLine(cb: (line: string, bytes: number) => void): void;
  /** A line that could not even be framed (over 1 MiB, invalid UTF-8): a protocol violation. */
  onFramingError(cb: (message: string) => void): void;
  onExit(cb: (exit: SandboxExit) => void): void;
  /**
   * Resolves when the sandbox has handled every line sent so far and run its jobs (vm: exact; native: when it
   * has been quiet for `quietMs` and, where /proc tells, is blocked reading stdin).
   */
  whenIdle(quietMs?: number): Promise<void>;
  /** The sandbox's process id (undefined once it could not be spawned). */
  readonly pid: number | undefined;
  /** Stop it now. */
  kill(reason?: string): void;
  readonly stderr: string[];
  readonly running: boolean;
}
