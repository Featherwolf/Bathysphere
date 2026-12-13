# SPDX-License-Identifier: GPL-2.0-or-later
"""L3 anchor packs: format, every lookup kind on small synthetic builds (webpack pretty and
minified, Vite), ambiguity, missing lookups with candidates, baselines, hostile input, the CLI
and the replay."""
import copy
import json
import os
import shutil

import pytest

from bathys_compat import anchors, l3check, l3replay
from bathys_compat.builds import dir_build, iter_dir_files, list_builds
from bathys_compat.cli import main
from bathys_compat.gitio import GitRepo
from bathys_compat.jsindex import JsFile
from bathys_compat.xxh import css_module_class, xxh64

from conftest import REPO_ROOT, git

ANCHORS = os.path.join(REPO_ROOT, "packages", "shim-l3", "anchors")
STYLE = "src/js/steampal/basicappdetailssectionstyler.module.scss"
CONT = css_module_class(STYLE, "AppDetailsContainer")
ROOT = css_module_class(STYLE, "AppDetailsRoot")

# ---------------------------------------------------------------------------- synthetic builds
WP_LIBRARY = '''(self.webpackChunksteamui = self.webpackChunksteamui || []).push([
  [1],
  {
    500: (e) => {
      e.exports = {
        AppDetailsContainer: "_2nsGqXzymHk0jsXBBWJ1a",
        AppDetailsRoot: "_3fp5y6tdU77MdrCQZtaS9",
        PlaySection: "_3scbHORkYB7utTUGfkMCC1",
      };
    },
    501: (e, t, n) => {
      "use strict";
      n.d(t, { A: () => Overview, M: () => j, R: () => routes });
      var a = n(500);
      const prefix = "/library",
        appRoute = (id) => `${prefix}/app/${id ?? ":appid"}`;
      function Overview(props) {
        const [tabs, setTabs] = useSetting("AppDetailsTabsActive", false);
        log("Overview rendered for the game page");
        return jsx(Panel, {
          className: a.AppDetailsRoot,
          children: jsx(Panel, {
            className: a.AppDetailsContainer,
            children: jsx(Tabs, {
              fnOnCancelFromTabHeader: () => props.FocusActionButton(),
              overview: props.overview,
            }),
          }),
        });
      }
      class MenuItem extends PureComponent {
        OnOKButton(e) {
          this.click();
        }
        OnMouseEnter() {}
        render() {
          return jsx("div", { className: "contextMenuItem" });
        }
      }
      let j = MenuItem;
      const routes = { App: (id) => `${appRoute(id)}` };
    },
    502: (e, t) => {
      t.createElement = function (a, b) {
        return [a, b];
      };
      t.useState = function (x) {
        return [x];
      };
      t.version = "19.1.1";
    },
  },
]);
'''

# The same code as a minifier writes it: no whitespace, single letters, backticks.
WP_LIBRARY_MIN = ('(self.webpackChunksteamui=self.webpackChunksteamui||[]).push([[1],{500:e=>{e.exports={'
                  'AppDetailsContainer:"_2nsGqXzymHk0jsXBBWJ1a",AppDetailsRoot:"_3fp5y6tdU77MdrCQZtaS9",'
                  'PlaySection:"_3scbHORkYB7utTUGfkMCC1"}},501:(e,t,n)=>{"use strict";n.d(t,{A:()=>o,M:()=>j,'
                  'R:()=>s});var a=n(500);const r=`/library`,i=e=>`${r}/app/${e??`:appid`}`;function o(e){const[t,n]'
                  '=u(`AppDetails\\x54absActive`,!1);l(`Overview rendered for the game page`);return c(p,{className:'
                  'a.AppDetailsRoot,children:c(p,{className:a.AppDetailsContainer,children:c(d,{'
                  'fnOnCancelFromTabHeader:()=>e.FocusActionButton(),overview:e.overview})})})}class f extends h{'
                  'OnOKButton(e){this.click()}OnMouseEnter(){}render(){return c(`div`,{className:`contextMenuItem`})}}'
                  'let j=f;const s={App:e=>`${i(e)}`}},502:(e,t)=>{t.createElement=function(e,t){return[e,t]},'
                  't.useState=function(e){return[e]},t.version="19.1.1"}}]);')

WP_CSS = '''.BasicUI ._2nsGqXzymHk0jsXBBWJ1a {
  display: flex;
  flex-flow: column;
  flex-grow: 1;
  height: calc(100vh - var(--basicui-header-height));
}
.BasicUI ._2nsGqXzymHk0jsXBBWJ1a .BoxSizerValidRegion {
  height: 85%;
}
.BasicUI ._3fp5y6tdU77MdrCQZtaS9 {
  background: rgba(14, 20, 27, 0.25);
}
.BasicUI ._3scbHORkYB7utTUGfkMCC1 {
  margin: 0 24px;
}
.GamepadMode .gpfocus {
  outline: none;
}
'''

VITE_UI = f'''const __vite__mapDeps = (i, m = __vite__mapDeps, d = m.f || (m.f = [`x.js`])) => i.map((i) => d[i]);
import {{ t as q }} from "./chunk~f025431ab0.js?contenthash=x";
var Aln = `40px`,
  Mln = `{CONT}`,
  Nln = `{ROOT}`;
var nA = `/library`,
  lA = (e) => `${{nA}}/app/${{e ?? `:appid`}}`;
function Nhr(e) {{
  let [n, r] = Js(`AppDetailsTabsActive`, !1);
  l(`Overview rendered for the game page`);
  return (0, Y.jsxs)(B, {{
    className: Nln,
    children: [
      (0, Y.jsx)(B, {{
        className: Mln,
        children: (0, Y.jsx)(zhr, {{ fnOnCancelFromTabHeader: () => e.FocusActionButton(), overview: e.overview }}),
      }}),
    ],
  }});
}}
var vg = class extends U.PureComponent {{
  OnOKButton(e) {{
    this.click();
  }}
  OnMouseEnter() {{}}
  render() {{
    return (0, Y.jsx)(`div`, {{ className: `contextMenuItem` }});
  }}
}};
function useMenu() {{
  return vg;
}}
var unused = class {{
  OnOKButton() {{}}
}};
var require_react = __commonJSMin((t) => {{
  t.createElement = function (a, b) {{
    return [a, b];
  }};
  t.useState = function (x) {{
    return [x];
  }};
}});
var Z = {{ Library: {{ App: {{ Root: (e) => `${{lA(e)}}` }} }} }};
export {{ Nhr as a, require_react as r, useMenu as u, Z as z }};
'''

VITE_CSS = f'''.BasicUI .{CONT} {{
  height: 0;
  height: calc(100vh - var(--basicui-header-height));
  flex-flow: column;
  flex-grow: 1;
}}
.BasicUI .{CONT} .BoxSizerValidRegion {{
  height: 85%;
}}
.BasicUI .{ROOT} {{
  background: #0e141b40;
}}
.GamepadMode .gpfocus {{
  outline: none;
}}
.ZtNAyb2pQ0A- {{
  margin: 0 24px;
}}
'''


