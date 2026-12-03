# SPDX-License-Identifier: GPL-2.0-or-later
"""Fake device roots for bathys-probe.sh.

Each fixture is a small file tree (the probe reads it through BATHYS_PROBE_ROOT) plus stub
programs (busctl, systemctl, python3, ...) that answer the way the real device would. Values
follow the research notes in the tester-kit work (SteamOS 3.9 on a Deck, CachyOS Handheld on an
ONEXPLAYER 3, Bazzite on a ROG Ally). Personal data is planted on purpose so the tests can check
that the redaction pass removes it.

The steamui files are tiny synthetic stand-ins that carry only the bundler markers the probe
looks for (index.html script tags, the webpackChunksteamui / __vite__mapDeps names, file names);
no Valve code is copied.
"""

import os
import socket
import stat
import textwrap

# Planted personal data. None of these strings may appear in any output file.
STEAMID = "76561198012345678"
ACCOUNT_ID = str(int(STEAMID) - 76561197960265728)  # 52079950
PERSONA = "ZorblaxTheGreat"
ACCOUNT_NAME = "zorblax_acct"
MAC = "aa:bb:cc:dd:ee:ff"
LAN_IP = "192.168.1.23"
IPV6 = "fe80::1ff:fe23:4567:890a"
UUID = "123e4567-e89b-12d3-a456-426614174000"
EMAIL = "zorblax@example.com"
ENERGY_SECRET = "987654321"  # a root-only energy counter value that must never be read
LIMIT_SECRET = "31415926"  # a power limit in a 0600 file that must never be read


class Fixture:
    """A fake root, stubs and environment for one probe run."""

    def __init__(self, name, user, home, hostname, uid=1000):
        self.name = name
        self.user = user
        self.home = home  # logical, e.g. /home/deck
        self.hostname = hostname
        self.uid = uid
        self.files = {}  # logical path -> (bytes, mode)
        self.symlinks = {}  # logical path -> target
        self.sockets = []
        self.fifos = []
        self.dirs = []
        self.stubs = {}  # command -> [(glob pattern of "$*", stdout, exit)]
        self.env = {
            "HOME": home,
            "USER": user,
            "LOGNAME": user,
            "XDG_RUNTIME_DIR": f"/run/user/{uid}",
            "DBUS_SESSION_BUS_ADDRESS": f"unix:path=/run/user/{uid}/bus",
        }
        self.forbidden_strings = [STEAMID, ACCOUNT_ID, PERSONA, ACCOUNT_NAME, MAC, LAN_IP, IPV6, UUID, EMAIL,
                                  ENERGY_SECRET, LIMIT_SECRET, f"/home/{user}", f"/var/home/{user}"]
        self.expect = {}  # dotted JSON path -> expected value
        self.expect_redacted = []  # tags such as "[persona]" that must appear in report.txt
        self.expect_notes = []  # substrings of summary.notes entries that must be present
        self.forbid_notes = []  # substrings that no summary.notes entry may contain

    # ----- building blocks -----
    def _p(self, path):
        if path.startswith("~/"):
            return self.home + path[1:]
        return path

    def file(self, path, content, mode=0o644):
        if isinstance(content, str):
            content = content.encode()
        self.files[self._p(path)] = (content, mode)

    def link(self, path, target):
        self.symlinks[self._p(path)] = target

    def sock(self, path):
        self.sockets.append(self._p(path))

    def mkdir(self, path):
        self.dirs.append(self._p(path))

    def fifo(self, path):
        self.fifos.append(self._p(path))

    def stub(self, cmd, pattern, out="", code=0):
        self.stubs.setdefault(cmd, []).append((pattern, out, code))

    # ----- materialise -----
    def build(self, root, stubdir, real_python):
        for d in self.dirs:
            os.makedirs(root + d, exist_ok=True)
        os.makedirs(root + self.home, exist_ok=True)
        for path, (data, mode) in self.files.items():
            full = root + path
            os.makedirs(os.path.dirname(full), exist_ok=True)
            with open(full, "wb") as f:
                f.write(data)
            os.chmod(full, mode)
        for path, target in self.symlinks.items():
            full = root + path
            os.makedirs(os.path.dirname(full), exist_ok=True)
            os.symlink(target, full)
        for path in self.sockets:
            full = root + path
            os.makedirs(os.path.dirname(full), exist_ok=True)
            s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            s.bind(full)
            s.close()
        for path in self.fifos:
            full = root + path
            os.makedirs(os.path.dirname(full), exist_ok=True)
            os.mkfifo(full)
        bindir = os.path.join(stubdir, "bin")
        datadir = os.path.join(stubdir, "data")
        os.makedirs(bindir, exist_ok=True)
        os.makedirs(datadir, exist_ok=True)
        for cmd, rules in self.stubs.items():
            lines = ["#!/bin/sh", 'printf "%s\\n" "' + cmd + ' $*" >>"$BATHYS_STUB_LOG"', 'args="$*"', "case $args in"]
            for i, (pattern, out, code) in enumerate(rules):
                data = os.path.join(datadir, f"{cmd}.{i}")
                with open(data, "w") as f:
                    f.write(out)
                if out == "@REAL_PYTHON@":
                    lines.append(f"  {pattern}) exec {real_python} \"$@\" ;;")
                else:
                    lines.append(f"  {pattern}) cat '{data}'; exit {code} ;;")
            lines += ["esac", "exit 1", ""]
            path = os.path.join(bindir, cmd)
            with open(path, "w") as f:
                f.write("\n".join(lines))
            os.chmod(path, 0o755)
        return bindir


# ---------------------------------------------------------------------------------------------
# Shared pieces
# ---------------------------------------------------------------------------------------------

def dmi(fx, vendor, product, board, bios, family=""):
    d = "/sys/class/dmi/id/"
    fx.file(d + "sys_vendor", vendor + "\n")
    fx.file(d + "product_name", product + "\n")
    fx.file(d + "product_family", family + "\n")
    fx.file(d + "product_version", "1\n")
    fx.file(d + "board_vendor", vendor + "\n")
    fx.file(d + "board_name", board + "\n")
    fx.file(d + "bios_version", bios + "\n")
    # Present on real systems, root-only, and never read by the probe.
    fx.file(d + "product_serial", "SERIAL-DO-NOT-READ\n", 0o400)
    fx.file(d + "product_uuid", UUID + "\n", 0o400)
    fx.forbidden_strings.append("SERIAL-DO-NOT-READ")


def kernel(fx, release, lsm, landlock_abi, userns_clone=None, yama="1", apparmor=None, selinux=None):
    fx.file("/proc/sys/kernel/osrelease", release + "\n")
    fx.file("/proc/sys/kernel/hostname", fx.hostname + "\n")
    fx.file("/etc/hostname", fx.hostname + "\n")
    fx.file("/sys/kernel/security/lsm", lsm)
    fx.file("/proc/sys/user/max_user_namespaces", "61514\n")
    if userns_clone is not None:
        fx.file("/proc/sys/kernel/unprivileged_userns_clone", userns_clone + "\n")
    fx.file("/proc/sys/kernel/yama/ptrace_scope", yama + "\n")
    fx.file("/proc/sys/kernel/seccomp/actions_avail", "kill_process kill_thread trap errno user_notif trace log allow\n")
    fx.file("/proc/self/status", "Name:\tsh\nUid:\t1000\t1000\t1000\t1000\nNoNewPrivs:\t0\nSeccomp:\t0\nSeccomp_filters:\t0\n")
    if apparmor is not None:
        fx.file("/sys/module/apparmor/parameters/enabled", apparmor + "\n")
    if selinux is not None:
        fx.file("/sys/fs/selinux/enforce", selinux)
    fx.stub("python3", "*syscall*", f"abi {landlock_abi}\n")
    fx.stub("python3", "*json*", "@REAL_PYTHON@")


