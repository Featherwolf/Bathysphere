# SPDX-License-Identifier: GPL-2.0-or-later
"""Tests for tools/device-probe/bathys-probe.sh.

Run with `python3 tools/device-probe/test/test_device_probe.py` or `python3 -m pytest tools`.
Needs dash and/or bash; uses jsonschema (draft 2020-12) when it is installed and shellcheck when
it is on PATH, and skips those checks otherwise.

Every fixture run happens against a fake root (BATHYS_PROBE_ROOT) with a PATH that holds only
stub programs and a fixed set of basic tools, so the tests also show which commands the probe
runs. One more run uses this machine's real /sys, /proc and /etc.
"""

import atexit
import glob
import json
import os
import pty
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import fixtures  # noqa: E402

PROBE = os.path.normpath(os.path.join(HERE, "..", "bathys-probe.sh"))
KIT_DIR = os.path.normpath(os.path.join(HERE, ".."))
SCHEMA = os.path.normpath(os.path.join(HERE, "..", "..", "..", "schemas", "probe-report.schema.json"))

# Basic tools every supported system has. The probe may use only these plus optional ones.
CORE = ["cat", "sed", "awk", "grep", "tr", "ls", "date", "mkdir", "rm", "mv", "wc", "head", "tail", "cut", "sort",
        "id", "df", "readlink", "env", "uname", "tar", "gzip", "sha256sum", "timeout", "stat", "getconf", "sleep"]
# A bare system: no timeout, stat, readlink, getconf, tar, gzip or sha256sum either.
MINIMAL = ["cat", "sed", "awk", "grep", "tr", "ls", "date", "mkdir", "rm", "mv", "wc", "head", "cut", "sort", "id",
           "df", "env"]
SHELLS = [s for s in ("dash", "bash") if shutil.which(s, path="/usr/local/bin:/usr/bin:/bin")]
# On SteamOS, CachyOS and Bazzite /bin/sh is bash, which runs in POSIX mode when started as sh, so
# `sh bathys-probe.sh` behaves differently from `bash bathys-probe.sh` (for example, a failed
# redirection on a special built-in ends the script). "sh-bash" runs bash under the name sh.
if "bash" in SHELLS:
    SHELLS.append("sh-bash")
_SH_DIR = []

try:
    import jsonschema  # type: ignore
except ImportError:  # pragma: no cover
    jsonschema = None

ALLOWED_VERBS = {
    "systemctl": {"is-system-running", "show", "list-units"},
    "busctl": {"call", "introspect", "get-property"},
    "gdbus": {"call", "introspect"},
}
FORBIDDEN_CMDS = {"sudo", "pkexec", "doas", "su", "curl", "wget", "nc", "systemd-run", "pacman", "gamescope", "steam",
                  "flatpak", "steamos-select-branch", "kill", "pkill", "killall", "reboot", "shutdown"}


SYSTEM_PATH = "/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin"


def system_tool(name):
    """A tool from the system directories (not from wrappers an outer environment may add to PATH)."""
    return shutil.which(name, path=SYSTEM_PATH)


def shell_path(shell):
    """The program for a SHELLS entry."""
    if shell != "sh-bash":
        return system_tool(shell)
    if not _SH_DIR:
        d = tempfile.mkdtemp(prefix="bathys-probe-sh-")
        atexit.register(shutil.rmtree, d, True)
        os.symlink(system_tool("bash"), os.path.join(d, "sh"))
        _SH_DIR.append(d)
    return os.path.join(_SH_DIR[0], "sh")


def make_bin(path, names):
    os.makedirs(path, exist_ok=True)
    for n in names:
        real = system_tool(n)
        if real and not os.path.exists(os.path.join(path, n)):
            os.symlink(real, os.path.join(path, n))
    return path


def dig(obj, dotted):
    for part in dotted.split("."):
        if isinstance(obj, list):
            obj = obj[int(part)]
        else:
            obj = obj[part]
    return obj


class Run:
    """One probe run against a fixture."""

    def __init__(self, fx, shell, args=("--yes", "--allow-root"), tools=CORE, stubs=True, stdin=None, use_pty=False,
                 answers=b""):
        self.fx = fx
        self.tmp = tempfile.mkdtemp(prefix="bathys-probe-test-")
        self.root = os.path.join(self.tmp, "root")
        self.stubdir = os.path.join(self.tmp, "stubs")
        self.tmpdir = os.path.join(self.tmp, "tmp")
        self.log = os.path.join(self.tmp, "stub.log")
        for d in (self.root, self.stubdir, self.tmpdir):
            os.makedirs(d)
        open(self.log, "w").close()
        if not stubs:
            fx.stubs = {}
        bindir = fx.build(self.root, self.stubdir, sys.executable)
        corebin = make_bin(os.path.join(self.tmp, "core"), tools)
        env = {"PATH": bindir + ":" + corebin, "TMPDIR": self.tmpdir, "BATHYS_PROBE_ROOT": self.root,
               "BATHYS_STUB_LOG": self.log, "TERM": "dumb"}
        env.update(fx.env)
        self.home = self.root + fx.home
        self.logical_home_existed = os.path.exists(fx.home)
        self.before = fixtures.snapshot(self.root, self.stubdir, self.tmpdir)
        cmd = [shell_path(shell), PROBE] + list(args)
        t0 = time.monotonic()
        if use_pty:
            master, slave = pty.openpty()
            os.write(master, answers)
            p = subprocess.run(cmd, env=env, stdin=slave, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=150)
            os.close(slave)
            os.close(master)
        else:
            p = subprocess.run(cmd, env=env, stdin=stdin if stdin is not None else subprocess.DEVNULL,
                               stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=150)
        self.seconds = time.monotonic() - t0
        self.code = p.returncode
        self.out = p.stdout.decode(errors="replace")
        self.after = fixtures.snapshot(self.root, self.stubdir, self.tmpdir)
        with open(self.log) as f:
            self.calls = [ln.rstrip("\n") for ln in f if ln.strip()]
        self.outdirs = [d for d in sorted(glob.glob(os.path.join(self.home, "bathys-probe-*"))) if os.path.isdir(d)]
        self.archives = sorted(glob.glob(os.path.join(self.home, "bathys-probe-*.tar.gz")))

    def report(self):
        with open(os.path.join(self.outdirs[0], "report.json")) as f:
            return json.load(f)

    def text(self, name="report.txt"):
        with open(os.path.join(self.outdirs[0], name)) as f:
            return f.read()

    def changes(self):
        added = sorted(set(self.after) - set(self.before))
        removed = sorted(set(self.before) - set(self.after))
        changed = sorted(p for p in set(self.before) & set(self.after) if self.before[p] != self.after[p])
        return added, removed, changed

    def cleanup(self):
        shutil.rmtree(self.tmp, ignore_errors=True)


