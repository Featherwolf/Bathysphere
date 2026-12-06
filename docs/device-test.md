<!-- SPDX-License-Identifier: GPL-2.0-or-later -->
# Device test: Bathysphere with EnhancedGV

For someone at the device, step by step: a Bazzite handheld first, then SteamOS 3.7 or later, then
CachyOS (the differences are under "Per system"). It takes about an hour. It covers what only a device
can test: the root helper under a real systemd, EnhancedGV's content on the game page and its dialogs,
the Bathysphere Quick Access tab, and the budgets of SPEC §10.2; and with the release's test plugin,
plugin pages in Steam, Steam's side menus closing, a Steam event and a Steam write. It ends with one
report to paste back.

You need the device with its network, your password on it (a new Steam Deck has none: set one with
`passwd`), the draft pre-release that the release workflow made (`installer/release/README.md`,
"The release workflow"), and the EnhancedGV fork's own draft release. Commands go into a terminal
(Konsole) in Desktop Mode unless a step says Game Mode. If the terminal runs fish (CachyOS), type `bash`
first.

## 1. Download

In Desktop Mode, in the browser, signed in to GitHub: Featherwolf/Bathysphere, Releases, the draft
"Bathysphere <version>". If `~/Downloads` has the files of an earlier round, move them away first: the
commands below take one of each. Download into `~/Downloads`:

- `bathysphere-<version>-x86_64.tar.gz`
- `bathysphere-<version>-src.tar.gz` (step 4 reads one file from it)
- `bathysphere-<version>-test-plugin.bpk`, Device Test Plugin, a small Decky-style plugin from
  Bathysphere's own tests, with a page, a Steam event and a Steam write (step 7). Only device-test releases
  carry it; Bathysphere releases bundle no plugins. If the draft has none, skip the lines that use it.
- `SHA256SUMS`

Then Featherwolf/EnhancedGV-Bathysphere, Releases, its draft "EnhancedGV ... for Bathysphere":
download `io.github.featherwolf.enhancedgv-<its version>.bpk` and
`io.github.featherwolf.enhancedgv-<its version>.bpk.sha256`, also into `~/Downloads`. Its notes name the
Bathysphere commit that packed it (`BATHYSPHERE_COMMIT` in the fork's `.github/workflows/build.yml`),
which should be the commit Bathysphere's draft names. If they differ, write both into the report.

## 2. Check the SHA-256

```sh
cd ~/Downloads
sha256sum -c --ignore-missing SHA256SUMS
sha256sum -c io.github.featherwolf.enhancedgv-*.bpk.sha256
```

Every file you downloaded says `OK`. Compare the line of the `x86_64` tarball with the one under "Build
and check the release" on the workflow run's summary page (Actions, "release", the run that made the
draft): the job that built it wrote it there. If anything differs or fails, stop: do not unpack it.

## 3. Install

Close Steam first (Steam menu, Exit), so the installer can add the Bathysphere shortcut to it.

```sh
cd ~/Downloads
tar -xzf bathysphere-*-x86_64.tar.gz
cd bathysphere-*-x86_64/
bash install.sh
alias bathys=~/.local/lib/bathysphere/bin/bathys
bathys status
```

Look for: `install.sh` ends without an error and says it added the shortcut; `bathys status` says hostd
runs. `README.txt` in this folder has more on each step and on uninstalling.

## 4. The root helper

In the same folder:

```sh
sudo bash install-helper.sh
systemctl status bathysphere-helper.socket --no-pager | grep Active:
```

Look for: exit 0, and `Active: active (listening)`. On Bazzite (SELinux) also:

```sh
getenforce
sudo ls -Z /var/lib/bathysphere-helper/bathys-helper
sudo ausearch -m avc,user_avc -ts boot 2>&1 | grep -i -e bathys -e 'not found' | sed -e "s|$HOME|~|g" -e "s|\b$(id -un)\b|[user]|g"
```

Look for: `Enforcing`, a label with `bin_t`, and no output from the last line (no SELinux denial; in a
denial, `sed` replaces your home folder and user name). Run that line again after 4a and 4b.