def cpu(fx, vendor, model, threads, mem_kb):
    blocks = []
    for i in range(threads):
        blocks.append(f"processor\t: {i}\nvendor_id\t: {vendor}\nmodel name\t: {model}\n")
    fx.file("/proc/cpuinfo", "\n".join(blocks) + "\n")
    fx.file("/proc/meminfo", f"MemTotal:       {mem_kb} kB\nMemFree:        1000000 kB\n")


def gpu(fx, card, vendor_id, device_id, driver):
    fx.file(f"/sys/class/drm/{card}/device/vendor", vendor_id + "\n")
    fx.file(f"/sys/class/drm/{card}/device/device", device_id + "\n")
    fx.link(f"/sys/class/drm/{card}/device/driver", f"../../../../bus/pci/drivers/{driver}")


def connector(fx, name, status, modes):
    fx.file(f"/sys/class/drm/{name}/status", status + "\n")
    fx.file(f"/sys/class/drm/{name}/modes", "".join(m + "\n" for m in modes))
    fx.file(f"/sys/class/drm/{name}/edid", b"\x00\xff\xff\xff\xff\xff\xff\x00EDID-SERIAL-DO-NOT-READ", 0o444)
    fx.forbidden_strings.append("EDID-SERIAL-DO-NOT-READ")


def processes(fx, comms, uptime=5000, steam_uptime=None, webhelper_cmdline=None):
    fx.file("/proc/uptime", f"{uptime}.00 {uptime * 3}.00\n")
    pid = 1000
    for comm in comms:
        pid += 1
        fx.file(f"/proc/{pid}/comm", comm + "\n")
        if comm == "steam" and steam_uptime is not None:
            start = (uptime - steam_uptime) * 100
            fields = [str(pid), "(steam)", "S"] + ["0"] * 18 + [str(start)] + ["0"] * 30
            fx.file(f"/proc/{pid}/stat", " ".join(fields) + "\n")
        if comm == "steamwebhelper" and webhelper_cmdline:
            fx.file(f"/proc/{pid}/cmdline", "\0".join(webhelper_cmdline) + "\0")


def pacman(fx, dbpath, packages):
    for name, ver in packages.items():
        fx.file(f"{dbpath}/local/{name}-{ver}/desc", f"%NAME%\n{name}\n\n%VERSION%\n{ver}\n\n%DESC%\nfixture\n\n")


def tcp(fx, listeners, family="tcp"):
    """listeners: [(hexaddr, hexport)] in /proc/net/tcp form."""
    head = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n"
    rows = []
    for i, (addr, port) in enumerate(listeners):
        rem = "0" * len(addr)
        rows.append(f"   {i}: {addr}:{port} {rem}:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 {40000 + i} 1 0000000000000000 100 0 0 10 0\n")
    # One established connection on 8080 that must not count as a listener.
    rows.append(f"   9: {'0100007F' if family == 'tcp' else '0' * 24 + '01000000'}:1F90 {'0100007F' if family == 'tcp' else '0' * 24 + '01000000'}:D431 01 00000000:00000000 00:00000000 00000000  1000        0 49999 1\n")
    fx.file(f"/proc/net/{family}", head + "".join(rows))


def units(fx, user_units, system_units, hhd=None):
    def blocks(us):
        out = []
        for name, (load, active, sub, filestate) in us.items():
            out.append(f"Id={name}\nLoadState={load}\nActiveState={active}\nSubState={sub}\nUnitFileState={filestate}\n")
        return "\n".join(out)
    fx.stub("systemctl", "'--user is-system-running'", "running\n")
    fx.stub("systemctl", "'--user --no-pager show '*", blocks(user_units))
    fx.stub("systemctl", "'--system --no-pager show '*", blocks(system_units))
    fx.stub("systemctl", "'--system --no-pager list-units '*", hhd or "")


def busctl_table(interfaces):
    """busctl introspect output: interfaces = [(iface, [(kind, name, sig, value, flags)])]."""
    rows = [("NAME", "TYPE", "SIGNATURE", "RESULT/VALUE", "FLAGS")]
    for iface, members in interfaces:
        rows.append((iface, "interface", "-", "-", "-"))
        for kind, name, sig, value, flags in members:
            rows.append(("." + name, kind, sig, value, flags))
    widths = [max(len(r[i]) for r in rows) for i in range(4)]
    out = []
    for r in rows:
        out.append("".join(r[i].ljust(widths[i] + 1) for i in range(4)) + r[4])
    return "\n".join(out) + "\n"


def gdbus_text(path, interfaces):
    out = [f"node {path} {{"]
    out.append("  interface org.freedesktop.DBus.Properties {\n    methods:\n      Get(in  s interface_name,\n          in  s property_name,\n          out v value);\n    signals:\n    properties:\n  };")
    for iface, members in interfaces:
        out.append(f"  interface {iface} {{")
        out.append("    methods:")
        for kind, name, sig, value, flags in members:
            if kind == "method":
                out.append(f"      {name}(in  u value);")
        out.append("    signals:")
        out.append("    properties:")
        for kind, name, sig, value, flags in members:
            if kind == "property":
                access = "readwrite" if "writable" in flags else "readonly"
                if "const" in flags:
                    out.append('      @org.freedesktop.DBus.Property.EmitsChangedSignal("const")')
                out.append(f"      {access} {sig} {name} = {value};")
        out.append("  };")
    out.append("};")
    return "\n".join(out) + "\n"


SOM = "com.steampowered.SteamOSManager1"
SOM_PATH = "/com/steampowered/SteamOSManager1"

DECK_SOM = [
    (SOM + ".Manager2", [("property", "DeviceModel", "(ss)", '"Jupiter" "Valve"', "const"),
                         ("method", "ReloadConfig", "-", "-", "-")]),
    (SOM + ".TdpLimit1", [("property", "TdpLimit", "u", "15", "emits-change writable"),
                          ("property", "TdpLimitMax", "u", "15", "const"),
                          ("property", "TdpLimitMin", "u", "3", "const")]),
    (SOM + ".GpuPerformanceLevel1", [("property", "AvailableGpuPerformanceLevels", "as", '4 "auto" "low" "high" "manual"', "const"),
                                     ("property", "GpuPerformanceLevel", "s", '"auto"', "emits-change writable"),
                                     ("property", "ManualGpuClockMax", "u", "1600", "const"),
                                     ("property", "ManualGpuClockMin", "u", "200", "const")]),
    (SOM + ".BatteryChargeLimit1", [("property", "MaxChargeLevel", "i", "-1", "emits-change writable"),
                                    ("property", "SuggestedMinimumLimit", "i", "10", "const")]),
    (SOM + ".PerformanceProfile1", [("property", "PerformanceProfile", "s", '"balanced"', "emits-change writable")]),
    (SOM + ".WifiBackend1", [("property", "WifiBackend", "s", '"iwd"', "emits-change writable")]),
    ("org.freedesktop.DBus.Introspectable", [("method", "Introspect", "-", "s", "-")]),
]


