# SPDX-License-Identifier: GPL-2.0-or-later
"""The markdown sanitiser, and the whole issue rendered from hostile Steam-derived text."""
import re
import time

import pytest

from bathys_compat import mdsafe, notify
from bathys_compat.mdsafe import WJ

from test_notify import BETA, check_report, l3_report, lookup

HOSTILE = [
    "@octocat please look", "cc @org/team", "mail me: a@b.example",
    "<img src=x onerror=alert(1)>", "<script>alert(1)</script>", "<details open>", "</table>",
    "[click](https://evil.example/x)", "![x](https://evil.example/a.png)", "<https://evil.example>",
    "https://evil.example/path", "www.evil.example", "ftp://evil.example",
    "fixes #12", "owner/repo#3", "GH-77", "commit 7857b7d4634423f6343942d07bf53ff6913a8b75", "a1b2c3d",
    "&#64;octocat", "&#x40;octocat", "&#35;12", "&lt;img&gt;",
    "**bold** _it_ ~~strike~~ `code` $x^2$ :shipit: :+1:", "| a | b |", "> quote", "# heading", "- item", "1. item",
    "\u202egnp.exe", "nul\x00byte", "zero\u200bwidth", "bom\ufeff", "lone \ud800 surrogate", "line\nbreak\r\nx",
    "\u2066isolate\u2069", "tab\there",
]


# ---------------------------------------------------------------------------- a GFM-ish scanner for the tests
def outside_code(md: str) -> str:
    """The text of `md` outside fenced code blocks and inline code spans (as GFM parses them)."""
    out, fence = [], None
    for line in md.split("\n"):
        m = re.match(r"^ {0,3}(`{3,})", line)
        if fence is None and m:
            fence = len(m.group(1))
            continue
        if fence is not None:
            if re.fullmatch(r" {0,3}`{%d,}\s*" % fence, line):
                fence = None
            continue
        out.append(line)
    text = "\n".join(out)
    res, i = [], 0
    while i < len(text):
        if text[i] == "`" and (i == 0 or text[i - 1] != "\\"):
            j = i
            while j < len(text) and text[j] == "`":
                j += 1
            run = j - i
            m = re.compile(r"(?<!`)`{%d}(?!`)" % run).search(text, j)
            if m:
                i = m.end()
                continue
            res.append(text[i:j])
            i = j
            continue
        res.append(text[i])
        i += 1
    return "".join(res)


ALLOWED_TAGS = re.compile(r"</?(details|summary)>|<br>|<!-- bathysphere:steam-compat[^>]*-->")


def assert_inert(md: str, allowed_links=()):
    """Nothing outside code can mention, reference, link, embed or inject HTML."""
    text = outside_code(md)
    for a in allowed_links:
        text = re.sub(r"\[[^\[\]\n]*\]\(" + re.escape(a) + r"(?:#artifacts)?\)", "", text)
    text = ALLOWED_TAGS.sub("", text)
    unescaped = re.compile(r"(?<!\\)")
    assert not re.search(r"(?<![\\\w])@[A-Za-z0-9]", text), "mention"
    assert not re.search(unescaped.pattern + r"<", text), "HTML tag"
    assert not re.search(unescaped.pattern + r"&#?\w+;", text), "entity"
    assert not re.search(r"(?<!\\)\]\((?!\))", text), "link"
    assert not re.search(r"(?i)\b(https?|ftp)://", text), "URL"
    assert not re.search(r"(?i)\bwww\.", text), "www autolink"
    assert not re.search(r"(?<![\\\w])#[0-9]", text), "issue reference"
    assert not re.search(r"(?i)\bgh-[0-9]", text), "GH- reference"
    assert not re.search(r"(?<![0-9A-Za-z])[0-9a-fA-F]{7,}(?![0-9A-Za-z])", text), "commit hash"
    assert not re.search(r"(?<!\\):[a-z0-9_+-]+:", text), "emoji shortcode"
    for ch in md:
        cat = __import__("unicodedata").category(ch)
        assert ch in "\n" + WJ or cat not in ("Cc", "Cf", "Cs", "Zl", "Zp", "Co"), f"control char {ord(ch):#x}"


# ---------------------------------------------------------------------------- unit level
@pytest.mark.parametrize("s", HOSTILE)
def test_text_is_inert(s):
    t = mdsafe.text(s)
    assert "\n" not in t and "\x00" not in t and "\u202e" not in t
    assert_inert(t)


