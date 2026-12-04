# SPDX-License-Identifier: MIT
"""Runs a Decky plugin's Python backend, unchanged, in Bathysphere's native sandbox (SPEC §5.5).

`bathys-sandbox --native` starts `python -I -S -B -X utf8 /app/decky/bridge.py` with an empty
environment. The bridge speaks the §5.2 envelope on stdin and stdout, starting with

    {"t":"init","env":{"HOME":..,"USER":..,"DECKY_USER":..,..},"api_version":1,"backend":"main.py",
     "programs":[..],"actions":{"<id>":["/usr/bin/systemctl","restart","x.service"]}}

`env` holds HOME, USER and the DECKY_* values except DECKY_VERSION, which the stand-ins set;
`api_version` is plugin.json's (absent for none); `backend` and `programs` are the manifest's; `actions`
maps each declared action to its command line. `{"t":"shutdown","uninstall":true}` also runs
`_uninstall`. A `decky.call` reply over the inline rule goes as `{"t":"part","id","data"}` lines whose
data joins to the value's JSON text, then the reply with `"v":null`.
"""
import asyncio
import base64
import bisect
import codecs
import concurrent.futures
import copy
import importlib.machinery
import importlib.util
import inspect
import io
import itertools
import json
import logging
import os
import subprocess
import sys
import threading
import time

DIR = os.path.dirname(os.path.abspath(__file__))  # /app/decky
sys.path.append(DIR)  # the stand-ins, ahead of the plugin's own modules
from bathys_unicode import CONTROL_RANGES  # noqa: E402

INLINE = 768 << 10  # §5.2's inline rule in encoded bytes, also the longest part line
REPLY_MAX = 16 << 20  # §5.5: the longest decky.call reply, sent in parts
NEST = 128  # §5.2: the arrays and objects a line nests at most, its envelope included
# SPEC Conventions' control characters by bathys-proto's tables, not the interpreter's Unicode version: a code point is
# one when an odd number of these bounds are at or below it.
CONTROL = [b for lo, hi in CONTROL_RANGES for b in (lo, hi + 1)]
FILES = os.path.join(os.path.dirname(DIR), "files")  # /app/files: the plugin's files/, read only (§5.1)

IDS, WAITING, TASKS, LOCK = itertools.count(), {}, set(), threading.Lock()
ACTIONS = {}  # a declared action's command line, also with its program's basename (§5.5 Root) -> its id
READY, STOPPING, PLUGIN, LEGACY, LOOP, EXEC = asyncio.Event(), None, None, False, None, asyncio.create_subprocess_exec
SAVE = True  # until net.fetch refuses saveTo, as it does without files.plugin (§5.5 Network)

# The protocol keeps the first stdin and stdout; plugin code, C extensions and programs get /dev/null
# and stderr, so nothing they print reaches it.
IN, OUT = os.fdopen(os.dup(0), "rb"), os.fdopen(os.dup(1), "wb")
with open(os.devnull, "rb") as null:
    os.dup2(null.fileno(), 0)
os.dup2(2, 1)
codecs.register_error("fffd", lambda e: (b"\xef\xbf\xbd" * (e.end - e.start), e.end))  # U+FFFD in UTF-8


class HostError(Exception):
    """hostd's error answer to a broker call (§5.2 codes)."""

    def __init__(self, code, message):
        super().__init__(f"{code}: {message}")
        self.code = code


def encode(value):
    """Compact JSON in UTF-8, lone surrogates as U+FFFD and no NaN, as every §5.2 line must be."""
    return json.dumps(value, ensure_ascii=False, separators=(",", ":"), allow_nan=False).encode("utf-8", "fffd")


def write(lines):
    with LOCK:
        OUT.writelines(lines)
        OUT.flush()


def line(head, value):
    """head, value's JSON and "}": a line whose payload keeps to the inline rule, else EQUOTA and nothing sent."""
    data = encode(value)
    if len(data) > INLINE:
        raise HostError("EQUOTA", f"{len(data)} bytes inline, over the {INLINE} a line carries")
    return head + data + b"}\n"