def steam_root(fx, rel, bundler, beta=None, manifest="steam_client_steamdeck_stable_ubuntu12.manifest", stale=False):
    base = "~/" + rel
    fx.file(base + "/steam.sh", "#!/bin/sh\n", 0o755)
    fx.mkdir(fx._p(base + "/ubuntu12_32"))
    fx.file(base + "/package/" + manifest, '"ubuntu12"\n{\n\t"version"\t\t"1794536281"\n}\n')
    if beta:
        fx.file(base + "/package/beta", beta + "\n")
    ui = base + "/steamui/"
    if bundler == "webpack":
        fx.file(ui + "index.html", '<!doctype html><html><head><title>SharedJSContext</title><meta charset="utf-8">'
                '<script>var CLSTAMP="11229305";</script><script defer="defer" src="/libraries/libraries~00299a408.js"></script>'
                '<script defer="defer" src="/library.js"></script></head><body><div id="root"></div></body></html>')
        fx.file(ui + "library.js", '(self.webpackChunksteamui=self.webpackChunksteamui||[]).push([[7],{}]);\n')
        fx.file(ui + "sp.js", "/* fixture */\n")
        fx.file(ui + "libraries/libraries~00299a408.js", "/* fixture */\n")
        fx.file(ui + "1243.js", "/* fixture */\n")
        fx.file(ui + "172.js", "/* fixture */\n")
        fx.file(ui + "chunk~2dcc5aaf7.js", "/* fixture */\n")
        fx.file(ui + "changelist.txt", "11229305\n")
    else:
        fx.file(ui + "index.html", '<!doctype html><html><head><title>SharedJSContext</title><meta charset="utf-8">'
                '<script>globalThis.CLSTAMP="11272995";</script><link rel="modulepreload" href="/chunk~f025431ab0.js?contenthash=C8f2gWku">'
                '<script type="module" src="/library.js?contenthash=t9xy63v9"></script></head><body><div id="root"></div></body></html>')
        fx.file(ui + "library.js", 'const __vite__mapDeps=(i,m=__vite__mapDeps,d=(m.f||(m.f=["./chunk~5ad53110ba.js"])))=>i.map(i=>d[i]);\n')
        fx.file(ui + "chunk~f025431ab0.js", "/* fixture */\n")
        fx.file(ui + "chunk~5ad53110ba.js", "/* fixture */\n")
        fx.file(ui + "changelist.txt", "11272995\n")
        if stale:
            fx.file(ui + "sp.js", "/* left over from a webpack build */\n")
    fx.file(base + "/config/loginusers.vdf", textwrap.dedent(f'''\
        "users"
        {{
        \t"{STEAMID}"
        \t{{
        \t\t"AccountName"\t\t"{ACCOUNT_NAME}"
        \t\t"PersonaName"\t\t"{PERSONA}"
        \t\t"RememberPassword"\t\t"1"
        \t\t"MostRecent"\t\t"1"
        \t}}
        }}
        '''))
    fx.file(base + f"/userdata/{ACCOUNT_ID}/config/localconfig.vdf", '"UserLocalConfigStore"\n{\n}\n')


def common_stubs(fx, bwrap_ok=True):
    fx.stub("unshare", "*", "", 0)
    fx.stub("bwrap", "--version", "bubblewrap 0.11.0\n", 0)
    if bwrap_ok:
        fx.stub("bwrap", "*", "", 0)
    else:
        fx.stub("bwrap", "*", "bwrap: setting up uid map: Permission denied\n", 1)


def forbidden_stubs(fx):
    """Commands the probe must never run. Each records its call; the tests fail if any ran."""
    for cmd in ["sudo", "pkexec", "doas", "su", "curl", "wget", "nc", "systemd-run", "pacman", "gamescope",
                "steam", "flatpak", "steamos-select-branch", "kill", "pkill", "killall", "reboot", "shutdown"]:
        fx.stub(cmd, "*", "", 1)


# ---------------------------------------------------------------------------------------------
# The fixtures
# ---------------------------------------------------------------------------------------------

