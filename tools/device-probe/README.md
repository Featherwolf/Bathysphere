<!-- SPDX-License-Identifier: GPL-2.0-or-later -->
# Bathysphere device probe (tester kit v0)

`bathys-probe.sh` looks at a handheld and writes a short report about the things Bathysphere
depends on: which sandbox features the kernel offers, whether user services run, which
gamescope and SteamOS Manager the system has, how Steam's interface files are built, whether
Decky Loader and Steam's debug switch are present, and which power controls exist. It works
before any Bathysphere program exists, because it only reads.

It is one shell script. It installs nothing, needs no password, and sends nothing anywhere. You
read the whole report before anything is packed, and you send the packed file yourself.

## For testers with a Steam Deck

You need about 10 minutes, the Deck charged above 30%, and ideally a keyboard (a USB or
Bluetooth keyboard makes typing easier; the on-screen keyboard works too).

### 1. Switch to Desktop Mode

Press the **Steam** button, choose **Power**, then **Switch to Desktop**.

### 2. Open Konsole (the terminal)

Click the **Application Launcher** in the bottom-left corner, then **System**, then **Konsole**.
To type without a keyboard, press **Steam + X** to show the on-screen keyboard. If you have the
commands below in a message or a browser on the Deck, you can copy them there and paste them into
Konsole with **Ctrl + Shift + V** instead of typing.

### 3. Download the script

Featherwolf will send you the download link and, **in a separate message**, a checksum (a long
string of letters and numbers). In Konsole, type the following and press Enter after each line
(use the link you were sent if it differs):

```sh
cd ~
curl -fLO https://raw.githubusercontent.com/Featherwolf/bathysphere/main/tools/device-probe/bathys-probe.sh
```

### 4. Check that it is the right file

```sh
sha256sum bathys-probe.sh
```

This prints a long string followed by the file name. Compare the string with the checksum from
Featherwolf's separate message: every character must match. If it does not match, stop and tell
Featherwolf. (A checksum printed on the same web page as the download would prove nothing, which
is why it comes separately.)

### 5. Optional: see what it would do

```sh
sh bathys-probe.sh --dry-run
```

This lists every check and writes nothing.

### 6. Run it

```sh
sh bathys-probe.sh
```

It explains what it does and asks **Start? [y/N]**. Type `y` and press Enter. The checks take
well under a minute. While it runs, Steam and your games are not touched.

To stop it at any time, press **Ctrl + C**. It then deletes the unfinished report (this can take a
few seconds). The script never asks for a password: if anything asks you for one, do not type it,
press **Ctrl + C**, and tell Featherwolf.

### 7. Read the report

The script prints the full report, which is everything that would be sent. Each item has a short
"What this means". Personal details (your Steam name, Steam ID, user name, device name, network
addresses, serial numbers) are removed or replaced with words in brackets such as `[persona]`.
If anything still looks personal to you, answer `n` to the next questions and tell Featherwolf.
The report is long; to read it at your own pace, open the folder `bathys-probe-<date>` in your
home folder with **Dolphin** (the file manager) and double-click `report.txt`.

It then asks whether to show the machine-readable copy (`report.json`, the same facts for
programs; you may look) and whether to pack the report.

### 8. Pack it and send it

Answer `y` to **Pack it into ~/bathys-probe-....tar.gz to send?**. The file appears in your
home folder (open **Dolphin**, the file manager, and click **Home**). Send that file to
Featherwolf **privately** (a direct message or an e-mail), not in a public issue or forum.

### 9. Clean up and go back

The script made only two things, both in your home folder. To delete them and the script:

```sh
rm -r ~/bathys-probe-20*
rm ~/bathys-probe.sh
```

(The first line matches only the report folder and the packed file, whose names start with
`bathys-probe-` and the date.) Then double-click **Return to Gaming Mode** on the desktop.

## What it reads, and what it never does

| It reads | It never |
|---|---|
| Device model names (DMI vendor, product, board, BIOS version), CPU and GPU vendor | reads serial numbers, UUIDs, the machine id or the screen's EDID |
| OS name, version and update channel; the kernel version | asks for a password, uses sudo or pkexec, or runs as root (it refuses) |
| Which security modules are on, the Landlock version (one harmless system call through python3), user-namespace settings, seccomp, bubblewrap; three test runs of the do-nothing program `true` in a throwaway sandbox | installs, changes, starts, stops or restarts anything, Steam included |
| systemd --user state and the state of the Game Mode, Steam, SteamOS Manager, Decky and power services (read-only queries) | wakes a sleeping service: it first asks the message bus whether the service already runs |
| gamescope's version (package database or the program file; gamescope is never run) and, from the session environment file, only the display names and Steam feature flags | reads other session variables |
| SteamOS Manager's interfaces and their current values, only if it already runs | sets a value or calls a method |
| Steam's install folders, update channel, build numbers and interface files (to tell Webpack from Vite) | reads your friends, games, library, chats or settings |
| Your Steam name, account name and Steam ID from Steam's login file (`loginusers.vdf`), only so it can remove them from the report | writes them anywhere |
| Whether Steam's debug switch file exists, and which ports listen locally (from the kernel's table) | creates or removes the debug switch, or connects to any port |
| Decky Loader's presence, version and plugin names | opens Decky's files for writing |
| Power-control files: their permissions, and their values only when every user may read them | writes them, or reads files only root may read |
| Battery level, charger state, screen resolution, free space in your home folder | connects to the internet |

