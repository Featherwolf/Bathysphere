// SPDX-License-Identifier: MIT
/**
 * The host's scratch directories (`/tmp/bathys-fake-*`: the plugin's files, package copies). A
 * host removes its own in `stop()`; these guards cover the rest: one left behind by a test that
 * never called `stop()` is removed when the process exits (or is ended by SIGINT, SIGTERM or
 * SIGHUP), and one left by a process that was killed outright is swept at the next start, found by
 * the owner's pid recorded inside it (or, for directories from before that record, by age).
 */
import { existsSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const PREFIX = "bathys-fake-";
const OWNER = ".owner";
/** A directory without an owner record is swept when it is older than this. */
const UNOWNED_MAX_AGE_MS = 6 * 3600_000;

const live = new Set<string>();
let guarded = false;
let swept = false;

/** The directory scratch directories go in. */
export function scratchBase(): string {
  return existsSync("/tmp") ? "/tmp" : tmpdir();
}

function removeLive(): void {
  for (const d of live) rmSync(d, { recursive: true, force: true });
  live.clear();
}

function guard(): void {
  if (guarded) return;
  guarded = true;
  process.on("exit", removeLive);
  for (const sig of ["SIGINT", "SIGTERM", "SIGHUP"] as const) {
    // Only when nobody else handles the signal: then its default (ending the process) is kept by
    // sending it again once the directories are gone.
    if (process.listenerCount(sig) > 0) continue;
    process.once(sig, () => {
      removeLive();
      process.kill(process.pid, sig);
    });
  }
}

function alive(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch (e) {
    return (e as NodeJS.ErrnoException).code === "EPERM";
  }
}

/** Removes scratch directories whose owner process is gone (once per process). */
export function sweepStale(base = scratchBase(), now = Date.now()): string[] {
  const removed: string[] = [];
  let names: string[] = [];
  try {
    names = readdirSync(base).filter((n) => n.startsWith(PREFIX));
  } catch {
    return removed;
  }
  for (const n of names) {
    const d = join(base, n);
    if (live.has(d)) continue;
    try {
      const owner = join(d, OWNER);
      const stale = existsSync(owner) ? !alive(Number(readFileSync(owner, "utf8").trim()) || -1) : now - statSync(d).mtimeMs > UNOWNED_MAX_AGE_MS;
      if (stale) {
        rmSync(d, { recursive: true, force: true });
        removed.push(d);
      }
    } catch {
      /* another process's directory we may not read, or one removed meanwhile */
    }
  }
  return removed;
}

/** A new scratch directory for one host, removed at exit unless released first. */
export function makeScratch(): string {
  if (!swept) {
    swept = true;
    sweepStale();
  }
  const d = mkdtempSync(join(scratchBase(), PREFIX));
  writeFileSync(join(d, OWNER), `${process.pid}\n`);
  live.add(d);
  guard();
  return d;
}

/** Removes a scratch directory now. */
export function releaseScratch(d: string): void {
  rmSync(d, { recursive: true, force: true });
  live.delete(d);
}