def validate(testcase, report):
    with open(SCHEMA) as f:
        schema = json.load(f)
    if jsonschema is None:
        testcase.assertEqual(report["schema"], "bathys-probe-report/0")
        for key in schema["required"]:
            testcase.assertIn(key, report)
        return
    jsonschema.Draft202012Validator.check_schema(schema)
    errors = sorted(jsonschema.Draft202012Validator(schema).iter_errors(report), key=lambda e: list(e.path))
    testcase.assertEqual([], [f"{list(e.path)}: {e.message[:300]}" for e in errors])


class FixtureRuns(unittest.TestCase):
    """Each fixture under each shell: schema, expectations, privacy, no side effects."""

    def check_run(self, make, shell):
        fx = make()
        r = Run(fx, shell)
        try:
            self.assertEqual(r.code, 0, r.out)
            self.assertLess(r.seconds, 120)
            self.assertEqual(len(r.outdirs), 1, r.out)
            self.assertEqual(len(r.archives), 1, r.out)
            report = r.report()
            validate(self, report)
            self.assertTrue(report["probe"]["fakeRoot"])
            self.assertLess(report["durationSeconds"], 120)
            self.assertEqual(report["budgetSkips"], 0)
            for key, want in fx.expect.items():
                self.assertEqual(dig(report, key), want, f"{fx.name}: {key}")
            notes = report["summary"]["notes"]
            for want in fx.expect_notes:
                self.assertTrue(any(want in n for n in notes), f"{fx.name}: no note with {want!r} in {notes}")
            if not fx.expect_notes:
                self.assertEqual([], [n for n in notes if "B7" in n or "B10" in n], fx.name)
            for bad in fx.forbid_notes:
                self.assertEqual([], [n for n in notes if bad in n], fx.name)

            # The report was shown in full before it was packed.
            self.assertIn("Your report (this is everything that would be sent)", r.out)
            self.assertLess(r.out.index("Your report"), r.out.index("Packed:"))
            self.assertIn("== Summary ==", r.out)

            # Nothing written anywhere except the output folder and the archive.
            added, removed, changed = r.changes()
            prefix = os.path.join(r.home, "bathys-probe-")
            self.assertEqual([], [p for p in added if not p.startswith(prefix)])
            self.assertEqual([], removed)
            self.assertEqual([], changed)
            self.assertEqual([], os.listdir(r.tmpdir), "temporary files were left in TMPDIR")
            if not r.logical_home_existed:
                self.assertFalse(os.path.exists(fx.home), "wrote to the real home path")

            # Output files and their permissions.
            names = sorted(os.listdir(r.outdirs[0]))
            self.assertEqual(names, ["redaction.txt", "report.json", "report.txt"])
            self.assertEqual(os.stat(r.outdirs[0]).st_mode & 0o777, 0o700)
            for n in names:
                self.assertEqual(os.stat(os.path.join(r.outdirs[0], n)).st_mode & 0o777, 0o600)
            self.assertEqual(os.stat(r.archives[0]).st_mode & 0o777, 0o600)
            with tarfile.open(r.archives[0]) as tar:
                members = sorted(m.name for m in tar.getmembers())
                base = os.path.basename(r.outdirs[0])
                self.assertEqual(members, [f"{base}/{n}" for n in names])
                # tar stores the owner's login name with each file unless told not to.
                self.assertEqual([("", "")] * len(names), [(m.uname, m.gname) for m in tar.getmembers()])
                packed = {m.name: tar.extractfile(m).read().decode() for m in tar.getmembers() if m.isfile()}

            # Privacy: planted personal data never reaches any output file or the archive.
            texts = {n: r.text(n) for n in names}
            texts.update(packed)
            for name, content in texts.items():
                low = content.lower()
                for bad in fx.forbidden_strings:
                    self.assertNotIn(bad.lower(), low, f"{fx.name}: {bad!r} leaked into {name}")
            for tag in fx.expect_redacted:
                self.assertIn(tag, texts["report.txt"] + texts["report.json"], f"{fx.name}: expected {tag}")
            # Values that must survive redaction.
            self.assertIn('"kernelMajorMinor"', texts["report.json"])
            if report["gamescope"]["version"]:
                self.assertIn(report["gamescope"]["version"], texts["report.txt"])

            # The probe ran only read-only commands.
            for call in r.calls:
                cmd, _, rest = call.partition(" ")
                self.assertNotIn(cmd, FORBIDDEN_CMDS, f"{fx.name} ran {call!r}")
                if cmd in ALLOWED_VERBS:
                    words = [w for w in rest.split() if not w.startswith("-")]
                    self.assertTrue(words and words[0] in ALLOWED_VERBS[cmd], f"{fx.name}: unexpected {call!r}")
                if cmd in ("busctl", "gdbus") and " call " in f" {rest} ":
                    self.assertTrue("NameHasOwner" in rest or "Properties.Get" in rest, f"{fx.name}: {call!r}")
                if cmd == "busctl":
                    # Never a password dialog, never a service started by the call itself.
                    self.assertIn("--allow-interactive-authorization=no", rest, f"{fx.name}: {call!r}")
                    if " call " not in f" {rest} ":
                        self.assertIn("--auto-start=no", rest, f"{fx.name}: {call!r}")
        finally:
            r.cleanup()


def _add_fixture_tests():
    for make in fixtures.ALL:
        for shell in SHELLS:
            name = f"test_{make.__name__}_{shell}"

            def t(self, make=make, shell=shell):
                self.check_run(make, shell)
            setattr(FixtureRuns, name, t)


_add_fixture_tests()