Everything goes into `~/bathys-probe-<time>/`: `report.txt` (for people), `report.json` (for
programs, schema `bathys-probe-report/0` in `schemas/probe-report.schema.json`) and
`redaction.txt` (how many items of each kind the privacy pass replaced; counts only). The
privacy pass runs over every file after the report is written. It replaces Steam IDs, account
numbers, persona and account names (read from `loginusers.vdf` into memory only, never written),
your user name in paths, the device's host name, MAC, IP and e-mail addresses and UUIDs, also in the
forms the report writes them (non-English letters shown as `?`, quotes escaped in `report.json`).
A dotted four-part number counts as a version, not an IP address, only where SPEC §10.1 says so:
in `report.json` when its key is `version`, `versionId`, `buildId`, `clientBuild` or `kernel`, and in
`report.txt` when the line's label (the words before its first colon) ends in one of those words
(`gamescope version: 3.16.30.2`). Anywhere else (a `packageVersion`, for example) it is replaced, and
numbers in 10/8, 100.64/10, 169.254/16, 172.16/12 or 192.168/16 are replaced everywhere.
The packed file stores no user or group names either.

Files that Steam, Decky or a session script write are read only if they are regular files of
normal size (for example at most 1 MiB for `steamui/index.html` and 64 MiB for `library.js`);
anything else is skipped and the report says so. So a damaged or unusual Steam folder cannot make
the probe hang or fill the memory.

Exit codes: 0 when finished (also when some tools were missing, or when you said no), 1 when the
report folder could not be created, 2 when it refused to start (run as root, no terminal without
`--yes`, unknown option).

## For the owner: CachyOS Handheld on the ONEXPLAYER 3

- The login shell is fish, so always start it with `sh bathys-probe.sh` (or `bash bathys-probe.sh`),
  never with `sudo`. `--yes` answers every question, which suits SSH runs.
- Run it twice: once from Konsole in Desktop Mode, and once over SSH while Game Mode is up
  (`ssh <user>@<device> 'sh ~/bathys-probe.sh --yes'`). Only the Game Mode run sees the live
  gamescope environment file (CachyOS deletes it when Game Mode stops) and a running SteamOS
  Manager user service.
- Expected on this device (from `bathys-tester-checklist/1`, profile `cachyos-oxp3`): Landlock ABI
  11 on a 7.3 kernel or 10 on 7.2; gamescope 3.17.0; steamos-manager possibly not installed
  (CachyOS's hardware detection does not match "ONEXPLAYER 3"), and when installed only
  CpuBoost1, CpuScaling1 and CpuScheduler1 without a device profile. The report's Notes list
  flags this, a Decky-leftover debug switch, the OXP3Deck plus TdpLimit1-remote conflict
  (re-plan B10) and a non-empty short-session tracker (B7).
- While Decky is being removed, the probe reports what is left (`~/homebrew`, the
  `.cef-enable-remote-debugging` file, port 8080). It never removes any of it.
- Not part of the probe (D14 keeps it off the friend's Deck): the RootManager question HS6. If you
  want it, run it yourself as your normal user and keep the answer private:
  `busctl --system get-property com.steampowered.SteamOSManager1 /com/steampowered/SteamOSManager1 com.steampowered.SteamOSManager1.RootManager WifiDebugModeState`
- Before the friend can download the script (re-plan B11), the repository or a pre-release must be
  public. Send the download link, and the output of `sha256sum tools/device-probe/bathys-probe.sh`
  in a separate message.

## Development

```sh
python3 tools/device-probe/test/test_device_probe.py   # or: python3 -m pytest tools
shellcheck -s sh tools/device-probe/bathys-probe.sh
```

The tests run the probe under dash, bash, and bash started as `sh` (POSIX mode, which is what `sh`
is on SteamOS, CachyOS and Bazzite) against fake device trees in `test/fixtures.py` (Steam Deck LCD
on SteamOS 3.9 stable with a Webpack Steam interface, Steam Deck OLED on SteamOS beta with a Vite
interface, the ONEXPLAYER 3 on CachyOS with and without steamos-manager and with Decky or its
leftovers, a ROG Ally on Bazzite, and a Deck whose home path has spaces, quotes and non-ASCII
letters), plus twice against this machine. They check the JSON against the schema, plant personal
data and check that none of it reaches any output file or the archive, compare snapshots to show
that nothing outside the report folder and archive is written, check that only read-only commands
ran (busctl always with `--allow-interactive-authorization=no`), and check that the probe still
finishes when tools are missing or hang, when Steam's folder holds oversized files, FIFOs or
symlink loops, and when a temporary file cannot be written.

`BATHYS_PROBE_ROOT=<dir>` makes the probe read `/sys`, `/proc`, `/etc`, `/usr`, `/var`, `/run`,
`/tmp`, `$XDG_RUNTIME_DIR` and `$HOME` below `<dir>`; only the tests set it. Sourcing the script
with `BATHYS_PROBE_LIB=1` defines its functions without running it (the redaction tests use that).
`--allow-root` lets the tests run it in containers where everything runs as root; testers never
need it.
