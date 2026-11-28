# SPDX-License-Identifier: GPL-2.0-or-later
"""The part of GitHub's issues API the notifier needs: an interface (`IssueTracker`), the REST
client (`GitHubClient`, standard library `urllib` only) and `DryRunTracker`, which reads through
another tracker but only records writes.

Client rules:

* The token is sent only to the configured API origin. Redirects are refused (urllib would
  resend the Authorization header to wherever a 3xx points), and so are pagination links to
  another origin or repository.
* Rate limits: a 403 or 429 with `retry-after`, or with `x-ratelimit-remaining: 0` and
  `x-ratelimit-reset`, or a "secondary rate limit" message, waits and retries (at most
  `max_retries` times, each wait at most `max_wait` seconds); otherwise it raises `RateLimited`.
* Server errors and network failures are retried only for requests that are safe to repeat
  (GET, and PATCH, which here only sets fields). A POST that failed in an unknown state is not
  repeated: the notifier's next run sees what happened and merges any duplicate.
* Every list follows `Link: rel="next"` up to `max_pages` pages.
"""
from __future__ import annotations

import abc
import json
import re
import time
import urllib.error
import urllib.parse
import urllib.request

USER_AGENT = "bathysphere-compat-ci"
API_VERSION = "2022-11-28"
MAX_RESPONSE = 8 * 1024 * 1024
_REPO = re.compile(r"[A-Za-z0-9_.-]{1,100}/[A-Za-z0-9_.-]{1,100}")
_LINK = re.compile(r'<([^<>\s]+)>\s*;\s*rel="([^"]+)"')


class ApiError(RuntimeError):
    def __init__(self, message: str, status: int | None = None):
        super().__init__(message)
        self.status = status


class RateLimited(ApiError):
    pass


def _issue(raw: object) -> dict:
    if not isinstance(raw, dict) or not isinstance(raw.get("number"), int) or isinstance(raw.get("number"), bool):
        raise ApiError("unexpected issue object in the API response")
    user = raw.get("user") if isinstance(raw.get("user"), dict) else {}
    labels = [lb.get("name") if isinstance(lb, dict) else lb for lb in raw.get("labels") or []]
    return {"number": raw["number"], "title": raw.get("title") if isinstance(raw.get("title"), str) else "",
            "body": raw.get("body") if isinstance(raw.get("body"), str) else "",
            "author": user.get("login") if isinstance(user.get("login"), str) else None,
            "labels": [x for x in labels if isinstance(x, str)],
            "state": raw.get("state") if isinstance(raw.get("state"), str) else None,
            "comments": raw.get("comments") if isinstance(raw.get("comments"), int) else None,
            "is_pr": "pull_request" in raw}


def _comment(raw: object) -> dict:
    if not isinstance(raw, dict) or not isinstance(raw.get("id"), int):
        raise ApiError("unexpected comment object in the API response")
    user = raw.get("user") if isinstance(raw.get("user"), dict) else {}
    return {"id": raw["id"], "body": raw.get("body") if isinstance(raw.get("body"), str) else "",
            "author": user.get("login") if isinstance(user.get("login"), str) else None}


class IssueTracker(abc.ABC):
    """Issues of one repository. Issues and comments are plain dicts:
    issue `{number, title, body, author, labels, state}`, comment `{id, body, author}`."""

    @abc.abstractmethod
    def open_issues(self, label: str) -> list[dict]:
        """Every open issue (not pull request) carrying `label`, oldest first."""

    @abc.abstractmethod
    def comments(self, number: int) -> list[dict]:
        """The issue's comments, oldest first (very long threads: the first and the last pages)."""

    @abc.abstractmethod
    def create_issue(self, title: str, body: str, labels: list[str]) -> dict: ...

    @abc.abstractmethod
    def update_issue(self, number: int, *, title: str | None = None, body: str | None = None) -> dict: ...

    @abc.abstractmethod
    def close_issue(self, number: int, reason: str = "completed") -> dict: ...

    @abc.abstractmethod
    def add_comment(self, number: int, body: str) -> dict: ...

    @abc.abstractmethod
    def ensure_label(self, name: str, color: str, description: str) -> bool:
        """Create the label unless it exists. True if it was created."""


class _NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None                      # urllib then raises HTTPError for the 3xx


