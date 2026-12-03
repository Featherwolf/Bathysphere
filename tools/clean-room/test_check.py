# SPDX-License-Identifier: GPL-2.0-or-later
import importlib.util, os

spec = importlib.util.spec_from_file_location("check", os.path.join(os.path.dirname(__file__), "check.py"))
check = importlib.util.module_from_spec(spec)
spec.loader.exec_module(check)

UPSTREAM = "export function findWidget(tree, predicate, depth) { if (depth > maxDepth) return null; " \
           "for (const child of tree.children ?? []) { const found = predicate(child) ? child : findWidget(child, predicate, depth + 1); " \
           "if (found) return found; } return null; }\n"


def test_a_copied_function_fails_and_own_code_passes(tmp_path):
    decky, ours = tmp_path / "decky", tmp_path / "ours"
    decky.mkdir(), ours.mkdir()
    (decky / "util.ts").write_text(UPSTREAM)
    (ours / "own.ts").write_text("export const scale = (value: number, factor: number): number => value * factor;\n")
    assert check.main([str(decky), "--root", str(ours)]) == 0
    (ours / "copied.ts").write_text("// helper\n" + UPSTREAM)
    assert check.main([str(decky), "--root", str(ours)]) == 1