class Behaviour(unittest.TestCase):
    shell = SHELLS[0] if SHELLS else None

    def setUp(self):
        if not self.shell:
            self.skipTest("neither dash nor bash found")

    def assertNothingWritten(self, r):
        added, removed, changed = r.changes()
        self.assertEqual(([], [], []), (added, removed, changed))

    def test_missing_tools_still_exit_0(self):
        # No python3, busctl, gdbus, systemctl, ss, bwrap, unshare, timeout, stat, tar, gzip ...
        for shell in SHELLS:
            r = Run(fixtures.deck_webpack(), shell, tools=MINIMAL, stubs=False)
            try:
                self.assertEqual(r.code, 0, r.out)
                report = r.report()
                validate(self, report)
                self.assertEqual(report["sandbox"]["landlock"]["status"], "unknown")
                self.assertEqual(report["summary"]["sandbox"], "unknown")
                self.assertEqual(report["systemd"]["userManager"], "no-systemctl")
                self.assertEqual(report["steamosManager"]["busTool"], "none")
                self.assertFalse(any(report["probe"]["tools"][t] for t in ("python3", "busctl", "tar")))
                self.assertEqual(report["summary"]["steamuiBundler"], "webpack")  # files alone suffice
                self.assertEqual(r.archives, [])
                self.assertIn("Could not pack it", r.out)
                added, removed, changed = r.changes()
                self.assertEqual([], [p for p in added if not p.startswith(os.path.join(r.home, "bathys-probe-"))])
                self.assertEqual(([], []), (removed, changed))
            finally:
                r.cleanup()

    def test_refuses_root_without_flag(self):
        if os.getuid() != 0:
            self.skipTest("not running as root")
        r = Run(fixtures.deck_webpack(), self.shell, args=("--yes",))
        try:
            self.assertEqual(r.code, 2)
            self.assertIn("without sudo", r.out)
            self.assertNothingWritten(r)
        finally:
            r.cleanup()

    def test_dry_run_writes_nothing(self):
        r = Run(fixtures.deck_webpack(), self.shell, args=("--dry-run",))
        try:
            self.assertEqual(r.code, 0)
            self.assertEqual(len(re.findall(r"^\s+\d+\. ", r.out, re.M)), 21)
            self.assertNothingWritten(r)
            self.assertEqual([], r.calls)
        finally:
            r.cleanup()

    def test_no_terminal_and_no_yes_refuses(self):
        r = Run(fixtures.deck_webpack(), self.shell, args=("--allow-root",))
        try:
            self.assertEqual(r.code, 2)
            self.assertIn("add --yes", r.out)
            self.assertNothingWritten(r)
        finally:
            r.cleanup()

    def test_declining_consent_writes_nothing(self):
        r = Run(fixtures.deck_webpack(), self.shell, args=("--allow-root",), use_pty=True, answers=b"n\n")
        try:
            self.assertEqual(r.code, 0, r.out)
            self.assertIn("Start? [y/N]", r.out)
            self.assertIn("Nothing was done.", r.out)
            self.assertNothingWritten(r)
            self.assertEqual([], r.calls)
        finally:
            r.cleanup()

    def test_accept_then_decline_packing(self):
        r = Run(fixtures.deck_webpack(), self.shell, args=("--allow-root",), use_pty=True, answers=b"y\nn\nn\n")
        try:
            self.assertEqual(r.code, 0, r.out)
            self.assertEqual(len(r.outdirs), 1)
            self.assertEqual(r.archives, [])
            self.assertIn("Nothing packed.", r.out)
            self.assertIn("Also show the machine-readable copy", r.out)
            validate(self, r.report())
        finally:
            r.cleanup()

    def test_failing_rm_leaves_nothing_unredacted(self):
        fx = fixtures.deck_webpack()
        fx.stub("rm", "*", "rm: refused\n", 1)
        r = Run(fx, self.shell)
        try:
            self.assertEqual(r.code, 0, r.out)
            leftovers = [n for n in os.listdir(r.outdirs[0]) if n.startswith(".")]
            for n in leftovers:
                self.assertEqual(os.path.getsize(os.path.join(r.outdirs[0], n)), 0, n)
            with tarfile.open(r.archives[0]) as tar:
                self.assertEqual(sorted(os.path.basename(m.name) for m in tar.getmembers()),
                                 ["redaction.txt", "report.json", "report.txt"])
        finally:
            r.cleanup()

    def test_unknown_option(self):
        r = Run(fixtures.deck_webpack(), self.shell, args=("--frobnicate",))
        try:
            self.assertEqual(r.code, 2)
            self.assertNothingWritten(r)
        finally:
            r.cleanup()


class HangingTool(unittest.TestCase):
    def test_hanging_python_is_cut_off(self):
        if not SHELLS:
            self.skipTest("no shell")
        fx = fixtures.deck_webpack()
        fx.stubs["python3"] = [("*syscall*", "@HANG@", 0), ("*json*", "@REAL_PYTHON@", 0)]
        orig_build = fx.build

        def build(root, stubdir, real_python):
            bindir = orig_build(root, stubdir, real_python)
            path = os.path.join(bindir, "python3")
            with open(path) as f:
                src = f.read()
            # The hang rule execs sleep so that timeout's signal reaches it directly.
            src = re.sub(r"cat '[^']*python3\.0'; exit 0", "exec sleep 60", src)
            with open(path, "w") as f:
                f.write(src)
            return bindir
        fx.build = build
        r = Run(fx, SHELLS[0])
        try:
            self.assertEqual(r.code, 0, r.out)
            self.assertLess(r.seconds, 40)
            report = r.report()
            validate(self, report)
            self.assertEqual(report["sandbox"]["landlock"]["status"], "unknown")
        finally:
            r.cleanup()


