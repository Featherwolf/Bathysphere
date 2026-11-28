# SPDX-License-Identifier: GPL-2.0-or-later
"""Fakes of GitHub for the notifier tests. Nothing here talks to the real API.

* `FakeTracker`: an in-memory IssueTracker with failure injection, for the state machine.
* `FakeServer`: just enough of the REST API on 127.0.0.1 (issues, comments, labels, pagination
  with Link headers, rate limits, redirects, errors), for the urllib client and the CLI.
"""
from __future__ import annotations

import json
import threading
import urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

from bathys_compat import ghapi

BOT = "github-actions[bot]"


class FakeTracker(ghapi.IssueTracker):
    def __init__(self, author: str = BOT):
        self.issues: dict[int, dict] = {}
        self.comments_: dict[int, list[dict]] = {}
        self.labels: set[str] = set()
        self.author = author
        self.next = 1
        self.calls: list[tuple] = []
        self.fail: dict[str, list] = {}      # method -> list of exceptions to raise, in order (None: succeed)

    def _maybe_fail(self, name: str, *args):
        self.calls.append((name, *args))
        q = self.fail.get(name)
        if q:
            exc = q.pop(0)
            if exc is not None:
                raise exc

    def add(self, title: str, body: str, *, labels=("steam-compat",), author: str = BOT, state: str = "open") -> int:
        n = self.next
        self.next += 1
        self.issues[n] = {"number": n, "title": title, "body": body, "author": author, "labels": list(labels),
                          "state": state, "state_reason": None}
        self.comments_[n] = []
        return n

    def comment_as(self, n: int, body: str, author: str):
        self.comments_[n].append({"id": len(self.comments_[n]) + 1, "body": body, "author": author})

    def open(self):
        return [i for i in self.issues.values() if i["state"] == "open"]

    # IssueTracker
    def open_issues(self, label):
        self._maybe_fail("open_issues", label)
        return [dict(i) for i in sorted(self.open(), key=lambda i: i["number"]) if label in i["labels"]]

    def comments(self, number):
        self._maybe_fail("comments", number)
        return [dict(c) for c in self.comments_.get(number, [])]

    def create_issue(self, title, body, labels):
        self._maybe_fail("create_issue", title)
        n = self.add(title, body, labels=labels, author=self.author)
        return dict(self.issues[n])

    def update_issue(self, number, *, title=None, body=None):
        self._maybe_fail("update_issue", number)
        if title is not None:
            self.issues[number]["title"] = title
        if body is not None:
            self.issues[number]["body"] = body
        return dict(self.issues[number])

    def close_issue(self, number, reason="completed"):
        self._maybe_fail("close_issue", number)
        self.issues[number].update(state="closed", state_reason=reason)
        return dict(self.issues[number])

    def add_comment(self, number, body):
        self._maybe_fail("add_comment", number)
        self.comment_as(number, body, self.author)
        return dict(self.comments_[number][-1])

    def ensure_label(self, name, color, description):
        self._maybe_fail("ensure_label", name)
        if name in self.labels:
            return False
        self.labels.add(name)
        return True

    def writes(self):
        return [c for c in self.calls if c[0] in ("create_issue", "update_issue", "close_issue", "add_comment",
                                                    "ensure_label")]


