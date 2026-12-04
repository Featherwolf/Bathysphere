# SPDX-License-Identifier: MIT
"""Plays hostd for the bridge in tests: starts it on a fixture plugin, speaks the §5.2 envelope, checks
every line it writes and answers its broker calls from a stub."""
import base64
import json
import os
import subprocess
import sys
import textwrap
import threading
import time

import pytest

HERE = os.path.dirname(os.path.abspath(__file__))
BRIDGE = os.path.join(os.path.dirname(HERE), "bridge.py")
INLINE, LINE_MAX = 768 << 10, 1 << 20


class Refused(Exception):
    """An error answer, Refused(code, message): the bridge's to a call, or a stub broker's."""


def response(status=200, body=b"", headers=None):
    """A net.fetch result."""
    return {"status": status, "headers": headers or {}, "body": base64.b64encode(body).decode(), "bodyEncoding": "base64"}


def refuse(method, params):
    raise Refused("ENOTSUP", method)


class Bridge:
    """files: the plugin holds files.plugin, so net.fetch takes saveTo; its files/ is self.files, which the bridge
    reads as /app/files beside /app/decky (tmp/app here, its decky a link to the bridge's directory)."""

    def __init__(self, tmp, plugin, api_version=1, programs=(), actions=None, broker=refuse, env=None, files=False):
        self.dirs = {k: str(tmp / k) for k in ("settings", "runtime", "logs")}
        for d in self.dirs.values():
            os.makedirs(d, exist_ok=True)
        self.files = files and str(tmp / "app" / "files")
        os.makedirs(tmp / "app" / "files", exist_ok=True)
        if not os.path.exists(tmp / "app" / "decky"):
            os.symlink(os.path.dirname(BRIDGE), tmp / "app" / "decky")
        self.env = {
            "HOME": "/home/deck", "USER": "deck", "DECKY_USER": "deck", "DECKY_USER_HOME": "/home/deck",
            "DECKY_HOME": "/home/deck/homebrew", "DECKY_PLUGIN_DIR": os.path.join(HERE, "plugins", plugin),
            "DECKY_PLUGIN_NAME": f"Fixture {plugin}", "DECKY_PLUGIN_VERSION": "1.2.3", "DECKY_PLUGIN_AUTHOR": "Tests",
            "DECKY_PLUGIN_SETTINGS_DIR": self.dirs["settings"], "DECKY_PLUGIN_RUNTIME_DIR": self.dirs["runtime"],
            "DECKY_PLUGIN_LOG_DIR": self.dirs["logs"], "DECKY_PLUGIN_LOG": os.path.join(self.dirs["logs"], "plugin.log"),
            **(env or {}),
        }
        init = {"t": "init", "env": self.env, "backend": "main.py", "programs": list(programs), "actions": actions or {}}
        if api_version is not None:
            init["api_version"] = api_version
        self.broker, self.calls, self.msgs, self.lines, self.stderr, self.id = broker, [], [], [], [], 0
        self.cond = threading.Condition()
        bridge = str(tmp / "app" / "decky" / "bridge.py")
        self.proc = subprocess.Popen([sys.executable, "-I", "-S", "-B", "-X", "utf8", bridge], env={},
                                     stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        threading.Thread(target=self._read, daemon=True).start()
        threading.Thread(target=lambda: self.stderr.extend(self.proc.stderr), daemon=True).start()
        self.send(init)

    def send(self, msg):
        self.proc.stdin.write(json.dumps(msg).encode() + b"\n")
        self.proc.stdin.flush()

    def _read(self):
        parts = {}
        for raw in self.proc.stdout:
            self.lines.append(raw)  # checked when the test ends
            msg = json.loads(raw.decode("utf-8"))  # strict UTF-8: a lone surrogate fails here
            if msg["t"] == "call":
                self.calls.append(msg)
                self._answer(msg)
            elif msg["t"] == "part":
                parts.setdefault(msg["id"], []).append(msg["data"])
            else:
                if msg["t"] == "reply" and msg["id"] in parts:
                    msg["final"], msg["v"] = msg["v"], json.loads("".join(parts.pop(msg["id"])))
                with self.cond:
                    self.msgs.append(msg)
                    self.cond.notify_all()

    def _answer(self, msg):
        try:
            v = self._hostd(msg["m"], msg["p"])
        except Refused as e:
            return self.send({"t": "result", "id": msg["id"], "ok": False, "e": {"code": e.args[0], "message": e.args[1]}})
        self.send({"t": "result", "id": msg["id"], "ok": True, "v": v})

    def _hostd(self, method, p):
        """What hostd adds to the stub's net.fetch (§5.4): the inline rule, saveTo (EPERM before anything is sent,
        without files.plugin) and fs.delete in files/, once the stub has taken it (it may refuse it, as ERATE)."""
        if method == "fs.delete" and self.files:
            return self.broker(method, p) or os.remove(os.path.join(self.files, p["path"])) or {}
        if method != "net.fetch":
            return self.broker(method, p)
        if "saveTo" in p and not self.files:
            raise Refused("EPERM", "`saveTo` needs permission `files.plugin`")
        v = self.broker(method, {k: x for k, x in p.items() if k != "saveTo"})
        if "saveTo" not in p:
            if len(json.dumps(v["body"])) - 2 > INLINE:
                raise Refused("EQUOTA", "the response body is over the 768 KiB inline limit; use saveTo")
            return v
        body = base64.b64decode(v["body"]) if v["bodyEncoding"] == "base64" else v["body"].encode()
        os.makedirs(os.path.dirname(path := os.path.join(self.files, p["saveTo"])), exist_ok=True)
        with open(path, "wb") as f:
            f.write(body)
        return {**v, "body": "", "bodyEncoding": "utf8", "saved": {"path": p["saveTo"], "size": len(body)}}

    def expect(self, pred, timeout=10):
        with self.cond:
            if not self.cond.wait_for(lambda: any(map(pred, self.msgs)), timeout):
                raise TimeoutError(f"no such message; stderr: {self.err()[-3000:]}")
            return next(filter(pred, self.msgs))

    def ready(self):
        return self.expect(lambda m: m["t"] == "ready")

    def invoke(self, method, *args, kwargs=None):
        """Sends decky.call (args as callable() sends them, kwargs as callPluginMethod) and returns its id."""
        self.id += 1
        p = {"method": method, "args": list(args)} if kwargs is None else {"method": method, "kwargs": kwargs}
        self.send({"t": "invoke", "id": self.id, "m": "decky.call", "p": p})
        return self.id

    def reply(self, id, timeout=10):
        return self.expect(lambda m: m["t"] == "reply" and m["id"] == id, timeout)

    def result(self, id, timeout=10):
        m = self.reply(id, timeout)
        if m["ok"]:
            return m["v"]
        raise Refused(m["e"]["code"], m["e"]["message"])

    def call(self, method, *args, kwargs=None, timeout=10):
        return self.result(self.invoke(method, *args, kwargs=kwargs), timeout)

    def run(self, src, timeout=10):
        """Runs test code in the plugin with the fixture's `run`: src defines `test(plugin)`."""
        return self.call("run", textwrap.dedent(src), timeout=timeout)

    def stop(self, uninstall=False, timeout=10):
        self.send({"t": "shutdown", "uninstall": True} if uninstall else {"t": "shutdown"})
        return self.proc.wait(timeout)

    def err(self):
        return b"".join(self.stderr).decode(errors="replace")

    def wait_err(self, text, timeout=5):
        end = time.monotonic() + timeout
        while text not in self.err():
            assert time.monotonic() < end, f"{text!r} not on stderr: {self.err()[-3000:]}"
            time.sleep(0.01)

    def read(self, *path):
        with open(os.path.join(*path), encoding="utf-8") as f:
            return f.read()


@pytest.fixture
def bridge(tmp_path):
    """bridge(plugin, **options) starts the bridge on a fixture; every line it wrote is checked at the end."""
    started = []

    def start(plugin="basic", **kw):
        started.append(Bridge(tmp_path, plugin, **kw))
        return started[-1]

    yield start
    for b in started:
        b.proc.kill()
        b.proc.wait()
        for raw in b.lines:
            assert len(raw) <= LINE_MAX + 1 and raw.endswith(b"\n")
            assert json.loads(raw)["t"] != "part" or len(raw) <= INLINE + 1
        assert all(m.get("final") is None for m in b.msgs)  # a reply after parts carries "v":null
