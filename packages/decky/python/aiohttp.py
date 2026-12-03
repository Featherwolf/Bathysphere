# SPDX-License-Identifier: MIT
"""aiohttp's client for a backend under Bathysphere's bridge (SPEC §5.5 Network). Decky Loader ships
aiohttp, so backends import it without vendoring it. Each request here is a net.fetch (§5.4) that hostd
checks, redirects included; ssl settings and connectors play no part. Servers and WebSockets are not
offered (genuine incompatibilities). Written from aiohttp's public client API."""
import asyncio
import base64
import functools
import io
import json as json_
from urllib.parse import urlencode, urljoin

import __main__ as bridge


class ClientError(Exception):
    pass


class ClientConnectionError(ClientError):
    pass


class ClientResponseError(ClientError):
    def __init__(self, request_info, history, *, status=None, message="", headers=None):
        super().__init__(f"{status}, message={message!r}, url={request_info!r}")
        self.request_info, self.history, self.status, self.message, self.headers = request_info, history, status, message, headers


class ContentTypeError(ClientResponseError):
    pass


class ClientTimeout:
    def __init__(self, total=None, *_, **__):
        self.total = total


class TCPConnector:
    def __init__(self, *_, **__):
        pass


class BasicAuth:
    def __init__(self, login, password="", encoding="latin1"):
        self.login, self.password, self.encoding = login, password, encoding

    def encode(self):
        return "Basic " + base64.b64encode(f"{self.login}:{self.password}".encode(self.encoding)).decode()


class StreamReader:
    """A response's content, read as aiohttp's stream reader gives it."""

    def __init__(self, body):
        self._body = io.BytesIO(body)

    async def read(self, n=-1):
        return self._body.read(n)

    async def readany(self):
        return self._body.read()


class ClientResponse:
    def __init__(self, method, url, status, headers, body):
        self.method, self.url, self.status, self.reason = method, url, status, bridge.reason(status)
        self.headers, self.content, self._body = bridge.message(headers), StreamReader(body), body
        self.content_type = self.headers.get("content-type", "application/octet-stream").split(";")[0].strip().lower()
        self.charset = self.headers.get_content_charset()

    async def read(self):
        return self._body

    async def text(self, encoding=None, errors="strict"):
        return self._body.decode(encoding or self.charset or "utf-8", errors)

    async def json(self, *, encoding=None, loads=json_.loads, content_type="application/json"):
        if content_type and content_type not in self.content_type:
            raise ContentTypeError(self.url, (), status=self.status, message=f"unexpected mimetype: {self.content_type}")
        return loads(await self.text(encoding))

    def raise_for_status(self):
        if self.status >= 400:
            raise ClientResponseError(self.url, (), status=self.status, message=self.reason, headers=self.headers)

    async def __aenter__(self):
        return self

    async def __aexit__(self, *exc):
        pass


class _RequestContext:
    """What session.get() and the others return: awaited, or used with `async with`."""

    def __init__(self, coro):
        self._coro = coro

    def __await__(self):
        return self._coro.__await__()

    async def __aenter__(self):
        return await self._coro

    async def __aexit__(self, *exc):
        pass


class ClientSession:
    def __init__(self, base_url=None, *, headers=None, timeout=None, raise_for_status=False, auth=None, **_):
        self._base_url, self._headers, self._timeout = base_url, headers or {}, timeout
        self._raise_for_status, self._auth, self.closed = raise_for_status, auth, False

    async def close(self):
        self.closed = True

    async def __aenter__(self):
        return self

    async def __aexit__(self, *exc):
        await self.close()

    def request(self, method, url, **kwargs):
        return _RequestContext(self._request(method, url, **kwargs))

    get = functools.partialmethod(request, "GET")
    post = functools.partialmethod(request, "POST")
    put = functools.partialmethod(request, "PUT")
    patch = functools.partialmethod(request, "PATCH")
    delete = functools.partialmethod(request, "DELETE")
    head = functools.partialmethod(request, "HEAD")

    async def _request(self, method, url, *, params=None, data=None, json=None, headers=None, timeout=None,
                       allow_redirects=True, max_redirects=10, auth=None, raise_for_status=None, **_):
        url = urljoin(str(self._base_url or ""), str(url))
        if params:
            url += ("&" if "?" in url else "?") + urlencode(params, doseq=True)
        headers = {**self._headers, **(headers or {})}
        if auth or self._auth:
            headers["Authorization"] = (auth or self._auth).encode()
        if json is not None:
            data, headers["Content-Type"] = json_.dumps(json), "application/json"
        total = getattr(timeout or self._timeout, "total", None)
        for _ in range(max_redirects + 1):
            try:
                resp = ClientResponse(method, url, *bridge.fetched(await asyncio.wrap_future(
                    bridge.call("net.fetch", bridge.fetch_params(url, method, headers.items(), data, total)))))
            except bridge.HostError as e:
                raise (asyncio.TimeoutError if e.code == "ETIMEDOUT" else ClientConnectionError)(str(e)) from None
            location = resp.headers.get("location")
            if not (allow_redirects and location and resp.status in (301, 302, 303, 307, 308)):
                break
            url = urljoin(url, location)
            if resp.status == 303 or resp.status in (301, 302) and method == "POST":
                method, data = "GET", None
        if self._raise_for_status if raise_for_status is None else raise_for_status:
            resp.raise_for_status()
        return resp