### 4a. PAM and systemd-run

No plugin in this release declares a root action yet, so this asks the helper directly, as hostd would,
with the reviewed type `time.ntp-on` ("Set the clock automatically from the internet", which most
devices already do). It asks once without a password, once with yours (the helper checks it with PAM
and runs `timedatectl set-ntp true` as a transient system service), lists the approval and forgets it.
The type's entry comes from the release's own source. Run it in Konsole on the device, not over SSH: the
helper answers only the active local session.

```sh
tar -xzOf ~/Downloads/bathysphere-*-src.tar.gz --wildcards '*/crates/bathys-helper/action-types.json' >/tmp/action-types.json
read -rsp 'Password: ' BATHYS_PW; echo; export BATHYS_PW
python3 - /tmp/action-types.json <<'EOF'
import hashlib, json, os, socket, sys
t = next(t for t in json.load(open(sys.argv[1]))["types"] if t["id"] == "time.ntp-on")
sha = hashlib.sha256(json.dumps({"params": {}, "type": t}, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode()).hexdigest()
def ask(op, p):
    s = socket.socket(socket.AF_UNIX)
    s.connect("/run/bathysphere-helper.sock")
    s.sendall((json.dumps({"op": op, "p": p}) + "\n").encode())
    print(op, "->", s.makefile().readline().strip())
p = {"plugin": "io.github.featherwolf.devicetest", "pluginName": "Device test", "local": True,
     "action": "ntp-on", "title": "Network time", "type": "time.ntp-on", "params": {}}
ask("run", p)
ask("run", dict(p, password=os.environ["BATHYS_PW"], sha256=sha))
ask("list", {"plugin": p["plugin"]})
ask("forget", {"plugin": p["plugin"]})
EOF
unset BATHYS_PW
```

Look for, in this order: `EPERM` "approval needed"; `"ok":true` with `"code":0`; one approval whose
`runs` has `"outcome":"ran"`; `"ok":true`. Anything else (`wrong password` with the right one,
`EINTERNAL`, `only an admin can approve this`, `session not active`) is a finding: copy the line.

### 4b. Does the helper need CAP_SYS_ADMIN?

SPEC §12 gives the helper's service `CAP_SYS_ADMIN` for starting units through `systemd-run`. This
takes it away for one try:

```sh
sudo mkdir -p /etc/systemd/system/bathysphere-helper.service.d
printf '[Service]\nCapabilityBoundingSet=\nCapabilityBoundingSet=CAP_AUDIT_WRITE CAP_DAC_READ_SEARCH CAP_SYS_PTRACE\n' |
  sudo tee /etc/systemd/system/bathysphere-helper.service.d/no-sys-admin.conf
sudo systemctl daemon-reload
sudo systemctl stop bathysphere-helper.service
```

Run the commands of 4a again and note the four lines. Then put it back, and check that it is back:

```sh
sudo rm -r /etc/systemd/system/bathysphere-helper.service.d
sudo systemctl daemon-reload
sudo systemctl stop bathysphere-helper.service
systemctl show bathysphere-helper.service -p CapabilityBoundingSet
```

The last line names `cap_sys_admin` again.

## 5. EnhancedGV and the in-Steam layers

```sh
bathys settings set developerMode on
bathys settings set layers.l2 on
bathys settings set layers.l3 on
bathys install --file ~/Downloads/io.github.featherwolf.enhancedgv-*.bpk
bathys install --file ~/Downloads/bathysphere-*-test-plugin.bpk
bathys plugins
```