def deck_webpack():
    """Stock Steam Deck LCD, SteamOS 3.9 stable, Desktop Mode, Steam stable (Webpack UI)."""
    fx = Fixture("deck-webpack", user="deck", home="/home/deck", hostname="zorblax-deck")
    fx.forbidden_strings += ["zorblax-deck"]
    dmi(fx, "Valve", "Jupiter", "Jupiter", "F7A0131")
    kernel(fx, "6.11.11-valve26-1-neptune-611-gb3afa9aa9ae7", "capability,landlock,lockdown,yama,bpf", 10)
    cpu(fx, "AuthenticAMD", "AMD Custom APU 0405", 8, 15990000)
    gpu(fx, "card0", "0x1002", "0x163f", "amdgpu")
    connector(fx, "card0-eDP-1", "connected", ["800x1280", "800x1280"])
    connector(fx, "card0-DP-1", "disconnected", [])
    fx.file("/etc/os-release", textwrap.dedent('''\
        NAME="SteamOS"
        PRETTY_NAME="SteamOS"
        VERSION_CODENAME=holo
        ID=steamos
        ID_LIKE=arch
        ANSI_COLOR="1;35"
        HOME_URL="https://www.steampowered.com/"
        DOCUMENTATION_URL="https://support.steampowered.com/"
        SUPPORT_URL="https://support.steampowered.com/"
        BUG_REPORT_URL="https://support.steampowered.com/"
        LOGO=steamos
        VARIANT_ID=steamdeck
        VERSION_ID=3.9.2
        BUILD_ID=20261020.1
        '''))
    fx.file("/var/lib/steamos-branch", "stable\n")
    fx.file("/etc/pacman.conf", "[options]\nDBPath      = /usr/lib/holo/pacmandb/\n")
    pacman(fx, "/usr/lib/holo/pacmandb", {
        "gamescope": "3.16.30.2-2", "steamos-manager": "26.4.1-1", "bubblewrap": "0.11.0-1",
        "steam-jupiter-stable": "1.0.0.85-1", "jupiter-hw-support": "20261001.1-1",
        "power-profiles-daemon": "0.23-1", "gamescope-session-steam": "3.9.2-1",
    })
    fx.file("/usr/bin/gamescope", b"\x7fELF fake 3.16.30.2 (gcc 14.2.1) fake\x00", 0o755)
    fx.file("/usr/bin/steamos-manager", b"\x7fELF", 0o755)
    fx.file("/usr/lib/systemd/user/steamos-manager.service", "[Unit]\n")
    fx.file("/usr/lib/systemd/system/steamos-manager.service", "[Unit]\n")
    fx.file("/usr/share/dbus-1/system-services/com.steampowered.SteamOSManager1.service", "[D-BUS Service]\n")
    fx.file("/usr/share/steamos-manager/devices/steam-deck.toml", "[tdp_limit]\n")
    fx.file("/usr/share/steamos-manager/platform.toml", "[factory_reset]\n")
    fx.file("/usr/lib/steamos/steam-short-session-tracker", "#!/bin/bash\n", 0o755)
    fx.file("/usr/lib/systemd/user/steam-launcher.service",
            "[Service]\nExecStartPre=/usr/lib/steamos/steam-short-session-tracker --track-started\n")
    fx.file("/usr/share/gamescope/scripts/00-gamescope/common/inspect.lua", "-- fixture\n")
    # A stale environment file from the last Game Mode session; its sockets are gone.
    fx.file(f"/run/user/{fx.uid}/gamescope-environment",
            f"DISPLAY=:0\nGAMESCOPE_WAYLAND_DISPLAY=gamescope-0\nHOME=/home/deck\nUSER=deck\nHOSTNAME={fx.hostname}\n"
            "STEAM_MULTIPLE_XWAYLANDS=1\nSTEAM_GAMESCOPE_HDR_SUPPORTED=1\nSOME_TOKEN=abcdef\n")
    steam_root(fx, ".local/share/Steam", "webpack")
    fx.link("~/.steam/steam", "../.local/share/Steam")
    fx.link("~/.steam/root", "/home/deck/.local/share/Steam")  # absolute, as Steam makes it
    processes(fx, ["systemd", "plasmashell", "kwin_wayland", "steam", "steamwebhelper", "steamwebhelper",
                   "steamos-manager", "konsole"], steam_uptime=3600,
              webhelper_cmdline=["/home/deck/.local/share/Steam/ubuntu12_64/steamwebhelper", f"-steamid={STEAMID}",
                                 "--type=renderer", "--no-sandbox", f"--user-data-dir=/home/deck/.local/share/Steam/config/htmlcache",
                                 "--enable-features=Foo,Bar", "--lang=en-US"])
    # Battery, charger, AMD hwmon.
    fx.file("/sys/class/power_supply/BAT1/type", "Battery\n")
    fx.file("/sys/class/power_supply/BAT1/status", "Discharging\n")
    fx.file("/sys/class/power_supply/BAT1/capacity", "76\n")
    fx.file("/sys/class/power_supply/BAT1/serial_number", "BATSERIAL-DO-NOT-READ\n")
    fx.forbidden_strings.append("BATSERIAL-DO-NOT-READ")
    fx.file("/sys/class/power_supply/ACAD/type", "Mains\n")
    fx.file("/sys/class/power_supply/ACAD/online", "0\n")
    fx.file("/sys/class/power_supply/hid-controller-battery/type", "Battery\n")
    fx.file("/sys/class/power_supply/hid-controller-battery/scope", "Device\n")
    fx.file("/sys/class/hwmon/hwmon3/name", "amdgpu\n")
    fx.file("/sys/class/hwmon/hwmon3/power1_cap", "15000000\n")
    fx.file("/sys/class/hwmon/hwmon3/power1_cap_max", "15000000\n")
    fx.file("/sys/class/hwmon/hwmon4/name", "steamdeck_hwmon\n")
    fx.file("/sys/class/hwmon/hwmon4/fan1_input", "2100\n")
    fx.file("/sys/class/drm/card0/device/power_dpm_force_performance_level", "auto\n")
    fx.file("/sys/class/drm/card0/device/pp_od_clk_voltage", "OD_SCLK:\n0: 200Mhz\n", 0o644)
    fx.file("/sys/devices/system/cpu/cpufreq/policy0/scaling_driver", "amd-pstate-epp\n")
    fx.file("/sys/devices/system/cpu/cpufreq/policy0/energy_performance_preference", "balance_performance\n")
    fx.file("/sys/devices/system/cpu/amd_pstate/status", "active\n")
    fx.file(f"/sys/fs/cgroup/user.slice/user-{os.getuid()}.slice/user@{os.getuid()}.service/cgroup.controllers", "cpuset cpu io memory pids\n")
    fx.file("/sys/fs/cgroup/cgroup.controllers", "cpuset cpu io memory hugetlb pids rdma misc\n")
    tcp(fx, [])
    units(fx,
          {"graphical-session.target": ("loaded", "active", "active", "static"),
           "gamescope-session.target": ("loaded", "inactive", "dead", "static"),
           "steam-launcher.service": ("loaded", "inactive", "dead", "static"),
           "steamos-manager.service": ("loaded", "active", "running", "enabled"),
           "plugin_loader.service": ("not-found", "inactive", "dead", ""),
           "bathysphere-hostd.service": ("not-found", "inactive", "dead", "")},
          {"steamos-manager.service": ("loaded", "active", "running", "enabled"),
           "power-profiles-daemon.service": ("loaded", "active", "running", "enabled"),
           "inputplumber.service": ("not-found", "inactive", "dead", "")})
    # A property value with planted personal data, to prove the redaction net catches it.
    leak = (SOM + ".TestLeak1", [("property", "Note", "s", f'"{PERSONA} {MAC} {STEAMID} {fx.hostname}"', "const")])
    fx.stub("busctl", f"'--user --allow-interactive-authorization=no call org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus NameHasOwner s {SOM}'", "b true\n")
    fx.stub("busctl", "'--system --allow-interactive-authorization=no call org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus NameHasOwner s org.freedesktop.UPower.PowerProfiles'", "b true\n")
    fx.stub("busctl", "*NameHasOwner*", "b false\n")
    fx.stub("busctl", f"'--user --no-pager --auto-start=no --allow-interactive-authorization=no introspect {SOM} {SOM_PATH}'", busctl_table(DECK_SOM + [leak]))
    fx.stub("busctl", "'--system --auto-start=no --allow-interactive-authorization=no get-property org.freedesktop.UPower.PowerProfiles '*", 's "power-saver"\n')
    common_stubs(fx)
    forbidden_stubs(fx)
    fx.expect = {
        "summary.profile": "deck-stock",
        "summary.steamuiBundler": "webpack",
        "steamui.confidence": "high",
        "steamui.clstamp": "11229305",
        "summary.landlockAbi": 10,
        "summary.tdpLimit1": True,
        "summary.mode": "desktop",
        # SPEC 10.1: a dotted four-part number is a version only under version, versionId, buildId,
        # clientBuild or kernel, so the copy under summary.gamescopeVersion is redacted.
        "gamescope.version": "3.16.30.2",
        "summary.gamescopeVersion": "[ip]",
        "gamescope.packageVersion": "[ip]-2",
        "summary.sandbox": "full",
        "summary.debugFlag": False,
        "summary.port8080": "none",
        "summary.decky": False,
        "os.channel.value": "stable",
        "os.family": "steamos",
        "steam.clientBranch.value": "stable",
        "steam.kind": "native",
        "steam.root": "~/.local/share/Steam",
        "steam.uptimeSeconds": 3600,
        "gamescope.environmentFile.exists": True,
        "gamescope.environmentFile.waylandSocketLive": False,
        "gamescope.environmentFile.keys.GAMESCOPE_WAYLAND_DISPLAY": "gamescope-0",
        "shortSessionTracker.restartWouldBeSafeNow": True,
        "shortSessionTracker.wiredIntoSteamLauncher": True,
        "services.powerProfilesDaemon.activeProfile": "power-saver",
        "sandbox.cgroup.userManagerControllers": ["cpuset", "cpu", "io", "memory", "pids"],
    }
    fx.expect_redacted = ["[persona]", "[mac]", "[steamid]", "[host]"]
    return fx


