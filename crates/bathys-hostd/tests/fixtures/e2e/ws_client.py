# SPDX-License-Identifier: GPL-2.0-or-later
"""A second, independent hostd client for tests/e2e_daemon.rs (Python standard library only).

It speaks HTTP/1.1 and RFC 6455 WebSocket over hostd's unix socket and runs one install-to-click
flow as a trusted Home client, timing each step, then prints one JSON object on stdout:

    python3 -I ws_client.py <hostd.sock> <plugin.bpk> <plugin id>

The test runs it as hostd's own (unprivileged) uid: the socket accepts only that uid.
"""

import base64
import hashlib
import json
import os
import socket
import struct
import sys
import time

GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"


class Ws:
    def __init__(self, path):
        self.s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.s.settimeout(30)
        self.s.connect(path)
        key = base64.b64encode(os.urandom(16)).decode()
        self.s.sendall(
            (
                "GET /api/ws HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
                f"Sec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
            ).encode()
        )
        buf = b""
        while b"\r\n\r\n" not in buf:
            chunk = self.s.recv(4096)
            if not chunk:
                raise RuntimeError("connection closed during the upgrade")
            buf += chunk
        head, self.buf = buf.split(b"\r\n\r\n", 1)
        if not head.startswith(b"HTTP/1.1 101"):
            raise RuntimeError(f"upgrade refused: {head!r}")
        accept = base64.b64encode(hashlib.sha1((key + GUID).encode()).digest())
        if accept not in head:
            raise RuntimeError("bad Sec-WebSocket-Accept")
        self.next_id = 1
        self.pushes = []

    def _exact(self, n):
        while len(self.buf) < n:
            chunk = self.s.recv(65536)
            if not chunk:
                raise RuntimeError("connection closed")
            self.buf += chunk
        out, self.buf = self.buf[:n], self.buf[n:]
        return out

    def _send_frame(self, opcode, payload):
        mask = os.urandom(4)
        n = len(payload)
        head = bytearray([0x80 | opcode])
        if n < 126:
            head.append(0x80 | n)
        elif n < 65536:
            head.append(0x80 | 126)
            head += struct.pack(">H", n)
        else:
            head.append(0x80 | 127)
            head += struct.pack(">Q", n)
        head += mask
        self.s.sendall(bytes(head) + bytes(b ^ mask[i % 4] for i, b in enumerate(payload)))

    def message(self):
        """The next text message (pings answered, fragments joined)."""
        parts = []
        while True:
            b0, b1 = self._exact(2)
            opcode, n = b0 & 0x0F, b1 & 0x7F
            if b1 & 0x80:
                raise RuntimeError("the server masked a frame")
            if n == 126:
                (n,) = struct.unpack(">H", self._exact(2))
            elif n == 127:
                (n,) = struct.unpack(">Q", self._exact(8))
            payload = self._exact(n)
            if opcode == 0x9:
                self._send_frame(0xA, payload)
                continue
            if opcode == 0x8:
                raise RuntimeError("the server closed the connection")
            if opcode in (0x1, 0x0):
                parts.append(payload)
                if b0 & 0x80:
                    return json.loads(b"".join(parts))

    def request(self, op, p):
        i = self.next_id
        self.next_id += 1
        self._send_frame(0x1, json.dumps({"id": i, "op": op, "p": p}).encode())
        while True:
            m = self.message()
            if "ev" in m:
                self.pushes.append(m)
            elif m.get("id") == i:
                if not m["ok"]:
                    raise RuntimeError(f"{op}: {m['e']['code']}: {m['e']['message']}")
                return m["v"]

    def push(self, ev, pred, timeout):
        deadline = time.monotonic() + timeout
        while True:
            for k, m in enumerate(self.pushes):
                if m["ev"] == ev and pred(m["p"]):
                    return self.pushes.pop(k)
            if time.monotonic() > deadline:
                raise RuntimeError(f"no {ev} push within {timeout} s")
            self.s.settimeout(max(0.05, deadline - time.monotonic()))
            try:
                m = self.message()
            except socket.timeout:
                continue
            finally:
                self.s.settimeout(30)
            if "ev" in m:
                self.pushes.append(m)


def node(tree, key):
    if tree.get("key") == key:
        return tree
    for c in tree.get("children", []):
        n = node(c, key)
        if n is not None:
            return n
    return None


def ms(t):
    return round((time.monotonic() - t) * 1000.0, 1)


def main():
    sock, bpk, plugin = sys.argv[1:4]
    out = {}
    t = time.monotonic()
    ws = Ws(sock)
    out["hello"] = ws.request("hello", {"client": "home", "version": "e2e-python"})
    out["connect_hello_ms"] = ms(t)
    ws.request("settings.set", {"key": "developerMode", "value": True})
    t = time.monotonic()
    consent = ws.request("install.start", {"source": "file", "path": bpk})
    out["consent"] = {k: consent[k] for k in ("source", "sha256", "permissions")}
    time.sleep(1.1)
    ws.request("consent.answer", {"consentId": consent["consentId"], "accept": True})
    out["install_ms"] = ms(t)
    t = time.monotonic()
    opened = ws.request("surface.open", {"plugin": plugin, "surface": "panel", "id": "main", "ctx": {}})
    out["first_open_ms"] = ms(t)
    tree = opened["tree"]
    out["clicks_before"] = node(tree, "clicks")["text"]
    t = time.monotonic()
    handler = node(tree, "click")["onClick"]
    ws.request(
        "ui.event",
        {"plugin": plugin, "surface": "panel", "id": "main", "inst": opened["inst"], "handler": handler},
    )
    pushed = ws.push(
        "surface.tree",
        lambda p: p["plugin"] == plugin and (node(p["tree"], "clicks") or {}).get("text") == "clicks 1",
        20,
    )
    out["click_to_tree_ms"] = ms(t)
    out["clicks_after"] = node(pushed["p"]["tree"], "clicks")["text"]
    entry = [e for e in ws.request("plugins.list", {}) if e["id"] == plugin][0]
    out["state"] = entry["state"]
    out["isolation"] = ws.request("health", {})["isolation"]
    print(json.dumps(out))


if __name__ == "__main__":
    main()
