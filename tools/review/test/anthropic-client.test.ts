// SPDX-License-Identifier: GPL-2.0-or-later
// The Claude API adapter against a local mock of the Messages API (loopback only, no external
// network): request shape (streaming, structured output, adaptive thinking, effort, caching,
// server-side fallback), response parsing, refusal details, error mapping and key redaction.

import assert from "node:assert/strict";
import http from "node:http";
import type { AddressInfo } from "node:net";
import { after, before, describe, it } from "node:test";
import { AnthropicLlmClient, FALLBACK_BETA } from "../src/anthropic-client.js";
import { LlmError, REVIEW_SCHEMA, type LlmRequest } from "../src/llm.js";

interface Seen { url: string; headers: http.IncomingHttpHeaders; body: Record<string, unknown> }
type Reply = { status?: number; events?: [string, unknown][]; json?: unknown };

let server: http.Server;
let base = "";
const seen: Seen[] = [];
let next: Reply[] = [];

function sse(text: string, stop: string, extra: Record<string, unknown> = {}, model = "claude-opus-5-5"): [string, unknown][] {
  return [
    ["message_start", { type: "message_start", message: { id: "msg_1", type: "message", role: "assistant", model, content: [], stop_reason: null, stop_sequence: null, usage: { input_tokens: 1200, output_tokens: 1, cache_read_input_tokens: 800, cache_creation_input_tokens: 0 } } }],
    ["content_block_start", { type: "content_block_start", index: 0, content_block: { type: "thinking", thinking: "", signature: "" } }],
    ["content_block_delta", { type: "content_block_delta", index: 0, delta: { type: "signature_delta", signature: "sig" } }],
    ["content_block_stop", { type: "content_block_stop", index: 0 }],
    ...(text ? ([
      ["content_block_start", { type: "content_block_start", index: 1, content_block: { type: "text", text: "" } }],
      ["content_block_delta", { type: "content_block_delta", index: 1, delta: { type: "text_delta", text: text.slice(0, 5) } }],
      ["content_block_delta", { type: "content_block_delta", index: 1, delta: { type: "text_delta", text: text.slice(5) } }],
      ["content_block_stop", { type: "content_block_stop", index: 1 }],
    ] as [string, unknown][]) : []),
    ["message_delta", { type: "message_delta", delta: { stop_reason: stop, stop_sequence: null, ...extra }, usage: { output_tokens: 321, ...(extra.iterations ? { iterations: extra.iterations } : {}) } }],
    ["message_stop", { type: "message_stop" }],
  ];
}

