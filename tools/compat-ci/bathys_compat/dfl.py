# SPDX-License-Identifier: GPL-2.0-or-later
"""Read what `@decky/ui` (decky-frontend-lib) types, without running anything from it.

* `typed_methods()`: the `SteamClient.<Namespace>.<Method>` names its typings declare
  (src/globals/steam-client), i.e. what plugin authors actually call.
* `class_filters()`: its `findClassModule((m) => m.A && !m.B)` filters, used as the
  L3 comparison set in the replay.

The clone is read either from its working tree or, with `rev`, from git objects
(`git show`-like, read-only).
"""
from __future__ import annotations

import json
import os
import posixpath
import re
from dataclasses import dataclass

from .gitio import GitError, GitRepo
from .jsscan import blank_comments

STEAM_CLIENT_DIR = "src/globals/steam-client"


class DflError(RuntimeError):
    pass


class DflSource:
    """File access to a decky-frontend-lib checkout, at its working tree or a git rev."""

    def __init__(self, root: str, rev: str | None = None):
        self.root = os.path.abspath(root)
        self.rev = rev
        self.repo: GitRepo | None = None
        self.commit: str | None = None
        if os.path.isdir(os.path.join(self.root, ".git")) or rev:
            try:
                self.repo = GitRepo(self.root, allow_fetch=False)
                self.commit = self.repo.rev_parse(rev or "HEAD")
            except GitError:
                if rev:
                    raise
                self.repo = None
        if rev and not self.commit:
            raise DflError(f"{root}: cannot resolve {rev}")

    def read(self, rel: str) -> str | None:
        if self.rev:
            data = self.repo.show_file(self.commit, rel)
            return None if data is None else data.decode("utf-8", "replace")
        p = os.path.join(self.root, rel)
        if not os.path.isfile(p):
            return None
        with open(p, encoding="utf-8", errors="replace") as f:
            return f.read()

    def list(self, rel_dir: str) -> list[str]:
        """Files under rel_dir (recursive), as root-relative posix paths."""
        if self.rev:
            entries = self.repo.ls_tree(self.commit, rel_dir)
            return sorted(e.path for e in entries if e.type == "blob")
        base = os.path.join(self.root, rel_dir)
        out = []
        for d, dirs, files in os.walk(base):
            dirs[:] = sorted(x for x in dirs if x != "node_modules")
            for f in files:
                out.append(os.path.relpath(os.path.join(d, f), self.root).replace(os.sep, "/"))
        return sorted(out)

    def meta(self) -> dict:
        version = None
        pkg = self.read("package.json")
        if pkg:
            try:
                version = json.loads(pkg).get("version")
            except ValueError:
                version = None
        return {"package": "@decky/ui", "version": version, "commit": self.commit}


# ---------------------------------------------------------------------------- TS parsing
RE_IMPORT = re.compile(r"import\s+(?:type\s+)?\{([^}]*)\}\s*from\s*[\"']([^\"']+)[\"']")
RE_IFACE = re.compile(r"(?:export\s+)?interface\s+([A-Za-z_$][\w$]*)\s*(?:<[^{]*?>)?\s*(?:extends\s+([^{]+?))?\s*\{")
RE_MEMBER = re.compile(r"(?:^|(?<=[;,{\n]))[ \t]*(?:readonly\s+)?([A-Za-z_$][\w$]*)\s*(\?)?\s*(<|\(|:)")


def _strip_strings(code: str) -> str:
    """Replace string literal contents with spaces (lengths kept) after comments are gone."""
    return re.sub(r"\"(?:[^\"\\\n]|\\.)*\"|'(?:[^'\\\n]|\\.)*'|`(?:[^`\\]|\\.)*`",
                  lambda m: m.group(0)[0] + " " * (len(m.group(0)) - 2) + m.group(0)[-1], code)