def write_build(root, files: dict, clstamp: str) -> str:
    os.makedirs(root, exist_ok=True)
    for rel, text in files.items():
        p = os.path.join(root, rel)
        os.makedirs(os.path.dirname(p), exist_ok=True)
        with open(p, "w", encoding="utf-8", newline="") as f:
            f.write(text)
    with open(os.path.join(root, "changelist.txt"), "w") as f:
        f.write(clstamp + "\n")
    return root


@pytest.fixture()
def builds(tmp_path):
    return {
        "wp": write_build(str(tmp_path / "wp"), {"library.js": WP_LIBRARY, "css/library.css": WP_CSS}, "1001"),
        "wpmin": write_build(str(tmp_path / "wpmin"), {"library.js": WP_LIBRARY_MIN, "css/library.css": WP_CSS}, "1002"),
        "vite": write_build(str(tmp_path / "vite"), {"ui.js": VITE_UI, "css/ui.css": VITE_CSS}, "2001"),
    }


# ---------------------------------------------------------------------------- packs
def _lk(id, kind, find, reach=None, eras=("webpack", "vite")):
    d = {"id": id, "description": f"test lookup {id}", "kind": kind, "eras": list(eras), "cardinality": "one",
         "find": find}
    if reach:
        d["reach"] = reach
    return d


def make_pack(era: str) -> dict:
    cont = ({"via": "classMap", "keys": ["AppDetailsContainer", "AppDetailsRoot"], "key": "AppDetailsContainer"}
            if era == "webpack" else {"via": "cssModule", "file": STYLE, "name": "AppDetailsContainer", "value": CONT})
    lookups = [
        _lk("t.react", "export", {"type": "object", "members": ["createElement", "useState"]}, "module"),
        _lk("t.module", "module", {"strings": ["AppDetailsTabsActive"]}),
        _lk("t.overview", "component", {"strings": ["AppDetailsTabsActive"], "props": ["fnOnCancelFromTabHeader"]}, "live"),
        _lk("t.anchor", "domAnchor", {"component": "t.overview", "prop": "fnOnCancelFromTabHeader", "place": "before"}),
        _lk("t.route", "route", {"path": "/library/app/:appid"}),
        _lk("t.menuItem", "export", {"type": "class", "members": ["OnOKButton", "OnMouseEnter"],
                                     "strings": ["contextMenuItem"]}, "module"),
        _lk("t.container", "cssClass", cont, eras=(era,)),
        _lk("t.focus", "cssClass", {"via": "global", "name": "gpfocus"}),
    ]
    return {"schema": anchors.SCHEMA, "id": f"test-{era}", "version": 1,
            "appliesTo": {"bundler": era}, "description": "test pack",
            "points": {"quickAccessTab": {"description": "q", "lookups": ["t.react", "t.module"]},
                       "gamePageSection": {"description": "g", "lookups": ["t.overview", "t.anchor", "t.route",
                                                                           "t.container"]},
                       "libraryContextMenu": {"description": "c", "lookups": ["t.menuItem"]},
                       "themes": {"description": "t", "lookups": ["t.focus"]}},
            "lookups": lookups}


def check(build_dir, *packs, baseline_dir=None, style_paths=None):
    packs = [(p["id"], anchors.validate(copy.deepcopy(p))) for p in packs]
    want = l3check.Want.for_packs([p for _, p in packs])
    b = dir_build(build_dir)
    ix = l3check.BuildIndex(b, iter_dir_files(b, l3=True), want, style_paths=style_paths or [])
    baselines = {}
    if baseline_dir:
        bb = dir_build(baseline_dir)
        bix = l3check.BuildIndex(bb, iter_dir_files(bb, l3=True), want, style_paths=style_paths or [])
        baselines = {pid: l3check.baseline_for(bix, p) for pid, p in packs}
    return l3check.run(ix, packs, baselines)


def lookups(rep, pack_index=0):
    return {r["id"]: r for r in rep["packs"][pack_index]["lookups"]}


# ---------------------------------------------------------------------------- format
def test_real_packs_are_valid_and_match_the_schema():
    wp = anchors.load(os.path.join(ANCHORS, "webpack.json"))
    vt = anchors.load(os.path.join(ANCHORS, "vite.json"))
    assert wp["appliesTo"]["bundler"] == "webpack" and vt["appliesTo"]["bundler"] == "vite"
    # the bundler decides: a stable webpack build made after the beta's switch must still get the webpack pack
    assert wp["appliesTo"] == {"bundler": "webpack"} and vt["appliesTo"] == {"bundler": "vite"}
    for p in (wp, vt):
        assert set(anchors.STANDARD_POINTS) <= set(p["points"])
        assert all(lk["cardinality"] == "one" for lk in p["lookups"])
    # the same purposes keep the same ids across eras; the elements point leaves out what an era cannot resolve
    def shared(p):
        used = {i for n, pt in p["points"].items() if n != "elements" for i in pt["lookups"]}
        return [lk["id"] for lk in p["lookups"] if lk["id"] in used]
    assert shared(wp) == shared(vt)
    assert set(vt["points"]["elements"]["lookups"]) <= set(wp["points"]["elements"]["lookups"])
    jsonschema = pytest.importorskip("jsonschema")
    with open(os.path.join(ANCHORS, "schema.json"), encoding="utf-8") as f:
        schema = json.load(f)
    jsonschema.Draft202012Validator.check_schema(schema)
    v = jsonschema.Draft202012Validator(schema)
    for p in (wp, vt, make_pack("webpack"), make_pack("vite")):
        assert not list(v.iter_errors(p))


def test_schema_and_validator_agree_on_fields():
    with open(os.path.join(ANCHORS, "schema.json"), encoding="utf-8") as f:
        schema = json.load(f)
    assert set(schema["properties"]) == anchors.TOP_KEYS
    assert set(schema["required"]) == anchors.TOP_REQUIRED
    assert set(schema["$defs"]["lookupBase"]["properties"]) == anchors.LOOKUP_KEYS
    assert set(schema["$defs"]["lookupBase"]["properties"]["kind"]["enum"]) == set(anchors.KINDS)
    assert set(schema["$defs"]["markerFind"]["properties"]) == anchors.MARKER_KEYS
    by_title = {b["title"]: b for b in schema["$defs"]["lookup"]["oneOf"]}
    assert set(by_title) == set(anchors.KINDS)
    comp = by_title["component"]["properties"]["find"]["properties"]
    assert set(comp) | anchors.MARKER_KEYS == anchors.FIND_KEYS["component"]
    assert set(by_title["export"]["properties"]["find"]["properties"]) == anchors.FIND_KEYS["export"]
    css = {b["properties"]["via"]["const"]: set(b["properties"]) for b in by_title["cssClass"]["properties"]["find"]["oneOf"]}
    assert css == {k.split(":")[1]: v for k, v in anchors.FIND_KEYS.items() if k.startswith("cssClass:")}
    assert set(by_title["route"]["properties"]["find"]["properties"]) == anchors.FIND_KEYS["route"]
    assert set(by_title["domAnchor"]["properties"]["find"]["properties"]) == anchors.FIND_KEYS["domAnchor"]


