# SPDX-License-Identifier: MIT
"""urllib.request, requests and the aiohttp stand-in over a stub net.fetch (SPEC §5.4, §5.5 Network)."""
import base64
import os
import shutil

from host import Refused, bridge, response  # noqa: F401 (bridge is a fixture)

JSON = {"content-type": "application/json; charset=utf-8"}
ROUTES = {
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
    """A stub net.fetch serving ROUTES."""
    assert method == "net.fetch"
    answer = ROUTES[params["url"]]
    if isinstance(answer, Refused):
        raise answer
    return answer


def fetches(b):
    return [c["p"] for c in b.calls]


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
    import certifi
    import charset_normalizer
    import idna
    import requests
    import urllib3

    site = {os.path.dirname(os.path.dirname(m.__file__)) for m in (requests, urllib3, idna, charset_normalizer, certifi)}
    # requests from a zip, whose one importer loads all its modules: only requests.adapters is patched
    zipped = shutil.make_archive(str(tmp_path / "requests"), "zip", os.path.dirname(requests.__path__[0]), "requests")
    b = bridge(broker=web, env={"FIXTURE_SITE": os.pathsep.join([zipped, *site])})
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
        [404, "Not Found"], "EPERM: blocked.example.com is not a declared host", "timeout", True, "no servers"]
    get, post = fetches(b)[:2]
    assert get["headers"] == {"user-agent": "fixture"} and get["timeoutMs"] == 5000 and "body" not in get
    assert post["headers"]["authorization"] == "Basic bWU6cHc=" and post["headers"]["content-type"] == "application/json"
    assert base64.b64decode(post["body"]) == b'{"a": 1}'
    assert [(f["method"], f["url"], "body" in f) for f in fetches(b)[2:6]] == [
        ("POST", "https://api.example.com/old", True), ("GET", "https://api.example.com/new", False),
        ("PUT", "https://api.example.com/other", True), ("GET", "https://api.example.com/new", False)]
