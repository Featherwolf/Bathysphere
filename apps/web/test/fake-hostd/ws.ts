// SPDX-License-Identifier: GPL-2.0-or-later
/**
 * A minimal RFC 6455 WebSocket server for the fake hostd (no dependencies): the upgrade
 * handshake, masked client frames, fragmentation, ping/pong, close, and a 1 MiB message limit
 * (hostd's MAX_CLIENT_MESSAGE_BYTES). Tests can also drop a connection without a close frame, as
 * a crashed hostd or a lost network would.
 */
import { createHash } from "node:crypto";
import type { IncomingMessage } from "node:http";
import type { Duplex } from "node:stream";

const GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
export const MAX_MESSAGE_BYTES = 1024 * 1024;

export function acceptKey(key: string): string {
  return createHash("sha1").update(key + GUID).digest("base64");
}

function hasToken(v: string | string[] | undefined, token: string): boolean {
  const all = Array.isArray(v) ? v.join(",") : (v ?? "");
  return all.split(",").some((t) => t.trim().toLowerCase() === token);
}

/** Is `req` a valid WebSocket upgrade request? */
export function isUpgrade(req: IncomingMessage): boolean {
  return (
    req.method === "GET" &&
    hasToken(req.headers.upgrade, "websocket") &&
    hasToken(req.headers.connection, "upgrade") &&
    req.headers["sec-websocket-version"] === "13" &&
    typeof req.headers["sec-websocket-key"] === "string"
  );
}

export function refuseUpgrade(socket: Duplex, status: number, reason: string): void {
  socket.end(`HTTP/1.1 ${status} ${reason}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n`);
}

export class WsConn {
  onMessage: (text: string) => void = () => undefined;
  onClose: () => void = () => undefined;
  private buf = Buffer.alloc(0);
  private fragments: Buffer[] = [];
  private fragOpcode = 0;
  private closed = false;

  constructor(private readonly socket: Duplex) {
    socket.on("data", (d: Buffer) => this.onData(d));
    socket.on("close", () => this.finish());
    socket.on("error", () => this.finish());
  }

  /** Accept the upgrade, selecting `protocol` (one the client offered) when given. */
  static accept(req: IncomingMessage, socket: Duplex, protocol?: string): WsConn {
    const key = String(req.headers["sec-websocket-key"]);
    socket.write(
      "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n" +
        `Sec-WebSocket-Accept: ${acceptKey(key)}\r\n` +
        (protocol !== undefined ? `Sec-WebSocket-Protocol: ${protocol}\r\n` : "") +
        "\r\n",
    );
    return new WsConn(socket);
  }

  get isOpen(): boolean {
    return !this.closed;
  }

  send(text: string): void {
    if (this.closed) return;
    this.writeFrame(0x1, Buffer.from(text, "utf8"));
  }

  close(code = 1000, reason = ""): void {
    if (this.closed) return;
    const r = Buffer.from(reason, "utf8");
    const p = Buffer.alloc(2 + r.length);
    p.writeUInt16BE(code, 0);
    r.copy(p, 2);
    this.writeFrame(0x8, p);
    this.socket.end();
    this.finish();
  }

  /** Drop the TCP connection without a close frame. */
  terminate(): void {
    this.socket.destroy();
    this.finish();
  }

  private finish(): void {
    if (this.closed) return;
    this.closed = true;
    this.onClose();
  }

  private writeFrame(opcode: number, payload: Buffer): void {
    const len = payload.length;
    let head: Buffer;
    if (len < 126) {
      head = Buffer.from([0x80 | opcode, len]);
    } else if (len < 65536) {
      head = Buffer.alloc(4);
      head[0] = 0x80 | opcode;
      head[1] = 126;
      head.writeUInt16BE(len, 2);
    } else {
      head = Buffer.alloc(10);
      head[0] = 0x80 | opcode;
      head[1] = 127;
      head.writeBigUInt64BE(BigInt(len), 2);
    }
    this.socket.write(Buffer.concat([head, payload]));
  }

  private onData(d: Buffer): void {
    this.buf = Buffer.concat([this.buf, d]);
    for (;;) {
      if (this.buf.length < 2) return;
      const b0 = this.buf[0]!;
      const b1 = this.buf[1]!;
      const fin = (b0 & 0x80) !== 0;
      const opcode = b0 & 0x0f;
      const masked = (b1 & 0x80) !== 0;
      let len = b1 & 0x7f;
      let off = 2;
      if (len === 126) {
        if (this.buf.length < 4) return;
        len = this.buf.readUInt16BE(2);
        off = 4;
      } else if (len === 127) {
        if (this.buf.length < 10) return;
        const big = this.buf.readBigUInt64BE(2);
        if (big > BigInt(MAX_MESSAGE_BYTES)) return this.close(1009, "too big");
        len = Number(big);
        off = 10;
      }
      if (!masked) return this.close(1002, "client frames must be masked");
      if (len > MAX_MESSAGE_BYTES) return this.close(1009, "too big");
      if (this.buf.length < off + 4 + len) return;
      const mask = this.buf.subarray(off, off + 4);
      const payload = Buffer.from(this.buf.subarray(off + 4, off + 4 + len));
      for (let i = 0; i < payload.length; i++) payload[i] = payload[i]! ^ mask[i % 4]!;
      this.buf = this.buf.subarray(off + 4 + len);
      if (opcode === 0x8) {
        this.close(1000, "");
        return;
      }
      if (opcode === 0x9) {
        this.writeFrame(0xa, payload);
        continue;
      }
      if (opcode === 0xa) continue;
      if (opcode === 0x1 || opcode === 0x2) {
        this.fragOpcode = opcode;
        this.fragments = [payload];
      } else if (opcode === 0x0) {
        this.fragments.push(payload);
      } else {
        return this.close(1002, "bad opcode");
      }
      const total = this.fragments.reduce((n, f) => n + f.length, 0);
      if (total > MAX_MESSAGE_BYTES) return this.close(1009, "too big");
      if (fin) {
        const msg = Buffer.concat(this.fragments);
        this.fragments = [];
        if (this.fragOpcode === 0x1) this.onMessage(msg.toString("utf8"));
      }
    }
  }
}