def _match_brace(code: str, i: int) -> int:
    """code[i] == '{'. Index of the matching '}' (strings/comments already blanked)."""
    depth = 0
    for j in range(i, len(code)):
        c = code[j]
        if c == "{":
            depth += 1
        elif c == "}":
            depth -= 1
            if depth == 0:
                return j
    raise DflError("unbalanced braces")


def _depth0_mask(body: str) -> list[bool]:
    """For each char of an interface body: is it at nesting depth 0 (outside (), {}, [], <>)?"""
    mask = []
    depth = 0
    i = 0
    n = len(body)
    while i < n:
        c = body[i]
        if c == "=" and i + 1 < n and body[i + 1] == ">":
            mask += [depth == 0, depth == 0]
            i += 2
            continue
        if c in "({[<":
            mask.append(depth == 0)
            depth += 1
        elif c in ")}]>":
            depth = max(0, depth - 1)
            mask.append(depth == 0)
        else:
            mask.append(depth == 0)
        i += 1
    return mask


@dataclass
class Interface:
    name: str
    methods: set[str]
    properties: dict[str, str]   # name -> type text (for namespace properties)
    extends: list[str]


def parse_interfaces(src: str) -> dict[str, Interface]:
    code = _strip_strings(blank_comments(src))
    out: dict[str, Interface] = {}
    for m in RE_IFACE.finditer(code):
        name = m.group(1)
        open_i = m.end() - 1
        close_i = _match_brace(code, open_i)
        body = code[open_i + 1:close_i]
        mask = _depth0_mask(body)
        methods: set[str] = set()
        props: dict[str, str] = {}
        for mm in RE_MEMBER.finditer(body):
            if not mask[mm.start(1)]:
                continue
            member, kind = mm.group(1), mm.group(3)
            if kind in "<(":
                methods.add(member)
                continue
            # property: take its type up to the next depth-0 ';' or newline-terminated member
            j = mm.end()
            k = j
            while k < len(body) and not (mask[k] and body[k] in ";,\n"):
                k += 1
            typ = body[j:k].strip()
            if re.match(r"^\(.*\)\s*=>", typ, re.S) or re.match(r"^<.*>\s*\(.*\)\s*=>", typ, re.S):
                methods.add(member)       # function-typed property: callable like a method
            else:
                props[member] = typ
        ext = [x.strip().split("<")[0].strip() for x in (m.group(2) or "").split(",") if x.strip()]
        prev = out.get(name)
        if prev:  # declaration merging within one file
            prev.methods |= methods
            prev.properties.update(props)
            prev.extends += ext
        else:
            out[name] = Interface(name, methods, props, ext)
    return out


def parse_imports(src: str) -> dict[str, tuple[str, str]]:
    """local name -> (module specifier, exported name)."""
    out = {}
    for m in RE_IMPORT.finditer(blank_comments(src)):
        for part in m.group(1).split(","):
            part = part.strip()
            if not part:
                continue
            part = re.sub(r"^type\s+", "", part)
            if " as " in part:
                exported, local = [x.strip() for x in part.split(" as ", 1)]
            else:
                exported = local = part
            out[local] = (m.group(2), exported)
    return out


class _Resolver:
    def __init__(self, src: DflSource):
        self.src = src
        self.cache: dict[str, tuple[dict[str, Interface], dict[str, tuple[str, str]]]] = {}

    def load(self, rel: str):
        if rel not in self.cache:
            text = self.src.read(rel)
            if text is None:
                raise DflError(f"missing typings file {rel}")
            self.cache[rel] = (parse_interfaces(text), parse_imports(text))
        return self.cache[rel]

    def resolve_module(self, from_rel: str, spec: str) -> str | None:
        if not spec.startswith("."):
            return None
        base = posixpath.normpath(posixpath.join(posixpath.dirname(from_rel), spec))
        for cand in (base + ".ts", base + ".d.ts", base + "/index.ts", base + "/index.d.ts"):
            if self.src.read(cand) is not None:
                return cand
        return None

    def interface(self, from_rel: str, name: str, seen=None) -> tuple[str, Interface] | None:
        """Find interface `name` as seen from file `from_rel` (local or imported)."""
        seen = seen or set()
        if (from_rel, name) in seen:
            return None
        seen.add((from_rel, name))
        ifaces, imports = self.load(from_rel)
        if name in ifaces:
            return from_rel, ifaces[name]
        if name in imports:
            spec, exported = imports[name]
            target = self.resolve_module(from_rel, spec)
            if target:
                return self.interface(target, exported, seen)
        return None

    def methods(self, from_rel: str, name: str, depth: int = 0) -> set[str]:
        found = self.interface(from_rel, name)
        if not found or depth > 8:
            return set()
        rel, iface = found
        out = set(iface.methods)
        for base in iface.extends:
            out |= self.methods(rel, base, depth + 1)
        return out