class Interrupt(unittest.TestCase):
    def test_ctrl_c_deletes_the_unfinished_report(self):
        if not SHELLS:
            self.skipTest("no shell")
        import signal
        for shell in SHELLS:
            fx = fixtures.deck_webpack()
            fx.stubs["python3"] = [("*syscall*", "", 0)]
            tmp = tempfile.mkdtemp(prefix="bathys-probe-int-")
            try:
                root = os.path.join(tmp, "root")
                os.makedirs(root)
                bindir = fx.build(root, os.path.join(tmp, "stubs"), sys.executable)
                with open(os.path.join(bindir, "python3"), "w") as f:
                    f.write("#!/bin/sh\nexec sleep 30\n")
                core = make_bin(os.path.join(tmp, "core"), CORE)
                env = {"PATH": bindir + ":" + core, "BATHYS_PROBE_ROOT": root, "TMPDIR": tmp,
                       "BATHYS_STUB_LOG": os.path.join(tmp, "log")}
                env.update(fx.env)
                p = subprocess.Popen([shell_path(shell), PROBE, "--yes", "--allow-root"], env=env,
                                     stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                     start_new_session=True)
                home = root + fx.home
                deadline = time.monotonic() + 10
                while not glob.glob(os.path.join(home, "bathys-probe-*")) and time.monotonic() < deadline:
                    time.sleep(0.05)
                time.sleep(0.5)  # now inside the hanging Landlock probe
                os.killpg(p.pid, signal.SIGINT)
                out, _ = p.communicate(timeout=30)
                self.assertEqual(p.returncode, 130, out.decode())
                self.assertIn("The unfinished report was deleted", out.decode())
                self.assertEqual([], glob.glob(os.path.join(home, "bathys-probe-*")))
            finally:
                shutil.rmtree(tmp, ignore_errors=True)


class RealSystem(unittest.TestCase):
    """One run against this machine's real /sys, /proc and /etc, with a throwaway home."""

    def test_real_container(self):
        for shell in SHELLS:
            tmp = tempfile.mkdtemp(prefix="bathys-probe-real-")
            try:
                os.chmod(tmp, 0o755)
                home = os.path.join(tmp, "home")
                tmpdir = os.path.join(tmp, "tmp")
                os.makedirs(home)
                os.makedirs(tmpdir)
                script = os.path.join(tmp, "bathys-probe.sh")
                shutil.copy(PROBE, script)
                os.chmod(script, 0o644)
                env = {"PATH": SYSTEM_PATH, "HOME": home, "TMPDIR": tmpdir, "USER": "tester"}
                cmd = [shell_path(shell), script, "--yes"]
                if os.getuid() == 0 and system_tool("setpriv"):
                    os.chown(home, 65534, 65534)
                    os.chown(tmpdir, 65534, 65534)
                    cmd = [system_tool("setpriv"), "--reuid=65534", "--regid=65534", "--clear-groups", "--"] + cmd
                elif os.getuid() == 0:
                    cmd.append("--allow-root")
                before = fixtures.snapshot(home, tmpdir)
                t0 = time.monotonic()
                p = subprocess.run(cmd, env=env, stdin=subprocess.DEVNULL, capture_output=True, timeout=150)
                self.assertEqual(p.returncode, 0, p.stdout.decode() + p.stderr.decode())
                self.assertLess(time.monotonic() - t0, 120)
                after = fixtures.snapshot(home, tmpdir)
                added = sorted(set(after) - set(before))
                self.assertTrue(added)
                self.assertEqual([], [a for a in added if not a.startswith(os.path.join(home, "bathys-probe-"))])
                self.assertEqual([], os.listdir(tmpdir))
                outdir = [d for d in glob.glob(os.path.join(home, "bathys-probe-*")) if os.path.isdir(d)][0]
                with open(os.path.join(outdir, "report.json")) as f:
                    report = json.load(f)
                validate(self, report)
                self.assertFalse(report["probe"]["fakeRoot"])
                with open(os.path.join(outdir, "report.txt")) as f:
                    text = f.read()
                self.assertNotIn(home, text)
                self.assertNotIn(home, json.dumps(report))
            finally:
                shutil.rmtree(tmp, ignore_errors=True)


