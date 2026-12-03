# SPDX-License-Identifier: MIT
"""The bridge's envelope, lifecycle and decky.call dispatch (SPEC §5.2, §5.5)."""
import json
import time

import pytest
from host import INLINE, Refused, bridge, response  # noqa: F401 (bridge is a fixture)


def events(b):
    return b.read(b.dirs["runtime"], "events").split()


def test_decky_call_dispatch(bridge):
    b = bridge()
    b.ready()
    assert b.call("add", 2, 3) == 5  # async method, args as callable() sends them
    assert b.call("add", kwargs={"a": 2, "b": 5}) == 7  # kwargs as callPluginMethod sends them
    assert b.call("echo", 1, "two") == [[1, "two"], {}]  # plain method
    with pytest.raises(Refused) as e:
        b.call("fail")
    assert e.value.args == ("EPLUGIN", "ValueError: bad thing")
    for name in ("missing", "value"):  # value: an attribute, not a method
        with pytest.raises(Refused) as e:
            b.call(name)
        assert e.value.args[0] == "ENOENT"
    assert b.run("def test(p): return isinstance(p, type)") is False  # api_version 1: an instance of Plugin


@pytest.mark.parametrize("api_version", [0, None])
def test_api_version_0_or_none_gets_the_class_as_self(bridge, api_version):
    b = bridge("legacy", api_version=api_version)
    b.ready()
    assert b.call("who", kwargs={"greeting": "hello"}) == ["hello", True, True]
    assert b.call("who") == ["hi", True, True]


def test_what_a_reply_cannot_carry_is_an_error(bridge):
    b = bridge()
    b.ready()
    for src, error in [
        ("def test(p): return {1, 2}", "TypeError: Object of type set is not JSON serializable"),
        ("def test(p): return float('nan')", "ValueError: Out of range float values are not JSON compliant: nan"),
        ("""async def test(p):
                import asyncio
                f = asyncio.get_running_loop().create_future()
                f.cancel()
                await f""", "CancelledError: "),
    ]:
        with pytest.raises(Refused) as e:
            b.run(src)
        assert e.value.args == ("EPLUGIN", error)
    with pytest.raises(Refused) as e:
        b.run("def test(p): raise RuntimeError('x' * (2 << 20))")
    assert e.value.args[1] == f"RuntimeError: {'x' * (INLINE // 6 - 14)}"  # cut to keep the inline rule
    assert b.run("def test(p): return 'a\\udcff b'") == "a\ufffd b"  # a lone surrogate, as UTF-8 cannot carry it


def test_lifecycle(bridge):
    b = bridge(env={"MIGRATION_SLEEP": "0.5"})
    early = b.invoke("add", 1, 1)  # waits for ready
    b.ready()
    assert events(b)[0] == "migration"
    assert b.result(early) == 2
    assert b.msgs.index(b.ready()) < b.msgs.index(b.reply(early))
    assert b.call("add", 1, 2) == 3  # served while _main runs
    assert events(b) == ["migration", "main"]
    b.call("finish_main")
    assert b.stop() == 0
    assert events(b) == ["migration", "main", "main-done", "unload", "unloaded"]


def test_uninstall_runs_unload_then_uninstall(bridge):
    b = bridge()
    b.ready()
    assert b.stop(uninstall=True) == 0
    assert events(b)[-4:] == ["unload", "unloaded", "uninstall", "uninstalled"]


def test_unload_and_uninstall_get_2_s_each(bridge):
    b = bridge(env={"UNLOAD_SLEEP": "30", "UNINSTALL_SLEEP": "30"})
    b.ready()
    start = time.monotonic()
    assert b.stop(uninstall=True) == 0
    assert 4 <= time.monotonic() - start < 6
    assert events(b)[-2:] == ["unload", "uninstall"]
    assert "_unload failed" in b.read(b.env["DECKY_PLUGIN_LOG"])


def test_end_of_input_stops_the_backend(bridge):
    b = bridge()
    b.ready()
    b.proc.stdin.close()
    assert b.proc.wait(10) == 0
    assert events(b)[-2:] == ["unload", "unloaded"]


