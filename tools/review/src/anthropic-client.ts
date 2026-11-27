// SPDX-License-Identifier: GPL-2.0-or-later
// LlmClient backed by the Claude API (@anthropic-ai/sdk). Streams the response (long inputs and
// up to 64k output tokens), uses structured outputs (output_config.format), adaptive thinking,
// prompt caching on the static system prompt and the bundle, and the server-side refusal
// fallback. The API key is read by the caller from ANTHROPIC_API_KEY and is never logged:
// error messages are scrubbed of it before they leave this module.

import Anthropic from "@anthropic-ai/sdk";
import { LlmError, type LlmClient, type LlmRequest, type LlmResponse } from "./llm.js";

export const FALLBACK_BETA = "server-side-fallback-2026-07-01";

export interface AnthropicClientOptions {
  apiKey: string;
  baseURL?: string;
  /** Per-request timeout in ms (default 20 min: reviews with high effort can take a while). */
  timeoutMs?: number;
  maxRetries?: number;
}

export class AnthropicLlmClient implements LlmClient {
  private readonly client: Anthropic;
  private readonly secret: string;

  constructor(opts: AnthropicClientOptions) {
    this.secret = opts.apiKey;
    this.client = new Anthropic({
      apiKey: opts.apiKey,
      ...(opts.baseURL ? { baseURL: opts.baseURL } : {}),
      timeout: opts.timeoutMs ?? 20 * 60 * 1000,
      maxRetries: opts.maxRetries ?? 3,
    });
  }

  private scrub(s: string): string {
    return this.secret ? s.split(this.secret).join("[redacted]") : s;
  }

  async complete(req: LlmRequest): Promise<LlmResponse> {
    try {
      const stream = this.client.beta.messages.stream({
        model: req.model,
        max_tokens: req.maxTokens,
        system: [{ type: "text", text: req.system, cache_control: { type: "ephemeral" } }],
        messages: [{
          role: "user",
          content: req.blocks.map((b) => ({ type: "text" as const, text: b.text, ...(b.cache ? { cache_control: { type: "ephemeral" as const } } : {}) })),
        }],
        thinking: { type: "adaptive" },
        output_config: { effort: req.effort, format: { type: "json_schema", schema: req.schema } },
        ...(req.fallback ? { betas: [FALLBACK_BETA], fallbacks: "default" as const } : {}),
      });
      const msg = await stream.finalMessage();
      let text = "";
      for (const block of msg.content) if (block.type === "text") text += block.text;
      const iterations = (msg.usage as { iterations?: { type: string }[] | null }).iterations ?? [];
      const fallbackUsed = iterations.some((it) => it.type === "fallback_message");
      const res: LlmResponse = {
        stopReason: msg.stop_reason ?? null,
        text,
        model: String(msg.model),
        fallbackUsed,
        usage: {
          inputTokens: msg.usage.input_tokens ?? 0,
          outputTokens: msg.usage.output_tokens ?? 0,
          cacheReadTokens: msg.usage.cache_read_input_tokens ?? 0,
          cacheWriteTokens: msg.usage.cache_creation_input_tokens ?? 0,
        },
      };
      if (msg.stop_reason === "refusal") {
        res.refusal = { category: msg.stop_details?.category ?? null, explanation: msg.stop_details?.explanation ?? null };
      }
      const rid = (msg as { _request_id?: string | null })._request_id;
      if (rid) res.requestId = rid;
      return res;
    } catch (e) {
      throw this.toLlmError(e);
    }
  }

  private toLlmError(e: unknown): LlmError {
    const msg = this.scrub(e instanceof Error ? e.message : String(e));
    if (e instanceof Anthropic.AuthenticationError) return new LlmError("auth", `authentication failed (check ANTHROPIC_API_KEY): ${msg}`, 401);
    if (e instanceof Anthropic.PermissionDeniedError) return new LlmError("permission", msg, 403);
    if (e instanceof Anthropic.NotFoundError) return new LlmError("not-found", `model or endpoint not found: ${msg}`, 404);
    if (e instanceof Anthropic.RateLimitError) return new LlmError("rate-limit", msg, 429);
    if (e instanceof Anthropic.BadRequestError) return new LlmError("bad-request", msg, 400);
    if (e instanceof Anthropic.APIConnectionTimeoutError) return new LlmError("timeout", msg);
    if (e instanceof Anthropic.APIConnectionError) return new LlmError("connection", msg);
    if (e instanceof Anthropic.InternalServerError) return new LlmError("server", msg, (e as { status?: number }).status);
    if (e instanceof Anthropic.APIError) return new LlmError("other", msg, (e as { status?: number }).status);
    return new LlmError("other", msg);
  }
}
