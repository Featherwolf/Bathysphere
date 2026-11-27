<!-- SPDX-License-Identifier: GPL-2.0-or-later -->
# bathys-steam test fixtures

Everything here is **synthetic**: written by hand (text files) or generated (the binary
`shortcuts.vdf`) to match the layout Steam uses. No file was copied from a real Steam install.

`home/` is a user home with a native Steam root at `.local/share/Steam`. Tests copy it to a
temp dir, replace `@HOME@`, `@LIB2@` and `@MISSING@` in `.vdf`/`.acf` files with temp paths, and
create the `~/.steam/steam` and `~/.steam/root` symlinks (see `tests/common/mod.rs`).
`lib2/` is a second library folder (an SD card).

| File | What it exercises |
|---|---|
| `steamapps/libraryfolders.vdf` | current format; three folders, one of them not present |
| `steamapps/appmanifest_*.acf` | `StateFlags` 4 / 6 / 1026, a comment line, mixed key case, a truncated manifest (`999`) and a non-numeric file name that must be skipped; app 413150 exists in both libraries |
| `config/loginusers.vdf` | two users, escaped quotes in a persona name |
| `userdata/39734273/config/localconfig.vdf` | playtime / last played, including a shortcut app id |
| `.steam/registry.vdf` | `ActiveProcess` with `ActiveUser` 11345 and `pid` 4242 |
| `userdata/39734273/config/shortcuts.vdf` | binary KeyValues, see below |

## shortcuts.vdf

Three entries under `shortcuts`, written with type bytes `0x00` (map), `0x01` (string),
`0x02` (int32) and `0x08` (end), followed by the root end byte:

- `"0"` RetroArch: full modern field set, `appid` stored, two tags.
- `"1"` Old Game: no `appid` field, lowercase `appname`/`exe` keys, `IsHidden` 1, a
  near-miss ownership token `--bathys-shortcutx=home`, and a non-UTF-8 byte (`0xE9`) in
  `ShortcutPath` to prove the byte-exact round trip.
- `"2"` a manual "Bathysphere" shortcut with the `Bathysphere` tag but **without** the
  ownership token: it must never be modified or removed.

The stored app ids were computed independently with Python's `zlib.crc32(exe + name) | 0x80000000`
(`exe` including its quotes): RetroArch `0xed86a348`, Old Game `0xc9a15425`,
look-alike `0x84bf8415`. The tests check the Rust implementation against these values.