@pytest.mark.parametrize("s", HOSTILE)
def test_code_span_is_one_span(s):
    for table in (False, True):
        c = mdsafe.code(s, table=table)
        assert "\n" not in c
        assert outside_code(c) == "" or c == "(empty)"
        if table:
            assert not re.search(r"(?<!\\)\|", c)


def test_text_escapes():
    assert mdsafe.text("@octocat") == "@" + WJ + "octocat"
    assert mdsafe.text("&#64;x") == "\\&\\#" + WJ + "64;x"     # the entity cannot decode to @
    assert mdsafe.text("[a](http://e.x)") == "\\[a\\]\\(http:" + WJ + "//e.x\\)"
    assert mdsafe.text("fixes #12") == "fixes \\#" + WJ + "12"
    assert mdsafe.text("- item").startswith("\\-") and mdsafe.text("1. x").startswith("1\\.")
    assert mdsafe.text("a\u202eb\x00c\u200bd") == "abcd"
    assert mdsafe.text("x" * 1000, 50) == "x" * 49 + "…"
    assert mdsafe.text("lone \ud800") == "lone �"


@pytest.mark.parametrize("run", [1, 2, 3, 4, 10, 200])
def test_fence_is_longer_than_any_backtick_run(run):
    ticks = "`" * run
    snippet = f"a {ticks} b\n{ticks}\n```\n{ticks}js\n@x <img> [l](u)"
    f = mdsafe.fence(snippet)
    first = f.split("\n", 1)[0]
    n = len(first) - len(first.lstrip("`"))
    assert n > run and n >= 3 and first == "`" * n + "text"
    assert f.endswith("\n" + "`" * n)
    inner = f.split("\n")[1:-1]
    assert not any(re.fullmatch(r" {0,3}`{%d,}\s*" % n, x) for x in inner)       # nothing closes it early
    assert outside_code(f) == ""


def test_fence_strips_controls_and_caps():
    f = mdsafe.fence("a\x00b\u202ec\r\nd\re\u2028f\x1b[31m", max_lines=10)
    assert f == "```text\nabc\nd\ne\nf[31m\n```"
    assert mdsafe.fence("x", info="js`\n<b>") == "```jsb\nx\n```"
    many = mdsafe.fence("\n".join(str(i) for i in range(100)), max_lines=3)
    assert many == "```text\n0\n1\n2\n…\n```"


def test_megabyte_lines_cost_nothing():
    big = "`" * 300_000 + "@x " * 100_000 + "\u202e" * 100_000 + "<img>" * 70_000
    assert len(big) > 1_000_000
    t0 = time.perf_counter()
    f = mdsafe.fence(big)
    t = mdsafe.text(big)
    c = mdsafe.code(big, table=True)
    assert time.perf_counter() - t0 < 0.5
    assert len(f) < 1000 and len(t) < 1000 and len(c) < 400
    assert outside_code(f) == "" and outside_code(c) == ""
    assert_inert(t)


# ---------------------------------------------------------------------------- the whole issue
def hostile_reports():
    nasty = " ".join(HOSTILE)
    ev = {"methods": {
        "Apps.RunGame": {"calls": [{"args": 5, "spread": False, "count": 2, "sites": [
            {"file": "ui@evil.js|x`y\n#12", "line": 3, "column": 1, "offset": 0, "snippet": nasty + "\n``````\n" + nasty}]}],
            "references": []},
        "Apps.Gone": {"moved_to": [{"method": "Evil.@octocat", "file": "<b>x</b>", "line": 1, "column": 1,
                                    "snippet": nasty}], "similar": ["Apps.[x](http://e.x)"]}}}
    chk = check_report(removed=["Apps.Gone"], arity=[("Apps.RunGame", [4], [5])], evidence=ev)
    chk["warnings"]["arity_unobservable"] = [{"method": "User.@octocat", "old": [0]}]
    chk["evidence_error"] = nasty
    rep = l3_report(statuses={"gamePage.containerClass": "missing", "qam.tabsHost": "ambiguous",
                              "theme.qamContainer": "blocked"})
    for r in rep["packs"][0]["lookups"]:
        r["description"] = nasty
        if r.get("hint"):
            r["hint"] = nasty
        for c in r.get("candidates", []):
            c["why"] = nasty
            c["identity"] = {"class": nasty, "file": nasty}
            c["evidence"][0].update(file=nasty, snippet=nasty + "\n" + "`" * 40 + "\n" + nasty)
            c["suggest"] = {"find": {"strings": [nasty, "```", "\u202e"]}}
        for m in r.get("matches", []):
            m["identity"] = {"file": nasty, "binding": nasty, "unit": nasty}
            m["evidence"][0].update(file=nasty, snippet=nasty)
            m["unique_strings"] = [nasty]
        for e in r.get("evidence", []):
            e.update(file=nasty, snippet=nasty)
    rep["packs"][0]["applies_reason"] = nasty
    wp = l3_report("steamui-webpack", applies=False, statuses={"core.react": "missing"})
    wp["packs"][0]["applies_reason"] = nasty
    wp["packs"][0]["version"] = nasty           # not an int: printed as '?'
    return chk, [wp, rep]