def deck_vite():
    """Steam Deck OLED, SteamOS 3.9 on the OS beta branch, Game Mode, Steam client beta (Vite UI with a
    leftover webpack file). gamescope has no package entry here, so its version comes from the binary."""
    fx = Fixture("deck-vite", user="deck", home="/home/deck", hostname="steamdeck")
    dmi(fx, "Valve", "Galileo", "Galileo", "F7G0110")
    kernel(fx, "6.16.12-valve8-1-neptune-616", "capability,landlock,lockdown,yama,bpf", 10)
    cpu(fx, "AuthenticAMD", "AMD Custom APU 0932", 8, 15990000)
    gpu(fx, "card1", "0x1002", "0x1435", "amdgpu")
    connector(fx, "card1-eDP-1", "connected", ["800x1280"])
    fx.file("/etc/os-release", "NAME=\"SteamOS\"\nID=steamos\nID_LIKE=arch\nVARIANT_ID=steamdeck\nVERSION_ID=3.9.3\nBUILD_ID=20261118.100\nVERSION_CODENAME=holo\n")
    fx.file("/var/lib/steamos-branch", "beta\n")
    fx.file("/etc/pacman.conf", "[options]\nDBPath = /usr/lib/holo/pacmandb/\n")
    pacman(fx, "/usr/lib/holo/pacmandb", {"steamos-manager": "26.4.1-1", "bubblewrap": "0.11.0-1"})
    fx.file("/usr/bin/gamescope", b"\x7fELF\x00\x01junk gamescope version %s\x00" + b"3.16.30.2 (gcc 14.2.1)\x00more", 0o755)
    fx.file("/usr/lib/steamos/steam-short-session-tracker", "#!/bin/bash\n", 0o755)
    fx.file("/usr/lib/systemd/user/steam-launcher.service", "ExecStopPost=/usr/lib/steamos/steam-short-session-tracker --track-stopped\n")
    fx.file(f"/run/user/{fx.uid}/gamescope-environment", "DISPLAY=:0\nGAMESCOPE_WAYLAND_DISPLAY=gamescope-0\nENABLE_GAMESCOPE_WSI=1\n")
    fx.sock(f"/run/user/{fx.uid}/gamescope-0")
    fx.sock("/tmp/.X11-unix/X0")
    fx.env["DISPLAY"] = ":0"
    fx.file("/tmp/steamos-short-session-tracker", "frog\n")
    fx.file("/tmp/steamos-short-session-start", "")
    fx.mkdir(fx._p("~/dot-steam.bak.1790000000"))
    steam_root(fx, ".local/share/Steam", "vite", beta="steamdeck_publicbeta",
               manifest="steam_client_steamdeck_publicbeta_steamrt64.manifest", stale=True)
    processes(fx, ["systemd", "gamescope-wl", "steam", "steamwebhelper", "mangoapp", "steamos-manager"],
              steam_uptime=40, webhelper_cmdline=["steamwebhelper", "--type=gpu-process", "--in-process-gpu"])
    fx.file("/sys/class/power_supply/BAT1/type", "Battery\n")
    fx.file("/sys/class/power_supply/BAT1/status", "Charging\n")
    fx.file("/sys/class/power_supply/BAT1/capacity", "41\n")
    fx.file("/sys/class/power_supply/BAT1/charge_control_end_threshold", "80\n", 0o644)
    tcp(fx, [])
    units(fx, {"gamescope-session.target": ("loaded", "active", "active", "static"),
               "steam-launcher.service": ("loaded", "active", "running", "static"),
               "steamos-manager.service": ("loaded", "active", "running", "enabled")},
          {"steamos-manager.service": ("loaded", "active", "running", "enabled")})
    fx.stub("busctl", f"*NameHasOwner*s?{SOM}", "b true\n")
    fx.stub("busctl", "*NameHasOwner*", "b false\n")
    fx.stub("busctl", "*introspect*", busctl_table(DECK_SOM))
    fx.stub("xrandr", "--current", "Screen 0: minimum 16 x 16, current 1280 x 800, maximum 32767 x 32767\n")
    common_stubs(fx)
    forbidden_stubs(fx)
    fx.expect = {
        "summary.profile": "deck-stock",
        "summary.steamuiBundler": "vite",
        "steamui.confidence": "high",
        "steamui.otherBundlerFilesPresent": True,
        "steamui.clstamp": "11272995",
        "summary.steamBranch": "steamdeck_publicbeta",
        "os.channel.value": "beta",
        "summary.mode": "game",
        "gamescope.environmentFile.waylandSocketLive": True,
        "gamescope.environmentFile.xSocketLive": True,
        "gamescope.version": "3.16.30.2",
        "gamescope.versionSource": "binary-strings",
        "os.versionId": "3.9.3",
        "shortSessionTracker.trackerLines": 1,
        "shortSessionTracker.restartWouldBeSafeNow": False,
        "shortSessionTracker.repairBackups": 1,
        "steam.uptimeSeconds": 40,
        "display.xrandrCurrent": "1280x800",
        "steam.webhelper.flags": ["--in-process-gpu", "--type=gpu-process"],
    }
    fx.expect_notes = ["re-plan B7", "repaired itself before"]
    return fx


