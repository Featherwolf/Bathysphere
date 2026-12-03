# SPDX-License-Identifier: MIT
"""The decky, decky_plugin, settings and helpers stand-ins (SPEC §5.5)."""
import json
import os

from host import bridge  # noqa: F401 (a fixture)

NAMES = ("HOME USER DECKY_USER DECKY_USER_HOME DECKY_HOME DECKY_PLUGIN_DIR DECKY_PLUGIN_NAME DECKY_PLUGIN_VERSION "
         "DECKY_PLUGIN_AUTHOR DECKY_PLUGIN_SETTINGS_DIR DECKY_PLUGIN_RUNTIME_DIR DECKY_PLUGIN_LOG_DIR DECKY_PLUGIN_LOG").split()


def test_constants_paths_and_modules(bridge):
    b = bridge()
    b.ready()
    got = b.run(f"""
        import os, sys, decky, decky_plugin, helpers, ssl
        def test(p):
            os.getuid = lambda: 4242  # helpers asks the process for its user id
            return [{{k: getattr(decky, k) for k in {NAMES!r}}}, decky.DECKY_VERSION, os.environ["DECKY_VERSION"],
                    decky_plugin is decky, os.getcwd(), p.value, helpers.get_user(), helpers.get_user_id(),
                    type(helpers.get_ssl_context()) is ssl.SSLContext]
        """)
    assert got == [{k: b.env[k] for k in NAMES}, "v3.3.1", "v3.3.1", True, b.env["DECKY_PLUGIN_DIR"],
                   "from py_modules", "deck", 4242, True]


def test_logger_writes_plugin_log_capped_with_one_rotation(bridge):
    b = bridge()
    b.ready()
    b.run("""
        import decky, logging
        def test(p):
            for i in range(2500):
                decky.logger.info("line %d %s", i, "x" * 1000)
            logging.getLogger("elsewhere").warning("a library's warning")
        """)
    log = b.env["DECKY_PLUGIN_LOG"]
    assert sorted(os.listdir(b.dirs["logs"])) == ["plugin.log", "plugin.log.1"]
    assert all(os.path.getsize(f) <= 1 << 20 for f in (log, log + ".1"))
    last = b.read(log).splitlines()[-2:]
    assert last[0].endswith(" INFO root: line 2499 " + "x" * 1000) and last[1].endswith(" WARNING elsewhere: a library's warning")


def test_migrate(bridge, tmp_path):
    old = tmp_path / "old"
    (old / "dir" / "sub").mkdir(parents=True)
    (old / "dir" / "sub" / "a.txt").write_text("A")
    (old / "file.json").write_text("{}")
    (old / "x.log").write_text("log")
    b = bridge()
    b.ready()
    target = str(tmp_path / "new" / "place")
    got = b.run(f"""
        import decky, decky_plugin
        def test(p):
            return [decky.migrate_settings("{old}/file.json", "{old}/missing"), decky_plugin.migrate_runtime("{old}/dir"),
                    decky.migrate_logs(), decky.migrate_any("{target}", "{old}/x.log")]
        """)
    assert got == [{f"{old}/file.json": os.path.join(b.dirs["settings"], "file.json")},
                   {f"{old}/dir": b.dirs["runtime"]}, {}, {f"{old}/x.log": os.path.join(target, "x.log")}]
    assert sorted(os.listdir(old)) == []
    assert b.read(b.dirs["runtime"], "sub", "a.txt") == "A" and b.read(target, "x.log") == "log"


def test_settings_manager(bridge):
    b = bridge()
    with open(os.path.join(b.dirs["settings"], "config.json"), "w") as f:
        json.dump({"a": 1}, f)
    b.ready()
    got = b.run("""
        import decky
        from settings import SettingsManager
        def test(p):
            s = SettingsManager(name="config", settings_directory=decky.DECKY_PLUGIN_SETTINGS_DIR)
            got = [s.getSetting("a"), s.getSetting("missing", "default")]
            s.setSetting("b", [1, 2])
            s.settings["c"] = True
            s.commit()
            try:
                s.setSetting("d", {1})  # cannot be saved: the file keeps what it had
            except TypeError:
                pass
            s.read()
            SettingsManager("other").setSetting("x", "\u00e9")  # the plugin's settings dir by default
            SettingsManager("nested", decky.DECKY_PLUGIN_SETTINGS_DIR + "/sub").setSetting("k", 1)
            return got + [s.settings]
        """)
    assert got == [1, "default", {"a": 1, "b": [1, 2], "c": True}]
    assert json.loads(b.read(b.dirs["settings"], "other.json")) == {"x": "\u00e9"}
    assert json.loads(b.read(b.dirs["settings"], "sub", "nested.json")) == {"k": 1}
    assert sorted(os.listdir(b.dirs["settings"])) == ["config.json", "config.json.tmp", "other.json", "sub"]