class Redaction(unittest.TestCase):
    """The redaction pass on its own, by sourcing the script as a library."""

    SAMPLE_TEXT = "\n".join([
        f"persona: {fixtures.PERSONA} and lower case {fixtures.PERSONA.lower()}",
        f"account: {fixtures.ACCOUNT_NAME}",
        f"steamid: {fixtures.STEAMID}, again inside https://example.invalid/profiles/{fixtures.STEAMID}/",
        f"account id dir: userdata/{fixtures.ACCOUNT_ID}/config and the bare id {fixtures.ACCOUNT_ID}",
        "home path: /home/zorbuser/.local/share/Steam and /var/home/zorbuser/x and /home/zorbuserx/keep",
        "user context: USER=zorbuser LOGNAME=zorbuser unit hhd@zorbuser.service and plain zorbuser word",
        f"mac: {fixtures.MAC} and AA-BB-CC-DD-EE-01",
        f"host: zorbs-deck.lan and ZORBS-DECK",
        f"uuid: {fixtures.UUID}",
        f"email: {fixtures.EMAIL}",
        f"ipv4: {fixtures.LAN_IP} but keep 127.0.0.1 and 0.0.0.0 and 1.2.3.4.5",
        "gamescope version: 3.16.30.2 stays (its label ends in version)",
        "Kernel: 6.1.2.3 stays",
        "gamescope version: 192.168.7.7 and 10.4.4.4 and 100.64.0.9 and 169.254.3.3 and 172.16.9.9 go (private)",
        "build note: version 3.16.30.9 goes (the label decides, not the word)",
        "Package versions: steam 1.0.0.85-1 goes (only the keys of the list)",
        "sentence: seen at 192.168.44.55. and at 8.8.4.4, then host.10.9.8.7 and ..10.9.8.6 (bathys-proto's tokens)",
        "not addresses: 1.2.3.4..5 and 1.1.2.3.4 and 6.1.2.3.4-x",
        f"ipv6: {fixtures.IPV6} and 2001:db8:0:0:0:0:0:1 but keep ::1 and 12:34:56",
        "machine-id: 0123456789abcdef0123456789abcdef",
        "keep: VARIANT_ID=steamdeck, Steam Deck, steamdeck_stable, deck",
    ]) + "\n"

    def run_lib(self, shell, files):
        tmp = tempfile.mkdtemp(prefix="bathys-probe-redact-")
        try:
            paths = {}
            for name, content in files.items():
                paths[name] = os.path.join(tmp, name)
                with open(paths[name], "w") as f:
                    f.write(content)
            counts = os.path.join(tmp, "counts")
            open(counts, "w").close()
            script = (
                '. "$PROBE"; U_NAME=zorbuser; DENY=; '
                f'deny_add persona "{fixtures.PERSONA}"; deny_add steam-account "{fixtures.ACCOUNT_NAME}"; '
                f'deny_add account "{fixtures.ACCOUNT_ID}"; deny_add host zorbs-deck; deny_add user zorbuser; '
                'deny_add persona Steam; deny_add host vm; '
                'SELF=$PROBE; redact_file "$1" text "$3" && redact_file "$2" json "$3"'
            )
            env = {"PATH": SYSTEM_PATH, "BATHYS_PROBE_LIB": "1", "PROBE": PROBE,
                   "HOME": "/home/zorbuser", "LC_ALL": "C"}
            p = subprocess.run([shell_path(shell), "-c", script, "redact", paths["t.txt"], paths["r.json"], counts],
                               env=env, capture_output=True, timeout=60)
            self.assertEqual(p.returncode, 0, p.stderr.decode())
            out = {}
            for name, path in paths.items():
                with open(path) as f:
                    out[name] = f.read()
            with open(counts) as f:
                out["counts"] = f.read()
            self.assertEqual(sorted(os.listdir(tmp)), ["counts", "r.json", "t.txt"])  # no temp files left
            return out
        finally:
            shutil.rmtree(tmp, ignore_errors=True)

    def test_redaction(self):
        sample_json = json.dumps({
            "name": f"{fixtures.PERSONA}'s theme",
            "path": "/home/zorbuser/.steam/root",
            "steam": {"note": f"{fixtures.STEAMID} {fixtures.MAC}"},
            "packageVersion": "3.16.30.2-2",
            "gamescope": {"version": "3.16.30.2", "kernel": "6.1.2.3", "clientBuild": "1.2.3.4",
                          "versionNote": "8.8.4.4", "lan": {"version": "192.168.5.5"}},
            "versions": ["1.0.0.85"],
            "note": "connected to 192.168.44.56.",
            "zorbuser": "keys are never changed",
            "list": ["zorbs-deck", "Steam Deck"],
        }, indent=2) + "\n"
        for shell in SHELLS:
            out = self.run_lib(shell, {"t.txt": self.SAMPLE_TEXT, "r.json": sample_json})
            t = out["t.txt"]
            for bad in [fixtures.PERSONA, fixtures.PERSONA.lower(), fixtures.ACCOUNT_NAME, fixtures.STEAMID,
                        fixtures.ACCOUNT_ID, "/home/zorbuser/", "/var/home/zorbuser", "USER=zorbuser",
                        "hhd@zorbuser", fixtures.MAC, "AA-BB-CC-DD-EE-01", "zorbs-deck", "ZORBS-DECK", fixtures.UUID,
                        fixtures.EMAIL, fixtures.LAN_IP, fixtures.IPV6, "2001:db8", "0123456789abcdef0123456789abcdef",
                        "plain zorbuser word", "192.168.7.7", "10.4.4.4", "100.64.0.9", "169.254.3.3", "172.16.9.9",
                        "3.16.30.9", "1.0.0.85", "192.168.44.55", "8.8.4.4", "10.9.8.7", "10.9.8.6"]:
                self.assertNotIn(bad, t, f"{shell}: {bad!r} survived")
            for keep in ["127.0.0.1", "0.0.0.0", "1.2.3.4.5", "1.2.3.4..5 and 1.1.2.3.4 and 6.1.2.3.4-x",
                         "seen at [ip]. and at [ip], then host.[ip] and ..[ip] (", "3.16.30.2", "Kernel: 6.1.2.3", "::1", "12:34:56", "VARIANT_ID=steamdeck",
                         "Steam Deck", "steamdeck_stable", "/home/zorbuserx/keep", "~/.local/share/Steam",
                         "USER=<user>", "LOGNAME=<user>", "hhd@<user>.service", "[persona]", "[steamid]", "[mac]",
                         "[host]", "[uuid]", "[email]", "[ip]", "[hex]", "userdata/<account>", "[account]", "[user]"]:
                self.assertIn(keep, t, f"{shell}: {keep!r} missing")
            j = json.loads(out["r.json"])  # still valid JSON
            self.assertEqual(j["name"], "[persona]'s theme")
            self.assertEqual(j["path"], "~/.steam/root")
            self.assertEqual(j["steam"]["note"], "[steamid] [mac]")
            # SPEC 10.1: a dotted four-part number is a version only under version, versionId,
            # buildId, clientBuild or kernel (bathys-proto VERSION_KEYS), never in the private ranges.
            self.assertEqual(j["packageVersion"], "[ip]-2")
            self.assertEqual(j["gamescope"], {"version": "3.16.30.2", "kernel": "6.1.2.3", "clientBuild": "1.2.3.4",
                                              "versionNote": "[ip]", "lan": {"version": "[ip]"}})
            self.assertEqual(j["versions"], ["[ip]"])
            self.assertEqual(j["note"], "connected to [ip].")  # an address that ends a sentence
            self.assertIn("zorbuser", j)  # keys are left alone
            self.assertEqual(j["list"], ["[host]", "Steam Deck"])
            counts = dict(line.split() for line in out["counts"].split("\n") if line)
            self.assertIn("persona", counts)
            # "Steam" and "vm" are words of the script itself or too short, so they were not used.
            self.assertIn("common-word-not-redacted", counts)


class RedactionWithoutVocabulary(unittest.TestCase):
    """When the script cannot read itself (piped into sh), a user named deck must not hit "Steam Deck"."""

    def test_deck_user_keeps_steam_deck(self):
        for shell in SHELLS:
            tmp = tempfile.mkdtemp(prefix="bathys-probe-redact-")
            try:
                path = os.path.join(tmp, "t.txt")
                with open(path, "w") as f:
                    f.write("Model: Steam Deck LCD at /home/deck/.steam and USER=deck\n")
                counts = os.path.join(tmp, "counts")
                script = '. "$PROBE"; U_NAME=deck; DENY=; deny_add user deck; SELF=; redact_file "$1" text "$2"'
                env = {"PATH": SYSTEM_PATH, "BATHYS_PROBE_LIB": "1", "PROBE": PROBE, "HOME": "/home/deck"}
                p = subprocess.run([shell_path(shell), "-c", script, "redact", path, counts], env=env,
                                   capture_output=True, timeout=60)
                self.assertEqual(p.returncode, 0, p.stderr.decode())
                with open(path) as f:
                    self.assertEqual(f.read(), "Model: Steam Deck LCD at ~/.steam and USER=<user>\n")
            finally:
                shutil.rmtree(tmp, ignore_errors=True)