@pytest.mark.parametrize("mutate, msg", [
    (lambda p: p.update(extra=1), "unknown field"),
    (lambda p: p["lookups"].append(copy.deepcopy(p["lookups"][0])), "duplicate id"),
    (lambda p: p["lookups"][3]["find"].update(component="t.nope"), "unknown lookup"),
    (lambda p: p["lookups"][3]["find"].update(component="t.route"), "must be a component lookup"),
    (lambda p: p["lookups"][6].update(find={"via": "cssModule", "file": STYLE, "name": "AppDetailsContainer",
                                            "value": "wrongValue1-"}), "is not the class name"),
    (lambda p: p["points"].pop("themes"), "missing standard point themes"),
    (lambda p: p["points"]["themes"].update(lookups=["t.react"]), "not used by any point"),
    (lambda p: p["points"]["gamePageSection"].update(lookups=["t.anchor", "t.route", "t.container"]),
     "needs 't.overview'"),
    (lambda p: p["lookups"][2]["find"].update(props=["not-an-identifier"]), "is not allowed here"),
    (lambda p: p["lookups"][2]["find"].update(strings=[], props=[]), "1..64 strings"),
    (lambda p: p["lookups"][2].pop("reach"), "reach: required"),
    (lambda p: p["lookups"][6].update(reach="module"), "not allowed for kind"),
    (lambda p: p["appliesTo"].update(minClstamp="20", maxClstamp="10"), "minClstamp is above"),
    (lambda p: p.update(version=True), "positive integer"),
    (lambda p: p["lookups"][1]["find"].update(strings=["lone \ud800"]), "lone surrogate"),
    (lambda p: p["lookups"][4]["find"].update(path="library/app"), "route path"),
    (lambda p: p["lookups"][6].update(find={"via": "cssModule", "file": "../../etc/x.module.scss", "name": "A",
                                            "value": "x-"}), "must be a .module.scss path"),
])
def test_pack_validation_rejects(mutate, msg):
    p = make_pack("webpack" if "classMap" not in msg else "webpack")
    if "is not the class name" in msg or "module.scss path" in msg:
        p = make_pack("vite")
    mutate(p)
    with pytest.raises(anchors.PackError, match=msg):
        anchors.validate(p)


def _patched(base, ops):
    """Apply a corpus mutant's edits (see packages/shim-l3/test/pack.test.ts) to a copy of its base."""
    root = copy.deepcopy(base)
    for op in ops:
        if "set" in op and not op["set"]:
            root = copy.deepcopy(op["value"])
            continue
        path = op.get("set", op.get("del", op.get("splice")))
        parent = path if "splice" in op else path[:-1]
        x = root
        for k in parent:
            x = x[k]
        if "splice" in op:
            x[op["at"]:op["at"] + op["remove"]] = copy.deepcopy(op["insert"])
        elif "del" in op:
            del x[path[-1]]
        else:
            x[path[-1]] = copy.deepcopy(op["value"])
    return root


def test_shim_l3_mutant_corpus_gets_the_same_verdicts():
    """Mutants of the shipped packs with packages/shim-l3's verdicts: compat-ci must agree on
    every one, newline and non-ASCII leaves included, and refuse with PackError, never a crash."""
    path = os.path.join(os.path.dirname(__file__), "fixtures", "l3", "pack-mutants.json")
    with open(path, encoding="utf-8") as f:
        corpus = json.load(f)
    assert corpus["schema"] == "bathysphere.l3-pack-mutants/1"
    assert len(corpus["mutants"]) >= 1000
    differ, crashes = [], []
    for i, m in enumerate(corpus["mutants"]):
        pack = _patched(corpus["bases"][m["base"]], m["ops"])
        try:
            anchors.validate(pack)
            ok = True
        except anchors.PackError:
            ok = False
        except Exception as e:                       # noqa: BLE001 (the point is to catch any crash)
            crashes.append((i, type(e).__name__, str(e)[:120]))
            continue
        if ok != m["valid"]:
            differ.append((i, m["ops"]))
    assert crashes == []
    assert differ == []
    # the corpus exercises both outcomes, and the newline/non-ASCII leaves
    assert 50 < sum(m["valid"] for m in corpus["mutants"]) < len(corpus["mutants"]) - 200
    leaves = json.dumps([m["ops"] for m in corpus["mutants"]])
    assert "abc\\n" in leaves and "foo\\u00e9" in leaves


@pytest.mark.parametrize("value", ["abc\n", "a1\n", "foo\u00e9", "\u0661\u0662"])
def test_patterns_match_whole_ascii_strings(value):
    """`$` must not match before a final newline, and `\\w`/digits must be ASCII only."""
    for mutate in (lambda p: p.update(id=value),
                   lambda p: p["lookups"][2]["find"].update(props=[value]),
                   lambda p: p["appliesTo"].update(minClstamp=value),
                   lambda p: p["lookups"][4]["find"].update(path="/" + value)):
        p = make_pack("webpack")
        mutate(p)
        with pytest.raises(anchors.PackError):
            anchors.validate(p)


@pytest.mark.parametrize("mutate", [
    lambda p: p["lookups"][3].update(find=["t.anchor"]),
    lambda p: p["lookups"][3]["find"].update(component=["t.overview"]),
    lambda p: p["lookups"][3]["find"].update(component={"x": 1}),
    lambda p: p["lookups"][6].update(kind="cssClass", find="x"),
    lambda p: p["lookups"][2]["find"].update(**{"in": ["t.library"]}),
    lambda p: p["lookups"][0]["find"].update(**{"in": ["t.module"]}),
    lambda p: p["lookups"][0]["find"].update(**{"in": 5}),
])
def test_malformed_values_are_refused_not_crashed(mutate):
    p = make_pack("webpack")
    mutate(p)
    with pytest.raises(anchors.PackError):
        anchors.validate(p)


def test_dependency_cycle_is_rejected():
    p = make_pack("webpack")
    p["lookups"].append(_lk("t.c1", "component", {"in": "t.c2", "strings": ["x"]}, "module"))
    p["lookups"].append(_lk("t.c2", "module", {"strings": ["y"]}))
    p["points"]["themes"]["lookups"] += ["t.c1", "t.c2"]
    anchors.validate(p)                               # module <- component: fine
    p["lookups"][-1] = _lk("t.c2", "component", {"in": "t.c1", "strings": ["y"]}, "module")
    with pytest.raises(anchors.PackError):
        anchors.validate(p)