before(async () => {
  server = http.createServer((req, res) => {
    let raw = "";
    req.on("data", (c) => (raw += c));
    req.on("end", () => {
      seen.push({ url: req.url ?? "", headers: req.headers, body: raw ? (JSON.parse(raw) as Record<string, unknown>) : {} });
      const r = next.shift() ?? { status: 500, json: { type: "error", error: { type: "api_error", message: "no scripted reply" } } };
      if (r.events) {
        res.writeHead(200, { "content-type": "text/event-stream", "request-id": "req_test_1" });
        for (const [ev, data] of r.events) res.write(`event: ${ev}\ndata: ${JSON.stringify(data)}\n\n`);
        res.end();
      } else {
        res.writeHead(r.status ?? 200, { "content-type": "application/json" });
        res.end(JSON.stringify(r.json));
      }
    });
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
});
after(() => server.close());

const KEY = "sk-ant-test-0123456789abcdefghijklmnopqrstuvwxyz";
const req = (over: Partial<LlmRequest> = {}): LlmRequest => ({
  purpose: "review", model: "claude-opus-5-5", system: "SYSTEM", blocks: [{ text: "BUNDLE", cache: true }, { text: "TASK" }],
  schema: REVIEW_SCHEMA as unknown as Record<string, unknown>, maxTokens: 64000, effort: "high", fallback: true, ...over,
});

describe("AnthropicLlmClient", () => {
  it("streams a structured-output request with adaptive thinking, caching and the fallback opt-in", async () => {
    next = [{ events: sse('{"ok":true}', "end_turn") }];
    seen.length = 0;
    const client = new AnthropicLlmClient({ apiKey: KEY, baseURL: base, maxRetries: 0 });
    const res = await client.complete(req());
    assert.equal(res.stopReason, "end_turn");
    assert.equal(res.text, '{"ok":true}');
    assert.equal(res.model, "claude-opus-5-5");
    assert.equal(res.fallbackUsed, false);
    assert.deepEqual(res.usage, { inputTokens: 1200, outputTokens: 321, cacheReadTokens: 800, cacheWriteTokens: 0 });
    const s = seen[0]!;
    assert.match(s.url, /^\/v1\/messages/);
    // SDK 1.x sends the key as a bearer token; older releases used x-api-key.
    assert.ok(s.headers["x-api-key"] === KEY || s.headers.authorization === `Bearer ${KEY}`);
    assert.ok(String(s.headers["anthropic-beta"]).includes(FALLBACK_BETA));
    const b = s.body;
    assert.equal(b.model, "claude-opus-5-5");
    assert.equal(b.max_tokens, 64000);
    assert.equal(b.stream, true);
    assert.deepEqual(b.thinking, { type: "adaptive" });
    assert.deepEqual(b.output_config, { effort: "high", format: { type: "json_schema", schema: REVIEW_SCHEMA } });
    assert.equal(b.fallbacks, "default");
    assert.deepEqual(b.system, [{ type: "text", text: "SYSTEM", cache_control: { type: "ephemeral" } }]);
    assert.deepEqual(b.messages, [{ role: "user", content: [{ type: "text", text: "BUNDLE", cache_control: { type: "ephemeral" } }, { type: "text", text: "TASK" }] }]);
    assert.equal("temperature" in b, false);
  });

  it("omits the fallback beta and parameter when disabled", async () => {
    next = [{ events: sse("{}", "end_turn") }];
    seen.length = 0;
    await new AnthropicLlmClient({ apiKey: KEY, baseURL: base, maxRetries: 0 }).complete(req({ fallback: false }));
    assert.equal("fallbacks" in seen[0]!.body, false);
    assert.ok(!String(seen[0]!.headers["anthropic-beta"] ?? "").includes(FALLBACK_BETA));
  });

  it("reports refusals with their category and a fallback that served the turn", async () => {
    next = [{ events: sse("", "refusal", { stop_details: { type: "refusal", category: "cyber", explanation: "declined" } }) }];
    const client = new AnthropicLlmClient({ apiKey: KEY, baseURL: base, maxRetries: 0 });
    const r = await client.complete(req());
    assert.equal(r.stopReason, "refusal");
    assert.deepEqual(r.refusal, { category: "cyber", explanation: "declined" });
    next = [{ events: sse("{}", "end_turn", { iterations: [{ type: "message", input_tokens: 1, output_tokens: 0 }, { type: "fallback_message", input_tokens: 1, output_tokens: 9 }] }, "claude-opus-4-8") }];
    const f = await client.complete(req());
    assert.equal(f.fallbackUsed, true);
    assert.equal(f.model, "claude-opus-4-8");
  });

  it("maps API errors to typed LlmErrors without leaking the key", async () => {
    const client = new AnthropicLlmClient({ apiKey: KEY, baseURL: base, maxRetries: 0 });
    const cases: [number, string, LlmError["kind"]][] = [[401, "authentication_error", "auth"], [404, "not_found_error", "not-found"], [429, "rate_limit_error", "rate-limit"], [400, "invalid_request_error", "bad-request"], [529, "overloaded_error", "server"]];
    for (const [status, type, kind] of cases) {
      next = [{ status, json: { type: "error", error: { type, message: `bad key ${KEY}` } } }];
      await assert.rejects(client.complete(req()), (e: unknown) => {
        assert.ok(e instanceof LlmError);
        assert.equal(e.kind, kind);
        assert.ok(!e.message.includes(KEY), "key must be redacted");
        return true;
      });
    }
  });

  it("maps connection failures", async () => {
    const client = new AnthropicLlmClient({ apiKey: KEY, baseURL: "http://127.0.0.1:1", maxRetries: 0, timeoutMs: 2000 });
    await assert.rejects(client.complete(req()), (e: unknown) => e instanceof LlmError && (e.kind === "connection" || e.kind === "timeout"));
  });
});
