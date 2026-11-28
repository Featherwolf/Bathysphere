// SPDX-License-Identifier: MIT
/**
 * Sandboxes as processes speaking §5.2 on stdio:
 *
 * * native mode: the real `bathys-runtime` binary (the native build of the runtime that ships as
 *   runtime.wasm), spawned with `--plugin-dir <dir>`, an empty environment and only stdio;
 * * vm mode: `node --experimental-vm-modules ../vm/runtime.js --plugin-dir <dir>` with
 *   `--max-old-space-size`, plus an IPC channel on which it reports when it is idle (exact
 *   `settle()`, and the heartbeat of a watchdog that stands in for the sandbox's runaway limit).
 *
 * The fake host frames stdout itself: a line over 1 MiB or with invalid UTF-8 is a protocol
 * violation, as in hostd.
 */
import { spawn, type ChildProcess } from "node:child_process";
import { existsSync, readFileSync, statSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { MAX_LINE_BYTES } from "../protocol.js";
import type { SandboxExit, Transport } from "./types.js";

const BIN = "bathys-runtime";

/** The `read` system call number, where /proc/<pid>/syscall can be read (Linux x86-64 and arm64). */
const READ_SYSCALL: string | undefined = process.platform !== "linux" ? undefined : process.arch === "x64" ? "0" : process.arch === "arm64" ? "63" : undefined;

/**
 * What the process is doing, from /proc: `stdin` when it sleeps in `read(0, …)` (the runtime is
 * single-threaded and reads its next line only after it has run every job and flushed its output,
 * and a reader that data has arrived for is runnable, not asleep), `busy` when it is runnable,
 * stopped or in uninterruptible sleep (a machine that has not scheduled it yet, SIGSTOP), and
 * `elsewhere` when it sleeps in another call. `undefined` where /proc cannot tell.
 */
export function sandboxActivity(pid: number | undefined): "stdin" | "busy" | "elsewhere" | undefined {
  if (READ_SYSCALL === undefined || pid === undefined) return undefined;
  try {
    const stat = readFileSync(`/proc/${pid}/stat`, "utf8");
    const state = stat.charAt(stat.lastIndexOf(")") + 2);
    if (state !== "S") return state === "Z" || state === "X" ? undefined : "busy";
    const [nr, fd] = readFileSync(`/proc/${pid}/syscall`, "utf8").split(" ");
    return nr === READ_SYSCALL && fd === "0x0" ? "stdin" : "elsewhere";
  } catch {
    return undefined;
  }
}
const PROFILES = ["release", "debug", "x86_64-unknown-linux-musl/release", "x86_64-unknown-linux-musl/debug"];

/**
 * Finds the native runtime: `BATHYS_RUNTIME_BIN`, else the newest `target/<profile>/bathys-runtime`
 * in the working directory or one of its parents, or above this package. `undefined` if none.
 */
export function locateRuntime(env: NodeJS.ProcessEnv = process.env): string | undefined {
  const explicit = env.BATHYS_RUNTIME_BIN;
  if (explicit) return existsSync(explicit) ? resolve(explicit) : undefined;
  const starts = [process.cwd(), dirname(fileURLToPath(import.meta.url))];
  const found: Array<{ path: string; mtime: number }> = [];
  const seen = new Set<string>();
  for (const start of starts) {
    let dir = resolve(start);
    for (;;) {
      if (!seen.has(dir)) {
        seen.add(dir);
        for (const p of PROFILES) {
          const candidate = join(dir, "target", p, BIN);
          try {
            const st = statSync(candidate);
            if (st.isFile()) found.push({ path: candidate, mtime: st.mtimeMs });
          } catch {
            // not here
          }
        }
      }
      const up = dirname(dir);
      if (up === dir) break;
      dir = up;
    }
  }
  found.sort((a, b) => b.mtime - a.mtime);
  return found[0]?.path;
}

export interface ProcessOptions {
  mode: "native" | "vm";
  command: string;
  args: string[];
  /** The child reports idleness over IPC (vm mode). */
  ipc: boolean;
  /** Kill a child that has not reported idle this long after a line was sent (0 = never). */
  watchdogMs: number;
}

export class ProcessTransport implements Transport {
  readonly mode: "native" | "vm";
  readonly stderr: string[] = [];
  private child: ChildProcess;
  private lineCb: (line: string, bytes: number) => void = () => {};
  private framingCb: (message: string) => void = () => {};
  private exitCb: (exit: SandboxExit) => void = () => {};
  private chunks: Buffer[] = [];
  private pending = 0;
  private skipping = false;
  private stderrRest = "";
  private lastActivity = Date.now();
  private killedReason: string | undefined;
  private sawShutdown = false;
  private exited = false;
  private readonly decoder = new TextDecoder("utf-8", { fatal: true });
  private sent = 0;
  private received = 0;
  private acked = { idle: 0, out: 0 };
  private idleWaiters: Array<() => void> = [];
  private readonly ipc: boolean;
  private watchdog: NodeJS.Timeout | undefined;
  private trapped: string | undefined;
  private busySince: number | undefined;
  /** native: /proc showed the process waiting on stdin at least once, so it is the runtime itself. */
  private procIdleWorks = false;

  constructor(opts: ProcessOptions) {
    this.mode = opts.mode;
    this.ipc = opts.ipc;
    this.child = spawn(opts.command, opts.args, { stdio: opts.ipc ? ["pipe", "pipe", "pipe", "ipc"] : ["pipe", "pipe", "pipe"], env: {} });
    this.child.stdout!.on("data", (b: Buffer) => this.onStdout(b));
    if (opts.ipc) {
      this.child.on("message", (m: { idle?: number; out?: number }) => {
        if (typeof m.idle === "number" && typeof m.out === "number") {
          this.acked = { idle: Math.max(this.acked.idle, m.idle), out: Math.max(this.acked.out, m.out) };
          if (this.acked.idle >= this.sent) this.busySince = undefined;
          this.wakeIdle();
        }
      });
      this.child.on("error", () => {
        // IPC errors after exit
      });
    }
    if (opts.watchdogMs > 0 && opts.ipc) {
      this.watchdog = setInterval(() => {
        if (this.exited || this.busySince === undefined) return;
        if (Date.now() - this.busySince > opts.watchdogMs) {
          this.trapped = `the plugin ran for more than ${opts.watchdogMs} ms without waiting for the host (runaway loop)`;
          this.stderr.push(`BATHYS-TRAP ${this.trapped}`);
          this.child.kill("SIGKILL");
        }
      }, Math.min(250, Math.max(20, Math.floor(opts.watchdogMs / 4))));
      this.watchdog.unref();
    }
    this.child.stderr!.setEncoding("utf8");
    this.child.stderr!.on("data", (s: string) => {
      const text = this.stderrRest + s;
      const lines = text.split("\n");
      this.stderrRest = lines.pop() ?? "";
      this.stderr.push(...lines);
    });
    this.child.stdin!.on("error", () => {
      // EPIPE after the runtime exited: the exit handler reports it.
    });
    this.child.on("error", (e) => {
      this.stderr.push(`spawn failed: ${e.message}`);
      this.finish(null, null);
    });
    this.child.on("close", (code, signal) => this.finish(code, signal));
  }

  get running(): boolean {
    return !this.exited;
  }

  get pid(): number | undefined {
    return this.child.pid;
  }

  private onStdout(b: Buffer): void {
    this.lastActivity = Date.now();
    let start = 0;
    for (;;) {
      const nl = b.indexOf(0x0a, start);
      if (nl < 0) {
        const rest = b.subarray(start);
        if (!this.skipping) {
          if (this.pending + rest.length > MAX_LINE_BYTES) {
            this.chunks = [];
            this.pending = 0;
            this.skipping = true;
          } else if (rest.length > 0) {
            this.chunks.push(Buffer.from(rest));
            this.pending += rest.length;
          }
        }
        return;
      }
      const part = b.subarray(start, nl);
      start = nl + 1;
      if (this.skipping) {
        this.skipping = false;
        this.framingCb(`line exceeds the ${MAX_LINE_BYTES}-byte limit`);
        continue;
      }
      if (this.pending + part.length > MAX_LINE_BYTES) {
        this.chunks = [];
        this.pending = 0;
        this.framingCb(`line exceeds the ${MAX_LINE_BYTES}-byte limit`);
        continue;
      }
      const whole = this.chunks.length ? Buffer.concat([...this.chunks, part]) : part;
      this.chunks = [];
      this.pending = 0;
      let text: string;
      try {
        text = this.decoder.decode(whole);
      } catch {
        this.framingCb("line is not valid UTF-8");
        continue;
      }
      this.received++;
      if (text.trim() === "") continue;
      this.lineCb(text, whole.length);
      this.wakeIdle();
    }
  }

  private wakeIdle(): void {
    if (!this.ipc) return;
    if (this.exited || (this.acked.idle >= this.sent && this.received >= this.acked.out)) {
      const w = this.idleWaiters.splice(0);
      for (const f of w) f();
    }
  }

  private finish(code: number | null, signal: NodeJS.Signals | null): void {
    if (this.exited) return;
    this.exited = true;
    if (this.watchdog) clearInterval(this.watchdog);
    if (this.stderrRest) this.stderr.push(this.stderrRest);
    const crashLine = this.stderr.find((l) => l.startsWith("BATHYS-CRASH "));
    let kind: SandboxExit["kind"] = "exit";
    let message = "";
    const oom = this.stderr.some((l) => /JavaScript heap out of memory|Reached heap limit/.test(l));
    if (this.trapped !== undefined) {
      kind = "trap";
      message = this.trapped;
    } else if (oom) {
      kind = "oom";
      message = "out of memory: the plugin's heap reached its limit";
    } else if (crashLine) {
      const rest = crashLine.slice("BATHYS-CRASH ".length);
      const sp = rest.indexOf(" ");
      const k = sp < 0 ? rest : rest.slice(0, sp);
      message = sp < 0 ? "" : rest.slice(sp + 1);
      kind = (["protocol", "load", "oom", "internal"] as const).find((x) => x === k) ?? "exit";
    } else if (this.killedReason !== undefined) {
      kind = "killed";
      message = this.killedReason;
    } else if (code === 0 && this.sawShutdown) {
      kind = "shutdown";
    } else {
      message = `runtime exited with ${code !== null ? `code ${code}` : `signal ${signal}`}`;
    }
    this.exitCb({ code, signal, kind, message, stderr: this.stderr });
    const w = this.idleWaiters.splice(0);
    for (const f of w) f();
  }

  send(line: string): void {
    if (this.exited) return;
    this.lastActivity = Date.now();
    this.sent++;
    if (this.busySince === undefined) this.busySince = Date.now();
    if (line.startsWith('{"t":"shutdown"')) this.sawShutdown = true;
    this.child.stdin!.write(`${line}\n`);
  }

  onLine(cb: (line: string, bytes: number) => void): void {
    this.lineCb = cb;
  }

  onFramingError(cb: (message: string) => void): void {
    this.framingCb = cb;
  }

  onExit(cb: (exit: SandboxExit) => void): void {
    this.exitCb = cb;
  }

  async whenIdle(quietMs = 25): Promise<void> {
    if (this.ipc) {
      if (this.exited || (this.acked.idle >= this.sent && this.received >= this.acked.out)) return;
      return new Promise((r) => this.idleWaiters.push(r));
    }
    // Native: no output for `quietMs`, and (where /proc can tell) the runtime is blocked reading
    // stdin, so a runtime that a busy machine has not scheduled yet is not taken for idle. A
    // runtime that never blocks (a runaway loop: the native binary has no watchdog of its own)
    // counts as idle after a second of silence, as before.
    for (;;) {
      if (this.exited) return;
      const idleFor = Date.now() - this.lastActivity;
      if (idleFor < quietMs) {
        await new Promise((r) => setTimeout(r, quietMs - idleFor + 1));
        continue;
      }
      const doing = sandboxActivity(this.child.pid);
      if (doing === "stdin") this.procIdleWorks = true;
      if (doing === undefined || doing === "stdin" || idleFor >= Math.max(quietMs, 1000)) return;
      // Asleep in another call before it was ever seen waiting on stdin: perhaps a wrapper around
      // the runtime, which /proc cannot see into; trust the quiet period.
      if (doing === "elsewhere" && !this.procIdleWorks) return;
      await new Promise((r) => setTimeout(r, 2));
    }
  }

  kill(reason = "stopped by the host"): void {
    if (this.exited) return;
    this.killedReason = reason;
    this.child.kill("SIGKILL");
  }
}

/** Native mode: the `bathys-runtime` binary. */
export function nativeTransport(bin: string, pluginDir: string): ProcessTransport {
  return new ProcessTransport({ mode: "native", command: bin, args: ["--plugin-dir", pluginDir], ipc: false, watchdogMs: 0 });
}

/** vm mode: the JavaScript runtime (`../vm/runtime.js`) in its own Node process. */
export function vmTransport(pluginDir: string, opts: { memoryLimitMb: number; watchdogMs: number }): ProcessTransport {
  const runtime = fileURLToPath(new URL("../vm/runtime.js", import.meta.url));
  const args = [
    "--experimental-vm-modules",
    "--no-warnings",
    `--max-old-space-size=${Math.max(16, opts.memoryLimitMb)}`,
    "--max-semi-space-size=4",
    "--stack-size=900",
    runtime,
    "--plugin-dir",
    pluginDir,
  ];
  return new ProcessTransport({ mode: "vm", command: process.execPath, args, ipc: true, watchdogMs: opts.watchdogMs });
}
