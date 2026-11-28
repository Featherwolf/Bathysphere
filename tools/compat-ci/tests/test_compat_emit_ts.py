# SPDX-License-Identifier: GPL-2.0-or-later
import json
import os
import re
import shutil
import subprocess

import pytest

from bathys_compat import contract as C
from bathys_compat.cli import main
from bathys_compat.emit_ts import render

from conftest import REPO_ROOT, fixture_contract

SHIM_TS = os.path.join(REPO_ROOT, "packages", "shim", "src", "contract.generated.ts")
TSC = os.path.join(REPO_ROOT, "node_modules", ".bin", "tsc")


def test_render_shape():
    ts = render(fixture_contract())
    assert ts.startswith("// SPDX-License-Identifier: GPL-2.0-or-later\n")
    assert "export const CONTRACT = {\n" in ts and "} as const;\n" in ts
    assert '    "Downloads.QueueAppUpdate": { min: 1, max: 1 },\n' in ts
    assert '    "Apps.SetAppHidden": null,\n' in ts                  # never called directly: unknown
    assert '    "Apps.RaiseWindowForGame": null,\n' in ts            # only spread call sites
    assert '    "appStore",\n' in ts and '    "vgp_onbuttondown",\n' in ts
    assert "    DIR_UP: 9,\n" in ts
    assert 'clstamp: "1001"' in ts
    for t in ("ContractMethod", "ContractStore", "VgpEvent", "GamepadButtonName"):
        assert f"export type {t} = " in ts
    assert render(fixture_contract()) == ts     # deterministic


def test_arity_range_spans_observed_counts():
    c = fixture_contract()
    c["methods"]["Window.SetWindowIcon"] = {"arity": [1, 3, 2]}
    assert '"Window.SetWindowIcon": { min: 1, max: 3 }' in render(c)


def test_cli_write_and_check(tmp_path, fx_contract_path, capsys):
    out = tmp_path / "shim" / "src" / "contract.generated.ts"
    assert main(["emit-ts", fx_contract_path, "--out", str(out)]) == 0
    assert main(["emit-ts", fx_contract_path, "--out", str(out), "--check"]) == 0
    out.write_text(out.read_text().replace("max: 4", "max: 5"))
    assert main(["emit-ts", fx_contract_path, "--out", str(out), "--check"]) == 1
    assert main(["emit-ts", fx_contract_path, "--out", str(tmp_path / "missing.ts"), "--check"]) == 1
    capsys.readouterr()
    assert main(["emit-ts", fx_contract_path]) == 0                       # default: stdout
    assert "export const CONTRACT" in capsys.readouterr().out


def test_committed_ts_matches_committed_contract():
    """packages/shim/src/contract.generated.ts must be emit-ts of tools/compat-ci/contract.json."""
    with open(SHIM_TS, encoding="utf-8") as f:
        assert f.read() == render(C.load(C.DEFAULT_CONTRACT))


@pytest.mark.skipif(not os.path.exists(TSC), reason="typescript is not installed at the repo root")
def test_generated_module_typechecks(tmp_path):
    shutil.copy(SHIM_TS, tmp_path / "contract.generated.ts")
    (tmp_path / "use.ts").write_text(
        'import { CONTRACT, type ContractMethod, type GamepadButtonName } from "./contract.generated.ts";\n'
        "export function arityOk(key: ContractMethod, n: number): boolean {\n"
        "  const a = CONTRACT.METHODS[key];\n"
        "  return a === null || (n >= a.min && n <= a.max);\n"
        "}\n"
        'const g: GamepadButtonName = "DIR_UP";\n'
        "export const v: number = CONTRACT.GAMEPAD_BUTTON[g];\n"
        "// @ts-expect-error not a contract method\n"
        'export const bad: ContractMethod = "Apps.NotAMethod";\n')
    (tmp_path / "tsconfig.json").write_text(json.dumps({
        "extends": os.path.join(REPO_ROOT, "tsconfig.base.json"),
        "compilerOptions": {"noEmit": True, "allowImportingTsExtensions": True, "types": []},
        "files": ["use.ts", "contract.generated.ts"]}))
    p = subprocess.run([TSC, "-p", str(tmp_path / "tsconfig.json")], stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    assert p.returncode == 0, p.stdout.decode()



def test_provenance_cannot_break_out_of_a_comment():
    # typings.version comes from decky-frontend-lib's package.json, clstamp from Steam's
    # changelist.txt: untrusted text that lands in the header comments of a file bundled into Steam.
    c = fixture_contract()
    c["typings"]["version"] = "5.0.2\nglobalThis.pwned = 1;//"
    c["steam_build"]["bundler"] = "vite\u2028evil()"
    c["steam_build"]["clstamp"] = "1001\r\nx()"
    ts = render(c)
    assert "\r" not in ts and "\u2028" not in ts and "\u2029" not in ts
    for line in ts.split("\n"):
        if line.startswith("//") or not any(x in line for x in ("pwned", "evil", "x()")):
            continue
        # outside comments the values only appear as JSON strings
        assert re.fullmatch(r'    (clstamp|bundler): "[^"]*",', line), line
    assert 'clstamp: "1001\\r\\nx()"' in ts and 'bundler: "vite\\u2028evil()"' in ts


def test_non_string_provenance_is_rejected(tmp_path):
    c = fixture_contract()
    c["typings"]["version"] = {"toString": "x"}
    with pytest.raises(C.ContractError, match="typings.version"):
        C.validate(c)
