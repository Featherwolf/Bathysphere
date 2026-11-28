# SPDX-License-Identifier: GPL-2.0-or-later
"""The urllib GitHub client against a fake API on 127.0.0.1 (never the real one)."""
import pytest

from bathys_compat import ghapi, notify

from fake_github import FakeServer


@pytest.fixture()
def server():
    s = FakeServer()
    yield s
    s.close()


class Sleeps(list):
    def __call__(self, seconds):
        self.append(seconds)


def client(server, **kw):
    kw.setdefault("sleep", Sleeps())
    return ghapi.GitHubClient(server.url, "owner/repo", "test-token", **kw)


def test_headers_and_basic_calls(server):
    c = client(server)
    i = c.create_issue("t", "b", ["steam-compat"])
    assert i["number"] == 1 and i["author"] == "github-actions[bot]" and i["labels"] == ["steam-compat"]
    assert c.open_issues("steam-compat")[0]["title"] == "t"
    c.update_issue(1, body="b2")
    c.add_comment(1, "hello")
    assert c.comments(1)[0]["body"] == "hello"
    c.close_issue(1, "completed")
    assert server.issues[1]["state"] == "closed" and server.issues[1]["state_reason"] == "completed"
    h = {k.lower(): v for k, v in server.requests[0]["headers"].items()}
    assert h["authorization"] == "Bearer test-token" and h["user-agent"] == "bathysphere-compat-ci"
    assert h["x-github-api-version"] == "2022-11-28" and h["accept"] == "application/vnd.github+json"
    q = server.requests[1]["query"]
    assert q == {"state": "open", "labels": "steam-compat", "sort": "created", "direction": "asc", "per_page": "100"}


def test_pagination_follows_link_headers_including_repositories_by_id(server):
    for k in range(250):
        server.add(f"i{k}", "x")
    server.add("pr", "x")
    server.issues[251]["labels"] = ["other"]
    issues = client(server).open_issues("steam-compat")
    assert [i["number"] for i in issues] == list(range(1, 251))
    gets = [r for r in server.requests if r["method"] == "GET"]
    assert [r["query"].get("page", "1") for r in gets] == ["1", "2", "3"]
    assert gets[1]["path"].startswith("/repositories/4242/")


def test_pull_requests_are_not_issues(server):
    server.add("i", "x")
    orig = server._issue_json
    server._issue_json = lambda i: dict(orig(i), pull_request={"url": "x"})
    assert client(server).open_issues("steam-compat") == []


def test_too_many_pages_is_an_error_but_comments_keep_the_last_page(server):
    for k in range(5):
        server.add(f"i{k}", "x")
    c = client(server, per_page=1, max_pages=3)
    with pytest.raises(ghapi.ApiError, match="more than 3 pages"):
        c.open_issues("steam-compat")
    for k in range(10):
        server.comments[1].append({"id": k + 1, "body": f"c{k}", "user": {"login": "x"}})
    got = [x["body"] for x in c.comments(1)]
    assert got == ["c0", "c1", "c2", "c9"]          # the first pages and the newest one


def test_pagination_link_to_another_host_is_refused(server):
    for k in range(3):
        server.add(f"i{k}", "x")
    server.next_link_host = "http://127.0.0.2:9"
    with pytest.raises(ghapi.ApiError, match="another location"):
        client(server, per_page=1).open_issues("steam-compat")
    assert len(server.requests) == 1


def test_redirects_are_refused(server):
    server.redirect_to = "http://127.0.0.2:9/elsewhere"     # urllib would resend the token there
    with pytest.raises(ghapi.ApiError, match="HTTP 302 redirect refused"):
        client(server).open_issues("steam-compat")
    assert len(server.requests) == 1


def test_secondary_rate_limit_waits_and_retries(server):
    sleeps = Sleeps()
    server.inject.append(("POST", "/repos/owner/repo/issues", 403, {"retry-after": "7"},
                          {"message": "You have exceeded a secondary rate limit"}))
    i = client(server, sleep=sleeps).create_issue("t", "b", [])
    assert i["number"] == 1 and sleeps == [7.0] and len(server.issues) == 1
    sleeps.clear()
    server.inject.append(("GET", "/repos/owner/repo/issues", 429, {}, {"message": "slow down"}))
    client(server, sleep=sleeps).open_issues("steam-compat")
    assert sleeps == [60.0]


