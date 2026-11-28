// SPDX-License-Identifier: MIT
import assert from "node:assert/strict";
import { beforeEach, describe, test } from "node:test";
import { FetchHeaders, FetchResponse, host, HostError, isHostError } from "@bathysphere/sdk";
import { FakeBathys, hostError } from "./helpers/fake-bathys.js";

let fake: FakeBathys;

beforeEach(() => {
  fake = new FakeBathys().install();
});

const b64 = (s: string | Uint8Array): string => Buffer.from(s as any).toString("base64");

describe("host.net.fetch request", () => {
  test("GET with defaults", async () => {
    fake.respond("net.fetch", { status: 200, headers: {}, body: "", bodyEncoding: "utf8" });
    await host.net.fetch("https://api.example.com/v1/items?q=1");
    assert.deepEqual(fake.callsTo("net.fetch")[0]!.params, { url: "https://api.example.com/v1/items?q=1", method: "GET" });
  });

  test("string bodies are utf8 with a default content-type; headers are normalized", async () => {
    fake.respond("net.fetch", { status: 201, headers: {}, body: "", bodyEncoding: "utf8" });
    await host.net.fetch("https://api.example.com/notes", {
      method: "post",
      headers: { Accept: "application/json", "X-Multi": ["a", "b"], "X-Num": 5 },
      body: JSON.stringify({ note: "café" }),
      timeoutMs: 5000,
    });
    assert.deepEqual(fake.callsTo("net.fetch")[0]!.params, {
      url: "https://api.example.com/notes",
      method: "POST",
      headers: { accept: "application/json", "x-multi": "a, b", "x-num": "5", "content-type": "text/plain;charset=UTF-8" },
      body: '{"note":"café"}',
      bodyEncoding: "utf8",
      timeoutMs: 5000,
    });
  });

  test("an explicit content-type is kept; binary bodies are base64", async () => {
    fake.respond("net.fetch", { status: 200 });
    const bytes = new Uint8Array([0, 255, 10, 13, 128]);
    await host.net.fetch("https://api.example.com/up", {
      method: "PUT",
      headers: [["Content-Type", "application/octet-stream"]],
      body: bytes,
    });
    await host.net.fetch("https://api.example.com/up", { method: "PUT", body: bytes.buffer });
    await host.net.fetch("https://api.example.com/up", { method: "PUT", body: new DataView(bytes.buffer, 1, 2) });
    await host.net.fetch("https://api.example.com/up", { method: "POST", body: '{"a":1}', headers: new Map([["content-type", "application/json"]]) as any });
    const calls = fake.callsTo("net.fetch").map((c) => c.params);
    assert.deepEqual(calls[0], { url: "https://api.example.com/up", method: "PUT", headers: { "content-type": "application/octet-stream" }, body: b64(bytes), bodyEncoding: "base64" });
    assert.equal(calls[1]!.body, b64(bytes));
    assert.equal(calls[1]!.headers, undefined);
    assert.equal(calls[2]!.body, b64(bytes.subarray(1, 3)));
    assert.deepEqual(calls[3]!.headers, { "content-type": "application/json" });
  });

  test("invalid requests reject with EINVAL before any call", async () => {
    const bad: Array<[any, any]> = [
      ["https://a.example.com", { method: "GET", body: "x" }],
      ["https://a.example.com", { method: "HEAD", body: new Uint8Array(1) }],
      ["https://a.example.com", { headers: { "bad header": "x" } }],
      ["https://a.example.com", { headers: { ok: "line\r\nInjected: 1" } }],
      ["https://a.example.com", { headers: [["only-name"]] }],
      ["https://a.example.com", { method: "GE T" }],
      ["https://a.example.com", { method: "TRACE" }],
      ["https://a.example.com", { method: "OPTIONS" }],
      ["https://a.example.com", { method: 5 }],
      ["https://a.example.com", { body: 12 }],
      ["https://a.example.com", { timeoutMs: -1 }],
      ["https://a.example.com", { timeoutMs: 1.5 }],
      ["https://a.example.com", { timeoutMs: 30001 }],
      // 64 headers plus the content-type the SDK adds for a string body: 65 (the host refuses it).
      ["https://a.example.com", { method: "POST", body: "x", headers: Object.fromEntries(Array.from({ length: 64 }, (_, i) => [`x-h${i}`, "v"])) }],
      ["https://a.example.com", { headers: { ":authority": "x" } }],
      ["https://a.example.com", { headers: { "x-name": "café" } }],
      ["https://a.example.com", { headers: { "x-name": "a\u0000b" } }],
      ["https://a.example.com", { headers: { ["x".repeat(257)]: "v" } }],
      ["https://a.example.com", { headers: Object.fromEntries(Array.from({ length: 65 }, (_, i) => [`x-h${i}`, "v"])) }],
      ["https://a.example.com", { headers: { "x-big": "v".repeat(16 * 1024) } }],
      ["https://a.example.com", { saveTo: "" }],
      ["https://a.example.com", { saveTo: 5 }],
      ["https://a.example.com", "not an object"],
      [undefined, {}],
    ];
    for (const [url, init] of bad) {
      await assert.rejects(host.net.fetch(url, init), (e: unknown) => isHostError(e, "EINVAL"), JSON.stringify(init));
    }
    assert.equal(fake.calls.length, 0);
  });

  test("every §5.4 method is accepted (case-insensitive); tabs and spaces are allowed in values; 64 headers", async () => {
    fake.respond("net.fetch", { status: 200 });
    for (const method of ["get", "HEAD", "Post", "PUT", "patch", "DELETE"]) {
      await host.net.fetch("https://api.example.com/", { method, ...(["get", "HEAD"].includes(method) ? {} : { body: "x" }) });
    }
    assert.deepEqual(fake.callsTo("net.fetch").map((c) => c.params.method), ["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE"]);
    const headers = Object.fromEntries(Array.from({ length: 64 }, (_, i) => [`x-h${i}`, "a\tb c"]));
    await host.net.fetch("https://api.example.com/", { headers });
    assert.equal(Object.keys(fake.callsTo("net.fetch").at(-1)!.params.headers as object).length, 64);
  });

  test("saveTo is sent and the result carries saved {path, size} with an empty body", async () => {
    fake.respond("net.fetch", { status: 200, headers: {}, body: "", bodyEncoding: "utf8", saved: { path: "dl/big.bin", size: 9000000 } });
    const res = await host.net.fetch("https://cdn.example.com/big.bin", { saveTo: "dl/big.bin" });
    assert.deepEqual(fake.callsTo("net.fetch")[0]!.params, { url: "https://cdn.example.com/big.bin", method: "GET", saveTo: "dl/big.bin" });
    assert.deepEqual(res.saved, { path: "dl/big.bin", size: 9000000 });
    assert.deepEqual(res.clone().saved, { path: "dl/big.bin", size: 9000000 });
    assert.equal(await res.text(), "");
    fake.respond("net.fetch", { status: 200 });
    assert.equal((await host.net.fetch("https://cdn.example.com/x")).saved, undefined);
  });

  test("request bodies over 768 KiB encoded are EQUOTA before any call (SPEC §5.2 inline rule)", async () => {
    fake.respond("net.fetch", { status: 200 });
    await host.net.fetch("https://api.example.com/", { method: "POST", body: "a".repeat(768 * 1024) });
    await assert.rejects(host.net.fetch("https://api.example.com/", { method: "POST", body: "a".repeat(768 * 1024 + 1) }), (e: unknown) => isHostError(e, "EQUOTA"));
    // 576 KiB of bytes is exactly 768 KiB of base64; one more triple goes over.
    await host.net.fetch("https://api.example.com/", { method: "POST", body: new Uint8Array(576 * 1024) });
    await assert.rejects(host.net.fetch("https://api.example.com/", { method: "POST", body: new Uint8Array(576 * 1024 + 3) }), (e: unknown) => isHostError(e, "EQUOTA"));
    assert.equal(fake.callsTo("net.fetch").length, 2);
  });

  test("broker errors (ENET, ETIMEDOUT, EPERM, EQUOTA, ERATE) reject with HostError", async () => {
    for (const code of ["ENET", "ETIMEDOUT", "EPERM", "EQUOTA", "ERATE"] as const) {
      fake.respond("net.fetch", () => {
        throw hostError(code, `${code} happened`);
      });
      await assert.rejects(host.net.fetch("https://api.example.com"), (e: unknown) => e instanceof HostError && e.code === code && e.method === "net.fetch");
    }
  });
});