def test_load_refuses_bad_files(tmp_path):
    big = tmp_path / "big.json"
    big.write_bytes(b" " * (4 * 1024 * 1024 + 1))
    with pytest.raises(anchors.PackError, match="larger than 4 MiB"):
        anchors.load(str(big))
    bad = tmp_path / "bad.json"
    bad.write_bytes(b"\xff\xfe{")
    with pytest.raises(anchors.PackError, match="not UTF-8"):
        anchors.load(str(bad))
    bad.write_text("{nope")
    with pytest.raises(anchors.PackError, match="not JSON"):
        anchors.load(str(bad))


def test_xxh64_and_vite_class_names():
    assert xxh64(b"") == 0xEF46DB3751D8E999
    assert xxh64(b"a") == 0xD24EC4F1A98C6E5B
    assert xxh64(b"abc") == 0x44BC2CF5AD770999
    assert xxh64(b"x" * 100) == xxh64(b"x" * 100) != xxh64(b"x" * 99)
    # values observed in Steam build 11272995
    assert css_module_class("../shared/js/ui/gamepadui/scrollfade.module.scss", "ScrollFade") == "bYH0yS6vdQ8-"
    q = "src/js/steampal/home/quickaccess/quickaccessmenu.module.scss"
    assert css_module_class(q, "QuickAccessMenu") == "QC-urYkMmYw-"       # `_` becomes `-`
    assert css_module_class(q, "Down") == "_4uT0h-3LOZA-"                 # digit start gets `_`
    assert css_module_class(STYLE, "AppDetailsContainer") == "hKFZHHtKR24-"
    assert css_module_class(STYLE, "AppDetailsRoot") == "FxbXgQP6ze4-"


def test_applies():
    p = make_pack("vite")
    p["appliesTo"].update(minClstamp="2000", maxClstamp="2999")
    assert anchors.applies(p, "vite", "2001")[0]
    assert not anchors.applies(p, "webpack", "2001")[0]
    assert "below" in anchors.applies(p, "vite", "1999")[1]
    assert "above" in anchors.applies(p, "vite", "3000")[1]
    assert not anchors.applies(p, "vite", None)[0]


# ---------------------------------------------------------------------------- every kind, both eras
def test_webpack_pretty_resolves_every_kind(builds):
    rep = check(builds["wp"], make_pack("webpack"))
    assert rep["ok"] and rep["packs"][0]["applies"]
    r = lookups(rep)
    assert all(x["status"] == "resolved" for x in r.values()), {k: v["status"] for k, v in r.items()}
    assert r["t.react"]["result"] == {"file": "library.js", "unit": "502", "reach": "export"}
    assert r["t.module"]["result"]["unit"] == "501"
    ov = r["t.overview"]["result"]
    assert (ov["unit"], ov["binding"], ov["reach"], ov["exports"]) == ("501", "Overview", "live", ["A"])
    assert r["t.anchor"]["result"]["prop"] == "fnOnCancelFromTabHeader"
    assert r["t.route"]["result"] == {"path": "/library/app/:appid"}
    mi = r["t.menuItem"]["result"]
    assert (mi["binding"], mi["exports"], mi["reach"]) == ("MenuItem", ["M"], "export")   # exported via `let j = MenuItem`
    assert r["t.container"]["result"] == {"class": "_2nsGqXzymHk0jsXBBWJ1a"}
    assert r["t.focus"]["result"] == {"class": "gpfocus"}
    ev = r["t.overview"]["evidence"][0]
    assert ev["file"] == "library.js" and ev["line"] == 18 and "AppDetailsTabsActive" in ev["snippet"]


def test_minified_and_pretty_resolve_the_same(builds):
    pretty = lookups(check(builds["wp"], make_pack("webpack")))
    mini = lookups(check(builds["wpmin"], make_pack("webpack")))
    assert all(x["status"] == "resolved" for x in mini.values()), {k: v["status"] for k, v in mini.items()}
    for k in pretty:
        a, b = pretty[k]["result"], mini[k]["result"]
        if "unit" in a:
            assert a["unit"] == b["unit"], k
        if "exports" in a:
            assert a["exports"] == b["exports"], k
        if "class" in a or "path" in a:
            assert a == b, k
    # the minified build escapes a marker (`\x54`) and uses backticks: still the same marker
    assert mini["t.overview"]["result"]["binding"] == "o"
    assert mini["t.overview"]["evidence"][0]["line"] == 1


def test_vite_resolves_every_kind(builds):
    rep = check(builds["vite"], make_pack("vite"))
    assert rep["ok"], to_text(rep)
    r = lookups(rep)
    assert r["t.react"]["result"]["binding"] == "require_react" and r["t.react"]["result"]["reach"] == "export"
    assert r["t.module"]["result"] == {"file": "ui.js", "unit": "ui.js", "line": 1}
    assert r["t.overview"]["result"]["binding"] == "Nhr"
    mi = r["t.menuItem"]["result"]
    # `vg` is not exported but used by an exported function: reachable through the module scope;
    # `unused` has OnOKButton too but lacks the rest
    assert (mi["binding"], mi["reach"]) == ("vg", "scope")
    assert r["t.container"]["result"] == {"class": CONT}
    assert r["t.container"]["evidence"][0]["file"] == "css/ui.css"
    assert r["t.route"]["status"] == "resolved"


def to_text(rep):
    return l3check.to_text(rep)


def test_reach_module_needs_an_export(builds, tmp_path):
    src = WP_LIBRARY.replace("n.d(t, { A: () => Overview, M: () => j, R: () => routes });",
                             "n.d(t, { A: () => Overview, R: () => routes });")
    d = write_build(str(tmp_path / "noexport"), {"library.js": src, "css/library.css": WP_CSS}, "1003")
    r = lookups(check(d, make_pack("webpack")))
    assert r["t.menuItem"]["status"] == "missing"
    c = r["t.menuItem"]["candidates"][0]
    assert c["identity"]["binding"] == "MenuItem" and "not reachable" in c["why"]
    # a live lookup does not need one
    assert r["t.overview"]["status"] == "resolved"


def test_exports_after_the_es_module_flag_and_a_class_map_without_key(tmp_path):
    # webpack writes `(n.r(t), n.d(t, {...}))` for an ES module (Steam's icons module): its exports
    # are reachable; a class map lookup without `key` (only a `classes.<map>` one) is the whole map, and
    # several distinct maps merge into one (the runtime's mergeMaps): it resolves, listing the others as merged
    src = WP_LIBRARY.replace('n.d(t, { A: () => Overview, M: () => j, R: () => routes });',
                             '(n.r(t), n.d(t, { A: () => Overview, M: () => j, R: () => routes }));')
    d = write_build(str(tmp_path / "flag"), {"library.js": src, "css/library.css": WP_CSS}, "1011")
    p = make_pack("webpack")
    p["lookups"].append(_lk("classes.tMap", "cssClass", {"via": "classMap", "keys": ["AppDetailsContainer", "PlaySection"]}, eras=("webpack",)))
    p["points"]["themes"]["lookups"].append("classes.tMap")
    other = copy.deepcopy(p)
    other["lookups"][-1]["id"] = "t.map"
    other["points"]["themes"]["lookups"][-1] = "t.map"
    with pytest.raises(anchors.PackError, match="find: missing field key"):
        anchors.validate(other)
    r = lookups(check(d, p))
    assert r["t.menuItem"]["status"] == "resolved" and r["t.menuItem"]["result"]["exports"] == ["M"]
    assert r["classes.tMap"]["status"] == "resolved" and r["classes.tMap"]["result"]["unit"] == "500", r["classes.tMap"]
    two = src.replace('    502: (e, t) => {', '    503: (e) => {\n      e.exports = { AppDetailsContainer: "x1", PlaySection: "x2" };\n    },\n    502: (e, t) => {')
    d2 = write_build(str(tmp_path / "two"), {"library.js": two, "css/library.css": WP_CSS}, "1012")
    r2 = lookups(check(d2, p))
    m = r2["classes.tMap"]
    assert m["status"] == "resolved" and len(m["merged"]) == 1 and m["merged"][0] != m["evidence"][0], m
    assert m["result"]["unit"] in ("500", "503")
    assert r2["t.container"]["status"] == "resolved"     # with `key`, the value of the map that has every key


