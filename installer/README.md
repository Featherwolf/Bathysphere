<!-- SPDX-License-Identifier: GPL-2.0-or-later -->
# installer/

The device-side installer of Bathysphere (SPEC §2, §9.4, §10.1): `install.sh`, `uninstall.sh` and
`bathys-verify-clean`, shipped in `bathysphere-<ver>-x86_64.tar.gz`. GPL-2.0-or-later.

| File | What it is |
|---|---|
| `install.sh` | Installs for the current user. Run as `bash install.sh` from the unpacked release. |
| `uninstall.sh` | Removes everything Bathysphere made. In the tarball, and copied into the prefix. |
| `bathys-verify-clean` | Read-only check that nothing is left (kit check K2). Needs no Bathysphere binary. |
| `lib/common.sh` | Shared shell code: environment and paths, systemd, processes, Steam, manifest I/O, safety checks. |
| `lib/verify.sh` | The verify-clean checks; `uninstall.sh` runs them at its end. |
| `lib/manifest.awk` | The JSON reader and writer (install manifest, artwork ledger, hostd's flag record, `PAYLOAD.sha256`, the verify-clean JSON), and the decoder of `systemctl --user show-environment`. |
| `dist-files` | The files `release/build-release.sh` copies from here into the tarball (same relative paths). |
| `README.txt` | Instructions for testers, shipped in the tarball. |
| `test/` | `sh installer/test/run.sh` runs every test. |
| `release/` | The release builder (a separate component). |

All three scripts are POSIX sh and pass under dash and bash. They use only what SteamOS and CachyOS
have: GNU coreutils, awk, sed, grep, find, sha256sum, systemctl. No jq, Python or Node, no network,
no sudo. Because the shell must also be dash: no arrays, no `local` (function variables carry a
prefix), no here-documents (bash may back them with temporary files outside `$HOME`), no
`test -O`. `lib/manifest.awk` sticks to POSIX awk (no `length(array)`, no `gensub`, no `delete
array`, no intervals in regular expressions, no `gsub` with backslashes in the replacement) and
always runs with `LC_ALL=C`, so strings are bytes. The scripts read it into a variable and pass it
as the program text, so it keeps working while `uninstall.sh` deletes the installed copy. Keep it
below 128 KiB (Linux's limit for one argument).

Each script first turns off shell options that bash takes from the environment (`SHELLOPTS`,
`BASHOPTS`, `GLOBIGNORE`: `noglob`, `failglob`, `nocasematch`, `pipefail`, `errexit`...), because
they change how names and paths match, and starts with `CDPATH` empty.

## What install.sh does

1. Refuses root, a system that is not Linux on x86_64, and an unusable `HOME` (unset, empty,
   relative, `/`, not a plain path, not a folder, not owned by the user). Uses an XDG variable only
   when it is absolute; refuses one that is not a plain path, points outside `HOME` or is `HOME`
   itself, and refuses data, state, cache or unit folders (as written or resolved) in or around
   the prefix or in `~/bathysphere-reports` (uninstall removes the data, state and cache folders
   as a whole). Uses `XDG_RUNTIME_DIR` (or `/run/user/<uid>`) only when it is the user's private
   folder: owned by the user, no read or write for group and others, not `HOME`, not inside it and
   not around it; refuses a `XDG_RUNTIME_DIR` that is not (uninstall removes listed paths there).
   Refuses `BATHYS_PREFIX` (unless it is the default) and `BATHYS_HOME`: the unit starts
   `%h/.local/lib/bathysphere/bin/bathys-hostd`, so only the default prefix works.
2. Checks the release folder: no links or special files; `PAYLOAD.sha256` in sha256sum's text form
   lists exactly the regular files there (except itself); every checksum matches; the binaries,
   `runtime.wasm` and the installer files are there. Nothing is written before this passes. When
   the folder holds `SOURCE-NOTE` (a test build from a dirty tree, written by
   `release/build-release.sh`), its first line is shown now, before anything is installed
   (control characters as `?`).
3. Asks `systemctl --user show-environment` (when systemd answers) and refuses when the manager's
   `HOME`, `XDG_CONFIG_HOME`, `XDG_DATA_HOME`, `XDG_STATE_HOME`, `XDG_CACHE_HOME` or
   `XDG_RUNTIME_DIR` would put files elsewhere than this shell's, or when it sets `BATHYS_PREFIX`
   or `BATHYS_HOME`: hostd runs with the manager's environment and must find the same files.
   systemd writes a value with a space or a special character as `KEY=$'...'` (backslash escapes,
   `\NNN` for control characters); `manifest.awk` (mode `sdenv`) decodes it first.
4. Reads the install manifest exactly (or refuses; the message says to keep the file and send it
   in, because uninstall needs it), and plans: every folder to create (only the missing ones are
   recorded), every file, the unit, the `.wants` folder and the enable link that
   `systemctl --user enable` will make, and the missing parents of hostd's data and cache folders
   (hostd creates its folders with all parents; making the parents here records them). It refuses
   to overwrite anything it did not record: an existing target file, unit or enable link, or an
   existing folder inside the prefix. A recorded file of the old install where the new one has a
   folder (or the other way round) is not a conflict: step 7 removes it. It refuses when a folder
   on the way leads outside `HOME` through a symbolic link (uninstall could not remove it). It
   checks free space.
5. Warns (only) when bwrap is missing, unprivileged user namespaces are off or restricted, or
   Landlock is not in `/sys/kernel/security/lsm`, and suggests `bathys doctor`.
6. Stops the unit if it runs (upgrade or reinstall), then reads the manifest again. Puts back a
   shortcuts backup that an interrupted run of an earlier version moved aside
   (`shortcuts.vdf.bathysphere-backup.bathys-saved`).
7. Creates the state folder. When its parents are missing too, they are made inside the staging
   folder `<parent>/.bathysphere-install.tmp`, recorded in a manifest written there, and moved
   into place with one rename.
8. Upgrades: removes the files and folders under the prefix that the old install recorded and the
   new payload does not have (also a file that becomes a folder, or the other way round), and drops
   their entries. A recorded path with a control character in it is left for uninstall (the list
   of entries to drop is one path per line). Then it plans again, strictly.
9. Records every new path in one manifest write, then creates folders and copies files. Each file
   is copied to `.<name>.bathys-new` next to its target and renamed over it (a running Home keeps
   its old binary). Unchanged files are not rewritten. A symbolic link at a target (a recorded
   file someone replaced) is removed first, so `mv` never follows it into a folder.
10. Writes the unit (exactly the SPEC §2 properties) the same way. Then, while hostd is still
    stopped (this script takes no lock on the manifest, see below), records what `bathys home add`
    will write, in every account folder of every Steam root: for an account without a shortcuts
    file, `shortcuts.vdf` itself as `{"file": ..., "removeIf": "empty-steam-shortcuts"}` (and
    `config/` when it is missing). `--no-home` skips this and step 12.
11. Runs `daemon-reload`, `enable` and `start` (`--no-start`: enable only). Without systemd it
    prints the commands to run later.
12. Runs `bathys home add`, which records, before it writes them, the folders
    and files it creates that are not recorded yet (also when it runs later, on its own): a missing
    `userdata/`, `userdata/<account>/` or `config/`, a missing `shortcuts.vdf` (the same entry as
    above), and the backup it makes of an existing shortcuts file as `{"file":
    ".../shortcuts.vdf.bathysphere-backup", "removeIf": "unchanged", "sha256": <SHA-256 of the
    file it copies>}` (dropped again when the write made no backup). A backup that is there
    already is the user's: bathys-steam never writes over anything at that path and nothing
    records it. Exit 4 (Steam runs) or any other failure only prints the command to run later;
    the install still succeeds. When a shortcuts file held the Home shortcut before (a reinstall
    or an upgrade) and bathys changed no shortcuts file, or Steam refused, it says the shortcut is
    already there instead. The temporary file bathys writes (`.shortcuts.vdf.bathys-tmp-*`)
    cannot be recorded in advance (its name is unique); if bathys is killed, uninstall removes it
    and verify-clean reports it.

Installed layout: `$prefix/bin/`, `$prefix/share/bathysphere/` as in the tarball (its empty
folders too, like the Python's `lib/python3.14/lib-dynload/`; files mode 0644, those in `bin/` and
`share/bathysphere/python/bin/` 0755), plus
`$prefix/share/bathysphere/installer/` (`uninstall.sh`, `bathys-verify-clean`, `lib/`, `VERSION`),
so a tester can uninstall after deleting the download. The unit is
`$XDG_CONFIG_HOME/systemd/user/bathysphere-hostd.service`, the manifest
`$XDG_STATE_HOME/bathysphere/install-manifest.json` (mode 0600, state folder 0700).

## What uninstall.sh does

See the header of `uninstall.sh`; in short: read the whole manifest exactly (else change nothing,
exit 1); refuse to delete data while a plugin's artwork ledger lists changes (Steam would keep the
plugin's images and lose the originals; `--keep-data` or `--discard-artwork` go on); stop and
disable the unit and wait for `bathys-hostd` and `bathys-sandbox` (TERM, then KILL, then give up);
`bathys home remove` (exit 4: carry on, exit 2 at the end; the user's own shortcuts backup is
never touched, and a backup that this run's `bathys home remove` makes is removed); remove
`.shortcuts.vdf.bathys-tmp-*` files that an interrupted `bathys home` left; remove recorded files
(and their
`.bathys-new` copies), the data and cache folders, the runtime folder, staging leftovers, the
recorded folders (rmdir, deepest first), and the state folder last; daemon-reload; run the
verify-clean checks.

Every recorded path is checked before anything acts on it: absolute, no empty, `.` or `..` parts,
inside `HOME` or `XDG_RUNTIME_DIR` (as written or resolved), not `HOME` or the runtime folder
itself, not in `~/bathysphere-reports` (nor in the folder it links to), not one of gamescope's
files in the runtime folder (as written and resolved), not below a recorded folder that is now a
symbolic link, and its folder, resolved, still inside `HOME` or the runtime folder. The one
exception is a Steam root that is outside `HOME` (Steam moved to another drive and linked back):
there the debug flag (`<root>/.cef-enable-remote-debugging`, which hostd records as resolved),
`userdata/`, `userdata/<account>/` and `userdata/<account>/config/`, its `shortcuts.vdf` and
`shortcuts.vdf.bathysphere-backup` are accepted. A refused entry is left alone and reported (a
warning, not a failure). A `shortcuts.vdf` is removed only when its entry carries
`"removeIf": "empty-steam-shortcuts"` and it holds no shortcuts (exactly the 13 bytes of an empty
binary VDF list); otherwise it stays. A file whose entry carries `"removeIf": "unchanged"` is
removed only while it is a regular file whose SHA-256 is the entry's `sha256`; otherwise it stays
("it was changed since"). An entry with any other `removeIf` is never acted on. Files are
removed only when they are regular files or symbolic links; folders only with `rmdir`. A `file`
entry that is now a folder or a special file is left alone with a warning (the installer never
makes one), and so is a `dir` entry that is now a symbolic link. A recorded folder that still holds
files is kept and reported; inside the prefix or the runtime folder that counts as a failure
(nobody else should put files there). Exit code 2 depends on what is really left: it is used when
a Bathysphere shortcut is still in a `shortcuts.vdf` after everything else is gone.

The data, state and cache folders are removed with `rm -rf` after `find -type d ... -exec chmod
u+rwx` (read-only plugin versions); neither follows symbolic links, and a link in place of the
folder itself is removed as a link.

The state folder holds the manifest, so it goes last. If install.sh made its parents, the topmost
of them that holds nothing else is renamed to the staging name and removed from there. So a run
killed at any point can be repeated: until the manifest is gone every recorded path is known, and
after that only the staging folder (a fixed name) can be left, which every script cleans up or
reports.

`--dry-run` prints the plan and changes nothing (not even the service). `--keep-data` keeps the
data, state and cache folders (and so the manifest).

## The install manifest

`$XDG_STATE_HOME/bathysphere/install-manifest.json`. Writers: install.sh, hostd (the debug flag,
`{"path": ...}`, and `{"shortcut": <appid>}`), and `bathys home add|remove` (`{"shortcut":
<appid>}` and what they create in a Steam folder). The Rust writers
(`crates/bathys-doctor/src/install_manifest.rs`, used by hostd and the CLI) hold an exclusive
`flock` on `install-manifest.lock` in the state folder around every read-modify-rename; the
scripts write only while hostd is stopped and before or after the `bathys` runs they start.

Forms (the same rules as `crates/bathys-doctor/src/install_manifest.rs` and hostd's
`steam/flag.rs`): a JSON array of entries; an object whose `entries` is an array (other members are
kept); one JSON object per line (also a single object on its own). Empty text is an empty array.

Entries:

| Entry | Written by | Meaning |
|---|---|---|
| `{"dir": "<path>"}` | install.sh | a folder it created; removed with rmdir |
| `{"file": "<path>"}` | install.sh | a file or symbolic link it created (or will create); its `.<name>.bathys-new` copy is covered too |
| `{"dir": "<path>"}` | `bathys home` | a folder it created in a Steam root (`userdata/`, `userdata/<account>/`, `config/`) |
| `{"file": "<path>", "removeIf": "empty-steam-shortcuts"}` | install.sh, `bathys home` | a `shortcuts.vdf` that `bathys home add` creates; removed only while it holds no shortcuts. An entry with any other `removeIf` is never acted on |
| `{"file": "<path>", "removeIf": "unchanged", "sha256": "<hex>"}` | `bathys home` | the `shortcuts.vdf.bathysphere-backup` it made; removed only while its SHA-256 is still `sha256` |
| `{"path": "<path>"}` | hostd, others | a path; a folder is removed with rmdir, anything else as a file |
| `{"shortcut": <appid>}` | `bathys home`, hostd | the Home shortcut; removed with `bathys home remove` |
| anything else | - | unknown: kept, reported, never acted on |

The reader (`lib/manifest.awk`, mode `manifest`) refuses the whole file unless it can decode it
exactly: valid UTF-8, no NUL bytes, no lone surrogate escapes, no `\u0000`, no duplicate keys,
nesting at most 64 deep, every entry an object with at most one of `path`, `file`, `dir` (a
non-empty string) and not also `shortcut`, every `shortcut` an integer from 0 to 4294967295, every
`removeIf` and `sha256` a string. It
prints single-quoted shell assignments that the scripts `eval` (the only `eval` of data).

The writer (mode `write`) keeps the form it finds, copies existing entries as written (the line
form gets them without line breaks), never adds a path that is already recorded, and writes new
entries the way serde_json does (a new file is a pretty array with sorted keys). It refuses to
record paths that are not valid UTF-8 or hold control characters. The scripts write through a
temporary `.install-manifest.json.bathys-new` in the state folder, `chmod 600` and rename, and
refuse a manifest that is a symbolic link.

## Exit codes

| Script | 0 | 1 | 2 | 3 |
|---|---|---|---|---|
| `install.sh` | installed | failed (nothing, or only recorded paths, were written) | usage | |
| `uninstall.sh` | removed, nothing left | failed, or something is left | everything else removed, the Home shortcut is still in Steam (Steam was running, or `bathys` was missing) | usage |
| `bathys-verify-clean` | nothing left | something is left | usage | nothing was checked (root, unusable `HOME` or runtime folder; with `--json` the document says `"checked": false` and has `error`) |

`uninstall.sh` uses 3 for usage because §9.4 gives 2 to "Steam is running".

## bathys-verify-clean

Checks (each a result with `id`, `status` pass|fail|kept|warn|skip, `path`, `message`): `prefix`,
`unit`, `unit-link` (any `*.wants`/`*.requires` link), `systemd` (`systemctl --user cat` fails;
`skip` when systemd does not answer), `processes`, `runtime`, `data`/`state`/`cache` (kept, or fail
with `--strict`), `staging`, `entry` (every recorded path and its `.bathys-new` copy; unknown and
refused entries are warnings; a recorded folder that holds other files outside the prefix is kept),
`debug-flag` (fail if Bathysphere's record lists it, kept when Decky Loader is installed, warning
when there is no record), `shortcut` (the bytes of every `userdata/*/config/shortcuts.vdf` under
every Steam root, searched for `--bathys-shortcut=` and the prefix's `bathys-overlay` and
`bathys-home` paths), `shortcut-backup` (an unrecorded `shortcuts.vdf.bathysphere-backup`: kept; a recorded one with
the `unchanged` rule: fail while unchanged, kept once changed),
`steam-temp` (a `.shortcuts.vdf.bathys-tmp-*` file next to a shortcuts file: fail), a
`shortcut-backup` still under the `.bathys-saved` name (fail: run uninstall again to put it back),
`artwork` (a kept data folder whose artwork ledger lists changes: warning), `probe` (kit shaders
`~/.local/share/gamescope/reshade/Shaders/bathys-probe-*.fx`), `reports` (kept). The text output ends
in `Nothing left.` (what kit K2 looks for) or `Something is left.`. `--json` prints:

```json
{
  "schema": "bathys-verify-clean/1",
  "version": "0.1.0",
  "checked": true,
  "clean": true,
  "strict": false,
  "manifest": "none",
  "left": [],
  "kept": ["~/bathysphere-reports"],
  "warnings": [],
  "results": [{"id": "prefix", "status": "pass", "path": "~/.local/lib/bathysphere", "message": "gone"}]
}
```

Paths use `~`; control characters and bytes that are not UTF-8 never reach the output (`?` in text,
U+FFFD in JSON).

## Testing

```sh
sh installer/test/run.sh            # everything (about 10 minutes)
sh installer/test/run.sh fresh hostile   # some cases
KEEP=1 sh installer/test/run.sh fresh    # keep the temporary files
```

Needs bash, dash, python3, jq, shellcheck, unshare (util-linux 2.38+) and sha256sum; gawk, mawk
and busybox are used when installed. It runs:

1. `shellcheck -s sh` on every script, these tests included. The few directives in the code say
   why each is there. It also checks the licence headers (the scripts and this README).
2. `test/helpers/awktest.py` for each awk: fixed cases (every escape, raw UTF-8, quotes,
   backslashes, newlines, a leading dash, glob characters, `$(...)`, C0 and C1 controls, all three
   forms, keys in any order) and a fuzz run compared with Python's `json`, with the output
   evaluated by dash and bash and compared byte for byte; about 65 documents that must be refused;
   the writer in every form (read back by the reader and by Python); the other modes; the
   `show-environment` decoder against a copy of systemd's quoting (`shell_maybe_quote`).
3. Every case in `test/cases.sh` under bash (with gawk) and dash (with mawk), and the manifest
   cases again with busybox awk, as uid 1000 in new user, PID and mount namespaces: the scripts'
   process checks and signals only meet the test's own fake processes, and read-only folders are
   read-only. Each case gets a fresh home (with a space in its name) and runtime folder, a fake
   release built by the test (stub binaries: `fakes/bathys` implements `home add|remove` like the
   CLI and returns 4 while a process named `steam` runs, and writes through `.bathys-tmp-*` files
   like bathys-steam; `fakes/bathys-hostd` makes hostd's folders and waits), a fake
   `systemctl --user` (`fakes/systemctl`, which quotes `show-environment` like systemd 255) and a
   fake Steam (a copy of
   `sleep` named `steam`). Most cases compare a full listing of the home, the runtime folder and a
   folder outside the home (type, mode, size, SHA-256, link target) before and after.

The cases: `fresh` (install details, the unit text, the manifest, hostd's data with read-only
plugin folders and links to outside files, uninstall leaves the tree identical, verify-clean text
and JSON), `bare_home`, `reinstall` (idempotent, manifest unchanged), `upgrade` (dropped files and
folders removed, data kept), `foreign` (a file, unit, prefix folder or enable link it did not make),
`root`, `bad_payload` (before any write), `kill_install`, `kill_upgrade`, `kill_uninstall` (SIGKILL
at every step, then uninstall or install again, then the tree is identical), `manifest_forms` (seven
forms with awkward names recorded by "hostd"), `corrupt` (ten broken manifests, invalid UTF-8, a NUL
byte, a symlinked manifest: nothing changes), `hostile` (entries outside `HOME`, relative, with `..`,
`.` or `//`, through a symlink to outside, below a recorded folder replaced by a link, a non-empty
recorded folder, reports, `HOME` itself, gamescope's runtime files, an unknown entry), `keep_data`,
`dry_run`, `steam_running` (exit 2, everything else gone, verify-clean reports the shortcut),
`steam_at_install`, `systemd_down`, `manager_env`, `home_checks` (also XDG folders that are `HOME`, in
the prefix or in the reports folder), `platform`, `xdg_custom`, `usage`, `decky`, `artwork`,
`installed_copy`, `flags`, `warnings`, `accounts`, `backup_kept` (the user's backup is unchanged,
also after a run of an earlier version that stopped half way), `linked_config`, `kill_bare` (the kill loops in an empty
home, through the staging folder), `symlink_targets` (recorded files replaced by links to
folders outside), `shell_options` (`SHELLOPTS`/`BASHOPTS`), `runtime_dir` (a foreign
`XDG_RUNTIME_DIR`), `cli_interrupted` (bathys killed during `home add`), `reports_link`,
`newline_entry`, `novdf` (an account without `shortcuts.vdf` or `config/`; recorded before hostd starts), `steam_elsewhere`
(Steam linked to another drive), `type_change` (a file becomes a folder and back), `cdpath`,
`verify_leftovers` (each kind of leftover alone), `slow_hostd` (hostd that exits a few seconds
after SIGTERM), `kill_backup` (SIGKILL around `bathys home` with a backup of the user's), `home_present`
(reinstall and upgrade, with Steam stopped and running, while the Home shortcut is already there),
`backup_recorded` (the backup bathys makes is recorded with its checksum and removed only while
unchanged, also after a later `bathys home add` and after Steam wrote a shortcuts file),
`source_note` (a test build's SOURCE-NOTE line before the install; README.txt names
`bathysphere-<version>-x86_64`).

Test hooks, inert unless set (only the tests set them):

- `BATHYS_INSTALLER_TEST_KILL_AT=<n>`: the script kills itself with SIGKILL at its n-th step
  (`bs_step`, before every change it makes).
- `BATHYS_INSTALLER_TEST_SYSROOT=<dir>`: read `/proc/sys`, `/sys` and `/etc` (sandbox warnings,
  Decky's system unit) below `<dir>`.
