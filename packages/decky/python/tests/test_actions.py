# SPDX-License-Identifier: MIT
"""A process whose argv is a declared action's command line runs as actions.run (SPEC §5.5 Root, §12)."""
from host import Refused, bridge  # noqa: F401 (bridge is a fixture)

ACTIONS = {"restart": ["/usr/bin/systemctl", "restart", "foo.service"], "tool": ["/opt/tools/tool", "--go"],
           "unblock": ["/usr/sbin/rfkill", "unblock", "bluetooth"]}
RAN = {"code": 3, "stdout": "out \xe9\n", "stderr": "err\n", "truncated": False}


def runs(answer):
    """A stub broker that answers actions.run with `answer`."""
    def broker(method, params):
        assert method == "actions.run"
        if isinstance(answer, Refused):
            raise answer
        return answer
    return broker


def test_a_matching_process_runs_as_the_action(bridge):
    b = bridge(actions=ACTIONS, broker=runs(RAN))
    b.ready()
    got = b.run("""
        import asyncio, subprocess
        async def test(p):
            r1 = subprocess.run(["systemctl", "restart", "foo.service"], capture_output=True)  # by basename: /usr/bin
            r2 = subprocess.run(["/usr/bin/systemctl", "restart", "foo.service"], capture_output=True, text=True)
            r3 = subprocess.run(["/opt/tools/tool", "--go"], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, encoding="utf-8")
            try:
                subprocess.check_output(["systemctl", "restart", "foo.service"], universal_newlines=True)
            except subprocess.CalledProcessError as e:
                r4 = [e.returncode, e.output]
            r5 = subprocess.run(["rfkill", "unblock", "bluetooth"], capture_output=True, errors="strict")  # by basename: /usr/sbin
            proc = await asyncio.create_subprocess_exec("systemctl", "restart", "foo.service",
                                                        stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.PIPE)
            out, err = await proc.communicate()
            proc.kill(), proc.terminate(), proc.send_signal(15)  # it has ended: nothing to signal
            return [[r1.returncode, r1.stdout.decode(), r1.stderr.decode()], [r2.returncode, r2.stdout, r2.stderr],
                    [r3.returncode, r3.stdout, r3.stderr], r4, [r5.returncode, r5.stdout, r5.stderr],
                    [proc.returncode, out.decode(), err.decode(), await proc.wait()]]
        """)
    assert got == [[3, "out \xe9\n", "err\n"], [3, "out \xe9\n", "err\n"], [3, "out \xe9\nerr\n", None],
                   [3, "out \xe9\n"], [3, "out \xe9\n", "err\n"], [3, "out \xe9\n", "err\n", 3]]
    assert [c["p"] for c in b.calls] == [{"id": i} for i in ("restart", "restart", "tool", "restart", "unblock", "restart")]


def test_near_misses_start_as_programs(bridge):
    b = bridge(actions=ACTIONS, broker=runs(RAN))  # no programs: each fails as not installed
    b.ready()
    assert b.run("""
        import asyncio, subprocess
        MISSES = [["systemctl", "restart", "foo.service", "--now"], ["systemctl", "restart"], ["SYSTEMCTL", "restart", "foo.service"],
                  ["/usr/local/bin/systemctl", "restart", "foo.service"], ["/bin/systemctl", "restart", "foo.service"],
                  ["tool", "--go"], ["sudo", "systemctl", "restart", "foo.service"]]
        async def test(p):
            out = []
            for start in [lambda argv=argv: subprocess.run(argv) for argv in MISSES] + [
                    lambda: subprocess.run(["systemctl", "restart", "foo.service"], shell=True)]:  # sh -c systemctl
                try:
                    start()
                except FileNotFoundError:
                    out.append("ENOENT")
            try:
                await asyncio.create_subprocess_exec("tool", "--go")
            except FileNotFoundError:
                out.append("ENOENT")
            return out
        """) == ["ENOENT"] * 9
    assert b.calls == []


def test_an_actions_run_error_ends_the_process_with_126(bridge):
    b = bridge(actions=ACTIONS, broker=runs(Refused("EPERM", "approval needed")))
    b.ready()
    assert b.run("""
        import asyncio, subprocess
        async def test(p):
            r = subprocess.run(["systemctl", "restart", "foo.service"], capture_output=True, text=True)
            proc = await asyncio.create_subprocess_exec("systemctl", "restart", "foo.service", stderr=asyncio.subprocess.PIPE)
            _, err = await proc.communicate()
            return [r.returncode, r.stdout, r.stderr, proc.returncode, err.decode()]
        """) == [126, "", "EPERM: approval needed\n", 126, "EPERM: approval needed\n"]


def test_output_goes_where_a_childs_would(bridge, tmp_path):
    b = bridge(actions=ACTIONS, broker=runs({"code": 0, "stdout": "to stdout\n", "stderr": "to stderr\n", "truncated": False}))
    b.ready()
    path = tmp_path / "out.txt"
    assert b.run(f"""
        import subprocess, sys
        def test(p):
            subprocess.run(["systemctl", "restart", "foo.service"])  # inherited: the bridge's stderr
            subprocess.run(["systemctl", "restart", "foo.service"], stdout=sys.stdout, stderr=sys.stderr)  # the same
            with open({str(path)!r}, "w") as f:
                subprocess.run(["systemctl", "restart", "foo.service"], stdout=f, stderr=subprocess.DEVNULL)
            return subprocess.call(["systemctl", "restart", "foo.service"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        """) == 0
    assert path.read_text() == "to stdout\n"
    b.wait_err("to stdout\nto stderr\n" * 2)