def _oxp3_base(name, user):
    fx = Fixture(name, user=user, home=f"/home/{user}", hostname=f"{user}-oxp3")
    fx.forbidden_strings += [f"{user}-oxp3", user]
    dmi(fx, "ONE-NETBOOK", "ONEXPLAYER 3", "ONEXPLAYER 3", "5.09")
    kernel(fx, "7.3.6-1-cachyos-deckify", "landlock,lockdown,yama,integrity,bpf", 11, userns_clone="1")
    cpu(fx, "GenuineIntel", "Intel(R) Core(TM) Ultra X7 358H", 16, 31700000)
    gpu(fx, "card1", "0x8086", "0xb0a0", "xe")
    connector(fx, "card1-eDP-1", "connected", ["1920x1200", "1920x1080"])
    fx.file("/etc/os-release", 'NAME="CachyOS Linux"\nPRETTY_NAME="CachyOS"\nID=cachyos\nBUILD_ID=rolling\nANSI_COLOR="38;2;23;147;209"\n')
    fx.mkdir("/usr/share/cachyos-handheld")
    fx.file("/etc/pacman.conf", "[options]\nHoldPkg = pacman glibc\n")
    fx.file("/usr/bin/gamescope", b"\x7fELF", 0o755)
    fx.file("/usr/lib/steamos/steam-short-session-tracker", "#!/bin/bash\n", 0o755)
    fx.file("/usr/lib/systemd/user/steam-launcher.service", "ExecStartPre=/usr/lib/steamos/steam-short-session-tracker --track-started\n")
    steam_root(fx, ".local/share/Steam", "webpack", beta="steamdeck_stable")
    fx.link("~/.steam/steam", "../.local/share/Steam")
    fx.link("~/.steam/root", f"/home/{user}/.local/share/Steam")
    rapl = "/sys/class/powercap/intel-rapl:0/"
    fx.file(rapl + "name", "package-0\n")
    fx.file(rapl + "enabled", "1\n")
    fx.file(rapl + "energy_uj", ENERGY_SECRET + "\n", 0o400)
    for i, (cname, maxp, lim) in enumerate([("long_term", "0", "25000000"), ("short_term", "0", "52000000"), ("peak_power", "0", "160000000")]):
        fx.file(rapl + f"constraint_{i}_name", cname + "\n")
        fx.file(rapl + f"constraint_{i}_max_power_uw", maxp + "\n", 0o444)
        fx.file(rapl + f"constraint_{i}_power_limit_uw", lim + "\n", 0o644)
        fx.file(rapl + f"constraint_{i}_time_window_us", "27983872\n", 0o644)
    mmio = "/sys/class/powercap/intel-rapl-mmio:0/"
    fx.file(mmio + "name", "package-0\n")
    fx.file(mmio + "constraint_0_name", "long_term\n")
    fx.file(mmio + "constraint_0_power_limit_uw", LIMIT_SECRET + "\n", 0o600)
    fx.file(mmio + "energy_uj", ENERGY_SECRET + "\n", 0o400)
    freq = "/sys/class/drm/card1/device/tile0/gt0/freq0/"
    for f, v in [("min_freq", "100"), ("max_freq", "2300"), ("rp0_freq", "2300"), ("rpn_freq", "100"), ("rpe_freq", "900"), ("rpa_freq", "1700")]:
        fx.file(freq + f, v + "\n", 0o644 if f in ("min_freq", "max_freq") else 0o444)
    cpuf = "/sys/devices/system/cpu/"
    fx.file(cpuf + "cpufreq/policy0/scaling_driver", "intel_pstate\n")
    fx.file(cpuf + "cpufreq/policy0/scaling_governor", "powersave\n")
    fx.file(cpuf + "cpufreq/policy0/energy_performance_preference", "balance_performance\n")
    fx.file(cpuf + "cpufreq/policy0/energy_performance_available_preferences", "default performance balance_performance balance_power power\n")
    fx.mkdir(cpuf + "cpufreq/policy1")
    fx.file(cpuf + "intel_pstate/status", "active\n")
    fx.file(cpuf + "intel_pstate/no_turbo", "0\n")
    fx.file("/sys/class/hwmon/hwmon0/name", "acpitz\n")
    fx.file("/sys/class/hwmon/hwmon5/name", "coretemp\n")
    fx.file("/sys/class/hwmon/hwmon5/temp1_input", "48000\n")
    fx.file("/sys/class/power_supply/BAT0/type", "Battery\n")
    fx.file("/sys/class/power_supply/BAT0/status", "Full\n")
    fx.file("/sys/class/power_supply/BAT0/capacity", "100\n")
    fx.file("/sys/class/power_supply/ADP1/type", "Mains\n")
    fx.file("/sys/class/power_supply/ADP1/online", "1\n")
    fx.file("/sys/firmware/acpi/platform_profile", "balanced\n")
    fx.file("/sys/firmware/acpi/platform_profile_choices", "low-power balanced performance\n")
    common_stubs(fx)
    forbidden_stubs(fx)
    return fx


def oxp3_with_som():
    """ONEXPLAYER 3, CachyOS Handheld, steamos-manager installed (no device profile), Decky installed."""
    fx = _oxp3_base("oxp3-som-decky", "featherfan")
    pacman(fx, "/var/lib/pacman", {
        "gamescope": "3.17.0-1", "steamos-manager": "26.4.1-3", "inputplumber": "0.85.0-1", "bubblewrap": "0.13.1-1",
        "steam-jupiter-stable": "1.0.0.85-2", "gamescope-session-cachyos": "1.1.6-3", "cachyos-handheld": "1.4.3-1",
        "steamos-powerbuttond": "4.2-1",
    })
    fx.file("/usr/bin/steamos-manager", b"\x7fELF", 0o755)
    fx.file("/usr/lib/systemd/user/steamos-manager.service", "[Unit]\n")
    fx.file("/usr/bin/inputplumber", b"\x7fELF", 0o755)
    fx.file("/etc/steamos-manager/remotes.d/oxp3-tdp.toml", '[TdpLimit1]\nbus_name = "local.oxp3.Tdp"\nobject_path = "/local/oxp3/Tdp"\n')
    # Decky Loader, installed by its own installer.
    fx.file("~/homebrew/services/PluginLoader", b"\x7fELF", 0o755)
    fx.file("~/homebrew/services/.loader.version", "v3.3.1\n")
    fx.file("/etc/systemd/system/plugin_loader.service", "[Service]\nUser=root\n")
    fx.file("~/homebrew/plugins/EnhancedGV/plugin.json", '{"name": "EnhancedGV", "author": "Featherwolf", "flags": []}\n')
    fx.file("~/homebrew/plugins/OXP3Deck/plugin.json", '{\n  "name": "OXP3Deck",\n  "flags": ["root"]\n}\n')
    # Free-text plugin names that happen to contain personal data.
    fx.file("~/homebrew/plugins/theme/plugin.json", f'{{"name": "{PERSONA} theme for featherfan"}}\n')
    fx.file("~/homebrew/plugins/netinfo/plugin.json", f'{{"name": "Net {LAN_IP} {EMAIL}"}}\n')
    fx.file("~/.local/share/Steam/.cef-enable-remote-debugging", "")
    processes(fx, ["systemd", "plasmashell", "kwin_wayland", "steam", "steamwebhelper", "PluginLoader",
                   "inputplumber", "steamos-manager"], steam_uptime=600,
              webhelper_cmdline=["steamwebhelper", "--remote-debugging-port=8080", "--remote-debugging-address=127.0.0.1"])
    tcp(fx, [("0100007F", "1F90"), ("0100007F", "0539")])
    units(fx, {"graphical-session.target": ("loaded", "active", "active", "static"),
               "gamescope-session.target": ("loaded", "inactive", "dead", "static"),
               "steamos-manager.service": ("loaded", "active", "running", "static")},
          {"inputplumber.service": ("loaded", "active", "running", "enabled"),
           "plugin_loader.service": ("loaded", "active", "running", "enabled"),
           "steamos-manager.service": ("loaded", "active", "running", "enabled")})
    oxp_som = [
        (SOM + ".Manager2", [("property", "DeviceModel", "(ss)", '"ONEXPLAYER 3" "ONE-NETBOOK"', "const")]),
        (SOM + ".CpuBoost1", [("property", "CpuBoostState", "u", "1", "emits-change writable")]),
        (SOM + ".CpuScaling1", [("property", "AvailableCpuScalingGovernors", "as", '2 "performance" "powersave"', "const"),
                                ("property", "CpuScalingGovernor", "s", '"powersave"', "emits-change writable")]),
        (SOM + ".CpuScheduler1", [("property", "CpuScheduler", "s", '"lavd"', "emits-change writable")]),
    ]
    fx.stub("busctl", f"'--user '*NameHasOwner?s?{SOM}", "b true\n")
    fx.stub("busctl", "*NameHasOwner*s?org.shadowblip.InputPlumber", "b true\n")
    fx.stub("busctl", f"'--system '*NameHasOwner?s?{SOM}", "b true\n")
    fx.stub("busctl", "*NameHasOwner*", "b false\n")
    fx.stub("busctl", "*introspect*", busctl_table(oxp_som))
    fx.expect = {
        "summary.profile": "cachyos-oxp3",
        "os.cachyosHandheld": True,
        "os.channel.value": "rolling",
        "summary.landlockAbi": 11,
        "summary.steamosManagerRunning": "yes",
        "summary.tdpLimit1": False,
        "steamosManager.remotes.0.interfaces": ["TdpLimit1"],
        "steamosManager.remotes.0.loadedBySteamosManager": True,
        "steamosManager.remotes.0.mentionsTdpLimit1": True,
        "steamosManager.systemBusOwned": "yes",
        "summary.decky": True,
        "decky.version": "v3.3.1",
        "decky.pluginCount": 4,
        "summary.debugFlagCreator": "decky",
        "summary.port8080": "loopback",
        "summary.steamuiBundler": "webpack",
        "summary.steamBranch": "steamdeck_stable",
        "services.inputplumber.busOwned": "yes",
        "services.inputplumber.packageVersion": "0.85.0-1",
        "gamescope.version": "3.17.0",
        "sandbox.userns.unprivilegedUsernsClone": 1,
        "power.rapl.0.energyUj.value": None,
        "power.rapl.0.energyUj.mode": "0400",
        "power.rapl.0.constraints.0.name": "long_term",
        "power.rapl.0.constraints.0.powerLimitUw.value": "25000000",
        "power.rapl.1.constraints.0.powerLimitUw.value": None,
        "power.rapl.1.constraints.0.powerLimitUw.worldReadable": False,
        "power.gpuClocks.0.files.0.value": "100",
        "power.cpufreq.policies": 2,
        "power.platformProfile.current.value": "balanced",
        "steam.webhelper.flags": ["--remote-debugging-address=loopback", "--remote-debugging-port=8080"],
    }
    fx.expect_redacted = ["[persona]", "[user]", "[ip]", "[email]"]
    fx.expect_notes = ["OXP3Deck pauses its own TDP control", "Decky's EnhancedGV is installed", "over SSH while Game Mode"]
    return fx