describe("FetchResponse", () => {
  test("status, ok, url, headers (case-insensitive, sorted iteration)", async () => {
    fake.respond("net.fetch", {
      status: 404,
      headers: { "Content-Type": "application/json", "X-B": "2", "x-a": ["1", "one"] },
      body: '{"error":"missing"}',
      bodyEncoding: "utf8",
    });
    const res = await host.net.fetch("https://api.example.com/x");
    assert.ok(res instanceof FetchResponse);
    assert.equal(res.status, 404);
    assert.equal(res.ok, false);
    assert.equal(res.statusText, "");
    assert.equal(res.url, "https://api.example.com/x");
    assert.equal(res.redirected, false);
    assert.equal(res.headers.get("content-type"), "application/json");
    assert.equal(res.headers.get("CONTENT-TYPE"), "application/json");
    assert.equal(res.headers.get("missing"), null);
    assert.equal(res.headers.has("X-A"), true);
    assert.deepEqual([...res.headers], [["content-type", "application/json"], ["x-a", "1, one"], ["x-b", "2"]]);
    assert.deepEqual([...res.headers.keys()], ["content-type", "x-a", "x-b"]);
    assert.deepEqual([...res.headers.values()], ["application/json", "1, one", "2"]);
    const seen: string[] = [];
    res.headers.forEach((v, k) => seen.push(`${k}=${v}`));
    assert.deepEqual(seen, ["content-type=application/json", "x-a=1, one", "x-b=2"]);
    assert.deepEqual(await res.json(), { error: "missing" });
  });

  test("headers given as [name, value] pairs", () => {
    const h = new FetchHeaders([["Set-Thing", "a"], ["set-thing", "b"], ["Location", "https://x.example.com/"]]);
    assert.equal(h.get("set-thing"), "a, b");
    assert.equal(h.get("location"), "https://x.example.com/");
    assert.deepEqual(h.toJSON(), { location: "https://x.example.com/", "set-thing": "a, b" });
  });

  test("utf8 bodies: text, json, bytes, arrayBuffer; BOM is dropped from text", async () => {
    const body = "﻿{\"name\":\"Zoë 🎮\"}";
    const mk = () => new FetchResponse({ status: 200, body, bodyEncoding: "utf8" });
    assert.equal(await mk().text(), '{"name":"Zoë 🎮"}');
    assert.deepEqual(await mk().json(), { name: "Zoë 🎮" });
    assert.deepEqual(Buffer.from(await mk().bytes()), Buffer.from(body, "utf8"));
    const ab = await mk().arrayBuffer();
    assert.ok(ab instanceof ArrayBuffer);
    assert.deepEqual(Buffer.from(ab), Buffer.from(body, "utf8"));
  });

  test("base64 bodies: binary-exact bytes/arrayBuffer, UTF-8 decoded text/json", async () => {
    const bytes = new Uint8Array(256).map((_, i) => i);
    fake.respond("net.fetch", { status: 200, headers: { "content-type": "image/png" }, body: b64(bytes), bodyEncoding: "base64" });
    const res = await host.net.fetch("https://cdn.example.com/a.png");
    const ab = await res.arrayBuffer();
    assert.equal(ab.byteLength, 256);
    assert.deepEqual(new Uint8Array(ab), bytes);

    const text = "héllo wörld ✓";
    const r2 = new FetchResponse({ status: 200, body: b64(text), bodyEncoding: "base64" });
    assert.equal(await r2.text(), text);
    const r3 = new FetchResponse({ status: 200, body: b64(JSON.stringify([1, "ü"])), bodyEncoding: "base64" });
    assert.deepEqual(await r3.json(), [1, "ü"]);
    const r4 = new FetchResponse({ status: 200, body: b64(bytes), bodyEncoding: "base64" });
    assert.deepEqual(await r4.bytes(), bytes);
    // Invalid UTF-8 decodes with replacement characters, like fetch.
    const r5 = new FetchResponse({ status: 200, body: b64(new Uint8Array([0x61, 0xff, 0x62])), bodyEncoding: "base64" });
    assert.equal(await r5.text(), "a�b");
  });

  test("the body can be read once; clone() before reading allows two reads", async () => {
    const res = new FetchResponse({ status: 200, body: "abc" });
    assert.equal(res.bodyUsed, false);
    const copy = res.clone();
    assert.equal(await res.text(), "abc");
    assert.equal(res.bodyUsed, true);
    await assert.rejects(res.text(), TypeError);
    await assert.rejects(res.json(), TypeError);
    await assert.rejects(res.arrayBuffer(), TypeError);
    assert.throws(() => res.clone(), TypeError);
    assert.equal(await copy.text(), "abc");
  });

  test("json() rejects with SyntaxError on non-JSON", async () => {
    await assert.rejects(new FetchResponse({ status: 200, body: "<html>" }).json(), SyntaxError);
  });

  test("ok covers exactly 200-299; 3xx is returned with Location (no redirect following)", async () => {
    for (const [status, ok] of [[199, false], [200, true], [204, true], [299, true], [300, false], [302, false], [500, false]] as const) {
      assert.equal(new FetchResponse({ status }).ok, ok, String(status));
    }
    fake.respond("net.fetch", { status: 302, headers: { Location: "https://api.example.com/next" }, body: "" });
    const res = await host.net.fetch("https://api.example.com/start");
    assert.equal(res.status, 302);
    assert.equal(res.headers.get("location"), "https://api.example.com/next");
    assert.equal(await res.text(), "");
  });

  test("missing body/headers/encoding default to empty utf8", async () => {
    fake.respond("net.fetch", { status: 204 });
    const res = await host.net.fetch("https://api.example.com/");
    assert.equal(await res.text(), "");
    assert.deepEqual([...res.headers], []);
  });

  test("malformed broker results are EINTERNAL", async () => {
    for (const raw of [null, "x", { status: "200" }, { status: 200.5 }, { status: 200, body: 5 }, { status: 200, bodyEncoding: "gzip" }, { status: 200, saved: { path: 1 } }]) {
      fake.respond("net.fetch", raw);
      await assert.rejects(host.net.fetch("https://api.example.com/"), (e: unknown) => isHostError(e, "EINTERNAL"), JSON.stringify(raw));
    }
  });
});
