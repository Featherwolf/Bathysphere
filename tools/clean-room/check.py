# SPDX-License-Identifier: GPL-2.0-or-later
"""Fail when a Bathysphere file shares a run of code or text with Decky's sources (RULES.md rule 8).

python3 tools/clean-room/check.py DECKY_CHECKOUT... [--root .] [--min 30]

Compares token runs (20 tokens of code, 15 words of Markdown; runs of punctuation and repeated
names are ignored) and reports files whose longest shared run reaches --min tokens. Shared facts
about Steam that both projects need are listed, with the reason, in allowed.json.
"""
import argparse, json, os, re, sys

TOK = re.compile(r"[A-Za-z_][A-Za-z0-9_]*|\d+|[^\sA-Za-z0-9_]")
WORD = re.compile(r"[A-Za-z_][A-Za-z0-9_]*$")
EXT = (".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".py", ".pyi", ".rs", ".sh", ".css", ".json", ".html", ".md")
SKIP_DIRS = {"node_modules", ".git", "dist", "target", "build", "out"}
SKIP = re.compile(r"(?i)^(licen[cs]e.*|copying.*|changelog.*|package-lock\.json|pnpm-lock\.yaml|.*\.min\.js)$")


def files(root):
    for dp, dn, fn in os.walk(root):
        dn[:] = [d for d in dn if d not in SKIP_DIRS]
        yield from (os.path.join(dp, f) for f in fn if f.endswith(EXT) and not SKIP.match(f))


def grams(path):
    text = open(path, errors="ignore").read()
    md = path.endswith(".md")
    t = re.findall(r"\w+", text.lower()) if md else TOK.findall(text)
    k = 15 if md else 20
    for i in range(len(t) - k + 1):
        g = t[i:i + k]
        w = [x for x in g if WORD.match(x)]
        if len(set(g)) >= 6 and len(w) >= 5 and len(set(w)) >= 4:
            yield i, k, ("md" if md else "") + "\0".join(g)


def main(argv=None):
    a = argparse.ArgumentParser()
    a.add_argument("decky", nargs="+")
    a.add_argument("--root", default=".")
    a.add_argument("--min", type=int, default=30)
    a = a.parse_args(argv)
    seen = {g for d in a.decky for p in files(d) for _, _, g in grams(p)}
    allowed = json.load(open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "allowed.json")))
    bad = 0
    for p in files(a.root):
        rel = os.path.relpath(p, a.root)
        if rel in allowed:
            continue
        hit = sorted({j for i, k, g in grams(p) if g in seen for j in range(i, i + k)})
        run = best = 0
        for x, y in zip(hit, hit[1:] + [None]):
            run = run + 1
            best = max(best, run)
            if y != x + 1:
                run = 0
        if best >= a.min:
            bad += 1
            print(f"{rel}: a run of {best} tokens matches Decky's sources", file=sys.stderr)
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