class FakeServer:
    """GitHub's REST API for one repository (owner/repo), token `test-token`."""

    REPO = "owner/repo"

    def __init__(self, per_page_max: int = 100, repo_id: int = 4242):
        self.issues: dict[int, dict] = {}
        self.comments: dict[int, list[dict]] = {}
        self.labels: dict[str, dict] = {}
        self.requests: list[dict] = []
        self.next = 1
        self.per_page_max = per_page_max
        self.repo_id = repo_id
        self.redirect_to = None
        self.next_link_host = None          # make pagination links point elsewhere
        self.repositories_links = True      # GitHub often uses /repositories/<id>/... in Link headers
        self.inject: list[tuple] = []       # (method, path prefix, status, headers, body) consumed once
        fake = self

        class H(BaseHTTPRequestHandler):
            def log_message(self, *a):
                pass

            def _send(self, code, obj=None, headers=None):
                data = json.dumps(obj).encode() if obj is not None else b""
                self.send_response(code)
                for k, v in (headers or {}).items():
                    self.send_header(k, v)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)

            def _handle(self, method):
                n = int(self.headers.get("Content-Length") or 0)
                raw = self.rfile.read(n) if n else b""
                body = json.loads(raw) if raw else None
                u = urllib.parse.urlsplit(self.path)
                q = dict(urllib.parse.parse_qsl(u.query))
                fake.requests.append({"method": method, "path": u.path, "query": q, "headers": dict(self.headers),
                                      "body": body})
                for i, (m, prefix, status, hdrs, obj) in enumerate(fake.inject):
                    if m == method and u.path.startswith(prefix):
                        fake.inject.pop(i)
                        return self._send(status, obj, hdrs)
                if self.headers.get("Authorization") != "Bearer test-token":
                    return self._send(401, {"message": "Bad credentials"})
                if fake.redirect_to:
                    return self._send(302, None, {"Location": fake.redirect_to})
                path = u.path
                for pre in (f"/repos/{fake.REPO}", f"/repositories/{fake.repo_id}"):
                    if path.startswith(pre):
                        rest = path[len(pre):]
                        break
                else:
                    return self._send(404, {"message": "Not Found"})
                if rest.startswith("/labels"):
                    name = urllib.parse.unquote(rest[len("/labels/"):]) if rest.startswith("/labels/") else None
                    if method == "GET" and name:
                        return self._send(200, fake.labels[name]) if name in fake.labels else \
                            self._send(404, {"message": "Not Found"})
                    if method == "POST" and name is None:
                        if body["name"] in fake.labels:
                            return self._send(422, {"message": "Validation Failed"})
                        fake.labels[body["name"]] = dict(body)
                        return self._send(201, fake.labels[body["name"]])
                    return self._send(404, {"message": "Not Found"})
                if not rest.startswith("/issues"):
                    return self._send(404, {"message": "Not Found"})
                rest = rest[len("/issues"):]
                if method == "GET" and rest == "":
                    out = [fake._issue_json(i) for i in sorted(fake.issues.values(), key=lambda i: i["number"])
                           if i["state"] == q.get("state", "open") and q.get("labels") in i["labels"]]
                    return fake._page(self, out, q, path)
                if method == "POST" and rest == "":
                    num = fake.add(body["title"], body["body"], labels=body.get("labels", []))
                    return self._send(201, fake._issue_json(fake.issues[num]))
                parts = rest.strip("/").split("/")
                num = int(parts[0])
                if num not in fake.issues:
                    return self._send(404, {"message": "Not Found"})
                if method == "PATCH" and len(parts) == 1:
                    fake.issues[num].update({k: v for k, v in body.items() if k in ("title", "body", "state",
                                                                                   "state_reason")})
                    return self._send(200, fake._issue_json(fake.issues[num]))
                if parts[1:] == ["comments"]:
                    if method == "GET":
                        return fake._page(self, fake.comments[num], q, path)
                    if method == "POST":
                        c = {"id": 1000 * num + len(fake.comments[num]) + 1, "body": body["body"],
                             "user": {"login": BOT}}
                        fake.comments[num].append(c)
                        return self._send(201, c)
                return self._send(404, {"message": "Not Found"})

            def do_GET(self):
                self._handle("GET")

            def do_POST(self):
                self._handle("POST")

            def do_PATCH(self):
                self._handle("PATCH")

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), H)
        self.url = f"http://127.0.0.1:{self.server.server_address[1]}"
        self.thread = threading.Thread(target=self.server.serve_forever, kwargs={"poll_interval": 0.02}, daemon=True)
        self.thread.start()

    def add(self, title, body, *, labels=("steam-compat",), author=BOT, state="open") -> int:
        n = self.next
        self.next += 1
        self.issues[n] = {"number": n, "title": title, "body": body, "labels": list(labels), "author": author,
                          "state": state}
        self.comments[n] = []
        return n

    def _issue_json(self, i):
        return {"number": i["number"], "title": i["title"], "body": i["body"], "state": i["state"],
                "state_reason": i.get("state_reason"), "user": {"login": i["author"]},
                "labels": [{"name": x} for x in i["labels"]], "comments": len(self.comments.get(i["number"], []))}

    def _page(self, handler, items, q, path):
        per = min(int(q.get("per_page", 30)), self.per_page_max)
        page = int(q.get("page", 1))
        chunk = items[(page - 1) * per: page * per]
        last = max(1, -(-len(items) // per))
        headers = {}
        if page < last:
            host = self.next_link_host or self.url
            p = path if not self.repositories_links else path.replace(f"/repos/{self.REPO}", f"/repositories/{self.repo_id}")
            qs = dict(q, page=str(page + 1))
            ql = dict(q, page=str(last))
            headers["Link"] = (f'<{host}{p}?{urllib.parse.urlencode(qs)}>; rel="next", '
                               f'<{host}{p}?{urllib.parse.urlencode(ql)}>; rel="last"')
        return handler._send(200, chunk, headers)

    def close(self):
        self.server.shutdown()
        self.server.server_close()