def test_broker_calls_work_while_the_plugin_is_imported(bridge):
    b = bridge(env={"IMPORT_FETCH": "https://example.com/at-start"}, broker=lambda m, p: response(body=b"fetched"))
    b.ready()
    assert b.run("def test(p): import main; return main.FETCHED") == "fetched"


def test_a_reply_over_the_inline_rule_goes_in_parts(bridge):
    b = bridge()
    b.ready()
    # A string's JSON text is its characters and two quotes.
    inline = b.reply(b.invoke("run", f"def test(p): return 'x' * {INLINE - 2}"))
    assert inline["v"] == "x" * (INLINE - 2) and "final" not in inline
    split = b.reply(b.invoke("run", f"def test(p): return 'x' * {INLINE - 1}"))
    assert split["v"] == "x" * (INLINE - 1) and split["final"] is None
    lines = [raw for raw in b.lines if json.loads(raw).get("id") == split["id"]]
    assert len(lines) == 3 and len(lines[0]) == INLINE + 1  # two part lines, the first exactly at the limit
    assert lines[-1] == b'{"t":"reply","id":%d,"ok":true,"v":null}\n' % split["id"]


def test_parts_cut_between_characters_and_escapes(bridge):
    b = bridge()
    b.ready()
    make = "['\"\\\\\u00e9\U0001F600' * 150_000, '\\\\' * 400_000, '\u00e9' * 400_000]"
    assert b.run(f"def test(p): return {make}") == eval(make)
    for shift in range(4):  # one of these puts a 4-byte character across the first cut
        assert b.run(f"def test(p): return 'x' * {shift} + '\\U0001F600' * 300_000") == "x" * shift + "\U0001F600" * 300_000


def test_a_reply_up_to_16_MiB_then_EQUOTA(bridge):
    b = bridge()
    b.ready()
    assert len(b.run(f"def test(p): return 'x' * {(16 << 20) - 2}")) == (16 << 20) - 2
    with pytest.raises(Refused) as e:
        b.run(f"def test(p): return 'x' * {(16 << 20) - 1}")
    assert e.value.args == ("EQUOTA", f"the reply is {(16 << 20) + 1} bytes, over {16 << 20}")


def test_a_cancelled_broker_call_leaves_the_bridge_working(bridge):
    def late(method, params):  # answers after the plugin stopped waiting
        time.sleep(0.5)
        return response(body=b"late")

    b = bridge(broker=late)
    b.ready()
    assert b.run("""
        import asyncio, aiohttp
        async def test(p):
            try:
                await asyncio.wait_for(aiohttp.ClientSession().get("https://example.com/slow"), 0.05)
            except asyncio.TimeoutError:
                return "timed out"
        """) == "timed out"
    assert b.call("add", 1, 2) == 3  # read after the late result
    assert b.stop() == 0


def test_a_line_nests_at_most_128_arrays_and_objects(bridge):
    b = bridge()
    b.ready()
    nest = 'import decky, json\ndef nest(n): return json.loads("[" * n + "]" * n)\n'
    assert b.run(nest + "def test(p): return nest(127)") == json.loads("[" * 127 + "]" * 127)  # the reply: 128
    with pytest.raises(Refused) as e:
        b.run(nest + "def test(p): return nest(128)")
    assert e.value.args == ("EPLUGIN", "ValueError: the value nests 128 arrays and objects, over the 127 a reply carries")
    assert b.run(nest + "async def test(p): await decky.emit('fits', nest(125))") is None  # in hostd's invoke p: 128
    with pytest.raises(Refused) as e:
        b.run(nest + "async def test(p): await decky.emit('deeper', nest(126))")
    assert e.value.args == ("EPLUGIN", "HostError: EINVAL: the args nest 127 arrays and objects, over the 126 an event carries")
    assert [m["event"] for m in b.msgs if m["t"] == "emit"] == ["fits"]


def test_emit(bridge):
    b = bridge()
    b.ready()
    assert b.run("""
        import decky, decky_plugin
        async def test(p):
            await decky.emit("progress", 1, "two", {"three": 3})
            await decky_plugin.emit("done")
            try:
                await decky.emit("big", "x" * (768 << 10))
            except Exception as e:
                return str(e)
        """) == f"EQUOTA: {(768 << 10) + 4} bytes inline, over the {768 << 10} a line carries"
    assert [m for m in b.msgs if m["t"] == "emit"] == [
        {"t": "emit", "event": "progress", "args": [1, "two", {"three": 3}]}, {"t": "emit", "event": "done", "args": []}]


