// SPDX-License-Identifier: GPL-2.0-or-later
// LlmClient implementations that need no network: a replay client that serves recorded
// responses (tests, offline re-runs of the report), and a recorder that wraps a real client and
// saves what it returned so a review can be replayed later.

import fs from "node:fs";
import type { LlmClient, LlmRequest, LlmResponse } from "./llm.js";
import { LlmError } from "./llm.js";

export interface Recording {
  schema: "bathys-review/recording@1";
  calls: { purpose: LlmRequest["purpose"]; response?: LlmResponse; error?: { kind: LlmError["kind"]; message: string } }[];
}

/** Serves responses in order, per purpose. A missing response is an error, never a silent default. */
export class ReplayLlmClient implements LlmClient {
  readonly requests: LlmRequest[] = [];
  private readonly queues = new Map<string, Recording["calls"]>();

  constructor(rec: Recording | Recording["calls"]) {
    const calls = Array.isArray(rec) ? rec : rec.calls;
    for (const c of calls) {
      if (!this.queues.has(c.purpose)) this.queues.set(c.purpose, []);
      this.queues.get(c.purpose)!.push(c);
    }
  }

  static fromFile(path: string): ReplayLlmClient {
    const rec = JSON.parse(fs.readFileSync(path, "utf8")) as Recording;
    if (rec.schema !== "bathys-review/recording@1" || !Array.isArray(rec.calls)) throw new Error(`${path} is not a bathys-review recording`);
    return new ReplayLlmClient(rec);
  }

  async complete(req: LlmRequest): Promise<LlmResponse> {
    this.requests.push(req);
    const next = this.queues.get(req.purpose)?.shift();
    if (!next) throw new LlmError("other", `no recorded response for a "${req.purpose}" call`);
    if (next.error) throw new LlmError(next.error.kind, next.error.message);
    return { ...next.response!, model: next.response!.model ?? req.model };
  }
}

/** Wraps a client and appends every response (or error) to a recording file. */
export class RecordingLlmClient implements LlmClient {
  private readonly rec: Recording = { schema: "bathys-review/recording@1", calls: [] };
  constructor(private readonly inner: LlmClient, private readonly path: string) {}

  async complete(req: LlmRequest): Promise<LlmResponse> {
    try {
      const res = await this.inner.complete(req);
      this.rec.calls.push({ purpose: req.purpose, response: res });
      return res;
    } catch (e) {
      const err = e instanceof LlmError ? e : new LlmError("other", (e as Error).message);
      this.rec.calls.push({ purpose: req.purpose, error: { kind: err.kind, message: err.message } });
      throw err;
    } finally {
      fs.writeFileSync(this.path, JSON.stringify(this.rec, null, 1) + "\n");
    }
  }
}