`layers.l2` shows the debug-port notice: read it and type `on`. Each `install` shows the consent prompt
(over the EnhancedGV of an earlier round, an update's): read it and type `allow`. Look for: EnhancedGV's
prompt names the hosts it reaches (Steam's store) and
says it is based on github.com/Featherwolf/EnhancedGV; the test plugin's names its Python backend, the host
`api.example.com`, the change "Change the resolution a game runs at" and its page "Board", and says it is
based on github.com/featherwolf/e2e-decky (made up: it is a test). `bathys plugins` lists both, enabled
(each is `stopped` until one of its panels, pages or sections opens).

## 6. Game Mode

Return to Game Mode (the desktop's "Return to Gaming Mode"). Steam starts with its debug port on, and
Bathysphere joins it. Give it a minute after the library appears.

## 7. What to look at

Note for each one what you saw, also when it works. A screenshot (Steam + R1) helps when something looks
wrong; send it only if it shows nothing private.

1. **Home**: Library, Non-Steam, "Bathysphere": it opens, the D-pad and B work, and EnhancedGV is listed.
2. **EnhancedGV on the game page**: open a game's page in the Library. Below Play: EnhancedGV's section
   (trailers and screenshots, description, features, reviews, Steam Deck compatibility, update history).
   Look for: it appears within a second or two; the D-pad moves into it and through it; a trailer plays;
   scrolling keeps the focused item in view; it never covers Play. Then leave the page and come back,
   open two other games (one not installed), and open a game while another one runs. Device Test Plugin adds a
   one-line section there too: `store: <the game's app id> installed` (or `not installed`).
3. **Plugin dialogs**: EnhancedGV opens dialogs, not full pages: "Open store view" in its Quick Access
   panel, and a review or a news item on the game page. Look for: the dialog opens over Steam with focus
   inside, the D-pad scrolls it, and B closes it with focus back where you pressed.
4. **The Bathysphere Quick Access tab**: press the Quick Access button (...). One tab with Bathysphere's
   icon lists the plugins (EnhancedGV and Device Test Plugin). A on one opens its panel with focus inside; B goes
   back to the list with focus on that plugin. A text field brings up the on-screen keyboard. With Decky
   installed: Decky's tab and plugins are all still there.
5. **A plugin page** (the test plugin): open Device Test Plugin in the Bathysphere tab. Its panel says
   `greeting: hello the frontend from Device Test Plugin` (its Python backend answered). Press **Board**. Look
   for: Quick Access closes as the page opens (Steam's side menus close); focus starts inside the page;
   the bar at the top shows Device Test Plugin's icon (a white ring on green), "Device Test Plugin" and "Bathysphere
   plugin"; the page says `board: 570` and fills the screen below the bar, not under Steam's top bar or
   past the bottom edge. B goes back to where you were before you opened Quick Access, with focus where
   it was. Open the page again and press its **Back** button (the plugin's `Navigation.NavigateBack`):
   the same.
6. **A Steam event and a Steam write** (the test plugin): the lines below are in Device Test Plugin's panel. Do
   them one after the other: it forgets them when it stops, a minute after its last panel, page or
   game-page section closed. Its other buttons are for Bathysphere's own tests.
   - The event: start an installed game from its page, and quit it once it runs. Open the panel. Look
     for: `app: <that game's app id> ended`.
   - A write after a press: press **Default**. Look for: `resolution: Default`. It set the game resolution
     of the game you just started (its page, the gear button, Properties, General, Game Resolution) to
     Default, Steam's own setting for every game: it changes nothing unless you had chosen another
     resolution for that game. If you had, choose it there again. (With no game started since Device Test Plugin
     started, it writes Portal 2's, and says `refused: ENOENT` without Portal 2: start a game first.)
   - Refused without a press: first go to Steam's Home or Library, not a game's page (its section of
     Device Test Plugin counts as open). Open Device Test Plugin's panel there, press **Later**, close Quick Access at
     once (the ... button) and wait 10 seconds. Open the panel again. Look for:
     `resolution: refused: EPERM`. Later makes the same write 5 seconds after its press, when Device Test Plugin
     shows nothing and was not pressed in the last 2 seconds, so Bathysphere refuses it and nothing
     reaches Steam.
   - A write its rules do not allow: press **Bad**. Look for: `resolution: refused: EINVAL` (nothing
     reaches Steam).
7. **Mode switches**: go to Desktop Mode and back to Game Mode. Items 2, 4 and 5 come back.

## 8. Budgets (SPEC §10.2)

- The report of step 9 measures, in the real sandbox: a plugin's cold start (HS7, p95 at most 500 ms),
  the plugin scope's memory limit (HS8) and image decode time (HS9).
- EnhancedGV's idle memory, in Game Mode with its Quick Access panel open. Leaving Game Mode restarts
  Bathysphere, so read it from there: over SSH from a computer (on the device first `sudo systemctl
  start sshd`; step 9 stops it again), or from Konsole added to Steam as a non-Steam game, with
  `sleep 30;` in front of the command: start it, go back to Steam, open the panel and wait.

  ```sh
  systemctl --user status 'bathys-sandbox-*.scope' --no-pager --lines=0
  ```

  Each scope is one sandbox: EnhancedGV's frontend, its Python backend (the one running `python3.14`)
  and, while images load, the image worker (`media.wasm`). Note the frontend's and the backend's
  `Memory:` values: the budget is 40 MiB for the two together (the values include file cache, so they can
  be more than the budget counts). The rest of that output names your home folder: do not paste it.
- Panel open (150 ms), a call from the frontend to the backend (10 ms) and re-rendering after a press
  (50 ms): no device kit measures these yet. Note whether the panel and the game-page section appear at
  once, and whether presses answer at once.

## 9. The report to paste back

In Game Mode over SSH if you have it (the health in the report then describes Game Mode), else from
Desktop Mode right after Game Mode (Bathysphere's logs keep what happened there). It takes a few minutes:

```sh
~/.local/lib/bathysphere/bin/bathys doctor --profile v1 --consent includeGameNames --logs --yes >~/bathysphere-report.txt
```

`--logs` adds, after the doctor's summary, hostd's health (layers, L3 points, the anchor pack in use),
the end of hostd's log, the plugins' logs, and this boot's journal of hostd and the root helper. Like the
doctor's report, it leaves out or replaces names, Steam IDs, network addresses, serial numbers and your
user name. `includeGameNames` keeps EnhancedGV's log, which names the games you opened; leave it out if
you do not want them in the report.

If you started sshd in step 8, stop it now, on the device: `sudo systemctl stop sshd`. While it runs,
anyone on the network can try your password.

Then uninstall the test plugin, also if you keep Bathysphere:

```sh
~/.local/lib/bathysphere/bin/bathys plugins uninstall io.github.featherwolf.e2e.decky --purge
~/.local/lib/bathysphere/bin/bathys plugins
```

Look for: no error, and the list has EnhancedGV only. Back in Game Mode, the Bathysphere tab lists
EnhancedGV only, and game pages have no "Store" section of Device Test Plugin.

Open `~/bathysphere-report.txt` in a text editor and read it. Then paste back, in one message:

```
Device and system: (for example "ROG Ally, Bazzite 43"; the report's summary names both)
Release: <version>; EnhancedGV <its version>, and the Bathysphere commit that packed it if not the release's
2. SHA-256: OK / what failed
3. install.sh: OK / the message
4. Helper: install-helper.sh exit code; the Active: line; Bazzite: getenforce, the label, the denials
4a. the four lines
4b. the four lines without CAP_SYS_ADMIN; the CapabilityBoundingSet line after
5. EnhancedGV and Device Test Plugin install: OK / the message
7.1 to 7.7: what you saw
8. the two Memory: values; how fast the panel, the game page and presses felt
9. Device Test Plugin uninstall: OK / the message
then the whole of ~/bathysphere-report.txt
```

Nothing is sent anywhere by Bathysphere; you send this yourself.

## 10. When you are done with the device

If sshd still runs from step 8, stop it: `sudo systemctl stop sshd`. Then keep Bathysphere installed for
the next round, or remove it, Steam closed, from the release folder:

```sh
bash uninstall.sh
sudo bash uninstall-helper.sh
bash bathys-verify-clean
```

The last command ends with "Nothing left."

## Per system

- **Bazzite**: the home folder is `/var/home/<user>`; SELinux is on, hence the checks in step 4. "Return
  to Game Mode" is on the desktop.
- **SteamOS 3.7 or later**: `passwd` first if the deck user has no password; no SELinux (skip its
  three lines in step 4).
- **CachyOS**: the terminal runs fish, so type `bash` before the commands (always `bash install.sh`); no
  SELinux.
