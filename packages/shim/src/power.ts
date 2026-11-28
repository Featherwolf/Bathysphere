// SPDX-License-Identifier: GPL-2.0-or-later
// steam.suspend / steam.resume (SPEC §7.1, host-internal: health and re-injection).
//
// SPEC v1.1 §7.2 names System.RegisterForOnSuspendRequest and System.RegisterForOnResumeFromSuspend,
// which the L2 contract of the committed build does not have. The contract's equivalents are
// User.RegisterForPrepareForSystemSuspendProgress (Steam preparing the system for sleep) and
// User.RegisterForResumeSuspendedGamesProgress (Steam resuming its suspended games after wake).
// Each fires several progress callbacks per transition; one event is sent per transition.
import type { Adapter } from "./adapter";
import { register } from "./probe";

export class PowerWatch {
  private last: "none" | "suspend" | "resume" = "none";
  private readonly disposers: (() => void)[] = [];

  constructor(
    private readonly adapter: Adapter,
    private readonly emit: (name: "steam.suspend" | "steam.resume") => void,
  ) {}

  /** Register both callbacks; returns how many Steam accepted. */
  start(guard: <A extends unknown[]>(fn: (...a: A) => void) => (...a: A) => void): number {
    const s = register(this.adapter, "User.RegisterForPrepareForSystemSuspendProgress", guard(() => this.suspend()));
    const r = register(this.adapter, "User.RegisterForResumeSuspendedGamesProgress", guard(() => this.resume()));
    for (const d of [s, r]) if (d !== null) this.disposers.push(d);
    return this.disposers.length;
  }

  stop(): void {
    for (const d of this.disposers.splice(0)) d();
  }

  suspend(): void {
    if (this.last === "suspend") return;
    this.last = "suspend";
    this.emit("steam.suspend");
  }

  resume(): void {
    if (this.last === "resume") return;
    this.last = "resume";
    this.emit("steam.resume");
  }
}