def test_a_subclass_exported_next_to_the_class_is_another_class(tmp_path):
    # Steam's TextField module exports TextField and a subclass of it. A class lookup counts the
    # members a class body declares, so the subclass never matches (shim-l3 counts own members at
    # runtime, the same rule: packages/shim-l3/test/resolver.test.ts).
    src = WP_LIBRARY.replace("n.d(t, { A: () => Overview, M: () => j, R: () => routes });",
                             "n.d(t, { A: () => Overview, M: () => j, S: () => Sub, R: () => routes });")
    src = src.replace("      let j = MenuItem;", "      class Sub extends MenuItem {}\n      let j = MenuItem;")
    assert "S: () => Sub" in src and "class Sub extends MenuItem" in src
    d = write_build(str(tmp_path / "sub"), {"library.js": src, "css/library.css": WP_CSS}, "1010")
    r = lookups(check(d, make_pack("webpack")))["t.menuItem"]
    assert r["status"] == "resolved", r
    assert r["result"]["binding"] == "MenuItem"


def test_markers_never_match_comments_or_partial_tokens(tmp_path):
    src = WP_LIBRARY.replace('useSetting("AppDetailsTabsActive", false)', 'useSetting("AppDetailsTabsActiveX", false) '
                             '/* "AppDetailsTabsActive" */ // "AppDetailsTabsActive"')
    src = src.replace("fnOnCancelFromTabHeader: () =>", "fnOnCancelFromTabHeaderX: () =>")
    d = write_build(str(tmp_path / "x"), {"library.js": src, "css/library.css": WP_CSS}, "1004")
    r = lookups(check(d, make_pack("webpack")))
    assert r["t.overview"]["status"] == "missing"
    assert r["t.anchor"]["status"] == "blocked" and r["t.anchor"]["blocked_by"] == ["t.overview"]
    assert r["t.module"]["status"] == "missing"


# ---------------------------------------------------------------------------- ambiguity and candidates
def test_ambiguous_lists_all_matches_and_disambiguators(tmp_path):
    twin = '''
      function OverviewTwin(props) {
        const [tabs] = useSetting("AppDetailsTabsActive", false);
        log("The twin with its own message");
        return jsx(Tabs, { fnOnCancelFromTabHeader: null });
      }
      class MenuItem extends PureComponent {'''
    src = WP_LIBRARY.replace("\n      class MenuItem extends PureComponent {", twin, 1)
    d = write_build(str(tmp_path / "amb"), {"library.js": src, "css/library.css": WP_CSS}, "1005")
    rep = check(d, make_pack("webpack"))
    assert not rep["ok"]
    r = lookups(rep)["t.overview"]
    assert r["status"] == "ambiguous" and r["match_count"] == 2
    assert sorted(m["identity"]["binding"] for m in r["matches"]) == ["Overview", "OverviewTwin"]
    sugg = {c["identity"]["binding"]: c["suggest"]["addStrings"] for c in r["candidates"]}
    assert "Overview rendered for the game page" in sugg["Overview"]
    assert "The twin with its own message" in sugg["OverviewTwin"]
    pt = rep["packs"][0]["points"]["gamePageSection"]
    assert not pt["ok"] and set(pt["broken"]) == {"t.overview", "t.anchor"}
    assert rep["packs"][0]["points"]["themes"]["ok"]
    md = l3check.to_markdown(rep)
    assert "2 matches (exactly one is required)" in md and "addStrings" in md


def test_missing_with_partial_candidate(tmp_path):
    src = WP_LIBRARY.replace('"AppDetailsTabsActive"', '"AppDetailsTabsOpen"')
    d = write_build(str(tmp_path / "ren"), {"library.js": src, "css/library.css": WP_CSS}, "1006")
    r = lookups(check(d, make_pack("webpack")))["t.overview"]
    assert r["status"] == "missing"
    c = r["candidates"][0]
    assert c["rank"] == 1 and c["identity"]["binding"] == "Overview" and c["score"] == 0.5
    assert 'lacks string "AppDetailsTabsActive"' in c["why"]
    assert c["evidence"][0]["line"] == 25          # fnOnCancelFromTabHeader


def test_class_map_renamed_key_is_suggested(tmp_path):
    src = WP_LIBRARY.replace('AppDetailsContainer: "_2nsGq', 'AppDetailsContainerOuter: "_2nsGq')
    d = write_build(str(tmp_path / "key"), {"library.js": src, "css/library.css": WP_CSS}, "1007")
    r = lookups(check(d, make_pack("webpack")))["t.container"]
    assert r["status"] == "missing"
    c = r["candidates"][0]
    assert c["suggest"]["renamedKey"] == ["AppDetailsContainerOuter"]


def test_baseline_finds_the_successor_across_the_vite_switch(builds):
    """The webpack pack on the Vite build: code lookups carry over (markers are tokens), the class
    map is gone; the CSS rules of the old class point at the new one, and a known style file
    names it."""
    rep = check(builds["vite"], make_pack("webpack"), baseline_dir=builds["wp"], style_paths=[STYLE])
    p = rep["packs"][0]
    assert not p["applies"] and not rep["ok"] and "no anchor pack applies" in rep["problem"]
    r = lookups(rep)
    assert r["t.overview"]["status"] == "resolved" and r["t.react"]["status"] == "resolved"
    cont = r["t.container"]
    assert cont["status"] == "missing"
    top = cont["candidates"][0]
    assert top["identity"] == {"class": CONT}
    assert top["suggest"] == {"kind": "cssClass", "find": {"via": "cssModule", "file": STYLE,
                                                           "name": "AppDetailsContainer", "value": CONT}}
    assert "CSS rules" in top["why"]


DECOY_STYLE = "../shared/js/ui/events/discussionwidget.module.scss"


