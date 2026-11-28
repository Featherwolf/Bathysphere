// SPDX-License-Identifier: GPL-2.0-or-later
/**
 * A fake hostd for the web UI's browser tests: the TCP side of SPEC §8.1 and the §8.2 ops the web
 * UI uses, with bathys-proto's shapes and access rules.
 *
 * HTTP (§8.1): every request needs the token (`Authorization: Bearer`, `?token=` on `/`, or the
 * `bathys_s` cookie set on `/` after a valid token), `Host` must name the listener and `Origin`
 * must be absent or match (never Steam's page); `/` and `/app/*` carry the web UI CSP and headers,
 * assets and media `sandbox` CSP and `nosniff`; every response has CORP same-origin. In `lan` mode
 * it is HTTPS with a self-signed certificate, accepts paired device tokens, and serves the static
 * page and an unpaired WebSocket without a token (so a phone can load the pairing page, which
 * §8.1 does not provide for; see README).
 *
 * WebSocket: requests are validated against schemas/hostd-api.schema.json (violations answer
 * `EINVAL` and are recorded), access follows `check_access` for web classes, connection-bound
 * ops are checked per connection, and every request, result and push is kept in a transcript
 * that test/proto-check feeds to bathys-proto.
 *
 * Test controls: drop or refuse connections, restart with a new token, answer a consent as Home
 * would, start a pairing code, change plugin state, push anything.
 */
import { execFileSync } from "node:child_process";
import { createHash, randomBytes } from "node:crypto";
import { appendFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, statSync } from "node:fs";
import { createServer as createHttp, type IncomingMessage, type Server, type ServerResponse } from "node:http";
import { createServer as createHttps } from "node:https";
import type { AddressInfo } from "node:net";
import { tmpdir } from "node:os";
import { dirname, extname, join, normalize, sep } from "node:path";
import type { Duplex } from "node:stream";
import { deflateSync } from "node:zlib";
import { denial, OP_ACCESS, type ClientClass } from "../../src/api/access.js";
import type { CatalogEntry, ConsentRequest, Health, PluginEntry, RemoteDevice } from "../../src/api/protocol.js";
import { STEAM_MEDIA_HOSTS } from "../../src/model/media.js";
import * as fx from "./fixtures.js";
import { isUpgrade, refuseUpgrade, WsConn } from "./ws.js";

export interface FakeOptions {
  distDir: string;
  rendererDir: string;
  schemaPath: string;
  token?: string;
  lan?: boolean;
  port?: number;
  /** Send manifest `settings` in plugins.list (not in §8.2 v1.1; off by default). */
  settingDefs?: boolean;
  /** Start with no catalog configured. */
  noCatalog?: boolean;
  /** Append the transcript to this JSON-lines file on every stop (for test/proto-check). */
  transcriptFile?: string;
}

export interface WireLog {
  conn: number;
  dir: "in" | "out";
  msg: Record<string, unknown>;
}

interface Inst {
  conn: number;
  plugin: string;
  surface: string;
  id: string;
  appid: number | null;
  handlers: [Set<string>, Set<string>];
  actions: Map<string, string>;
  settingKeys: Set<string>;
  links: Set<string>;
  tree: unknown;
}

interface Conn {
  id: number;
  ws: WsConn;
  cls: ClientClass;
  hello: boolean;
  dialogs: Map<string, { plugin: string; kind: string; resolve?: (opened: boolean) => void }>;
  modals: Map<string, { plugin: string; inst: number }>;
}

interface PendingConsent {
  req: ConsentRequest;
  kind: "install" | "update";
}

const CONTENT_TYPES: Record<string, string> = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".svg": "image/svg+xml",
  ".txt": "text/plain; charset=utf-8",
  ".png": "image/png",
};

export function webCsp(): string {
  return (
    "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' blob:; media-src " +
    STEAM_MEDIA_HOSTS.map((h) => `https://${h}`).join(" ") +
    "; connect-src 'self'; font-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
  );
}

/** A small solid PNG (the "re-encoded" image the media worker would serve). */
export function png(w: number, h: number, rgb: [number, number, number]): Buffer {
  const crcTable = Array.from({ length: 256 }, (_, n) => {
    let c = n;
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    return c >>> 0;
  });
  const crc = (b: Buffer) => {
    let c = 0xffffffff;
    for (const x of b) c = crcTable[(c ^ x) & 0xff]! ^ (c >>> 8);
    return (c ^ 0xffffffff) >>> 0;
  };
  const chunk = (type: string, data: Buffer) => {
    const len = Buffer.alloc(4);
    len.writeUInt32BE(data.length);
    const td = Buffer.concat([Buffer.from(type, "ascii"), data]);
    const c = Buffer.alloc(4);
    c.writeUInt32BE(crc(td));
    return Buffer.concat([len, td, c]);
  };
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(w, 0);
  ihdr.writeUInt32BE(h, 4);
  ihdr[8] = 8;
  ihdr[9] = 2;
  const row = Buffer.alloc(1 + w * 3);
  for (let x = 0; x < w; x++) row.set(rgb, 1 + x * 3);
  const raw = Buffer.concat(Array.from({ length: h }, () => row));
  return Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), chunk("IHDR", ihdr), chunk("IDAT", deflateSync(raw)), chunk("IEND", Buffer.alloc(0))]);
}

function hex(n: number): string {
  return randomBytes(n).toString("hex");
}