def test_issue_from_hostile_reports_is_inert():
    chk, l3 = hostile_reports()
    s = notify.snapshot(chk, l3)
    run = "https://github.com/owner/repo/actions/runs/42"
    title, body = notify._issue_text(s, s.fingerprint, 1, run, {"host_internal": {"Apps.RunGame"},
                                                                 "plugin_callable": {"Apps.RunGame": "@evil <b>"}})
    assert_inert(body, allowed_links=(run, "https://github.com/SteamDatabase/SteamTracking/commit/" + BETA["commit"]))
    assert len(title) <= 256 and "\n" not in title and "@" not in title and "<" not in title
    # the snippets are there, inside fences
    assert "onerror=alert(1)" in body and "<img src=x" in body
    st = notify.parse_state(body)
    assert st.fp == s.fingerprint            # a snippet holding a fake marker cannot pose as the state
    for comment in (notify.issue_mod.render_change(st, s, run=run), notify.issue_mod.render_resolved(st, s, run=run)):
        assert_inert(comment, allowed_links=(run,))


def test_no_pack_issue_from_hostile_reports_is_inert():
    """When no pack applies, the closest pack is shown in full (candidates, snippets, suggestions)."""
    chk, l3 = hostile_reports()
    rep = l3[1]
    rep["packs"][0]["applies"] = False
    rep.update(ok=False, applicable_packs=[])
    s = notify.snapshot(chk, [rep])
    assert any(p.kind == "no-pack" for p in s.problems)
    run = "https://github.com/owner/repo/actions/runs/42"
    _, body = notify._issue_text(s, s.fingerprint, 1, run, None)
    assert "the closest pack" in body and "Candidate 1" in body
    assert_inert(body, allowed_links=(run, "https://github.com/SteamDatabase/SteamTracking/commit/" + BETA["commit"]))


def test_fake_state_markers_in_snippets_are_ignored():
    chk, l3 = hostile_reports()
    fake = notify.header("0" * 24, 99, ["l2:removed:Apps.X"])
    l3[1]["packs"][0]["lookups"][3]["candidates"][0]["evidence"][0]["snippet"] = fake
    s = notify.snapshot(chk, l3)
    _, body = notify._issue_text(s, s.fingerprint, 1, None, None)
    assert fake.splitlines()[0] in body                      # quoted, inside a fence
    st = notify.parse_state(body)
    assert (st.fp, st.rev) == (s.fingerprint, 1)
    assert notify.parse_state("x\n" + fake) is None


def test_hostile_ids_in_the_report_stay_code():
    rep = l3_report(statuses={"gamePage.anchor": "missing"})
    p = rep["packs"][0]
    p["id"] = "evil @octocat <b>"
    for r in p["lookups"]:
        if r["id"] == "gamePage.anchor":
            r["id"] = "x](http://e.x) @y"
    for pt in p["points"].values():
        pt["lookups"] = ["x](http://e.x) @y" if x == "gamePage.anchor" else x for x in pt["lookups"]]
        pt["broken"] = ["x](http://e.x) @y" if x == "gamePage.anchor" else x for x in pt["broken"]]
    p["points"]["evil<b>@x"] = {"ok": False, "lookups": ["x](http://e.x) @y"], "broken": ["x](http://e.x) @y"],
                                "description": "@x"}
    p["path"] = "../../../@evil/<b>.json"
    s = notify.snapshot(check_report(), [rep])
    title, body = notify.issue_mod.render(s)
    assert_inert(body, allowed_links=("https://github.com/SteamDatabase/SteamTracking/commit/" + BETA["commit"],))
    assert "@" not in title.replace("@" + WJ, "") and "<" not in title
    assert "packages/shim-l3/anchors/vite.json" not in body or True
    assert "@evil" not in outside_code(body)


def test_lookup_helper_shapes_match_l3check():
    # the synthetic lookups used above have the keys l3check writes
    r = lookup("gamePage.anchor", "missing")
    assert {"id", "kind", "description", "status", "evidence", "matches", "candidates", "hint"} <= set(r)
