# SPDX-License-Identifier: GPL-2.0-or-later
import pytest

from bathys_compat.jsscan import blank_comments, count_call_args, decode_string, in_literal, literals, mask_literals


def args(code):
    return count_call_args(code, code.index("("))


@pytest.mark.parametrize("code,n", [
    ("f()", 0),
    ("f( )", 0),
    ("f(\n)", 0),
    ("f(a)", 1),
    ("f(a,b)", 2),
    ("f(a, b, c)", 3),
    # formatter output: one argument per line plus a trailing comma
    ("f(\n  a,\n)", 1),
    ("f(\n  a,\n  b,\n  c,\n)", 3),
    ("f({ a: 1, b: 2 },)", 1),
    # nesting
    ("f(g(a, b), [c, d], { e, f })", 3),
    ("f((a, b) => a + b, c)", 2),
    ("f(a => b, c)", 2),
    ("f(a ? b : c, d)", 2),
    # strings and templates hide commas and parens
    ("f(\"a, b)\", 'c, (d')", 2),
    ("f(`a, ${g(b, c)} )`, d)", 2),
    ("f(`a${`nested, ${x}`}`)", 1),
    ("f('it\\'s, fine', x)", 2),
    # regex literals hide commas and parens; division does not start one
    ("f(/a,(b)/g.exec(x)[0])", 1),
    ("f(/steam:\\/\\/(run|open),(\\d+)/.exec(e)[0])", 1),
    ("f(a / b, c / d)", 2),
    ("f(x, (y) => y / 2)", 2),
    ("f(a, typeof b === 'x' ? /re,/ : c)", 2),
    # comments
    ("f(a /* , */, b // ,\n)", 2),
    ("f(\n  // only a comment\n)", 0),
])
def test_count_args(code, n):
    assert args(code) == (n, False)


def test_spread_is_flagged():
    assert args("f(...e)") == (1, True)
    assert args("f(a, ...rest)") == (2, True)
    # a spread inside a nested array literal is not a spread argument
    assert args("f([...a], b)") == (2, False)


def test_unterminated_and_bad_input():
    assert args("f(a, b") == (None, False)
    assert count_call_args("f(" + "a," * 50, 1, limit=20) == (None, False)
    with pytest.raises(ValueError):
        count_call_args("abc", 0)


def test_minified_and_pretty_agree():
    pretty = "SteamClient.Apps.RunGame(\n  e,\n  \"\",\n  -1,\n  100,\n);"
    mini = 'SteamClient.Apps.RunGame(e,"",-1,100);'
    assert args(pretty) == args(mini) == (4, False)


def test_in_literal():
    s = 'x = "SteamClient.Apps.X( " + y; SteamClient.Apps.Y(1)'
    assert in_literal(s, s.index("SteamClient.Apps.X"))
    assert not in_literal(s, s.index("SteamClient.Apps.Y"))
    t = "a = `text SteamClient.Apps.X(` ; b"
    assert in_literal(t, t.index("SteamClient"))
    c = "// SteamClient.Apps.X(\nSteamClient.Apps.Z()"
    assert in_literal(c, c.index("SteamClient"))
    assert not in_literal(c, c.rindex("SteamClient"))
    r = 'q = /"/g; SteamClient.Apps.W(1)'   # a quote inside a regex literal opens no string
    assert not in_literal(r, r.index("SteamClient"))


def test_blank_comments_keeps_strings_and_lines():
    src = ('const u = "ws://127.0.0.1:33771/api/ws"; // trailing SteamClient.Apps.X\n'
           "/* block\n   eval(x) */ const r = /\\/\\/ not a comment/; f('//', `${a /* in template */}`);\n")
    out = blank_comments(src)
    assert len(out) == len(src)
    assert out.count("\n") == src.count("\n")
    assert '"ws://127.0.0.1:33771/api/ws"' in out
    assert "SteamClient" not in out and "eval" not in out and "in template" not in out
    assert "/\\/\\/ not a comment/" in out
    assert "f('//'" in out


@pytest.mark.parametrize("code,n", [
    # postfix ++/-- leave an operand: the `/` after them divides (it used to open a regex
    # literal `/2,b/` and swallow the comma)
    ("f(a++/2,b/3)", 2),
    ("f(a--/2,b/3)", 2),
    ("f(i++ / 2, j / 3)", 2),
    ("f(this.x++ /2, y/ 4)", 2),
    ("f(a[i]++/2, b/3)", 2),
    # prefix ++ still lets a regex follow an operator
    ("f(++a, /x,y/)", 2),
    ("f(x, -/a,b/.source.length)", 2),
])
def test_count_args_increment_decrement(code, n):
    assert args(code) == (n, False)


def test_in_literal_template_substitutions_are_code():
    # Valve's ui.js: the only call site of OpenVR.GetWebSecret sits in a template's ${}.
    s = "x = `ws://${e}:${t}?secret=${await SteamClient.OpenVR.GetWebSecret()}`"
    assert not in_literal(s, s.index("SteamClient"))
    nested = "x = `a${`b${SteamClient.A.B()}`}`; y = 'SteamClient.A.C('"
    assert not in_literal(nested, nested.index("SteamClient"))
    assert in_literal(nested, nested.rindex("SteamClient"))
    text = "x = `a ${b} SteamClient.A.D( ${c}`"           # template text after a substitution
    assert in_literal(text, text.index("SteamClient"))
    inner = "x = `${ 'SteamClient.A.E(' }`"               # a string inside a substitution
    assert in_literal(inner, inner.index("SteamClient"))
    deep = "x = " + "`${" * 3000 + "SteamClient.A.F()" + "}`" * 3000
    assert in_literal(deep, deep.index("SteamClient")) in (True, False)   # no crash on absurd nesting


def test_literals_and_masking():
    src = "const a = 'Steam\\x43lient', b = `t${\"in\"}x`, c = /re'x/g; d(`plain`, \"x\\\ny\")"
    lits = literals(src)
    assert [(x.kind, x.value) for x in lits] == [("str", "SteamClient"), ("tpl", None), ("str", "in"),
                                                ("regex", None), ("tpl", "plain"), ("str", "xy")]
    masked = mask_literals(src, lits)
    assert len(masked) == len(src) and masked.count("\n") == src.count("\n")
    assert "Steam" not in masked and "re'x" not in masked and "plain" not in masked
    assert masked.startswith("const a = '") and "${\"  \"}" in masked and "/    /g" in masked


@pytest.mark.parametrize("raw,value", [
    (r"Steam\x43lient", "SteamClient"),
    (r"SteamClient", "SteamClient"),
    (r"\u{53}team\u{0043}lient", "SteamClient"),
    (r"\123teamClient", "SteamClient"),         # legacy octal
    (r"a\nb\tc\\d\'e", "a\nb\tc\\d'e"),
    ("line\\\ncontinued", "linecontinued"),
    (r"bad \x4 and \u12 and \u{110000}", "bad x4 and u12 and u{110000}"),
    ("trailing\\", "trailing\\"),
])
def test_decode_string(raw, value):
    assert decode_string(raw) == value