def typed_methods(src: DflSource) -> set[str]:
    """`Namespace.Method` for every method of every top-level SteamClient namespace.

    Nested namespaces (e.g. `System.Audio.*`) are not included: the L2 contract is
    two-level (`SteamClient.<Namespace>.<Method>`, SPEC §7).
    """
    index = f"{STEAM_CLIENT_DIR}/index.ts"
    r = _Resolver(src)
    found = r.interface(index, "SteamClient")
    if not found:
        raise DflError(f"interface SteamClient not found in {index}")
    rel, root = found
    out: set[str] = set()
    for ns, typ in root.properties.items():
        tname = re.match(r"^([A-Za-z_$][\w$]*)", typ)
        if not tname:
            continue
        for meth in r.methods(rel, tname.group(1)):
            out.add(f"{ns}.{meth}")
    if not out:
        raise DflError("no SteamClient methods found in the typings")
    return out


# ---------------------------------------------------------------------------- class filters (L3 set)
RE_FIND_CLASS = re.compile(r"findClassModule\s*\(\s*(?:\(\s*([A-Za-z_$][\w$]*)\s*(?::[^)]*)?\)|([A-Za-z_$][\w$]*))\s*=>\s*")


def _filter_terms(expr: str, param: str) -> tuple[list[str], list[str]] | None:
    """Parse `m.A && !m.B && m['c-d']` into (all_of, none_of). None if it is anything else."""
    terms = [t.strip() for t in expr.split("&&")]
    pos, neg = [], []
    rx = re.compile(r"^(!?)\s*" + re.escape(param) + r"\s*(?:\??\.\s*([A-Za-z_$][\w$-]*)|\[\s*[\"']([^\"']+)[\"']\s*\])$")
    for t in terms:
        while t.startswith("(") and t.endswith(")"):
            t = t[1:-1].strip()
        m = rx.match(t)
        if not m:
            return None
        (neg if m.group(1) else pos).append(m.group(2) or m.group(3))
    return (pos, neg) if pos else None


def class_filters(src: DflSource) -> list[dict]:
    """All `findClassModule(m => ...)` filters under src/ that are plain conjunctions."""
    out = []
    for rel in src.list("src"):
        if not rel.endswith((".ts", ".tsx")):
            continue
        text = src.read(rel) or ""
        code = blank_comments(text)
        for m in RE_FIND_CLASS.finditer(code):
            param = m.group(1) or m.group(2)
            # expression runs to the call's closing paren at depth 0
            depth, j = 0, m.end()
            while j < len(code):
                c = code[j]
                if c in "([{":
                    depth += 1
                elif c in ")]}":
                    if depth == 0:
                        break
                    depth -= 1
                elif c == "," and depth == 0:
                    break
                j += 1
            expr = " ".join(code[m.end():j].split())
            terms = _filter_terms(expr, param)
            if terms is None:
                continue
            line = code.count("\n", 0, m.start()) + 1
            out.append({"id": "+".join(terms[0]) + "".join("-" + k for k in terms[1]), "all_of": terms[0], "none_of": terms[1],
                        "source": f"{rel}:{line}"})
    return out