class Hardening(unittest.TestCase):
    """Problems found in review. Each test fails on the probe as it was before the fix."""

    def setUp(self):
        if not SHELLS:
            self.skipTest("neither dash nor bash found")

    def test_hostile_steamui_and_other_files_are_not_read(self):
        # An oversized library.js (sparse, so it costs no disk) whose Webpack marker lies beyond
        # the 64 MiB cap next to a Vite index.html without CLSTAMP; an oversized changelist.txt;
        # symlink loops, FIFOs and a link to /dev/zero among the chunk files; FIFOs where Steam
        # and Decky keep small files; an oversized gamescope environment file. Opening a FIFO
        # would block the probe until the test's timeout.
        for shell in SHELLS:
            fx = fixtures.deck_webpack()
            ui = "~/.local/share/Steam/steamui/"
            for k in [k for k in fx.files if "/steamui/" in k]:
                del fx.files[k]
            fx.file(ui + "index.html", '<!doctype html><html><head><link rel="modulepreload" href="/chunk~f025431ab0.js">'
                    '<script type="module" src="/library.js"></script></head></html>')
            fx.link(ui + "sp.js", "sp.js")
            fx.link(ui + "libraries", "libraries")
            fx.link(ui + "456.js", "/dev/zero")
            fx.fifo(ui + "123.js")
            fx.fifo(ui + "chunk~0123456789.js")
            fx.fifo("~/.local/share/Steam/package/beta")
            fx.fifo("~/homebrew/plugins/x/plugin.json")
            envfile = f"/run/user/{fx.uid}/gamescope-environment"
            del fx.files[envfile]
            orig = fx.build

            def build(root, stubdir, real_python, orig=orig, fx=fx, envfile=envfile):
                bindir = orig(root, stubdir, real_python)
                base = root + fx.home + "/.local/share/Steam/steamui/"
                with open(base + "library.js", "wb") as f:
                    f.write(b"const __x = 1;\n")
                    f.seek(65 * 1024 * 1024)
                    f.write(b"(self.webpackChunksteamui=self.webpackChunksteamui||[])\n")
                with open(base + "changelist.txt", "wb") as f:
                    f.seek(80 * 1024 * 1024)
                    f.write(b"1\n")
                os.makedirs(os.path.dirname(root + envfile), exist_ok=True)
                with open(root + envfile, "wb") as f:
                    f.write(b"DISPLAY=:0\n")
                    f.seek(1024 * 1024)
                    f.write(b"\n")
                return bindir
            fx.build = build
            r = Run(fx, shell)
            try:
                self.assertEqual(r.code, 0, r.out)
                self.assertLess(r.seconds, 60)
                report = r.report()
                validate(self, report)
                ui_r = report["steamui"]
                self.assertEqual((ui_r["bundler"], ui_r["confidence"], ui_r["clstamp"]), ("vite", "high", None), ui_r)
                self.assertIn("library.js not read (not a regular readable file, or larger than 64 MiB)", ui_r["evidence"])
                self.assertFalse(any(e.startswith("webpack:") for e in ui_r["evidence"]), ui_r)
                self.assertEqual(report["steam"]["clientBranch"], {"value": "stable", "source": "no package/beta file"})
                self.assertEqual(report["gamescope"]["environmentFile"]["keys"], {})
                self.assertEqual(report["decky"]["plugins"], ["x"])
            finally:
                r.cleanup()

    def test_b10_note_follows_oxp3decks_own_rule(self):
        # OXP3Deck pauses when any file in remotes.d contains "TdpLimit1" (power.py
        # _steamos_remote), even outside a section name and in files SteamOS Manager ignores.
        fx = fixtures.oxp3_with_som()
        del fx.files["/etc/steamos-manager/remotes.d/oxp3-tdp.toml"]
        fx.file("/usr/share/steamos-manager/remotes.d/powerstation.toml", '[performance.tdp_limit]\nmethod = "TdpLimit1"\n')
        fx.file("/etc/steamos-manager/remotes.d/old-tdp.toml.bak", '[TdpLimit1]\nbus_name = "x.y"\nobject_path = "/x"\n')
        r = Run(fx, SHELLS[0])
        try:
            self.assertEqual(r.code, 0, r.out)
            report = r.report()
            validate(self, report)
            remotes = {os.path.basename(x["file"]): x for x in report["steamosManager"]["remotes"]}
            self.assertEqual(remotes["powerstation.toml"],
                             {"file": "/usr/share/steamos-manager/remotes.d/powerstation.toml",
                              "interfaces": ["performance.tdp_limit"], "loadedBySteamosManager": True,
                              "mentionsTdpLimit1": True})
            self.assertEqual((remotes["old-tdp.toml.bak"]["loadedBySteamosManager"],
                              remotes["old-tdp.toml.bak"]["mentionsTdpLimit1"]), (False, True))
            self.assertTrue(any("OXP3Deck pauses" in n for n in report["summary"]["notes"]), report["summary"]["notes"])
        finally:
            r.cleanup()
        # No file that mentions TdpLimit1: no note.
        fx = fixtures.oxp3_with_som()
        fx.files["/etc/steamos-manager/remotes.d/oxp3-tdp.toml"] = (b'[CpuBoost1]\nbus_name = "x.y"\nobject_path = "/x"\n', 0o644)
        r = Run(fx, SHELLS[0])
        try:
            notes = r.report()["summary"]["notes"]
            self.assertFalse(any("OXP3Deck pauses" in n for n in notes), notes)
        finally:
            r.cleanup()

    def test_xrandr_never_uses_a_network_display(self):
        # DISPLAY=localhost:10.0 (SSH forwarding) would make xrandr connect over TCP.
        fx = fixtures.deck_vite()
        fx.env["DISPLAY"] = "localhost:10.0"
        r = Run(fx, SHELLS[0])
        try:
            self.assertEqual(r.code, 0, r.out)
            display = r.report()["display"]
            self.assertIsNone(display["xrandrCurrent"])
            self.assertEqual(display["gamescopeXrandrCurrent"], "1280x800")  # gamescope's own :0
            self.assertEqual(1, len([c for c in r.calls if c.startswith("xrandr ")]), r.calls)
        finally:
            r.cleanup()

    def test_unwritable_temp_file_does_not_end_the_run(self):
        # dash and bash-as-sh end the script when a redirection on ':' fails; it used `: >file`.
        for shell in SHELLS:
            fx = fixtures.deck_webpack()
            orig = fx.build

            def build(root, stubdir, real_python, orig=orig):
                bindir = orig(root, stubdir, real_python)
                with open(os.path.join(bindir, "python3"), "w") as f:
                    f.write('#!/bin/sh\ncase "$*" in\n'
                            '  *syscall*) for d in "$BATHYS_PROBE_ROOT$HOME"/bathys-probe-*/; do mkdir "$d.work"; done; echo "abi 10" ;;\n'
                            f'  *) exec {real_python} "$@" ;;\nesac\n')
                return bindir
            fx.build = build
            r = Run(fx, shell)
            try:
                self.assertEqual(r.code, 0, f"{shell}: {r.out}")
                validate(self, r.report())
                self.assertEqual(sorted(os.listdir(r.outdirs[0])), [".work", "redaction.txt", "report.json", "report.txt"])
                self.assertEqual([], os.listdir(os.path.join(r.outdirs[0], ".work")))
                with tarfile.open(r.archives[0]) as tar:
                    self.assertEqual(sorted(os.path.basename(m.name) for m in tar.getmembers()),
                                     ["redaction.txt", "report.json", "report.txt"])
            finally:
                r.cleanup()

    def test_unexpected_end_deletes_the_unfinished_report(self):
        for shell in SHELLS:
            tmp = tempfile.mkdtemp(prefix="bathys-probe-exit-")
            try:
                home = os.path.join(tmp, "home")
                os.makedirs(home)
                script = ('. "$PROBE"; H=$HOME; OUT="$H/bathys-probe-x"; mkdir "$OUT"; echo unredacted >"$OUT/.body.txt"; '
                          'trap on_exit EXIT; : >/nonexistent-dir/file; true')
                env = {"PATH": SYSTEM_PATH, "BATHYS_PROBE_LIB": "1", "PROBE": PROBE, "HOME": home}
                p = subprocess.run([shell_path(shell), "-c", script], env=env, capture_output=True, timeout=60)
                self.assertEqual([], os.listdir(home), shell)
                self.assertIn(b"The unfinished report was deleted", p.stderr, shell)
            finally:
                shutil.rmtree(tmp, ignore_errors=True)

    def test_restart_rule_uses_the_trackers_own_clock(self):
        # Steam has run for an hour, but the tracker's start file was touched just now: the tracker
        # would count a stop within 60 s as a quick exit.
        fx = fixtures.deck_webpack()
        fx.file("/tmp/steamos-short-session-start", "")
        r = Run(fx, SHELLS[0])
        try:
            tracker = r.report()["shortSessionTracker"]
            self.assertTrue(tracker["startFileExists"])
            self.assertLess(tracker["startFileAgeSeconds"], 90)
            self.assertFalse(tracker["restartWouldBeSafeNow"])
        finally:
            r.cleanup()

    def test_redaction_matches_shown_and_escaped_forms(self):
        # report.json shows non-ASCII bytes as "?" and escapes quotes; the redaction pass must match
        # those forms of the home folder, the user name and personal words too.
        home = "/home/jürgen/it's \"q\" dir"
        text = f"path {home}/x, jürgen, Zörblax and the shown form Z??rblax and j??rgen\n"
        js = '{\n  "p": "/home/j??rgen/it\'s \\"q\\" dir/x",\n  "n": "Z??rblax theme",\n  "u": "made by j??rgen"\n}\n'
        for shell in SHELLS:
            tmp = tempfile.mkdtemp(prefix="bathys-probe-redact-")
            try:
                t, j, c = (os.path.join(tmp, n) for n in ("t.txt", "r.json", "counts"))
                with open(t, "w") as f:
                    f.write(text)
                with open(j, "w") as f:
                    f.write(js)
                script = ('. "$PROBE"; U_NAME=$(printf "j\\303\\274rgen"); DENY=; deny_add user "$U_NAME"; '
                          'deny_add persona "$(printf "Z\\303\\266rblax")"; SELF=$PROBE; '
                          'redact_file "$1" text "$3" && redact_file "$2" json "$3"')
                env = {"PATH": SYSTEM_PATH, "BATHYS_PROBE_LIB": "1", "PROBE": PROBE, "HOME": home}
                p = subprocess.run([shell_path(shell), "-c", script, "redact", t, j, c], env=env, capture_output=True, timeout=60)
                self.assertEqual(p.returncode, 0, p.stderr.decode())
                with open(t, encoding="utf-8") as f:
                    out_t = f.read()
                with open(j) as f:
                    out_j = json.load(f)
                self.assertEqual(out_t, "path ~/x, [user], [persona] and the shown form [persona] and [user]\n", shell)
                self.assertEqual(out_j, {"p": "~/x", "n": "[persona] theme", "u": "made by [user]"}, shell)
            finally:
                shutil.rmtree(tmp, ignore_errors=True)