class GitHubClient(IssueTracker):
    def __init__(self, api_url: str, repo: str, token: str, *, timeout: float = 30.0, opener=None,
                 sleep=None, clock=None, max_pages: int = 10, max_retries: int = 3,
                 max_wait: float = 90.0, per_page: int = 100):
        if not isinstance(repo, str) or not _REPO.fullmatch(repo) or ".." in repo:
            raise ApiError(f"bad repository name {repo!r} (want owner/name)")
        u = urllib.parse.urlsplit(api_url or "")
        if u.scheme not in ("https", "http") or not u.hostname or u.query or u.fragment or u.username:
            raise ApiError(f"bad API URL {api_url!r}")
        if u.scheme == "http" and u.hostname not in ("127.0.0.1", "localhost", "::1"):
            raise ApiError("the API URL must be https (plain http only for a local test server)")
        if not token:
            raise ApiError("no token")
        self.base = f"{u.scheme}://{u.netloc}{u.path.rstrip('/')}"
        self._origin = (u.scheme, u.hostname, u.port)
        self._basepath = u.path.rstrip("/")
        # pagination links may name the repository by id: /repositories/<id>/issues?page=2
        self._paths = re.compile(re.escape(self._basepath) + r"/(?:repos/" + re.escape(repo) + r"|repositories/[0-9]+)/",
                                 re.IGNORECASE)
        self.repo = repo
        self._token = token
        self.timeout = timeout
        self.opener = opener or urllib.request.build_opener(_NoRedirect())
        self.sleep = sleep if sleep is not None else (lambda seconds: time.sleep(seconds))
        self.clock = clock if clock is not None else (lambda: time.time())
        self.max_pages = max_pages
        self.max_retries = max_retries
        self.max_wait = max_wait
        self.per_page = per_page
        self.calls = 0

    # ------------------------------------------------------------------ transport
    def _url(self, path: str, query: dict | None = None) -> str:
        url = f"{self.base}/repos/{self.repo}{path}"
        return url + ("?" + urllib.parse.urlencode(query) if query else "")

    def _ours(self, url: str) -> bool:
        u = urllib.parse.urlsplit(url)
        return ((u.scheme, u.hostname, u.port) == self._origin and self._paths.match(u.path) is not None
                and not u.username)

    def _rate_wait(self, status: int, headers, message: str) -> float | None:
        if status not in (403, 429):
            return None
        ra = (headers.get("retry-after") or "").strip() if headers else ""
        if ra.isdigit():
            return max(1.0, float(ra))
        if headers and (headers.get("x-ratelimit-remaining") or "").strip() == "0":
            reset = (headers.get("x-ratelimit-reset") or "").strip()
            if reset.isdigit():
                return max(1.0, float(reset) - self.clock() + 1)
            return 60.0
        if status == 429 or "rate limit" in message.lower():
            return 60.0                  # GitHub: wait at least a minute after a secondary limit
        return None

    @staticmethod
    def _message(raw: bytes) -> str:
        try:
            m = json.loads(raw.decode("utf-8", "replace")).get("message")
        except (ValueError, AttributeError):
            return ""
        if not isinstance(m, str):
            return ""
        m = "".join(ch if ch.isprintable() else " " for ch in m)
        return m[:200]

    def _call(self, method: str, url: str, body: dict | None = None) -> tuple[object, object]:
        if not self._ours(url):
            raise ApiError(f"refusing to send the token to {urllib.parse.urlsplit(url).netloc or url!r}")
        idempotent = method in ("GET", "PATCH")
        what = f"{method} {urllib.parse.urlsplit(url).path[len(self._basepath):]}"
        data = json.dumps(body).encode() if body is not None else None
        attempt = 0
        while True:
            attempt += 1
            self.calls += 1
            req = urllib.request.Request(url, data=data, method=method, headers={
                "Accept": "application/vnd.github+json", "X-GitHub-Api-Version": API_VERSION,
                "Authorization": f"Bearer {self._token}", "User-Agent": USER_AGENT,
                **({"Content-Type": "application/json"} if data is not None else {})})
            try:
                with self.opener.open(req, timeout=self.timeout) as resp:
                    if not self._ours(resp.geturl()):
                        raise ApiError(f"{what}: the API answered from another location; refusing")
                    raw = resp.read(MAX_RESPONSE + 1)
                    headers = resp.headers
            except urllib.error.HTTPError as e:
                try:
                    raw = e.read(64 * 1024) if e.fp is not None else b""
                except OSError:
                    raw = b""
                msg = self._message(raw)
                if 300 <= e.code < 400:
                    raise ApiError(f"{what}: HTTP {e.code} redirect refused (it would resend the token)", e.code) from None
                wait = self._rate_wait(e.code, e.headers, msg)
                if wait is not None:
                    if attempt <= self.max_retries and wait <= self.max_wait:
                        self.sleep(wait)
                        continue
                    raise RateLimited(f"{what}: rate limited (HTTP {e.code}, retry in {int(wait)} s)", e.code) from None
                if e.code >= 500 and idempotent and attempt <= self.max_retries:
                    self.sleep(min(30.0, 2.0 ** attempt))
                    continue
                hint = {401: "bad or expired token", 403: "the token lacks permission (issues: write?)",
                        404: "repository or issue not found, or no access", 410: "issues are disabled in this repository",
                        422: "GitHub rejected the request"}.get(e.code, "")
                detail = "; ".join(x for x in (msg, hint) if x)
                raise ApiError(f"{what}: HTTP {e.code}" + (f" ({detail})" if detail else ""), e.code) from None
            except (urllib.error.URLError, OSError, TimeoutError) as e:
                if idempotent and attempt <= self.max_retries:
                    self.sleep(min(30.0, 2.0 ** attempt))
                    continue
                raise ApiError(f"{what}: {getattr(e, 'reason', None) or e}") from None
            if len(raw) > MAX_RESPONSE:
                raise ApiError(f"{what}: response too large")
            try:
                return (json.loads(raw) if raw.strip() else None), headers
            except ValueError:
                raise ApiError(f"{what}: the response is not JSON") from None

    def _pages(self, url: str, *, keep_last: bool = False) -> list:
        out: list = []
        pages = 0
        while url:
            data, headers = self._call("GET", url)
            if not isinstance(data, list):
                raise ApiError("expected a list in the API response")
            out.extend(data)
            pages += 1
            links = {rel: u for u, rel in _LINK.findall((headers.get("link") or "") if headers else "")}
            url = links.get("next")
            if url and not self._ours(url):
                raise ApiError("a pagination link points to another location; refusing")
            if url and pages >= self.max_pages:
                last = links.get("last")
                if keep_last and last and self._ours(last):
                    data, _ = self._call("GET", last)
                    if isinstance(data, list):
                        out.extend(data)
                    break
                raise ApiError(f"more than {self.max_pages} pages of results; refusing to guess")
        return out

    # ------------------------------------------------------------------ IssueTracker
    def open_issues(self, label: str) -> list[dict]:
        raw = self._pages(self._url("/issues", {"state": "open", "labels": label, "sort": "created",
                                                "direction": "asc", "per_page": str(self.per_page)}))
        issues = [_issue(x) for x in raw]
        return sorted((i for i in issues if not i["is_pr"]), key=lambda i: i["number"])

    def comments(self, number: int) -> list[dict]:
        raw = self._pages(self._url(f"/issues/{int(number)}/comments", {"per_page": str(self.per_page)}),
                          keep_last=True)
        seen, out = set(), []
        for c in map(_comment, raw):
            if c["id"] not in seen:
                seen.add(c["id"])
                out.append(c)
        return out

    def create_issue(self, title: str, body: str, labels: list[str]) -> dict:
        data, _ = self._call("POST", self._url("/issues"), {"title": title, "body": body, "labels": list(labels)})
        return _issue(data)

    def update_issue(self, number: int, *, title: str | None = None, body: str | None = None) -> dict:
        patch = {k: v for k, v in (("title", title), ("body", body)) if v is not None}
        data, _ = self._call("PATCH", self._url(f"/issues/{int(number)}"), patch)
        return _issue(data)

    def close_issue(self, number: int, reason: str = "completed") -> dict:
        data, _ = self._call("PATCH", self._url(f"/issues/{int(number)}"), {"state": "closed", "state_reason": reason})
        return _issue(data)

    def add_comment(self, number: int, body: str) -> dict:
        data, _ = self._call("POST", self._url(f"/issues/{int(number)}/comments"), {"body": body})
        return _comment(data)

    def ensure_label(self, name: str, color: str, description: str) -> bool:
        try:
            self._call("GET", self._url(f"/labels/{urllib.parse.quote(name, safe='')}"))
            return False
        except ApiError as e:
            if e.status != 404:
                raise
        try:
            self._call("POST", self._url("/labels"), {"name": name, "color": color, "description": description})
        except ApiError as e:
            if e.status == 422:          # created meanwhile
                return False
            raise
        return True