def test_an_event_name_is_1_to_256_characters_without_control_characters(bridge):
    b = bridge()
    b.ready()
    # Empty, too long, then one of each control category (Cc, Cf, Zl, Zp, Co, Cs, Cn), and not a string. The categories
    # are bathys-proto's Unicode 15.1, whatever the interpreter's: U+1C89 is Cn there (a letter from Unicode 16), and
    # U+2FFC is not (Cn before Unicode 15.1), so hostd takes every line the bridge sends.
    bad = r'["", "e" * 257, "e\n", "a\u200bb", "\u2028", "\u2029", "\ue000", "\ud800", "\u0378", "\u1c89", 5]'
    assert b.run(f"""
        import decky
        async def test(p):
            refused = []
            for name in {bad}:
                try:
                    await decky.emit(name)
                except Exception as e:
                    refused.append(str(e))
            await decky.emit("é" * 256)
            await decky.emit("\\u2ffc")
            return refused
        """) == ["EINVAL: an event name is 1 to 256 characters without control characters"] * 11
    assert [m["event"] for m in b.msgs if m["t"] == "emit"] == ["é" * 256, "\u2ffc"]


def test_print_goes_to_the_plugin_log_not_the_protocol(bridge):
    b = bridge(programs=["/bin/sh"])
    b.ready()
    assert b.run("""
        import logging, os, subprocess, sys
        def test(p):
            print("printed", 42)
            print("no newline yet", end="")
            print(" and the rest")
            logging.getLogger("mine").addHandler(logging.StreamHandler(sys.stdout))  # back to print: no loop
            logging.getLogger("mine").warning("to a stream handler")
            os.write(1, b"written to fd 1\\n")
            subprocess.run(["/bin/sh", "-c", "echo from a program"])
            subprocess.run(["/bin/sh", "-c", "echo to sys.stdout"], stdout=sys.stdout)  # fd 1, as C code's
            return sys.stdin.read()
        """) == ""
    log = [line.split(" ", 2)[2] for line in b.read(b.env["DECKY_PLUGIN_LOG"]).splitlines()]
    assert log == ["INFO print: printed 42", "INFO print: no newline yet and the rest",
                   "INFO print: to a stream handler", "WARNING mine: to a stream handler"]
    b.wait_err("written to fd 1\n")
    b.wait_err("from a program\nto sys.stdout\n")


def test_without_programs_starting_one_fails_with_ENOENT(bridge):
    b = bridge()
    b.ready()
    assert b.run("""
        import asyncio, ctypes, os, signal, subprocess
        async def test(p):
            out = []
            for start in (lambda: subprocess.run(["/bin/true"]), os.fork, lambda: os.posix_spawn("/bin/true", ["true"], {})):
                try:
                    start()
                except FileNotFoundError:
                    out.append("ENOENT")
            try:
                await asyncio.create_subprocess_exec("/bin/true")
            except FileNotFoundError:
                out.append("ENOENT")
            libc = ctypes.CDLL(None, use_errno=True)  # each call the filter answers, made directly
            for nr, args in ((59, (b"/bin/true", None, None)), (322, (0, None, None, None, 0)), (57, ()), (58, ()),
                             (56, (signal.SIGCHLD, None, None, None, None)), (435, (None, 0))):
                r = libc.syscall(nr, *args)
                if r == 0:
                    os._exit(0)  # a child the filter let start
                out.append([r, ctypes.get_errno()])
            return out + [await asyncio.to_thread(lambda: "threads still start")]
        """) == ["ENOENT"] * 4 + [[-1, 2]] * 5 + [[-1, 38], "threads still start"]  # clone3: ENOSYS, as in the sandbox


def test_declared_programs_start(bridge):
    b = bridge(programs=["/bin/true"])
    b.ready()
    assert b.run("import subprocess\ndef test(p): return subprocess.run(['/bin/true']).returncode") == 0