def oxp3_without_som():
    """ONEXPLAYER 3, CachyOS Handheld, no steamos-manager; Decky removed but its folder and flag remain."""
    fx = _oxp3_base("oxp3-nosom", "wolfowner")
    pacman(fx, "/var/lib/pacman", {"gamescope": "3.17.0-1", "bubblewrap": "0.13.1-1", "cachyos-handheld": "1.4.3-1"})
    fx.mkdir(fx._p("~/homebrew/plugins"))
    fx.file("~/homebrew/settings/loader.json", "{}\n")
    # Plugin folders left behind do not run without Decky, so no B10 note may be raised for them.
    fx.file("~/homebrew/plugins/OXP3Deck/plugin.json", '{"name": "OXP3Deck"}\n')
    fx.file("~/homebrew/plugins/EnhancedGV/plugin.json", '{"name": "EnhancedGV"}\n')
    fx.file("/etc/steamos-manager/remotes.d/oxp3-tdp.toml", '[TdpLimit1]\nbus_name = "local.oxp3.Tdp"\nobject_path = "/x"\n')
    fx.file("~/.local/share/Steam/.cef-enable-remote-debugging", "")
    processes(fx, ["systemd", "plasmashell", "kwin_wayland", "steam", "steamwebhelper"], steam_uptime=120)
    tcp(fx, [("00000000", "1F90")])
    tcp(fx, [], family="tcp6")
    units(fx, {"gamescope-session.target": ("loaded", "inactive", "dead", "static"),
               "steamos-manager.service": ("not-found", "inactive", "dead", "")},
          {"steamos-manager.service": ("not-found", "inactive", "dead", ""),
           "plugin_loader.service": ("not-found", "inactive", "dead", "")})
    # Only gdbus on this one, to exercise the second D-Bus client.
    fx.stub("gdbus", "*NameHasOwner*", "(false,)\n")
    fx.expect = {
        "summary.profile": "cachyos-oxp3",
        "steamosManager.binary": False,
        "steamosManager.sessionBusOwned": "no",
        "steamosManager.busTool": "gdbus",
        "summary.steamosManagerRunning": "no",
        "summary.decky": False,
        "decky.leftoverFolder": True,
        "summary.debugFlagCreator": "decky-leftover",
        "summary.port8080": "any",
        "ports.source": "proc",
    }
    fx.expect_notes = ["although Decky was removed", "listens beyond this device", "steamos-manager is not installed"]
    fx.forbid_notes = ["re-plan B10"]
    return fx