class DryRunTracker(IssueTracker):
    """Reads through `reader` (None: a repository without issues); writes are only recorded."""

    def __init__(self, reader: IssueTracker | None = None):
        self.reader = reader
        self.planned: list[tuple[str, dict]] = []

    def open_issues(self, label: str) -> list[dict]:
        return self.reader.open_issues(label) if self.reader else []

    def comments(self, number: int) -> list[dict]:
        return self.reader.comments(number) if self.reader and number > 0 else []

    def create_issue(self, title, body, labels):
        self.planned.append(("create_issue", {"title": title, "body": body, "labels": list(labels)}))
        return {"number": 0, "title": title, "body": body, "author": None, "labels": list(labels), "state": "open"}

    def update_issue(self, number, *, title=None, body=None):
        self.planned.append(("update_issue", {"number": number, "title": title, "body": body}))
        return {"number": number, "title": title or "", "body": body or ""}

    def close_issue(self, number, reason="completed"):
        self.planned.append(("close_issue", {"number": number, "reason": reason}))
        return {"number": number, "state": "closed"}

    def add_comment(self, number, body):
        self.planned.append(("add_comment", {"number": number, "body": body}))
        return {"id": 0, "body": body, "author": None}

    def ensure_label(self, name, color, description):
        self.planned.append(("ensure_label", {"name": name, "color": color, "description": description}))
        return False
