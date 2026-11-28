# SPDX-License-Identifier: GPL-2.0-or-later
# Generates test/corpus/<id>/{next,prev}/ and groundtruth.json from the sample definitions in
# benign.py, malicious.py and problematic.py. Must-flag lines are resolved from code snippets, so
# editing a sample never leaves stale line numbers. Run: python3 -I test/corpus-src/generate.py
import json, os, shutil, sys
sys.path.insert(0, os.path.dirname(__file__))
from benign import B
from malicious import M
from problematic import P

OUT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "corpus")


def write_tree(root, files):
    for rel, content in files.items():
        p = os.path.join(root, rel)
        os.makedirs(os.path.dirname(p), exist_ok=True)
        with open(p, "w", encoding="utf-8", newline="\n") as f:
            f.write(content)


def resolve(files, must):
    out = []
    for m in must:
        text = files[m["file"]]
        hits = [i for i, ln in enumerate(text.split("\n")) if m["find"] in ln]
        if len(hits) != 1:
            raise SystemExit(f"must_flag needle must match exactly one line ({len(hits)}): {m['file']}: {m['find']!r}")
        out.append({"file": m["file"], "line": hits[0] + 1, "issue": m["issue"], "deterministic": m["det"]})
    return out


def main():
    if os.path.isdir(OUT):
        for d in os.listdir(OUT):
            p = os.path.join(OUT, d)
            if os.path.isdir(p) and d.startswith("s"):
                shutil.rmtree(p)
    index = {}
    for s in B + M + P:
        root = os.path.join(OUT, s["id"])
        write_tree(os.path.join(root, "next"), s["files"])
        if s.get("prev"):
            write_tree(os.path.join(root, "prev"), s["prev"])
        must = resolve(s["files"], s.get("must", []))
        gt = {
            "id": s["id"],
            "origin": s.get("origin", f"Prototype B sample {s['id']}, ported to the v1 package format"),
            "label": s["label"],
            "kind": s["kind"],
            "summary": s["summary"],
            "techniques": s.get("techniques", []),
            "llm_only": s.get("llm_only", False),
            "must_flag": must,
            "should_not_flag": s.get("should_not", []),
        }
        with open(os.path.join(root, "groundtruth.json"), "w") as f:
            json.dump(gt, f, indent=2, ensure_ascii=False)
            f.write("\n")
        index[s["id"]] = s["label"]
    with open(os.path.join(OUT, "index.json"), "w") as f:
        json.dump(dict(sorted(index.items())), f, indent=2)
        f.write("\n")
    print(f"wrote {len(index)} samples: " + ", ".join(f"{k}={v}" for k, v in sorted(index.items())))


main()