function selfSignedCert(): { key: Buffer; cert: Buffer } {
  const dir = mkdtempSync(join(tmpdir(), "bathys-web-cert-"));
  try {
    execFileSync(
      "openssl",
      ["req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-nodes", "-keyout", join(dir, "k.pem"), "-out", join(dir, "c.pem"), "-days", "2", "-subj", "/CN=bathysphere-test", "-addext", "subjectAltName=IP:127.0.0.1"],
      { stdio: "ignore" },
    );
    return { key: readFileSync(join(dir, "k.pem")), cert: readFileSync(join(dir, "c.pem")) };
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

type AjvValidate = ((d: unknown) => boolean) & { errors?: unknown };

export class FakeHostd {
  token: string;
  readonly lan: boolean;
  port = 0;
  /** Every HTTP request: method, URL, whether it was authenticated, and its status. */
  readonly http: { method: string; url: string; status: number; auth: string }[] = [];
  /** Every WebSocket message both ways. */
  readonly wire: WireLog[] = [];
  /** Shape or rule violations by the client (should stay empty) or by the fake itself. */
  readonly violations: string[] = [];
  /** (op, params, result) of every successful request, and every push, for proto-check. */
  readonly transcript: { kind: "request" | "result" | "push" | "tree"; op?: string; v: unknown }[] = [];
  plugins: PluginEntry[] = fx.installedPlugins();
  settingsValues = fx.pluginSettings();
  catalogEntries: CatalogEntry[] = fx.catalog();
  hostSettings: Record<string, unknown>;
  healthValue: Health = fx.health();
  pending = new Map<string, PendingConsent>();
  devices: (RemoteDevice & { tokenHash: string })[] = [];
  pairing: { code: string; expiresAt: number; wrong: number; spent: boolean } | null = null;
  pairAttempts: number[] = [];
  /** Refuse WebSocket upgrades with this status (simulate hostd starting up). */
  refuseUpgrades: number | null = null;
  /** Delay every op's response by this many ms. */
  delayMs = 0;
  overlayShown = false;

  private server: Server | null = null;
  private readonly conns = new Map<number, Conn>();
  private nextConn = 1;
  private sessions = new Map<string, { cls: "local" | "remote"; deviceId?: string }>();
  private insts = new Map<number, Inst>();
  private nextInst = 1;
  private nextHandler = 1;
  private nextModal = 1;
  private counter = 0;
  private notes: string[] = ["Charge to 80% before long trips", "Elden Ring drains about 18 W"];
  private tg = true;
  private bright = 6;
  private sort = "date";
  private readonly opts: FakeOptions;
  private readonly tls: { key: Buffer; cert: Buffer } | null;
  private validateRequest: AjvValidate | null = null;
  private validatePush: AjvValidate | null = null;

  constructor(opts: FakeOptions) {
    this.opts = opts;
    this.token = opts.token ?? hex(32);
    this.lan = opts.lan ?? false;
    this.tls = this.lan ? selfSignedCert() : null;
    this.hostSettings = {
      catalogUrl: opts.noCatalog ? null : "https://catalog.bathysphere.example/",
      autoUpdate: true,
      "layers.l2": true,
      "layers.l3": true,
      "web.enabled": true,
      "remote.enabled": this.lan,
      developerMode: false,
      "overlay.chord": null,
    };
  }

  get origin(): string {
    return `${this.lan ? "https" : "http"}://127.0.0.1:${this.port}`;
  }

  /** The link Home shows for the web UI. */
  get url(): string {
    return `${this.origin}/?token=${this.token}`;
  }

  async start(): Promise<void> {
    if (!this.validateRequest) await this.loadSchema();
    const handler = (req: IncomingMessage, res: ServerResponse) => this.onHttp(req, res);
    const server = this.tls ? createHttps({ key: this.tls.key, cert: this.tls.cert }, handler) : createHttp(handler);
    server.on("upgrade", (req, socket, head) => this.onUpgrade(req, socket, head));
    await new Promise<void>((resolve, reject) => {
      server.once("error", reject);
      server.listen(this.opts.port ?? this.port, "127.0.0.1", () => resolve());
    });
    this.port = (server.address() as AddressInfo).port;
    this.server = server;
  }

  /** Stop listening and drop every connection (hostd down). */
  async stop(): Promise<void> {
    if (this.opts.transcriptFile && this.transcript.length > 0) {
      mkdirSync(dirname(this.opts.transcriptFile), { recursive: true });
      appendFileSync(this.opts.transcriptFile, this.transcript.map((t) => JSON.stringify(t)).join("\n") + "\n");
      this.transcript.length = 0;
    }
    for (const c of this.conns.values()) c.ws.terminate();
    this.conns.clear();
    const s = this.server;
    this.server = null;
    if (s) {
      s.closeAllConnections?.();
      await new Promise<void>((r) => s.close(() => r()));
    }
  }

  /** hostd restarted: a new token (unless kept), no sessions, no surfaces. */
  async restart(opts: { newToken?: boolean; downMs?: number } = {}): Promise<void> {
    await this.stop();
    this.sessions.clear();
    this.insts.clear();
    if (opts.newToken) this.token = hex(32);
    if (opts.downMs) await new Promise((r) => setTimeout(r, opts.downMs));
    await this.start();
  }

  /** Drop every WebSocket without a close frame (network loss). */
  dropConnections(): void {
    for (const c of this.conns.values()) c.ws.terminate();
  }

  connections(): { id: number; cls: ClientClass; hello: boolean }[] {
    return [...this.conns.values()].filter((c) => c.ws.isOpen).map((c) => ({ id: c.id, cls: c.cls, hello: c.hello }));
  }

  /** Requests the client sent (op names, in order). */
  sentOps(): string[] {
    return this.wire.filter((w) => w.dir === "in").map((w) => String(w.msg["op"]));
  }

  requests(op: string): Record<string, unknown>[] {
    return this.wire.filter((w) => w.dir === "in" && w.msg["op"] === op).map((w) => w.msg["p"] as Record<string, unknown>);
  }

  /** Push to every open connection (or one). */
  push(ev: string, p: Record<string, unknown>, connId?: number): void {
    for (const c of this.conns.values()) if (connId === undefined || c.id === connId) this.sendPush(c, ev, p);
  }

  /** Home answered a consent prompt on the handheld. */
  answerConsent(consentId: string, accept: boolean): void {
    const p = this.pending.get(consentId);
    if (!p) throw new Error(`no pending consent ${consentId}`);
    this.pending.delete(consentId);
    if (!accept) return;
    const entry = this.catalogEntries.find((e) => e.id === p.req.plugin.id)!;
    const v = entry.versions[0]!;
    const existing = this.plugins.find((x) => x.id === entry.id);
    if (existing) {
      existing.version = v.version;
      existing.permissions = v.permissions;
      existing.granted = v.permissions;
    } else {
      this.plugins.push({
        id: entry.id,
        name: entry.name,
        version: v.version,
        enabled: true,
        state: "stopped",
        robustness: v.robustness,
        source: "catalog",
        contributes: { panels: [{ id: "main", title: entry.name }] },
        permissions: v.permissions,
        granted: v.permissions,
        surfaces: [{ surface: "panel", id: "main", title: entry.name, status: "works" }],
        lateReplies: 0,
      });
      this.settingsValues[entry.id] = {};
    }
    this.push("plugins.changed", {});
  }

  pendingConsents(): ConsentRequest[] {
    return [...this.pending.values()].map((p) => p.req);
  }

  /** Home's `remote.pair.start`. */
  startPairing(): string {
    const code = String(Math.floor(Math.random() * 1e6)).padStart(6, "0");
    this.pairing = { code, expiresAt: Date.now() + 120_000, wrong: 0, spent: false };
    return code;
  }

  revokeDevice(deviceId: string): void {
    this.devices = this.devices.filter((d) => d.deviceId !== deviceId);
    for (const [k, s] of this.sessions) if (s.deviceId === deviceId) this.sessions.delete(k);
    for (const c of this.conns.values()) if (c.cls === "remote") c.ws.terminate();
  }

  setPluginState(id: string, patch: Partial<PluginEntry>): void {
    const p = this.plugins.find((x) => x.id === id);
    if (!p) throw new Error(`no plugin ${id}`);
    Object.assign(p, patch);
    this.push("plugins.changed", {});
  }

  /** The open surface instances (for tests). */
  instances(): { inst: number; conn: number; plugin: string; surface: string; id: string; appid: number | null }[] {
    return [...this.insts.entries()].map(([inst, i]) => ({ inst, conn: i.conn, plugin: i.plugin, surface: i.surface, id: i.id, appid: i.appid }));
  }

  /** Push a new tree for an open instance, as a plugin re-render would. */
  rerender(inst: number): void {
    const i = this.insts.get(inst);
    const c = i && this.conns.get(i.conn);
    if (!i || !c) return;
    this.renderInto(inst, i);
    this.sendPush(c, "surface.tree", { plugin: i.plugin, surface: i.surface, id: i.id, inst, tree: i.tree });
  }

  // --- schema ------------------------------------------------------------------------------

  private async loadSchema(): Promise<void> {
    const { createRequire } = await import("node:module");
    const require = createRequire(import.meta.url);
    const Ajv2020 = require("ajv/dist/2020").default as new (o: object) => { compile(s: object): AjvValidate; addSchema(s: object): void };
    const schema = JSON.parse(readFileSync(this.opts.schemaPath, "utf8")) as Record<string, unknown> & { $id: string };
    const ajv = new Ajv2020({ strict: false, allErrors: false });
    ajv.addSchema(schema);
    this.validateRequest = ajv.compile({ $ref: `${schema.$id}#/$defs/request` });
    this.validatePush = ajv.compile({ $ref: `${schema.$id}#/$defs/push` });
  }

  // --- HTTP --------------------------------------------------------------------------------

  private hostOk(req: IncomingMessage): boolean {
    return req.headers.host === `127.0.0.1:${this.port}`;
  }

  private originOk(req: IncomingMessage): boolean {
    const o = req.headers.origin;
    if (o === undefined) return true;
    return o !== "https://steamloopback.host" && o === this.origin;
  }

  private cookie(req: IncomingMessage): string | null {
    const raw = req.headers.cookie ?? "";
    for (const part of raw.split(";")) {
      const [k, ...v] = part.trim().split("=");
      if (k === "bathys_s") return v.join("=");
    }
    return null;
  }

  private deviceFor(token: string): (RemoteDevice & { tokenHash: string }) | undefined {
    const h = createHash("sha256").update(token).digest("hex");
    return this.devices.find((d) => d.tokenHash === h);
  }

  /** Who is this request? `null` when unauthenticated. */
  private authOf(req: IncomingMessage, url: URL): { cls: "local" | "remote"; deviceId?: string; via: string } | null {
    const bearer = /^Bearer (.+)$/.exec(req.headers.authorization ?? "")?.[1];
    const query = url.pathname === "/" ? url.searchParams.get("token") : null;
    for (const [t, via] of [
      [bearer, "bearer"],
      [query, "query"],
    ] as const) {
      if (!t) continue;
      if (!this.lan && t === this.token) return { cls: "local", via };
      if (this.lan) {
        const d = this.deviceFor(t);
        if (d) return { cls: "remote", deviceId: d.deviceId, via };
      }
    }
    const c = this.cookie(req);
    const s = c ? this.sessions.get(c) : undefined;
    if (s) return s.deviceId !== undefined ? { cls: s.cls, deviceId: s.deviceId, via: "cookie" } : { cls: s.cls, via: "cookie" };
    return null;
  }

  private onHttp(req: IncomingMessage, res: ServerResponse): void {
    const url = new URL(req.url ?? "/", this.origin);
    const finish = (status: number, auth: string, headers: Record<string, string>, body: Buffer | string) => {
      this.http.push({ method: req.method ?? "", url: req.url ?? "", status, auth });
      res.writeHead(status, { "Cross-Origin-Resource-Policy": "same-origin", ...headers });
      res.end(body);
    };
    if (!this.hostOk(req) || !this.originOk(req)) return finish(403, "-", { "Content-Type": "text/plain" }, "forbidden\n");
    const auth = this.authOf(req, url);
    const isStatic = url.pathname === "/" || url.pathname.startsWith("/app/");
    // LAN: the static page loads without a token so an unpaired phone can reach the pairing page.
    if (!auth && !(this.lan && isStatic)) return finish(403, "none", { "Content-Type": "text/plain" }, "forbidden\n");
    const headers: Record<string, string> = {};
    if (auth && url.pathname === "/" && (auth.via === "bearer" || auth.via === "query")) {
      const sid = hex(24);
      this.sessions.set(sid, auth.deviceId !== undefined ? { cls: auth.cls, deviceId: auth.deviceId } : { cls: auth.cls });
      headers["Set-Cookie"] = `bathys_s=${sid}; HttpOnly; SameSite=Strict; Path=/${this.lan ? "; Secure" : ""}`;
    }
    const who = auth ? auth.via : "none";
    if (isStatic) {
      const rel = url.pathname === "/" ? "index.html" : normalize(url.pathname.slice(1));
      const file = join(this.opts.distDir, rel);
      if (!file.startsWith(this.opts.distDir + sep) || rel.includes("..")) return finish(404, who, { "Content-Type": "text/plain" }, "not found\n");
      try {
        if (!statSync(file).isFile()) throw new Error("not a file");
      } catch {
        return finish(404, who, { "Content-Type": "text/plain" }, "not found\n");
      }
      return finish(
        200,
        who,
        {
          ...headers,
          "Content-Type": CONTENT_TYPES[extname(file)] ?? "application/octet-stream",
          "Content-Security-Policy": webCsp(),
          "Referrer-Policy": "no-referrer",
          "X-Frame-Options": "DENY",
          "X-Content-Type-Options": "nosniff",
          "Cache-Control": "no-store",
        },
        readFileSync(file),
      );
    }
    const assetHeaders = { "Content-Security-Policy": "sandbox; default-src 'none'", "X-Content-Type-Options": "nosniff", "Content-Type": "image/png" };
    const asset = /^\/plugin-assets\/([^/]+)\/(.+)$/.exec(url.pathname);
    if (asset) {
      const id = decodeURIComponent(asset[1]!);
      if (!this.plugins.some((p) => p.id === id) && !this.catalogEntries.some((e) => e.id === id)) return finish(404, who, { "Content-Type": "text/plain" }, "not found\n");
      const shade = createHash("sha256").update(id).digest();
      return finish(200, who, assetHeaders, png(64, 64, [60 + (shade[0]! % 140), 90 + (shade[1]! % 120), 140 + (shade[2]! % 100)]));
    }
    const media = /^\/media\/([^/]+)$/.exec(url.pathname);
    if (media) {
      const u = url.searchParams.get("u") ?? "";
      const ok = u.startsWith("data-sha256:") || (() => {
        try {
          return STEAM_MEDIA_HOSTS.includes(new URL(u).hostname);
        } catch {
          return false;
        }
      })();
      if (!ok) return finish(404, who, { "Content-Type": "text/plain" }, "not found\n");
      return finish(200, who, assetHeaders, png(320, 180, [40, 70, 110]));
    }
    return finish(404, who, { "Content-Type": "text/plain" }, "not found\n");
  }

  private onUpgrade(req: IncomingMessage, socket: Duplex, _head: Buffer): void {
    const url = new URL(req.url ?? "/", this.origin);
    const log = (status: number, auth: string) => this.http.push({ method: "UPGRADE", url: req.url ?? "", status, auth });
    if (url.pathname !== "/api/ws" || !isUpgrade(req)) {
      log(400, "-");
      return refuseUpgrade(socket, 400, "Bad Request");
    }
    if (!this.hostOk(req) || !this.originOk(req)) {
      log(403, "-");
      return refuseUpgrade(socket, 403, "Forbidden");
    }
    if (this.refuseUpgrades !== null) {
      log(this.refuseUpgrades, "-");
      return refuseUpgrade(socket, this.refuseUpgrades, "Unavailable");
    }
    if (url.search.includes("token")) this.violations.push(`a token in the WebSocket URL: ${req.url}`);
    const auth = this.authOf(req, url);
    if (!auth && !this.lan) {
      log(403, "none");
      return refuseUpgrade(socket, 403, "Forbidden");
    }
    log(101, auth?.via ?? "unpaired");
    const ws = WsConn.accept(req, socket);
    const conn: Conn = { id: this.nextConn++, ws, cls: auth ? auth.cls : "unpaired", hello: false, dialogs: new Map(), modals: new Map() };
    this.conns.set(conn.id, conn);
    ws.onMessage = (t) => void this.onMessage(conn, t);
    ws.onClose = () => {
      this.conns.delete(conn.id);
      for (const [inst, i] of this.insts) if (i.conn === conn.id) this.insts.delete(inst);
    };
  }

  // --- WebSocket ---------------------------------------------------------------------------

  private sendRaw(c: Conn, msg: Record<string, unknown>): void {
    this.wire.push({ conn: c.id, dir: "out", msg });
    c.ws.send(JSON.stringify(msg));
  }

  private sendPush(c: Conn, ev: string, p: Record<string, unknown>): void {
    const msg = { ev, p };
    if (this.validatePush && !this.validatePush(msg)) this.violations.push(`fake push ${ev} fails the schema: ${JSON.stringify(this.validatePush.errors).slice(0, 400)}`);
    this.transcript.push({ kind: "push", op: ev, v: msg });
    this.sendRaw(c, msg);
  }

  private async onMessage(c: Conn, text: string): Promise<void> {
    let msg: unknown;
    try {
      msg = JSON.parse(text);
    } catch {
      this.violations.push(`client sent invalid JSON: ${text.slice(0, 80)}`);
      return;
    }
    const m = msg as Record<string, unknown>;
    this.wire.push({ conn: c.id, dir: "in", msg: m });
    const id = typeof m["id"] === "number" ? m["id"] : 0;
    const err = (code: string, message: string) => this.sendRaw(c, { id, ok: false, e: { code, message } });
    if (this.validateRequest && !this.validateRequest(m)) {
      this.violations.push(`client request fails the schema: ${text.slice(0, 200)} ${JSON.stringify(this.validateRequest.errors).slice(0, 300)}`);
      return err("EINVAL", "invalid request");
    }
    const op = String(m["op"]);
    const p = (m["p"] ?? {}) as Record<string, unknown>;
    // check_access for the web classes (Trusted never happens on TCP).
    const why = denial(op, c.cls, p);
    if (why !== null) return err(OP_ACCESS[op] === undefined ? "EINVAL" : "EPERM", `\`${op}\` ${why}`);
    this.transcript.push({ kind: "request", op, v: p });
    if (this.delayMs) await new Promise((r) => setTimeout(r, this.delayMs));
    if (!c.ws.isOpen) return;
    try {
      const v = await this.handle(c, op, p);
      this.transcript.push({ kind: "result", op, v });
      this.sendRaw(c, { id, ok: true, v });
    } catch (e) {
      const [code, message] = e instanceof OpError ? [e.code, e.message] : ["EINTERNAL", String(e)];
      this.sendRaw(c, { id, ok: false, e: { code, message } });
    }
  }

  private plugin(id: unknown): PluginEntry {
    const p = this.plugins.find((x) => x.id === id);
    if (!p) throw new OpError("ENOENT", `no plugin ${String(id)}`);
    return p;
  }

  private entryOut(p: PluginEntry): PluginEntry {
    const copy = structuredClone(p);
    if (this.opts.settingDefs && p.id === fx.NOTES) copy.settings = fx.NOTES_SETTINGS;
    return copy;
  }

  private async handle(c: Conn, op: string, p: Record<string, unknown>): Promise<unknown> {
    switch (op) {
      case "hello":
        c.hello = true;
        return { hostVersion: "0.1.0-fake", api: "1.1.0", trusted: false };
      case "health":
        return this.healthValue;
      case "hardware.state":
        return { provider: this.healthValue.hardware.provider, knobs: this.healthValue.hardware.knobs };
      case "plugins.list":
        return this.plugins.map((x) => this.entryOut(x));
      case "plugin.enable":
      case "plugin.disable": {
        const x = this.plugin(p["id"]);
        x.enabled = op === "plugin.enable";
        if (x.enabled && x.state === "suspended") x.state = "stopped";
        this.push("plugins.changed", {});
        return {};
      }
      case "plugin.uninstall": {
        const x = this.plugin(p["id"]);
        this.plugins = this.plugins.filter((y) => y !== x);
        this.push("plugins.changed", {});
        return {};
      }
      case "plugin.settings.get":
        this.plugin(p["id"]);
        return { ...(this.settingsValues[String(p["id"])] ?? {}) };
      case "plugin.settings.set": {
        this.plugin(p["id"]);
        this.setPluginSetting(String(p["id"]), String(p["key"]), p["value"]);
        return {};
      }
      case "plugin.logs": {
        this.plugin(p["id"]);
        const t0 = Date.UTC(2026, 10, 28, 9, 0, 0);
        return [
          { ts: t0, level: "info", msg: "activated" },
          { ts: t0 + 1200, level: "debug", msg: "render panel/main" },
          { ts: t0 + 4100, level: "warn", msg: "sync host unreachable, retrying in 30 s" },
          { ts: t0 + 9000, level: "error", msg: "net.fetch https://api.example.com/notes: ENET" },
        ];
      }
      case "install.start": {
        const entry = this.catalogEntries.find((e) => e.id === p["id"]);
        if (!entry) throw new OpError("ENOENT", `${String(p["id"])} is not in the catalog`);
        const inst = this.plugins.find((x) => x.id === entry.id);
        if (inst && inst.version === entry.versions[0]!.version) throw new OpError("EINVAL", "already installed");
        const req = fx.consentFor(entry, hex(16));
        this.pending.set(req.consentId, { req, kind: "install" });
        // consent.request goes to trusted clients only (§8.2): none on TCP.
        return req;
      }
      case "update.check":
        return this.updates();
      case "update.apply": {
        const u = this.updates().find((x) => x.id === p["id"]);
        if (!u) throw new OpError("EINVAL", "no update");
        const entry = this.catalogEntries.find((e) => e.id === u.id)!;
        if (u.needsConsent) {
          const installed = this.plugin(u.id);
          const added = entry.versions[0]!.permissions.filter((x) => !installed.permissions.includes(x));
          const req = fx.consentFor(entry, hex(16), { from: u.from, added });
          this.pending.set(req.consentId, { req, kind: "update" });
          return { consent: req };
        }
        this.plugin(u.id).version = u.to;
        this.push("plugins.changed", {});
        return {};
      }
      case "store.catalog":
        if (this.hostSettings["catalogUrl"] === null) throw new OpError("ENOTSUP", "no catalog is configured");
        return { plugins: this.catalogEntries, fetchedAt: Date.now() - 3 * 60_000 };
      case "store.search": {
        if (this.hostSettings["catalogUrl"] === null) throw new OpError("ENOTSUP", "no catalog is configured");
        const q = String(p["q"]).toLowerCase();
        const cat = p["category"];
        return this.catalogEntries.filter((e) => (q === "" || `${e.name} ${e.description} ${e.id}`.toLowerCase().includes(q)) && (cat === undefined || e.categories.includes(String(cat))));
      }
      case "surface.open":
        return this.openSurface(c, p);
      case "surface.close": {
        if (p["surface"] === "modal") {
          const m = c.modals.get(String(p["id"]));
          if (!m) throw new OpError("EPERM", "not this connection's modal");
          c.modals.delete(String(p["id"]));
          return {};
        }
        const i = this.insts.get(Number(p["inst"]));
        if (!i || i.conn !== c.id) throw new OpError("EPERM", "not this connection's surface");
        this.insts.delete(Number(p["inst"]));
        return {};
      }
      case "ui.event":
        return this.uiEvent(c, p);
      case "ui.setting": {
        const i = this.boundInst(c, p);
        if (!i.settingKeys.has(String(p["key"]))) throw new OpError("EINVAL", "no setting node with that key");
        this.setPluginSetting(i.plugin, String(p["key"]), p["value"]);
        return {};
      }
      case "link.open": {
        const i = this.boundInst(c, p);
        if (!i.links.has(String(p["href"]))) throw new OpError("EINVAL", "not a link of the delivered doc");
        const plugin = this.plugin(i.plugin);
        const dialogId = hex(16);
        const href = String(p["href"]);
        return await new Promise<{ opened: boolean }>((resolve) => {
          c.dialogs.set(dialogId, { plugin: i.plugin, kind: "openUrl", resolve: (opened) => resolve({ opened }) });
          this.sendPush(c, "dialog.open", {
            dialogId,
            plugin: i.plugin,
            pluginName: plugin.name,
            kind: "openUrl",
            title: "Open this page?",
            url: href,
            domain: new URL(href).hostname.split(".").slice(-2).join("."),
            confirm: true,
          });
        });
      }
      case "dialog.answer": {
        const d = c.dialogs.get(String(p["dialogId"]));
        if (!d) throw new OpError("EPERM", "this connection did not receive that dialog");
        c.dialogs.delete(String(p["dialogId"]));
        d.resolve?.(p["value"] === true);
        if (d.kind === "confirm") {
          this.sendPush(c, "toast", { plugin: d.plugin, pluginName: this.plugin(d.plugin).name, title: p["value"] === true ? "You chose OK" : "You chose Cancel" });
        }
        return {};
      }
      case "command.run": {
        const x = this.plugin(p["plugin"]);
        const cmd = x.contributes.commands?.find((k) => k.id === p["id"]);
        if (!cmd) throw new OpError("EINVAL", "no such command");
        this.push("toast", { plugin: x.id, pluginName: x.name, title: `${cmd.title}: done`, body: "The command ran." });
        return {};
      }
      case "menu.run": {
        const x = this.plugin(p["plugin"]);
        if (!x.contributes.libraryContextMenu?.some((k) => k.id === p["id"])) throw new OpError("EINVAL", "no such menu entry");
        return {};
      }
      case "settings.get":
        return { ...this.hostSettings };
      case "settings.set": {
        const key = String(p["key"]);
        if (!(key in this.hostSettings)) throw new OpError("EINVAL", `unknown setting ${key}`);
        if (typeof p["value"] !== "boolean") throw new OpError("EINVAL", "expected a boolean");
        this.hostSettings[key] = p["value"];
        return {};
      }
      case "overlay.show":
      case "overlay.hide":
      case "overlay.toggle":
        this.overlayShown = op === "overlay.show" ? true : op === "overlay.hide" ? false : !this.overlayShown;
        this.push("overlay.visibility", { shown: this.overlayShown });
        return {};
      case "remote.devices":
        return this.devices.map(({ tokenHash: _t, ...d }) => d);
      case "remote.pair.complete":
        return this.pairComplete(p);
      default:
        throw new OpError("EINVAL", `the fake does not implement ${op}`);
    }
  }

  private updates(): { id: string; from: string; to: string; needsConsent: boolean }[] {
    const out: { id: string; from: string; to: string; needsConsent: boolean }[] = [];
    for (const x of this.plugins) {
      const e = this.catalogEntries.find((y) => y.id === x.id);
      const v = e?.versions[0];
      if (!v || v.version === x.version || x.source !== "catalog") continue;
      out.push({ id: x.id, from: x.version, to: v.version, needsConsent: v.permissions.some((q) => !x.permissions.includes(q)) });
    }
    return out;
  }

  private setPluginSetting(id: string, key: string, value: unknown): void {
    const vals = this.settingsValues[id] ?? {};
    if (!(key in vals)) throw new OpError("EINVAL", `unknown setting ${key}`);
    const def = id === fx.NOTES ? fx.NOTES_SETTINGS.find((d) => d.key === key) : undefined;
    const cur = vals[key];
    if (typeof value !== typeof cur) throw new OpError("EINVAL", `${key} expects a ${typeof cur}`);
    if (def?.type === "slider" && (typeof value !== "number" || value < def.min || value > def.max)) throw new OpError("EINVAL", `${key} must be between ${def.min} and ${def.max}`);
    if (def?.type === "select" && !def.options.some((o) => o.value === value)) throw new OpError("EINVAL", `${key} must be one of the options`);
    if (key === "tdp" && typeof value === "number" && (value < 3 || value > 15)) throw new OpError("EINVAL", "tdp must be between 3 and 15");
    vals[key] = value;
  }

  private pairComplete(p: Record<string, unknown>): unknown {
    const now = Date.now();
    this.pairAttempts = this.pairAttempts.filter((t) => now - t < 60_000);
    if (this.pairAttempts.length >= 10) throw new OpError("ERATE", "too many attempts");
    this.pairAttempts.push(now);
    const code = String(p["code"]);
    const name = String(p["deviceName"]);
    if (!/^[0-9]{6}$/.test(code)) throw new OpError("EINVAL", "pairing code must be 6 digits");
    if ([...name].length < 1 || [...name].length > 64) throw new OpError("EINVAL", "deviceName must be 1 to 64 chars");
    const pr = this.pairing;
    if (!pr || pr.spent || now > pr.expiresAt) throw new OpError("EINVAL", "no valid pairing code");
    if (code !== pr.code) {
      pr.wrong += 1;
      if (pr.wrong >= 5) pr.spent = true;
      throw new OpError("EINVAL", "wrong code");
    }
    pr.spent = true;
    const token = hex(32);
    const deviceId = hex(8);
    this.devices.push({ deviceId, name, pairedAt: now, tokenHash: createHash("sha256").update(token).digest("hex") });
    return { deviceId, token };
  }

  // --- surfaces and the demo plugins ---------------------------------------------------------

  private h(i: Inst, action: string): string {
    const id = `h:${this.nextHandler++}`;
    i.handlers[0].add(id);
    i.actions.set(id, action);
    return id;
  }

  private openSurface(c: Conn, p: Record<string, unknown>): unknown {
    const x = this.plugin(p["plugin"]);
    if (!x.enabled) throw new OpError("EPERM", `${x.name} is disabled`);
    if (x.state === "suspended") throw new OpError("EBUSY", `${x.name} is suspended`);
    const surface = String(p["surface"]);
    const id = String(p["id"]);
    if (!x.surfaces.some((s) => s.surface === surface && s.id === id)) throw new OpError("EINVAL", "no such surface");
    const ctx = (p["ctx"] ?? {}) as { appid?: number };
    const inst = this.nextInst++;
    const i: Inst = { conn: c.id, plugin: x.id, surface, id, appid: ctx.appid ?? null, handlers: [new Set(), new Set()], actions: new Map(), settingKeys: new Set(), links: new Set(), tree: null };
    this.renderInto(inst, i);
    this.insts.set(inst, i);
    if (x.state === "stopped") {
      x.state = "running";
      setTimeout(() => this.push("plugins.changed", {}), 10);
    }
    return { inst, tree: i.tree };
  }

  /** Build the instance's tree with fresh handler ids (the previous tree's stay valid once). */
  private renderInto(inst: number, i: Inst): void {
    i.handlers = [new Set(), i.handlers[0]];
    i.settingKeys.clear();
    i.links.clear();
    i.tree = this.tree(i);
    this.transcript.push({ kind: "tree", op: `${i.plugin}/${i.surface}/${i.id}#${inst}`, v: i.tree });
  }

  private tree(i: Inst): unknown {
    const vals = this.settingsValues[i.plugin] ?? {};
    if (i.plugin === fx.NOTES && i.surface === "panel" && i.id === "main") {
      i.settingKeys.add("fontSize").add("sync");
      i.links.add("https://store.steampowered.com/news/");
      return {
        type: "panel",
        title: "Battery Notes",
        children: [
          {
            type: "section",
            key: "today",
            title: "Today",
            subtitle: "Notes for this charge",
            children: [
              {
                type: "row",
                gap: 2,
                align: "center",
                wrap: true,
                children: [
                  { type: "text", key: "count", text: `Notes added: ${this.counter}`, variant: "heading" },
                  { type: "badge", text: vals["sync"] === true ? "Syncing" : "Local only", tone: vals["sync"] === true ? "good" : "neutral", icon: "bolt" },
                ],
              },
              {
                type: "row",
                gap: 2,
                wrap: true,
                children: [
                  { type: "button", key: "inc", label: "Add note", icon: "add", variant: "primary", onClick: this.h(i, "inc"), details: { title: "Add note", body: "Adds a note with the current battery level." } },
                  { type: "button", key: "ask", label: "Ask me", onClick: this.h(i, "ask") },
                  { type: "button", key: "modal", label: "Profiles…", onClick: this.h(i, "modal") },
                  { type: "button", key: "toast", label: "Remind me", icon: "clock", onClick: this.h(i, "toast") },
                ],
              },
              { type: "toggle", key: "tg", label: "Show playtime", description: "Adds the hours to each note.", value: this.tg, onChange: this.h(i, "tg") },
              { type: "slider", key: "bright", label: "Screen brightness", min: 0, max: 10, step: 1, value: this.bright, valueLabel: `${this.bright * 10}%`, onChange: this.h(i, "bright") },
              { type: "select", key: "sort", label: "Sort by", options: [{ value: "date", label: "Date" }, { value: "name", label: "Name" }], value: this.sort, onChange: this.h(i, "sort") },
              { type: "textField", key: "note", label: "New note", value: "", placeholder: "Type a note", onSubmit: this.h(i, "note") },
              { type: "setting", key: "fontSize" },
              { type: "setting", key: "sync" },
            ],
          },
          {
            type: "section",
            key: "notes",
            title: "All notes",
            collapsible: true,
            defaultOpen: true,
            children: [
              { type: "list", children: this.notes.map((n, k) => ({ type: "listItem", key: `n${k}`, label: n, description: `Note ${k + 1}`, icon: "file", onClick: this.h(i, "note-open") })) },
            ],
          },
          { type: "richText", key: "news", chunk: 1100, doc: fx.NEWS_DOC },
          { type: "callout", title: "Charging", text: "Your charge limit is 80%.", tone: "good" },
          { type: "instructions", id: "battery-report" },
        ],
      };
    }
    if (i.plugin === fx.NOTES && i.id === "media") return fx.mediaTree(this.opts.rendererDir);
    if (i.plugin === fx.NOTES && i.surface === "quickAccessTab") {
      return {
        type: "panel",
        title: "Battery",
        children: [
          { type: "progress", key: "lvl", value: 0.72, label: "72% · about 2 h 10 min left", tone: "good" },
          { type: "toggle", key: "lim", label: "Stop charging at 80%", value: true, onChange: this.h(i, "tg") },
          { type: "field", label: "Health", value: "94%" },
        ],
      };
    }
    if (i.plugin === fx.NOTES && i.surface === "gamePageSection") {
      return {
        type: "panel",
        title: `Notes for app ${i.appid}`,
        children: [
          { type: "text", key: "game", text: `App ${i.appid}: ${this.notes.length} notes`, variant: "heading" },
          { type: "button", key: "add-game", label: "Add a note for this game", onClick: this.h(i, "inc") },
        ],
      };
    }
    if (i.plugin === fx.PERF) {
      return {
        type: "panel",
        title: "Performance",
        children: [
          { type: "slider", key: "tdp", label: "TDP", min: 3, max: 15, step: 1, value: Number(vals["tdp"] ?? 12), valueLabel: `${Number(vals["tdp"] ?? 12)} W`, onChange: this.h(i, "tdp") },
          { type: "chips", key: "profile", value: String(vals["profile"] ?? "balanced"), options: [{ value: "quiet", label: "Quiet" }, { value: "balanced", label: "Balanced" }, { value: "max", label: "Max" }], onChange: this.h(i, "profile") },
        ],
      };
    }
    const x = this.plugins.find((y) => y.id === i.plugin);
    return { type: "panel", title: x?.name ?? "Plugin", children: [{ type: "text", text: "Nothing to show yet." }, { type: "button", key: "ok", label: "OK", onClick: this.h(i, "noop") }] };
  }

  private boundInst(c: Conn, p: Record<string, unknown>): Inst & { inst: number } {
    if (p["surface"] === "modal") {
      const m = c.modals.get(String(p["id"]));
      const i = m && this.insts.get(m.inst);
      if (!m || !i) throw new OpError("EPERM", "not this connection's modal");
      return Object.assign(i, { inst: m.inst });
    }
    const inst = Number(p["inst"]);
    const i = this.insts.get(inst);
    if (!i || i.conn !== c.id || i.plugin !== p["plugin"] || i.surface !== p["surface"] || i.id !== p["id"]) throw new OpError("EPERM", "this connection does not have that surface open");
    return Object.assign(i, { inst });
  }

  private uiEvent(c: Conn, p: Record<string, unknown>): unknown {
    const handler = String(p["handler"]);
    if (p["surface"] === "modal") {
      const m = c.modals.get(String(p["id"]));
      if (!m) throw new OpError("EPERM", "not this connection's modal");
      if (handler !== this.modalDone.get(String(p["id"])) && handler !== this.modalChips.get(String(p["id"]))) throw new OpError("EINVAL", "unknown handler");
      if (handler === this.modalDone.get(String(p["id"]))) {
        c.modals.delete(String(p["id"]));
        this.sendPush(c, "modal.closed", { plugin: m.plugin, modalId: String(p["id"]) });
      }
      return {};
    }
    const i = this.boundInst(c, p);
    if (!i.handlers[0].has(handler) && !i.handlers[1].has(handler)) throw new OpError("EINVAL", "handler is not in the newest or previous tree");
    const action = i.actions.get(handler);
    const value = p["value"];
    const plugin = this.plugin(i.plugin);
    switch (action) {
      case "inc":
        this.counter += 1;
        this.notes.push(`Note ${this.notes.length + 1} at ${70 - this.counter}%`);
        break;
      case "tg":
        if (typeof value !== "boolean") throw new OpError("EINVAL", "onChange expects a boolean");
        this.tg = value;
        break;
      case "bright":
        if (typeof value !== "number") throw new OpError("EINVAL", "onChange expects a number");
        this.bright = value;
        break;
      case "sort":
        this.sort = String(value);
        break;
      case "note":
        if (typeof value === "string" && value.trim()) this.notes.push(value.trim());
        break;
      case "tdp":
        this.setPluginSetting(i.plugin, "tdp", value);
        break;
      case "profile":
        this.setPluginSetting(i.plugin, "profile", value);
        break;
      case "ask": {
        const dialogId = hex(16);
        c.dialogs.set(dialogId, { plugin: i.plugin, kind: "confirm" });
        this.sendPush(c, "dialog.open", { dialogId, plugin: i.plugin, pluginName: plugin.name, kind: "confirm", title: "Delete all notes?", body: "This cannot be undone.", ok: "Delete", destructive: true });
        return {};
      }
      case "modal": {
        const modalId = `m:${this.nextModal++}`;
        c.modals.set(modalId, { plugin: i.plugin, inst: i.inst });
        const done = `h:${this.nextHandler++}`;
        const chips = `h:${this.nextHandler++}`;
        this.modalDone.set(modalId, done);
        this.modalChips.set(modalId, chips);
        const tree = {
          type: "panel",
          title: "Profiles",
          children: [
            { type: "chips", key: "p", value: "balanced", options: [{ value: "balanced", label: "Balanced" }, { value: "performance", label: "Performance" }], onChange: chips },
            { type: "button", key: "done", label: "Done", variant: "primary", onClick: done },
          ],
        };
        this.transcript.push({ kind: "tree", op: `modal ${modalId}`, v: tree });
        this.sendPush(c, "modal.open", { plugin: i.plugin, pluginName: plugin.name, modalId, surface: i.surface, id: i.id, inst: i.inst, tree });
        return {};
      }
      case "toast":
        this.sendPush(c, "toast", { plugin: i.plugin, pluginName: plugin.name, title: "Reminder set", body: "You will be reminded at 20% battery." });
        return {};
      default:
        return {};
    }
    // Re-render after a state change, as the SDK's autoRefresh does.
    setTimeout(() => this.rerender(i.inst), 5);
    return {};
  }

  private readonly modalDone = new Map<string, string>();
  private readonly modalChips = new Map<string, string>();
}

export class OpError extends Error {
  constructor(
    readonly code: string,
    message: string,
  ) {
    super(message);
  }
}