class RealSystemOddHome(unittest.TestCase):
    """BATHYS_PROBE_ROOT unset, as on a tester's device: a home folder whose path has spaces,
    quotes and non-ASCII letters, with Steam's absolute ~/.steam/root link pointing into it."""

    def test_odd_home_never_reaches_the_report(self):
        if not SHELLS:
            self.skipTest("no shell")
        for shell in SHELLS:
            tmp = tempfile.mkdtemp(prefix="bathys-probe-real-")
            try:
                os.chmod(tmp, 0o755)
                home = os.path.join(tmp, "Jürgen's \"home\" dir")
                steam = os.path.join(home, ".local", "share", "Steam")
                os.makedirs(os.path.join(steam, "steamui"))
                with open(os.path.join(steam, "steam.sh"), "w") as f:
                    f.write("#!/bin/sh\n")
                os.makedirs(os.path.join(home, ".steam"))
                os.symlink(steam, os.path.join(home, ".steam", "root"))
                os.symlink("../.local/share/Steam", os.path.join(home, ".steam", "steam"))
                tmpdir = os.path.join(tmp, "tmp")
                os.makedirs(tmpdir)
                script = os.path.join(tmp, "bathys-probe.sh")
                shutil.copy(PROBE, script)
                os.chmod(script, 0o644)
                env = {"PATH": SYSTEM_PATH, "HOME": home, "TMPDIR": tmpdir, "USER": "tester"}
                cmd = [shell_path(shell), script, "--yes"]
                if os.getuid() == 0 and system_tool("setpriv"):
                    for dirpath, dirnames, filenames in os.walk(tmp):
                        for n in dirnames + filenames + [""]:
                            os.lchown(os.path.join(dirpath, n), 65534, 65534)
                    cmd = [system_tool("setpriv"), "--reuid=65534", "--regid=65534", "--clear-groups", "--"] + cmd
                elif os.getuid() == 0:
                    cmd.append("--allow-root")
                p = subprocess.run(cmd, env=env, stdin=subprocess.DEVNULL, capture_output=True, timeout=150)
                self.assertEqual(p.returncode, 0, p.stdout.decode(errors="replace") + p.stderr.decode(errors="replace"))
                outdir = [d for d in glob.glob(glob.escape(home) + "/bathys-probe-*") if os.path.isdir(d)][0]
                arch = glob.glob(glob.escape(home) + "/bathys-probe-*.tar.gz")[0]
                blobs = {}
                for n in ("report.json", "report.txt", "redaction.txt"):
                    with open(os.path.join(outdir, n), "rb") as f:
                        blobs[n] = f.read()
                with tarfile.open(arch) as tar:
                    self.assertEqual([("", "")] * 3, [(m.uname, m.gname) for m in tar.getmembers()])
                    for m in tar.getmembers():
                        blobs["archive:" + m.name] = tar.extractfile(m).read()
                forms = [home.encode(), b"J??rgen", b"rgen's", tmp.encode()]
                for name, data in blobs.items():
                    for bad in forms:
                        self.assertNotIn(bad, data, f"{shell}: {bad!r} in {name}")
                report = json.loads(blobs["report.json"])
                links = {i["path"]: i["linkTarget"] for i in report["steam"]["installs"]}
                self.assertEqual(links["~/.steam/root"], "~/.local/share/Steam")
                self.assertEqual(report["steam"]["root"], "~/.local/share/Steam")
            finally:
                shutil.rmtree(tmp, ignore_errors=True)