def _switch_with_decoy(tmp_path):
    """The real 2026-11-19 case for a class lookup: the successor is only recognisable by its
    rules (about 40% alike: its style file is not known yet), while hashing the same class name
    with a known but unrelated style file hits a class whose rules have nothing in common."""
    decoy = css_module_class(DECOY_STYLE, "AppDetailsContainer")
    old_css = (".BasicUI ._2nsGqXzymHk0jsXBBWJ1a {\n  display: flex;\n  flex-flow: column;\n  flex-grow: 1;\n"
               "  height: 100px;\n}\n.BasicUI ._3fp5y6tdU77MdrCQZtaS9 {\n  background: red;\n}\n")
    new_css = (f".BasicUI .{CONT} {{\n  display: flex;\n  flex-flow: column;\n  color: red;\n  width: 5px;\n}}\n"
               f".{decoy} {{\n  margin: 0 24px;\n}}\n.BasicUI .{ROOT} {{\n  background: red;\n}}\n")
    wp = write_build(str(tmp_path / "wp-d"), {"library.js": WP_LIBRARY, "css/library.css": old_css}, "1001")
    vite = write_build(str(tmp_path / "vite-d"), {"ui.js": VITE_UI, "css/ui.css": new_css}, "2001")
    return wp, vite, decoy


def test_a_name_hit_whose_rules_disagree_ranks_below_a_rules_match(tmp_path):
    wp, vite, decoy = _switch_with_decoy(tmp_path)
    cont = lookups(check(vite, make_pack("webpack"), baseline_dir=wp, style_paths=[DECOY_STYLE]))["t.container"]
    assert cont["status"] == "missing"
    by_class = {c["identity"]["class"]: c for c in cont["candidates"]}
    assert set(by_class) >= {CONT, decoy}
    assert 0.3 <= by_class[CONT]["score"] < 0.5                 # found by its rules alone
    assert "0% like the old class" in by_class[decoy]["why"]
    assert cont["candidates"][0]["identity"] == {"class": CONT}, [(c["identity"], c["score"]) for c in cont["candidates"]]
    assert by_class[decoy]["rank"] > 1
    # name and rules agreeing still ranks first
    agree = lookups(check(vite, make_pack("webpack"), baseline_dir=wp, style_paths=[STYLE, DECOY_STYLE]))["t.container"]
    top = agree["candidates"][0]
    assert top["identity"] == {"class": CONT} and top["score"] >= 0.65
    assert top["suggest"]["find"] == {"via": "cssModule", "file": STYLE, "name": "AppDetailsContainer", "value": CONT}


def test_candidates_do_not_depend_on_the_other_packs_checked_with_it(tmp_path):
    """The daily job checks each pack alone; a maintainer may pass both. Another pack's style
    files (here: the Vite pack's, which name the answer) must not change a pack's candidates."""
    wp, vite, _ = _switch_with_decoy(tmp_path)
    pw, pv = tmp_path / "w.json", tmp_path / "v.json"
    pw.write_text(json.dumps(make_pack("webpack")))
    pv.write_text(json.dumps(make_pack("vite")))
    reps = {}
    for name, packs in (("alone", [pw]), ("together", [pw, pv])):
        js = tmp_path / f"{name}.json"
        args = ["l3-check", "--steamui", vite, "--baseline-steamui", wp, "--json", str(js)]
        for p in packs:
            args += ["--pack", str(p)]
        main(args)
        rep = json.loads(js.read_text())
        reps[name] = next(p for p in rep["packs"] if p["id"] == "test-webpack")
    assert reps["alone"]["lookups"] == reps["together"]["lookups"]
    cont = {r["id"]: r for r in reps["together"]["lookups"]}["t.container"]
    assert cont["status"] == "missing" and cont["candidates"]
    # STYLE is only known from the Vite pack: no candidate may be derived from it
    assert all((c.get("suggest") or {}).get("find", {}).get("via") != "cssModule" for c in cont["candidates"])
    # a pack's own style files are used: its container lookup names a file that moved, another
    # of its lookups names the file the class is in now
    pack = make_pack("vite")
    old = "src/js/steampal/old.module.scss"
    pack["lookups"][6]["find"].update(file=old, value=css_module_class(old, "AppDetailsContainer"))
    pack["points"]["themes"]["lookups"].append("t.root")
    pack["lookups"].append(_lk("t.root", "cssClass", {"via": "cssModule", "file": STYLE, "name": "AppDetailsRoot",
                                                      "value": ROOT}, eras=("vite",)))
    r = lookups(check(vite, pack))
    assert r["t.root"]["status"] == "resolved" and r["t.container"]["status"] == "missing"
    top = r["t.container"]["candidates"][0]
    assert top["identity"] == {"class": CONT} and top["suggest"]["find"]["file"] == STYLE


def test_replay_uses_the_style_paths_known_at_each_build(builds, tmp_path):
    root = str(tmp_path / "STsp")
    _steamtracking(root, [builds["wp"], builds["vite"]])
    repo = GitRepo(root, allow_fetch=False)
    bs = list_builds(repo)
    assert l3replay.style_paths_at(repo, bs[0].commit) == []          # no tools/chunk_names.ts there
    seen = []

    def paths(b):
        seen.append(b.commit)
        return [STYLE] if b.commit == bs[-1].commit else []
    pw = make_pack("webpack")
    cache = str(tmp_path / "cache")
    l3replay.run(repo, bs, [("w", pw)], style_paths=paths, cache_dir=cache)
    assert sorted(seen) == sorted(b.commit for b in bs)
    n = len(os.listdir(cache))
    l3replay.run(repo, bs, [("w", pw)], style_paths=[], cache_dir=cache)
    assert len(os.listdir(cache)) > n            # the cache is keyed on the style paths too


def test_baseline_fingerprint_finds_a_renamed_component(builds, tmp_path):
    # both markers changed, the rest of what the component says is the same
    src = WP_LIBRARY.replace('"AppDetailsTabsActive"', '"AppDetailsTabsOpen"').replace(
        "fnOnCancelFromTabHeader", "fnCancelFromTabs").replace(
        'log("Overview rendered for the game page");',
        'log("Overview rendered for the game page"); log("a second message"); log("and a third one");')
    base = WP_LIBRARY.replace('log("Overview rendered for the game page");',
                              'log("Overview rendered for the game page"); log("a second message"); '
                              'log("and a third one");')
    bdir = write_build(str(tmp_path / "base"), {"library.js": base, "css/library.css": WP_CSS}, "1008")
    d = write_build(str(tmp_path / "new"), {"library.js": src, "css/library.css": WP_CSS}, "1009")
    r = lookups(check(d, make_pack("webpack"), baseline_dir=bdir))["t.overview"]
    assert r["status"] == "missing"
    top = r["candidates"][0]
    assert top["identity"]["binding"] == "Overview"
    assert "strings of Overview" in top["why"]


