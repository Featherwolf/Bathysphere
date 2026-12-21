# SPDX-License-Identifier: MIT
"""urllib.request, requests and the aiohttp stand-in over a stub net.fetch (SPEC §5.4, §5.5 Network)."""
import base64
import hashlib
import os
import shutil

from host import INLINE, Refused, bridge, response  # noqa: F401 (bridge is a fixture)

JSON = {"content-type": "application/json; charset=utf-8"}
BIG = bytes(range(256)) * (INLINE // 256 + 1)  # over the inline rule, also before base64
ROUTES = {
    "https://api.example.com/big": response(200, BIG, {"content-type": "application/octet-stream"}),
    "https://api.example.com/data?q=1": response(200, b'{"ok": true}', JSON),
    "https://api.example.com/text": response(200, b"plain \xc3\xa9", {"content-type": "text/plain"}),
    "https://api.example.com/old": response(302, headers={"location": "/new"}),
    "https://api.example.com/other": response(303, headers={"location": "/new"}),
    "https://api.example.com/new": response(200, b"moved"),
    "https://api.example.com/missing": response(404, b"nope"),
    "https://blocked.example.com/": Refused("EPERM", "blocked.example.com is not a declared host"),
    "https://slow.example.com/": Refused("ETIMEDOUT", "no answer in 30 s"),
    "http://api.example.com/plain": Refused("EINVAL", "https only"),
}


def web(method, params):
    """A stub net.fetch serving ROUTES; it takes every fs.delete."""
    if method == "fs.delete":
        return None
    assert method == "net.fetch"
    answer = ROUTES[params["url"]]
    if isinstance(answer, Refused):
        raise answer
    return answer


def site():
    """Where the test interpreter's requests and its dependencies are, for the plugin's sys.path."""
    import certifi
    import charset_normalizer
    import idna
    import requests
    import urllib3

    return [os.path.dirname(os.path.dirname(m.__file__)) for m in (requests, urllib3, idna, charset_normalizer, certifi)]


def fetches(b):
    """The net.fetch params hostd took: without files.plugin, the first fetch's saveTo is refused and it goes inline."""
    return [c["p"] for c in b.calls if "saveTo" not in c["p"]]


def test_urllib(bridge):
    b = bridge(broker=web)
    b.ready()
    got = b.run("""
        import json, ssl, sys
        def test(p):
            before = "urllib.request" in sys.modules
            import urllib.error, urllib.request
            insecure = ssl._create_unverified_context()  # ignored: hostd always verifies
            req = urllib.request.Request("https://api.example.com/data?q=1", b"payload", {"X-Key": "k"}, method="PUT")
            with urllib.request.urlopen(req, timeout=60, context=insecure) as r:
                first = [r.status, r.reason, r.headers["Content-Type"], json.load(r)]
            moved = urllib.request.urlopen("https://api.example.com/old", timeout=5).read().decode()
            errors = []
            for url in ("https://api.example.com/missing", "https://blocked.example.com/", "http://api.example.com/plain"):
                try:
                    urllib.request.urlopen(url)
                except urllib.error.HTTPError as e:
                    errors.append([e.code, e.read().decode()])
                except urllib.error.URLError as e:
                    errors.append(str(e.reason))
            return [before, first, moved, errors]
        """)
    assert got == [False, [200, "OK", "application/json; charset=utf-8", {"ok": True}], "moved",
                   [[404, "nope"], "EPERM: blocked.example.com is not a declared host", "EINVAL: https only"]]
    put = fetches(b)[0]
    assert put["method"] == "PUT" and base64.b64decode(put["body"]) == b"payload" and put["timeoutMs"] == 30000
    assert put["headers"]["x-key"] == "k" and put["bodyEncoding"] == "base64"
    assert [f["url"] for f in fetches(b)[1:3]] == ["https://api.example.com/old", "https://api.example.com/new"]
    assert fetches(b)[1]["timeoutMs"] == 5000


def test_requests(bridge, tmp_path):
    import requests

    # requests from a zip, whose one importer loads all its modules: only requests.adapters is patched
    zipped = shutil.make_archive(str(tmp_path / "requests"), "zip", os.path.dirname(requests.__path__[0]), "requests")
    b = bridge(broker=web, env={"FIXTURE_SITE": os.pathsep.join([zipped, *site()])})
    b.ready()
    got = b.run("""
        import os, sys, zipimport
        def test(p):
            before = "requests" in sys.modules
            sys.path += os.environ["FIXTURE_SITE"].split(os.pathsep)
            import requests
            assert isinstance(requests.adapters.__loader__, zipimport.zipimporter)
            r = requests.post("https://api.example.com/data?q=1", json={"a": 1}, timeout=(3, 7), verify=False)
            moved = requests.get("https://api.example.com/old")
            errors = []
            for url in ("https://blocked.example.com/", "https://slow.example.com/"):
                try:
                    requests.get(url)
                except requests.Timeout as e:
                    errors.append(["timeout", isinstance(e, requests.ConnectionError)])
                except requests.ConnectionError as e:
                    errors.append(str(e))
            return [before, r.status_code, r.reason, r.headers["CONTENT-TYPE"], r.json(), moved.text,
                    [h.status_code for h in moved.history], moved.url, errors,
                    requests.get("https://api.example.com/missing").status_code]
        """)
    assert got == [False, 200, "OK", "application/json; charset=utf-8", {"ok": True}, "moved", [302],
                   "https://api.example.com/new", ["EPERM: blocked.example.com is not a declared host", ["timeout", True]], 404]
    post = fetches(b)[0]
    assert post["method"] == "POST" and base64.b64decode(post["body"]) == b'{"a": 1}' and post["timeoutMs"] == 7000
    assert post["headers"]["content-type"] == "application/json"


def test_aiohttp(bridge):
    b = bridge(broker=web)
    b.ready()
    got = b.run("""
        import asyncio, aiohttp
        async def test(p):
            out = []
            timeout, connector = aiohttp.ClientTimeout(total=5), aiohttp.TCPConnector(ssl=False, limit=4)
            async with aiohttp.ClientSession(headers={"User-Agent": "fixture"}, timeout=timeout, connector=connector) as s:
                async with s.get("https://api.example.com/data", params={"q": 1}, ssl=False) as r:
                    out.append([r.status, r.reason, r.headers.get("Content-Type"), r.content_type, await r.json(),
                                await r.text(), (await r.read()).decode()])
                r = await s.post("https://api.example.com/data?q=1", json={"a": 1}, auth=aiohttp.BasicAuth("me", "pw"))
                out.append(await r.json())
                r = await s.post("https://api.example.com/old", data="form")  # 302 to a POST: on with a GET
                out.append([r.status, r.url, await r.text()])
                r = await s.put("https://api.example.com/other", data="form")  # 303: on with a GET
                out.append([r.status, r.url])
                async with s.get("https://api.example.com/text") as r:
                    out.append([(await r.content.read(3)).decode(), (await r.content.readany()).decode(), await r.text()])
                    try:
                        await r.json()
                    except aiohttp.ContentTypeError:
                        out.append("not json")
                try:
                    await s.get("https://api.example.com/missing", raise_for_status=True)
                except aiohttp.ClientResponseError as e:
                    out.append([e.status, e.message])
                async with s.request("get", "https://api.example.com/text") as r:
                    out.append(r.method)
                for url in ("https://blocked.example.com/", "https://slow.example.com/"):
                    try:
                        await s.get(url)
                    except aiohttp.ClientConnectionError as e:
                        out.append(str(e))
                    except asyncio.TimeoutError:
                        out.append("timeout")
            out.append(s.closed)
            try:
                from aiohttp import web
            except ImportError:
                out.append("no servers")
            return out
        """)
    assert got == [
        [200, "OK", "application/json; charset=utf-8", "application/json", {"ok": True}, '{"ok": true}', '{"ok": true}'],
        {"ok": True}, [200, "https://api.example.com/new", "moved"], [200, "https://api.example.com/new"],
        ["pla", "in \u00e9", "plain \u00e9"], "not json",
        [404, "Not Found"], "GET", "EPERM: blocked.example.com is not a declared host", "timeout", True, "no servers"]
    get, post = fetches(b)[:2]
    assert get["headers"] == {"user-agent": "fixture"} and get["timeoutMs"] == 5000 and "body" not in get
    assert post["headers"]["authorization"] == "Basic bWU6cHc=" and post["headers"]["content-type"] == "application/json"
    assert base64.b64decode(post["body"]) == b'{"a": 1}'
    assert [(f["method"], f["url"], "body" in f) for f in fetches(b)[2:6]] == [
        ("POST", "https://api.example.com/old", True), ("GET", "https://api.example.com/new", False),
        ("PUT", "https://api.example.com/other", True), ("GET", "https://api.example.com/new", False)]


EACH_WAY = """
    import asyncio, hashlib, os, sys
    async def test(p):
        sys.path += os.environ["FIXTURE_SITE"].split(os.pathsep)
        import aiohttp, requests, urllib.request
        out, urlopen = [], lambda url: urllib.request.urlopen(url).read()
        for get, url in ((urlopen, "https://blocked.example.com/"), (urlopen, "https://api.example.com/big"),
                         (lambda url: requests.get(url).content, "https://api.example.com/big")):
            try:
                out.append(hashlib.sha256(get(url)).hexdigest())
            except (urllib.request.URLError, requests.ConnectionError) as e:
                out.append(str(getattr(e, "reason", e)))
        async with aiohttp.ClientSession() as s:
            try:
                async with s.get("https://api.example.com/big") as r:
                    out.append(hashlib.sha256(await r.read()).hexdigest())
            except aiohttp.ClientConnectionError as e:
                out.append(str(e))
            out.append(await (await s.get("https://api.example.com/text")).text())
        return out
    """
BLOCKED = "EPERM: blocked.example.com is not a declared host"


def test_with_files_plugin_a_response_over_the_inline_rule_comes_through_files(bridge):
    """Each response travels through a file in files/ (saveTo), read at /app/files and deleted, so one over the inline
    rule reaches urllib, requests and the aiohttp stand-in unchanged (§5.5 Network). A host refused with and without
    saveTo says nothing about files.plugin."""
    b = bridge(broker=web, files=True, env={"FIXTURE_SITE": os.pathsep.join(site())})
    b.ready()
    assert b.run(EACH_WAY) == [BLOCKED, *[hashlib.sha256(BIG).hexdigest()] * 3, "plain \u00e9"]
    saved = [c["p"].get("saveTo") for c in b.calls if c["m"] == "net.fetch"]
    assert saved[1] is None and len(set(saved)) == 6 and all(s.startswith("fetched/") for s in saved[:1] + saved[2:])
    assert [c["p"]["path"] for c in b.calls if c["m"] == "fs.delete"] == saved[2:]
    assert os.listdir(os.path.join(b.files, "fetched")) == []


def test_without_files_plugin_a_response_over_the_inline_rule_is_EQUOTA(bridge):
    """net.fetch refuses saveTo before it sends anything, and once a request it took inline shows that saveTo alone
    was refused, the bridge sends inline: a body over the inline rule fails with EQUOTA, which the porting report
    answers with files.plugin (§5.5 Network). No request is sent twice."""
    b = bridge(broker=web, env={"FIXTURE_SITE": os.pathsep.join(site())})
    b.ready()
    equota = "EQUOTA: the response body is over the 768 KiB inline limit; use saveTo"
    assert b.run(EACH_WAY) == [BLOCKED, *[equota] * 3, "plain \u00e9"]
    assert ["saveTo" in c["p"] for c in b.calls] == [True, False, True, False, False, False, False]


def test_a_saved_body_is_deleted_again_after_erate(bridge):
    """fs.delete of a saved body is sent again after ERATE, which a frontend and backend sharing the plugin's rate
    limit can cause, so no body stays in files/ (§5.5 Network)."""
    refusals = iter([True, True])

    def broker(method, params):
        if method == "fs.delete" and next(refusals, False):
            raise Refused("ERATE", "too many calls")
        return web(method, params)

    b = bridge(broker=broker, files=True)
    b.ready()
    assert b.run("""
        import urllib.request
        def test(p):
            return urllib.request.urlopen("https://api.example.com/text").read().decode()
        """) == "plain \u00e9"
    saved = [c["p"]["saveTo"] for c in b.calls if c["m"] == "net.fetch"]
    assert [c["p"]["path"] for c in b.calls if c["m"] == "fs.delete"] == saved * 3
    assert os.listdir(os.path.join(b.files, "fetched")) == []