class Static(unittest.TestCase):
    def test_spdx_headers(self):
        for dirpath, dirnames, filenames in os.walk(KIT_DIR):
            dirnames[:] = [d for d in dirnames if d not in ("__pycache__", ".pytest_cache")]
            for name in filenames:
                if name.endswith((".pyc",)):
                    continue
                with open(os.path.join(dirpath, name)) as f:
                    head = "".join(f.readline() for _ in range(3))
                self.assertIn("SPDX-License-Identifier: GPL-2.0-or-later", head, os.path.join(dirpath, name))
        with open(SCHEMA) as f:
            self.assertIn("SPDX-License-Identifier", json.load(f)["$comment"])

    @staticmethod
    def code_lines():
        """Script lines without comments and without the probe description table (prose)."""
        with open(PROBE) as f:
            src = f.read()
        start = src.index('PROBES="')
        end = src.index('"\n', start + len('PROBES="'))
        src = src[:start] + src[end:]
        return [ln for ln in src.split("\n") if not ln.lstrip().startswith("#")]

    def test_no_privileged_or_network_commands(self):
        code = self.code_lines()
        bad = re.compile(r"(^|[;&|(`]\s*|\$\(\s*|\bthen\s+|\bdo\s+|\belse\s+)(sudo|pkexec|doas|su|curl|wget|nc|systemd-run|pacman|flatpak|gamescope|steam)\s")
        offenders = [ln for ln in code if bad.search(ln) and not re.match(r"\s*(say|t_kv|t_note|t|ladd|printf)\b", ln.strip())]
        self.assertEqual([], offenders)
        joined = "\n".join(code)
        for pattern in [r"systemctl[^\n]*\b(start|stop|restart|enable|disable|kill|mask|reload|daemon-reload)\b",
                        r"busctl[^\n]*\bset-property\b", r"(^|[;&|]\s*)touch\s", r"\bdbus-send\b", r"/dev/tcp/"]:
            self.assertIsNone(re.search(pattern, joined, re.M), pattern)

    def test_posix_shell_only(self):
        with open(PROBE) as f:
            self.assertTrue(f.read().startswith("#!/bin/sh\n"))
        code = "\n".join(self.code_lines())
        for pattern in [r"(^|\s)\[\[\s", r"(^|[;&|{]\s*)local\s", r"<<<", r"<<\s*-?['\"A-Z]", r"\bdeclare\b", r"\becho -e\b", r"\$\{[A-Za-z_]+:[0-9]"]:
            self.assertIsNone(re.search(pattern, code, re.M), pattern)

    def test_no_special_builtin_redirections(self):
        # A failed redirection on ':' or exec ends dash and bash-as-sh on the spot.
        code = "\n".join(self.code_lines())
        self.assertIsNone(re.search(r"(^|[;&|{(]\s*|\bthen\s+|\bdo\s+|\belse\s+):\s*[0-9]*>", code, re.M))
        # The one exec that opens files runs after the files were created (closing with >&- cannot fail).
        self.assertEqual(1, len(re.findall(r"^\s*exec [0-9]>[^&]", code, re.M)))
        self.assertIn("tar --numeric-owner ", code)

    def test_shellcheck(self):
        sc = shutil.which("shellcheck")
        if not sc:
            self.skipTest("shellcheck not installed")
        for dialect in ("sh", "dash", "bash"):
            p = subprocess.run([sc, "-s", dialect, PROBE], capture_output=True, timeout=120)
            self.assertEqual(p.returncode, 0, p.stdout.decode())


if __name__ == "__main__":
    unittest.main(verbosity=2)