def test_dom_anchor_and_route_candidates(tmp_path):
    src = WP_LIBRARY.replace("fnOnCancelFromTabHeader: () =>", "fnOnCancelFromTabHeaders: () =>").replace(
        'fnOnCancelFromTabHeader"', 'x"')
    src = src.replace("${prefix}/app/${id", "${prefix}/game/${id")
    d = write_build(str(tmp_path / "anc"), {"library.js": src, "css/library.css": WP_CSS}, "1010")
    pack = make_pack("webpack")
    pack["lookups"][2]["find"] = {"strings": ["AppDetailsTabsActive"]}
    r = lookups(check(d, pack))
    a = r["t.anchor"]
    assert a["status"] == "missing" and a["candidates"][0]["identity"]["prop"] == "fnOnCancelFromTabHeaders"
    rt = r["t.route"]
    assert rt["status"] == "missing" and rt["candidates"][0]["identity"] == {"path": "/library/game/:appid"}


def test_css_global_and_module_candidates(tmp_path, builds):
    pack = make_pack("vite")
    pack["lookups"][7]["find"]["name"] = "gpfocused"
    pack["lookups"][6]["find"] = {"via": "cssModule", "file": "src/js/steampal/old.module.scss",
                                  "name": "AppDetailsContainer",
                                  "value": css_module_class("src/js/steampal/old.module.scss", "AppDetailsContainer")}
    r = lookups(check(builds["vite"], pack, style_paths=[STYLE, "src/js/steampal/old.module.scss"]))
    assert r["t.focus"]["status"] == "missing"
    assert r["t.focus"]["candidates"][0]["identity"] == {"class": "gpfocus"}
    c = r["t.container"]
    assert c["status"] == "missing"
    assert c["candidates"][0]["suggest"]["find"]["file"] == STYLE      # the file moved


# ---------------------------------------------------------------------------- hostile input
def test_hostile_input_does_not_crash_or_leak(tmp_path):
    nasty = ("(" * 200_000) + "\n"                              # deep nesting, unbalanced
    nasty += '"unterminated string\n`unterminated ${ template\n/unterminated regex\n'
    nasty += 'const ŝtëam = "émoji 🎮 \\ud800 lone surrogate", x = a / b / c;\n'
    nasty += 'const bidi = "‮AppDetailsTabsActive‬";\n'
    nasty += "\x00\x01 NUL and control bytes\n"
    nasty += 'var inj = "| ![x](http://example.invalid/i.png) <img src=x> `code` [l](javascript:x)";\n'
    nasty += "}" * 50_000 + ")" * 10 + "]"
    nasty += "\n" + '"AppDetailsTabsActive";' * 3
    big = "x = [" + ",".join(['"filler string %d"' % i for i in range(300_000)]) + "];\n"
    d = write_build(str(tmp_path / "nasty"), {"library.js": nasty, "big.js": big, "css/x.css": '.a { b: "}" } .c\\{ {'},
                    "1011")
    rep = check(d, make_pack("webpack"))
    assert not rep["ok"]
    out = l3check.to_json(rep)
    json.loads(out)
    assert not any(0xD800 <= ord(ch) <= 0xDFFF for ch in out)
    assert "‮" not in out and "\x00" not in out
    md = l3check.to_markdown(rep)
    assert "![x](" not in md and "<img" not in md and "‮" not in md
    # the JsFile scanner itself: no recursion, all brackets accounted for
    f = JsFile("n.js", nasty)
    assert len(f.opens) >= 200_000


def test_markdown_escapes_snippets(tmp_path):
    src = WP_LIBRARY.replace('log("Overview rendered for the game page");',
                             'log("| ![p](http://example.invalid/) <script>x</script> `tick` |");')
    src = src.replace('"AppDetailsTabsActive"', '"AppDetailsTabsOpen"')
    d = write_build(str(tmp_path / "md"), {"library.js": src, "css/library.css": WP_CSS}, "1012")
    rep = check(d, make_pack("webpack"))
    md = l3check.to_markdown(rep)
    assert "<script>" not in md and "![p](" not in md
    for line in md.splitlines():
        if line.startswith("| ") and "Overview" in line:
            # unescaped pipes would add table columns
            assert line.count(" | ") <= 6


def test_size_limits(tmp_path, monkeypatch):
    d = write_build(str(tmp_path / "huge"), {"library.js": WP_LIBRARY}, "1013")
    monkeypatch.setattr(l3check, "MAX_FILE_BYTES", 1000)
    p = tmp_path / "p.json"
    p.write_text(json.dumps(make_pack("webpack")))
    assert main(["l3-check", "--steamui", d, "--pack", str(p)]) == 2


# ---------------------------------------------------------------------------- CLI
def test_cli_exit_codes(builds, tmp_path, capsys):
    wp, vt = tmp_path / "wp.json", tmp_path / "vt.json"
    wp.write_text(json.dumps(make_pack("webpack")))
    vt.write_text(json.dumps(make_pack("vite")))
    js, md = tmp_path / "o.json", tmp_path / "o.md"
    assert main(["l3-check", "--steamui", builds["wp"], "--pack", str(wp), "--pack", str(vt),
                 "--json", str(js), "--markdown", str(md)]) == 0
    rep = json.loads(js.read_text())
    assert rep["schema"] == "bathysphere.l3-check/1" and rep["applicable_packs"] == ["test-webpack"]
    assert md.read_text().startswith("## L3 anchor check")
    out = capsys.readouterr().out
    assert "test-webpack v1 (applies): OK" in out and out.rstrip().endswith("PASS")
    # only a pack for the other era: L3 would be unavailable -> 1
    assert main(["l3-check", "--steamui", builds["vite"], "--pack", str(wp)]) == 1
    # with a baseline directory, candidates point at the Vite class
    assert main(["l3-check", "--steamui", builds["vite"], "--pack", str(wp), "--baseline-steamui", builds["wp"],
                 "--json", str(js)]) == 1
    rep = json.loads(js.read_text())
    cont = next(r for r in rep["packs"][0]["lookups"] if r["id"] == "t.container")
    assert cont["candidates"][0]["identity"] == {"class": CONT}
    # cannot run: bad pack, missing build, no JS
    bad = tmp_path / "bad.json"
    bad.write_text("{}")
    assert main(["l3-check", "--steamui", builds["wp"], "--pack", str(bad)]) == 2
    assert main(["l3-check", "--steamui", str(tmp_path / "nope"), "--pack", str(wp)]) == 2
    empty = write_build(str(tmp_path / "empty"), {"css/a.css": ".a{}"}, "1")
    assert main(["l3-check", "--steamui", empty, "--pack", str(wp)]) == 2
    same = tmp_path / "same.json"
    same.write_text(json.dumps(make_pack("webpack")))
    assert main(["l3-check", "--steamui", builds["wp"], "--pack", str(wp), "--pack", str(same)]) == 2


def test_real_packs_load_in_the_cli(builds, tmp_path):
    # the real packs run on the synthetic build (most lookups are missing there): exit 1, not 2
    assert main(["l3-check", "--steamui", builds["wp"], "--pack", os.path.join(ANCHORS, "webpack.json"),
                 "--pack", os.path.join(ANCHORS, "vite.json"), "--json", str(tmp_path / "r.json")]) == 1
    rep = json.loads((tmp_path / "r.json").read_text())
    assert [p["id"] for p in rep["packs"]] == ["steamui-webpack", "steamui-vite"]