def bazzite_ally():
    """ASUS ROG Ally on Bazzite (deck image), Flatpak Steam, hhd, SELinux, gdbus and ss only."""
    fx = Fixture("bazzite-ally", user="allyuser", home="/var/home/allyuser", hostname="ally-of-zorblax")
    fx.forbidden_strings += ["ally-of-zorblax", "allyuser"]
    dmi(fx, "ASUSTeK COMPUTER INC.", "ROG Ally RC71L_RC71L", "RC71L", "RC71L.341", family="ROG Ally")
    kernel(fx, "6.17.7-ba14.fc43.x86_64", "lockdown,capability,landlock,yama,selinux,bpf,ima", 6, selinux="1")
    cpu(fx, "AuthenticAMD", "AMD Ryzen Z1 Extreme", 16, 15800000)
    gpu(fx, "card1", "0x1002", "0x15bf", "amdgpu")
    connector(fx, "card1-eDP-1", "connected", ["1920x1080"])
    fx.file("/usr/lib/os-release", 'NAME="Bazzite"\nPRETTY_NAME="Bazzite 43 (FROM Fedora Kinoite)"\nID=bazzite\nID_LIKE="fedora"\n'
            'VERSION_ID="43"\nVARIANT="Deck (Desktop)"\nVARIANT_ID=bazzite-deck\nIMAGE_ID="bazzite-deck"\nIMAGE_VERSION="43.20261115"\n')
    fx.file("/usr/share/ublue-os/image-info.json", '{\n  "image-name": "bazzite-deck",\n  "image-tag": "stable",\n  "fedora-version": "43"\n}\n')
    fx.file("/usr/bin/gamescope", b"\x7fELF", 0o755)
    fx.file("/usr/bin/hhd", "#!/usr/bin/python3\n", 0o755)
    fx.file("/usr/bin/steamos-manager", b"\x7fELF", 0o755)
    fx.mkdir("/var/lib/flatpak/app/com.valvesoftware.Steam")
    steam_root(fx, ".var/app/com.valvesoftware.Steam/data/Steam", "webpack")
    fx.link("~/.var/app/com.valvesoftware.Steam/.steam/root", "/var/home/allyuser/.var/app/com.valvesoftware.Steam/data/Steam")
    processes(fx, ["systemd", "plasmashell", "kwin_wayland", "hhd", "steam"], steam_uptime=200)
    fx.file("/sys/class/drm/card1/device/power_dpm_force_performance_level", "auto\n")
    fx.file("/sys/class/drm/card1/device/pp_od_clk_voltage", "OD_SCLK:\n", 0o644)
    fx.file("/sys/class/hwmon/hwmon2/name", "asus\n")
    fx.file("/sys/class/hwmon/hwmon6/name", "amdgpu\n")
    fx.file("/sys/class/hwmon/hwmon6/power1_cap", "15000000\n", 0o644)
    units(fx, {"gamescope-session.target": ("loaded", "inactive", "dead", "static")},
          {"tuned-ppd.service": ("loaded", "active", "running", "enabled"),
           "steamos-manager.service": ("loaded", "active", "running", "enabled")},
          hhd="hhd@allyuser.service loaded active running Handheld Daemon\n")
    fx.file("/usr/lib/sysimage/rpm/rpmdb.sqlite", "")
    fx.stub("rpm", "*' gamescope'", "3.16.4-104.bazzite")
    fx.stub("rpm", "*' hhd'", "3.18.2-1.fc43")
    fx.stub("rpm", "*' tuned-ppd'", "2.26.0-1.fc43")
    fx.stub("rpm", "*' steamos-manager'", "26.4.1-1.fc43")
    fx.stub("rpm", "*", "package is not installed\n", 1)
    ally_som = [
        (SOM + ".TdpLimit1", [("property", "TdpLimit", "u", "15", "emits-change writable"),
                              ("property", "TdpLimitMax", "u", "30", "const"),
                              ("property", "TdpLimitMin", "u", "5", "const"),
                              ("method", "Reset", "-", "-", "-")]),
        (SOM + ".TestLeak1", [("property", "Where", "s", f"'{IPV6} {UUID} {EMAIL}'", "const")]),
    ]
    fx.stub("gdbus", f"'call --session '*NameHasOwner?{SOM}", "(true,)\n")
    fx.stub("gdbus", "'call --system '*NameHasOwner?org.freedesktop.UPower.PowerProfiles", "(true,)\n")
    fx.stub("gdbus", "*NameHasOwner*", "(false,)\n")
    fx.stub("gdbus", "'introspect --session '*", gdbus_text(SOM_PATH, ally_som))
    fx.stub("gdbus", "*Properties.Get*ActiveProfile", "(<'balanced'>,)\n")
    fx.stub("ss", "-ltnH", "LISTEN 0      4096       127.0.0.1:8080      0.0.0.0:*\nLISTEN 0 128 0.0.0.0:22 0.0.0.0:*\n")
    common_stubs(fx, bwrap_ok=True)
    forbidden_stubs(fx)
    fx.expect = {
        "summary.profile": "bazzite",
        "os.family": "bazzite",
        "os.channel.value": "stable",
        "os.variantId": "bazzite-deck",
        "sandbox.selinux.present": True,
        "sandbox.selinux.enforce": 1,
        "sandbox.landlock.abi": 6,
        "services.handheldDaemon.instanceUnits": ["hhd@<user>.service active"],
        "services.handheldDaemon.packageVersion": "3.18.2-1.fc43",
        "services.powerProfilesDaemon.activeProfile": "balanced",
        "steam.kind": "flatpak",
        "steam.flatpakAppInstalled": True,
        "summary.tdpLimit1": True,
        "steamosManager.busTool": "gdbus",
        "steamosManager.interfaces.0.methods": ["Reset"],
        "ports.source": "ss",
        "summary.port8080": "loopback",
        "gamescope.version": "3.16.4",
        "summary.steamuiBundler": "webpack",
    }
    fx.expect_redacted = ["[ip]", "[uuid]", "[email]"]
    return fx


# A persona with non-ASCII letters: the report shows such bytes as "?", so the redaction pass must
# also match that form.
PERSONA_U = "Z\u00f6rblax \u00dcnicode"
STEAMID_U = "76561198087654321"


def odd_home():
    """deck_webpack with a home folder whose path has spaces, quotes and non-ASCII letters, a
    non-ASCII user and persona, Decky plugin folders that carry the persona, and symlink loops."""
    old_user, old_home = "deck", "/home/deck"
    user, home = "j\u00fcrgen", "/home/j\u00fcrgen's \"deck\" files"
    base = deck_webpack()
    fx = Fixture("odd-home", user=user, home=home, hostname="zorblax-deck")

    def move(path):
        return home + path[len(old_home):] if path == old_home or path.startswith(old_home + "/") else path
    fx.files = {move(p): v for p, v in base.files.items()}
    fx.symlinks = {move(p): move(t) for p, t in base.symlinks.items()}
    fx.dirs = [move(d) for d in base.dirs]
    fx.sockets = [move(x) for x in base.sockets]
    fx.stubs = base.stubs
    fx.expect = {k: v for k, v in base.expect.items()}
    fx.expect_redacted = list(base.expect_redacted)
    fx.forbidden_strings = base.forbidden_strings + [
        user, "j??rgen", "deck\\\" files", 'deck" files', PERSONA_U, "Z??rblax", "??nicode", STEAMID_U]
    # A second Steam login whose persona is not plain ASCII.
    vdf = fx.files[home + "/.local/share/Steam/config/loginusers.vdf"][0].decode()
    vdf = vdf.rstrip().rstrip("}") + textwrap.dedent(f'''\
        \t"{STEAMID_U}"
        \t{{
        \t\t"AccountName"\t\t"second_acct"
        \t\t"PersonaName"\t\t"{PERSONA_U}"
        \t}}
        }}
        ''')
    fx.file(home + "/.local/share/Steam/config/loginusers.vdf", vdf)
    fx.forbidden_strings.append("second_acct")
    # Decky is gone but its plugin folders remain; names are free text and carry the persona.
    fx.file("~/homebrew/plugins/theme/plugin.json", f'{{"name": "{PERSONA_U} theme"}}\n')
    fx.file("~/homebrew/plugins/who/plugin.json", f'{{"name": "made by {user}"}}\n')
    # A symlink loop where the Flatpak's Steam folder would be; the probe must step over it.
    fx.link("~/.var/app/com.valvesoftware.Steam/data/Steam", "Steam")
    fx.env.update({k: v for k, v in base.env.items() if k not in ("HOME", "USER", "LOGNAME")})
    fx.expect["steam.root"] = "~/.local/share/Steam"
    fx.expect["steam.installs.1.linkTarget"] = "../.local/share/Steam"
    # ~/.steam/root points into the home folder by its absolute path (as Steam makes it).
    fx.expect["steam.installs.2.linkTarget"] = "~/.local/share/Steam"
    fx.expect["steam.installs.3.linkTarget"] = "Steam"
    fx.expect["steam.installs.3.looksLikeSteam"] = False
    fx.expect["decky.pluginCount"] = 2
    fx.expect_redacted = fx.expect_redacted + ["[user]"]
    return fx


ALL = [deck_webpack, deck_vite, oxp3_with_som, oxp3_without_som, bazzite_ally, odd_home]


def snapshot(*roots):
    """{path: (kind, size, mtime_ns, mode)} for everything under the given directories."""
    snap = {}
    for root in roots:
        for dirpath, dirnames, filenames in os.walk(root):
            for name in dirnames + filenames:
                p = os.path.join(dirpath, name)
                st = os.lstat(p)
                kind = "l" if stat.S_ISLNK(st.st_mode) else "d" if stat.S_ISDIR(st.st_mode) else "s" if stat.S_ISSOCK(st.st_mode) else "f"
                snap[p] = (kind, st.st_size if kind == "f" else 0, st.st_mtime_ns if kind != "d" else 0, stat.S_IMODE(st.st_mode))
    return snap