def call(method, params):
    """Sends a broker call (§5.3); returns a Future of hostd's result message."""
    id = next(IDS)
    data = line(b'{"t":"call","id":%d,"m":%s,"p":' % (id, encode(method)), params)
    WAITING[id] = result = concurrent.futures.Future()
    result.set_running_or_notify_cancel()  # so a cancelled await cannot cancel it before the reader sets it
    write([data])
    return result


def depth(value):
    """How deeply value nests arrays and objects."""
    if isinstance(value, dict):
        value = value.values()
    elif not isinstance(value, (list, tuple)):
        return 0
    return 1 + max((depth(v) for v in value if isinstance(v, (dict, list, tuple))), default=0)


def emit(event, args):
    if not isinstance(event, str) or not 1 <= len(event) <= 256 or any(bisect.bisect_right(CONTROL, ord(c)) % 2 for c in event):
        raise HostError("EINVAL", "an event name is 1 to 256 characters without control characters")
    data = line(b'{"t":"emit","event":%s,"args":' % encode(event), list(args))
    if depth(args) > NEST - 2:  # the invoke hostd delivers them in adds its envelope and p
        raise HostError("EINVAL", f"the args nest {depth(args)} arrays and objects, over the {NEST - 2} an event carries")
    write([data])


def error(id, code, message):
    # Cut to keep the inline rule: a character escapes to at most 6 bytes.
    write([b'{"t":"reply","id":%d,"ok":false,"e":%s}\n' % (id, encode({"code": code, "message": message[:INLINE // 6]}))])


def reply(id, data):
    """A decky.call result (§5.5): inline within the rule, else part lines then the reply, up to 16 MiB."""
    if len(data) <= INLINE:
        write([b'{"t":"reply","id":%d,"ok":true,"v":' % id, data, b"}\n"])
    elif len(data) > REPLY_MAX:
        error(id, "EQUOTA", f"the reply is {len(data)} bytes, over {REPLY_MAX}")
    else:
        write([*parts(id, data), b'{"t":"reply","id":%d,"ok":true,"v":null}\n' % id])


def parts(id, text):
    """Part lines of at most INLINE bytes whose data, joined, is the JSON text; cut between UTF-8 characters."""
    head = b'{"t":"part","id":%d,"data":"' % id
    room, i = INLINE - len(head) - 2, 0
    while i < len(text):
        j = min(i + room, len(text))
        while (over := j - i + text.count(b'"', i, j) + text.count(b"\\", i, j) - room) > 0:  # escaping doubles " and \
            j -= (over + 1) // 2
        while j < len(text) and 0x80 <= text[j] < 0xC0:
            j -= 1
        yield head + text[i:j].replace(b"\\", b"\\\\").replace(b'"', b'\\"') + b'"}\n'
        i = j


def read():
    """Reader thread: a result reaches its call at once, even while plugin code blocks the loop."""
    for raw in IN:
        msg = json.loads(raw)
        if msg["t"] == "result":
            WAITING.pop(msg["id"]).set_result(msg)
        else:
            LOOP.call_soon_threadsafe(handle, msg)
    LOOP.call_soon_threadsafe(handle, {"t": "shutdown"})


def handle(msg):
    global STOPPING
    if msg["t"] == "invoke":
        spawn(invoke(msg))
    elif msg["t"] == "shutdown" and not STOPPING:
        STOPPING = spawn(stop(msg.get("uninstall", False)))


def spawn(coro):
    """A task the loop keeps until it is done."""
    task = LOOP.create_task(coro)
    TASKS.add(task)
    task.add_done_callback(TASKS.discard)
    return task


async def invoke(msg):
    """decky.call {method, args?} | {method, kwargs} (§5.5); there is no timeout."""
    await READY.wait()
    p = msg["p"]
    try:
        fn = getattr(PLUGIN, p["method"], None)
        if not callable(fn):
            return error(msg["id"], "ENOENT", f"the plugin has no method {p['method']}")
        res = fn(*([PLUGIN] if LEGACY else []), *p.get("args", []), **p.get("kwargs", {}))
        data = encode(res := await res if inspect.isawaitable(res) else res)
        if depth(res) >= NEST:  # the reply's envelope adds one
            raise ValueError(f"the value nests {depth(res)} arrays and objects, over the {NEST - 1} a reply carries")
    except (Exception, asyncio.CancelledError) as e:
        return error(msg["id"], "EPLUGIN", f"{type(e).__name__}: {e}")
    reply(msg["id"], data)


async def hook(name, timeout=None):
    """Runs a lifecycle method if the plugin has it; a failure or timeout goes to the plugin's log."""
    try:
        fn = getattr(PLUGIN, name, None)
        res = fn and fn(*([PLUGIN] if LEGACY else []))
        if inspect.isawaitable(res):
            await asyncio.wait_for(res, timeout)
    except Exception:
        logging.exception(f"{name} failed")


async def stop(uninstall):
    """Stop runs _unload (2 s), and on uninstall then _uninstall (2 s)."""
    await hook("_unload", 2)
    if uninstall:
        await hook("_uninstall", 2)
    os._exit(0)


def no_programs():
    """§5.1: with no programs declared, starting one fails with ENOENT, so the plugin finds it not installed."""
    import ctypes
    import struct

    allow, enoent, enosys = 0x7FFF0000, 0x00050002, 0x00050026  # SECCOMP_RET_ALLOW, SECCOMP_RET_ERRNO | errno
    code = [
        (0x20, 0, 0, 4), (0x15, 1, 0, 0xC000003E), (0x06, 0, 0, allow),  # not x86_64: the sandbox's filter decides
        (0x20, 0, 0, 0), (0x15, 7, 0, 59), (0x15, 6, 0, 322), (0x15, 5, 0, 57), (0x15, 4, 0, 58),  # execve(at), (v)fork
        (0x15, 5, 0, 435),  # clone3 fails with ENOSYS, as in the sandbox's filter, so a thread starts with clone
        (0x15, 0, 3, 56), (0x20, 0, 0, 16), (0x45, 1, 0, 0x10000),  # clone, unless it makes a thread (CLONE_THREAD)
        (0x06, 0, 0, enoent), (0x06, 0, 0, allow), (0x06, 0, 0, enosys),
    ]
    filt = ctypes.create_string_buffer(b"".join(struct.pack("HBBI", *c) for c in code))
    libc = ctypes.CDLL(None, use_errno=True)
    libc.prctl(38, 1, 0, 0, 0)  # PR_SET_NO_NEW_PRIVS, which a filter needs: the sandbox has set it already
    if libc.prctl(22, 2, struct.pack("HxxxxxxP", len(code), ctypes.addressof(filt)), 0, 0):  # PR_SET_SECCOMP
        raise OSError(ctypes.get_errno(), "seccomp filter")


def action_for(args):
    """The id of the declared action whose command line args is (§5.5 Root), or None."""
    return ACTIONS.get(tuple(map(os.fsdecode, [args] if isinstance(args, (str, bytes, os.PathLike)) else args)))


def ran(msg):
    """An actions.run result as its process's (exit code, stdout, stderr); an error ends it with 126."""
    if not msg["ok"]:
        return 126, b"", f'{msg["e"]["code"]}: {msg["e"]["message"]}\n'.encode()
    return msg["v"]["code"], msg["v"]["stdout"].encode(), msg["v"]["stderr"].encode()


def outputs(out, err, stdout, stderr):
    """The process's (stdout, stderr) where they are PIPEs; other output goes where a child's would."""
    if stderr == subprocess.STDOUT:
        out, err, stderr = out + err, b"", subprocess.DEVNULL
    for data, target, fd in ((out, stdout, 1), (err, stderr, 2)):
        if target not in (subprocess.PIPE, subprocess.DEVNULL):
            os.write(fd if target is None else target if isinstance(target, int) else target.fileno(), data)
    return out if stdout == subprocess.PIPE else None, err if stderr == subprocess.PIPE else None


class Popen(subprocess.Popen):
    """subprocess.Popen, where a declared action's command line runs as that action."""

    def __init__(self, args, *rest, **kw):
        id = None if kw.get("shell") else action_for(args)
        if id is None:
            return super().__init__(args, *rest, **kw)
        self.args, self.pid, self.stdin = args, None, None
        self.returncode, out, err = ran(call("actions.run", {"id": id}).result())
        text = kw.get("text") or kw.get("universal_newlines") or kw.get("encoding") or kw.get("errors")
        self.stdout, self.stderr = (
            None if b is None else io.TextIOWrapper(io.BytesIO(b), kw.get("encoding"), kw.get("errors")) if text
            else io.BytesIO(b) for b in outputs(out, err, kw.get("stdout"), kw.get("stderr")))

    def communicate(self, input=None, timeout=None):
        if self.pid is not None:
            return super().communicate(input, timeout)
        return tuple(s and s.read() for s in (self.stdout, self.stderr))


async def create_subprocess_exec(program, *args, stdin=None, stdout=None, stderr=None, **kw):
    """asyncio's create_subprocess_exec, where a declared action's command line runs as that action."""
    id = action_for((program, *args))
    if id is None:
        return await EXEC(program, *args, stdin=stdin, stdout=stdout, stderr=stderr, **kw)
    return Ran(*ran(await asyncio.wrap_future(call("actions.run", {"id": id}))), stdout, stderr)


class Ran:
    """The asyncio Process of a declared action that has run."""

    def __init__(self, code, out, err, stdout, stderr):
        self.pid, self.stdin, self.returncode = None, None, code
        self.stdout, self.stderr = (None if b is None else reader(b) for b in outputs(out, err, stdout, stderr))

    async def wait(self):
        return self.returncode

    async def communicate(self, input=None):
        return tuple([s and await s.read() for s in (self.stdout, self.stderr)])

    def kill(self, *_):  # it has ended
        pass

    terminate = send_signal = kill


def reader(data):
    r = asyncio.StreamReader()
    r.feed_data(data)
    r.feed_eof()
    return r


def fetch_params(url, method, headers, body, timeout):
    """net.fetch params (§5.4) for a request of a plugin's HTTP client; its TLS settings play no part.
    No timeout, or a longer one, becomes the longest net.fetch allows."""
    t = timeout if isinstance(timeout, (int, float)) and timeout > 0 else 30
    p = {"url": url, "method": method, "headers": {k.lower(): str(v) for k, v in headers}, "timeoutMs": int(min(t, 30) * 1000)}
    if body is not None:
        p.update(body=base64.b64encode(body.encode() if isinstance(body, str) else body).decode(), bodyEncoding="base64")
    return p


def fetched(msg):
    """A net.fetch result as (status, headers, body bytes); HostError for an error."""
    if not msg["ok"]:
        raise HostError(msg["e"]["code"], msg["e"]["message"])
    v = msg["v"]
    return v["status"], v["headers"], base64.b64decode(v["body"]) if v["bodyEncoding"] == "base64" else v["body"].encode()


def fetch(params):
    """A net.fetch for the HTTP shims (§5.5 Network), as fetched() gives it. The body comes through a file in files/
    (saveTo), read at FILES and deleted, again after ERATE (the plugin's calls share one rate limit), so one over the
    inline rule reaches the plugin too and none stays behind. Without files.plugin, net.fetch refuses saveTo before
    it sends anything (EPERM), and the bodies come inline from then on."""
    global SAVE
    if SAVE:
        path = f"fetched/{next(IDS)}"
        msg = call("net.fetch", {**params, "saveTo": path}).result()
        if msg["ok"]:
            with open(os.path.join(FILES, path), "rb") as f:
                body = f.read()
            while not (d := call("fs.delete", {"path": path}).result())["ok"] and d["e"]["code"] == "ERATE":
                time.sleep(0.05)
            return msg["v"]["status"], msg["v"]["headers"], body
        if msg["e"]["code"] != "EPERM":
            raise HostError(msg["e"]["code"], msg["e"]["message"])
    msg = call("net.fetch", params).result()
    SAVE = SAVE and not msg["ok"] and msg["e"]["code"] == "EPERM"  # else only saveTo was refused: no files.plugin
    return fetched(msg)


def message(headers):
    """Headers as http.client gives them, names matched case-insensitively."""
    import http.client

    m = http.client.HTTPMessage()
    for k, v in headers.items():
        m[k] = v
    return m


def reason(status):
    import http.client

    return http.client.responses.get(status, "")


def patch_urllib(request):
    """urllib.request (§5.5 Network): https and http go to net.fetch, and urllib follows each redirect with
    a new one, which hostd checks again."""

    def open_(handler, req):
        try:
            status, headers, body = fetch(fetch_params(req.full_url, req.get_method(), req.header_items(), req.data, req.timeout))
        except HostError as e:
            raise request.URLError(e) from None
        r = request.addinfourl(io.BytesIO(body), message(headers), req.full_url, status)
        r.msg = r.reason = reason(status)
        return r

    request.HTTPSHandler.https_open = request.HTTPHandler.http_open = open_


def patch_requests(adapters):
    """requests' HTTPAdapter (§5.5 Network), in the plugin's own copy: each request, redirects included, is a net.fetch."""

    def send(self, request, stream=False, timeout=None, verify=True, cert=None, proxies=None):
        try:
            status, headers, body = fetch(fetch_params(request.url, request.method, request.headers.items(), request.body,
                                                       timeout[-1] if isinstance(timeout, tuple) else timeout))
        except HostError as e:
            raise (adapters.ConnectTimeout if e.code == "ETIMEDOUT" else adapters.ConnectionError)(e, request=request) from None
        r = adapters.Response()
        r.status_code, r.headers, r.raw, r.reason = status, adapters.CaseInsensitiveDict(headers), io.BytesIO(body), reason(status)
        r.url, r.request, r.connection, r.encoding = request.url, request, self, adapters.get_encoding_from_headers(r.headers)
        return r

    adapters.HTTPAdapter.send = send


class Patcher:
    """A meta path finder that patches urllib.request and requests.adapters as the plugin first imports them."""

    PATCHES = {"urllib.request": patch_urllib, "requests.adapters": patch_requests}

    def find_spec(self, name, path, target=None):
        patch = self.PATCHES.get(name)
        spec = patch and importlib.machinery.PathFinder.find_spec(name, path)
        if spec:
            spec.loader = copy.copy(spec.loader)  # a zip's importer also loads the zip's other modules
            load = spec.loader.exec_module
            spec.loader.exec_module = lambda module: (load(module), patch(module))
        return spec


def main():
    global LOOP, PLUGIN, LEGACY
    init = json.loads(IN.readline())
    os.environ.update(init["env"])
    if not init.get("programs"):
        no_programs()
    for id, argv in init.get("actions", {}).items():
        ACTIONS[tuple(argv)] = id
        if os.path.dirname(argv[0]) in ("/usr/bin", "/usr/sbin"):
            ACTIONS[(os.path.basename(argv[0]), *argv[1:])] = id
    plugin_dir = os.environ["DECKY_PLUGIN_DIR"]
    os.chdir(plugin_dir)
    # The stand-ins win over a vendored aiohttp, and nothing shadows the standard library.
    sys.path += [plugin_dir, os.path.join(plugin_dir, "py_modules")]
    sys.meta_path.insert(0, Patcher())
    subprocess.Popen = Popen
    asyncio.create_subprocess_exec = asyncio.subprocess.create_subprocess_exec = create_subprocess_exec
    LOOP = asyncio.new_event_loop()
    asyncio.set_event_loop(LOOP)
    import decky

    sys.modules["decky_plugin"] = decky
    threading.Thread(target=read, daemon=True).start()
    path = os.path.join(plugin_dir, init["backend"])
    spec = importlib.util.spec_from_file_location(os.path.splitext(os.path.basename(path))[0], path)
    module = sys.modules[spec.name] = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    LEGACY = (init.get("api_version") or 0) < 1  # api_version 0 or none: the class itself is self
    PLUGIN = module.Plugin if LEGACY else module.Plugin()
    LOOP.run_until_complete(hook("_migration"))
    write([b'{"t":"ready"}\n'])
    spawn(hook("_main"))
    READY.set()
    LOOP.run_forever()


if __name__ == "__main__":
    main()