def test_primary_rate_limit_waits_until_reset_or_gives_up(server):
    now = 1_800_000_000
    sleeps = Sleeps()
    server.inject.append(("GET", "/repos/owner/repo/issues", 403,
                          {"x-ratelimit-remaining": "0", "x-ratelimit-reset": str(now + 5)},
                          {"message": "API rate limit exceeded"}))
    client(server, sleep=sleeps, clock=lambda: now).open_issues("steam-compat")
    assert sleeps == [6.0]
    server.inject.append(("GET", "/repos/owner/repo/issues", 403,
                          {"x-ratelimit-remaining": "0", "x-ratelimit-reset": str(now + 3600)}, {"message": "x"}))
    sleeps.clear()
    with pytest.raises(ghapi.RateLimited, match="retry in 3601 s"):
        client(server, sleep=sleeps, clock=lambda: now).open_issues("steam-compat")
    assert sleeps == []
    for _ in range(5):
        server.inject.append(("GET", "/repos/owner/repo/issues", 429, {"retry-after": "1"}, {}))
    with pytest.raises(ghapi.RateLimited):
        client(server, max_retries=3).open_issues("steam-compat")


def test_server_errors_are_retried_only_when_safe(server):
    sleeps = Sleeps()
    server.inject.append(("GET", "/repos/owner/repo/issues", 502, {}, {"message": "bad gateway"}))
    assert client(server, sleep=sleeps).open_issues("steam-compat") == [] and sleeps == [2.0]
    server.inject.append(("POST", "/repos/owner/repo/issues", 502, {}, {"message": "bad gateway"}))
    n = len(server.requests)
    with pytest.raises(ghapi.ApiError, match="HTTP 502"):
        client(server).create_issue("t", "b", [])
    assert len(server.requests) == n + 1 and not server.issues       # a POST is never repeated


def test_errors_say_what_is_wrong(server):
    with pytest.raises(ghapi.ApiError, match=r"HTTP 401 \(Bad credentials; bad or expired token\)"):
        ghapi.GitHubClient(server.url, "owner/repo", "wrong", sleep=Sleeps()).open_issues("x")
    with pytest.raises(ghapi.ApiError, match="HTTP 404"):
        ghapi.GitHubClient(server.url, "other/repo", "test-token").create_issue("t", "b", [])
    server.inject.append(("POST", "/repos/owner/repo/issues", 403, {},
                          {"message": "Resource not accessible by integration"}))
    with pytest.raises(ghapi.ApiError, match="not accessible by integration; the token lacks permission"):
        client(server).create_issue("t", "b", [])
    server.inject.append(("GET", "/repos/owner/repo/issues", 200, {}, {"not": "a list"}))
    with pytest.raises(ghapi.ApiError, match="expected a list"):
        client(server).open_issues("x")


def test_unreachable_api_is_an_error_not_a_crash():
    sleeps = Sleeps()
    c = ghapi.GitHubClient("http://127.0.0.1:9", "owner/repo", "t", sleep=sleeps, timeout=2)
    with pytest.raises(ghapi.ApiError):
        c.open_issues("x")
    assert len(sleeps) == 3


def test_bad_configuration_is_refused():
    with pytest.raises(ghapi.ApiError, match="https"):
        ghapi.GitHubClient("http://example.invalid", "owner/repo", "t")
    for bad in ("owner/repo/../x", "owner", "own er/repo", "../repo"):
        with pytest.raises(ghapi.ApiError, match="repository"):
            ghapi.GitHubClient("https://api.github.com", bad, "t")
    with pytest.raises(ghapi.ApiError, match="API URL"):
        ghapi.GitHubClient("https://user:pw@api.github.com", "owner/repo", "t")
    with pytest.raises(ghapi.ApiError, match="no token"):
        ghapi.GitHubClient("https://api.github.com", "owner/repo", "")


def test_ensure_label(server):
    c = client(server)
    assert c.ensure_label("steam-compat", notify.LABEL_COLOR, notify.LABEL_DESCRIPTION) is True
    assert server.labels["steam-compat"]["color"] == "d93f0b"
    assert c.ensure_label("steam-compat", "x", "y") is False
    # created meanwhile by another run: GET 404, then POST 422
    server.inject.append(("GET", "/repos/owner/repo/labels/new", 404, {}, {"message": "Not Found"}))
    server.labels["new"] = {"name": "new"}
    assert c.ensure_label("new", "x", "y") is False
    server.inject.append(("GET", "/repos/owner/repo/labels/x", 403, {}, {"message": "nope"}))
    with pytest.raises(ghapi.ApiError, match="403"):
        c.ensure_label("x", "x", "y")


def test_dry_run_tracker_reads_but_never_writes(server):
    server.add("t", "b")
    d = ghapi.DryRunTracker(client(server))
    assert [i["number"] for i in d.open_issues("steam-compat")] == [1]
    d.add_comment(1, "x")
    d.close_issue(1)
    d.create_issue("a", "b", ["steam-compat"])
    d.ensure_label("steam-compat", "c", "d")
    assert [op for op, _ in d.planned] == ["add_comment", "close_issue", "create_issue", "ensure_label"]
    assert all(r["method"] == "GET" for r in server.requests) and server.issues[1]["state"] == "open"
    assert ghapi.DryRunTracker(None).open_issues("x") == []