# ---------------------------------------------------------------------------- replay
def _steamtracking(root, dirs):
    os.makedirs(root)
    git("init", "-q", "-b", "master", cwd=root)
    with open(os.path.join(root, "README.md"), "w") as f:
        f.write("fixture\n")
    git("add", "-A", cwd=root)
    env = {"GIT_AUTHOR_DATE": "2026-01-01T00:00:00+00:00", "GIT_COMMITTER_DATE": "2026-01-01T00:00:00+00:00"}
    git("commit", "-q", "-m", "init", cwd=root, env=env)
    for i, d in enumerate(dirs):
        dst = os.path.join(root, "ClientExtracted", "steamui")
        shutil.rmtree(dst, ignore_errors=True)
        shutil.copytree(d, dst, copy_function=shutil.copyfile)
        date = f"2026-01-{2 + i:02d}T00:00:00+00:00"
        git("add", "-A", cwd=root)
        git("commit", "-q", "-m", f"build {i}", cwd=root, env={"GIT_AUTHOR_DATE": date, "GIT_COMMITTER_DATE": date})


def test_replay_reports_the_switch_and_the_successor(builds, tmp_path):
    root = str(tmp_path / "ST")
    _steamtracking(root, [builds["wp"], builds["wpmin"], builds["vite"]])
    wp, vt = tmp_path / "wp.json", tmp_path / "vt.json"
    pw, pv = make_pack("webpack"), make_pack("vite")
    pv["appliesTo"]["minClstamp"] = "2000"
    wp.write_text(json.dumps(pw))
    vt.write_text(json.dumps(pv))
    js, md = tmp_path / "r.json", tmp_path / "r.md"
    args = ["l3-replay", "--steamtracking", root, "--offline", "--all", "--pack", str(wp), "--pack", str(vt),
            "--style-paths", os.devnull, "--json", str(js), "--markdown", str(md), "-q"]
    assert main(args + ["--cache", str(tmp_path / "cache")]) == 0
    rep = json.loads(js.read_text())
    assert rep["schema"] == "bathysphere.l3-replay/1" and rep["totals"]["builds_checked"] == 3
    pk = {p["id"]: p for p in rep["packs"]}
    w = pk["test-webpack"]
    assert w["applies_in"] == 2 and w["ok_where_applies"] == 2
    t = {x["id"]: x for x in w["lookups"]}
    ev = t["t.container"]["events"]
    assert len(ev) == 1 and ev[0]["type"] == "broke" and ev[0]["at"]["bundler"] == "vite"
    assert ev[0]["status"] == "missing" and ev[0]["successor"] == {"pack": "test-vite", "result": "class:" + CONT}
    assert ev[0]["successor_rank"] == 1
    ov = t["t.overview"]
    assert ov["resolved_in"] == 3 and not [e for e in ov["events"] if e["type"] == "broke"]   # carries over
    # it is the same function each time, renamed by the minifier and moved by the bundler
    assert ov["events"] == [] and ov["moved"] == 2
    vc = {x["id"]: x for x in pk["test-vite"]["lookups"]}["t.container"]
    assert [e["type"] for e in vc["events"]] == ["first_resolved"]
    v = pk["test-vite"]
    assert v["applies_in"] == 1 and v["ok_where_applies"] == 1
    text = md.read_text()
    assert "# L3 anchor replay" in text and "successor (from `test-vite`) is candidate #1" in text
    # the cache gives the same answer, and so do several processes
    assert main(args + ["--cache", str(tmp_path / "cache")]) == 0
    assert json.loads(js.read_text())["packs"] == rep["packs"]
    assert main(args + ["--jobs", "2"]) == 0
    assert json.loads(js.read_text())["packs"] == rep["packs"]


def test_committed_replay_report_matches_its_json():
    """replay/l3-all-local-builds.md is what to_markdown makes of the committed JSON (so the two
    cannot drift apart), and its build ids are plain text a maintainer can grep for."""
    base = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "replay", "l3-all-local-builds")
    with open(base + ".json", encoding="utf-8") as f:
        rep = json.load(f)
    with open(base + ".md", encoding="utf-8") as f:
        md = f.read()
    assert l3replay.to_markdown(rep) == md
    assert "⁠" not in md and "a1743f64" in md
    breaks = [(p["id"], lk["id"], e) for p in rep["packs"] for lk in p["lookups"] for e in lk["events"]
              if e["type"] == "broke"]
    assert sorted(x[1] for x in breaks) == ["gamePage.containerClass", "theme.appDetailsRoot", "theme.qamContainer"]
    assert all(e["successor_rank"] == 1 for _, _, e in breaks)


def test_replay_partial_builds_report_unknown(builds, tmp_path):
    root = str(tmp_path / "ST2")
    _steamtracking(root, [builds["wp"], builds["vite"]])
    repo = GitRepo(root, allow_fetch=False)
    bs = list_builds(repo)
    pw = make_pack("webpack")
    files, missing = l3replay.read_build(repo, bs[0], allow_partial=True)
    assert missing == [] and len(list(files)) == 3
    rep = l3replay.run(repo, bs, [("w", pw)], style_paths=[])
    assert rep["totals"]["builds_checked"] == 2
    row = rep["builds"][1]
    assert row["packs"]["test-webpack"]["missing"] >= 1
    assert l3replay.parse_style_paths('x = ["src/a/b.module.scss", "../shared/c.module.scss", "/abs.module.scss"]') == [
        "src/a/b.module.scss", "../src/a/b.module.scss", "shared/c.module.scss", "../shared/c.module.scss"]


# ---------------------------------------------------------------------------- the real builds (optional)
ST = os.environ.get("BATHYS_STEAMTRACKING")


@pytest.mark.skipif(not ST, reason="set BATHYS_STEAMTRACKING to a SteamTracking clone to check the real packs")
def test_real_packs_resolve_on_the_newest_build_of_their_era(tmp_path):
    """Every lookup of each real pack resolves to exactly one match on the newest build of its era."""
    repo = GitRepo(ST, allow_fetch=False)
    seen = {}
    for b in reversed(list_builds(repo)):
        js = tmp_path / f"{b.id}.json"
        main(["l3-check", "--steamtracking", ST, "--rev", b.commit, "--offline",
              "--pack", os.path.join(ANCHORS, "webpack.json"), "--pack", os.path.join(ANCHORS, "vite.json"),
              "--json", str(js)])
        rep = json.loads(js.read_text())
        era = rep["build"]["bundler"]
        if era in seen:
            continue
        seen[era] = b.id
        pack = next(p for p in rep["packs"] if p["applies"])
        assert pack["id"] == f"steamui-{era}"
        assert pack["ok"], [(r["id"], r["status"]) for r in pack["lookups"] if r["status"] != "resolved"]
        if len(seen) == 2:
            break
    assert set(seen) == {"webpack", "vite"}
