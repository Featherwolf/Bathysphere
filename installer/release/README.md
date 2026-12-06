<!-- SPDX-License-Identifier: GPL-2.0-or-later -->
# Release builder

This folder builds the Goal-1 pre-release of SPEC §9.4: the files a tester downloads, checks and
installs. It runs on a maintainer machine or in CI, never on the device. The release workflow (below)
runs it in CI and makes a draft pre-release; `docs/device-test.md` is the checklist for the device.

| File | What |
|---|---|
| `build-release.sh` | Builds the three release files and runs `check-release.sh` on them. |
| `build-python.sh` | Builds the pinned Python (SPEC §5.5) from `python-sources.tsv`, or finds it in the cache, and prints its folder (see "The pinned Python"). |
| `python-sources.tsv` | The Python's pinned sources: CPython and the libraries built into it, each with its version, SHA-256, licence and URL. |
| `check-release.sh` | Checks a built release against the contract below. Run it again on what you upload. |
| `notices.mjs` | Writes `LICENSES/THIRD-PARTY-NOTICES.txt` (called by `build-release.sh`). |
| `artifacts.tsv` | The compiled files: cargo package, binary, target and profile of each. |
| `licence-allowlist.txt` | Reviewed licence gaps: crates that ship no licence file, and where their text comes from. |
| `strings-allowlist.txt` | Reviewed code literals that contain `/home/` or `/root/` (counted per file). |
| `notices/` | Upstream licence texts: toolchain libraries (musl, wasi-libc, libunwind) and crates that ship none. |
| `test-check-release.sh` | Breaks copies of a built release in 44 ways and checks that `check-release.sh` catches each. |
| `test-build-release.sh` | Runs `build-release.sh` in a scratch clone with a stand-in `cargo build` (copies a real build's artifacts) and checks what it does. |
| `test_release_workflow.py` | Runs release workflow steps: the fork install on forks that try to run code through npm, the fork build on forks that name their own build folder, the Hasheous key's step (also through links a fork planted), the pack's check of tools/review and the key, and the draft's files and notes (pytest, in CI). |

## Cutting a pre-release

1. Commit everything. `build-release.sh` refuses a dirty tree, because the source tarball must be
   the exact source of the binaries (GPL-2.0-or-later). `--allow-dirty` makes a test build: its
   file names and `VERSION` end in `-dirty` (`bathysphere-0.1.0-dirty-x86_64.tar.gz`, and the
   installer says "Bathysphere 0.1.0-dirty"), it carries a `SOURCE-NOTE`, and it must not be
   published.
2. Make sure `installer/dist-files` lists every installer file (the scripts component owns it).
3. Build:

   ```
   installer/release/build-release.sh --out out/release
   ```

   It prints the SHA-256 of both tarballs at the end and leaves `out/release/build-info.txt`:
   the commit and the toolchain that built the artifacts, C compilers included (not a release
   file; see step 6).
4. Check what you will upload, failing on a dirty build too. In this repository it also checks
   that the source tarball is `git archive` of its commit and that the binaries carry that commit:

   ```
   installer/release/check-release.sh --publish out/release
   ```

5. Reproduce it: build the same commit on a second machine (or a CI job) with the toolchain in
   `build-info.txt` and compare the SHA-256 of `bathysphere-<ver>-x86_64.tar.gz`. They should be
   equal (see "Reproducibility"). The source tarball's bytes can differ between git versions;
   `check-release.sh` compares its contents with git instead.
6. Create a GitHub **pre-release** for tag `v<ver>` with `bathysphere-<ver>-x86_64.tar.gz`,
   `bathysphere-<ver>-src.tar.gz` and `SHA256SUMS`, and paste `build-info.txt` into its
   description, so anyone can rebuild with the same toolchain.
7. Send each tester the SHA-256 of `bathysphere-<ver>-x86_64.tar.gz` over a separate channel
   (chat, mail). They compare it with `sha256sum` before unpacking (README.txt in the tarball says
   how).

The release workflow (below) does steps 3, 4 and 6 in CI, the last as a draft; step 5 is then a build on
your machine compared with it.

Options: `--version VER` (default: the workspace version in `Cargo.toml`; a different value only
renames the files, the binaries still report the workspace version), `--out DIR` (default
`out/release`), `--allow-dirty`, `--skip-build` (reuse the last build's artifacts, see below),
`--installer-dir DIR` (take the installer files and `dist-files` from DIR instead of the source;
for tests).

After a change to the installer scripts, `--skip-build` repacks in under a minute: it stages the
source again and takes the new installer files. It refuses when the artifacts no longer match:
another version, another commit (the binaries carry their commit, so a new commit needs a build;
cargo then rebuilds only what embeds it), or any change outside `installer/` or inside
`installer/release/` (the build recipe and the notices' inputs). `build-info.txt` repeats the
toolchain recorded when the artifacts were built, not the one on `PATH` now.

Environment: `CARGO_TARGET_DIR` (default `target/release-tarball`; the staged source and the
artifacts go in `<target dir>/bathys-release/`), `BATHYS_RELEASE_NO_ZIG=1` (build bathys-overlay
and bathys-helper against the host glibc even if cargo-zigbuild is installed),
`BATHYS_RELEASE_MIN_FREE_GB` (default 6; a full build needs about 4 GB in the target dir),
`BATHYS_RELEASE_CACHE` (the Python's cache, see "The pinned Python").

### Build machine

- Rust from rustup. `rust-toolchain.toml` pins the toolchain with the `x86_64-unknown-linux-musl`
  and `wasm32-wasip1` targets, and rustup installs them on first use; to reproduce an older
  release, use the toolchain in its `build-info.txt`.
- `musl-gcc` (Debian/Ubuntu `musl-tools`), for the C code in ring and AWS-LC.
- clang, `llvm-ar-18` and the wasi-libc sysroot in `/usr` (Debian/Ubuntu `clang`, `llvm`,
  `wasi-libc`, `libclang-rt-18-dev-wasm32`), for QuickJS and libwebp in the wasm modules
  (`.cargo/config.toml`).
- `pkg-config` and `libudev-dev`, for bathys-overlay; `libpam.so.0` (Linux-PAM, Debian/Ubuntu
  `libpam0g`, on every system), for bathys-helper.
- Node 22 and npm (the build runs `npm ci` in the staged source).
- cargo-zigbuild 0.24.1 and zig 0.17.1 (preferred, see below; `build-release.sh` refuses other
  versions): `cargo install --locked cargo-zigbuild --version 0.24.1`, and zig from PyPI's x86_64
  Linux wheel, checked against its SHA-256 (on Ubuntu 24.04 in a virtual environment whose `bin/`
  is on `PATH`):

  ```
  echo 'ziglang==0.17.1 --hash=sha256:ea6cc5d87b033cf0aedfbc8f9549a908cae6c50ac31f1698188fa48a74524b54' |
    python3 -m pip install --require-hashes -r /dev/stdin
  ```

  (or zig 0.17.1 from ziglang.org on `PATH`, its minisign signature checked).
- GNU tar (1.28 or later), gzip, sha256sum, binutils (`readelf`), git.
- For the Python: a C compiler as `cc` (gcc) with glibc no newer than the ceiling (Ubuntu 24.04 has
  2.39), make, perl (OpenSSL's build), pkg-config, curl, xz and strip.

Network: `npm ci --prefer-offline` and `cargo --locked` need the npm and crates.io registries,
or warm caches. `build-python.sh` downloads the Python's sources once (HTTPS only, each checked
against its pinned SHA-256 before use) and keeps them in its cache. Nothing else is downloaded.
Without `WASI_SDK`, rquickjs-sys's build script would fetch wasi-sdk 24 (119 MB, with curl and no
checksum) for runtime.wasm, although nothing in it is used: `.cargo/config.toml` compiles QuickJS
with the system clang and the wasi-libc sysroot in `/usr`, and the Rust bindings are the ones
rquickjs-sys ships. `.cargo/config.toml` sets `WASI_SDK=/usr` (and `build-release.sh` exports it as
well), that same toolchain, so every build works offline and runtime.wasm is the same.

## The release workflow

`.github/workflows/release.yml` makes a test release without a maintainer machine. Start it in the
Actions tab: "release", "Run workflow", the branch to build (its newest commit is built), a `version`
(`MAJOR.MINOR.PATCH[-PRE]`, for example `0.1.0-alpha.1`; the binaries still report the workspace version
of `Cargo.toml`) and `fork_ref`, the branch, tag or full commit id of Featherwolf/EnhancedGV-Bathysphere to
pack (default `main`). Its three jobs:

- **build** (`contents: read`, no secret): the toolchain of "Build machine" (cargo-zigbuild and zig at
  their pins), `build-release.sh --version <version>`, then `check-release.sh --publish`; then it packs
  the test plugin (below) with this commit's `bathys-plugin pack --decky` and tools/review and adds it to
  `SHA256SUMS`. It shows `SHA256SUMS` on the run's summary page and gives its hash to the release job as a
  job output.
- **fork** (`contents: read`): with the secret below, fetches the fork at `fork_ref` (the only step that
  reads the token), installs its npm packages, builds it with `bathys-plugin build --decky`, adds the
  Hasheous key (below) and packs it with `bathys-plugin pack --no-build` and tools/review, all from the
  same commit as the release (`BATHYS_REVIEW_CLI` names that checkout's review). The build refuses a
  fork whose `package.json` has `bathysphere` settings, so bathys-plugin builds and packs `dist/`, which
  build writes afresh; the pack fails unless tools/review checked the package (`pack` alone only warns
  when the review fails or is stale) and, with a key, the package holds it. npm runs the program a
  project's `.npmrc` names as git even with `--ignore-scripts`, so the install deletes the fork's `.npmrc`
  files, sets `--git=/bin/false`, and refuses a `package-lock.json` (or any `npm-shrinkwrap.json`) with a
  package that is not an npm registry tarball with its integrity (`test_release_workflow.py`). No code of
  the fork or of its packages runs, and those steps never see the token.
- **release** (`contents: write`, runs nothing of the build): first checks the build's `SHA256SUMS`
  against the build job's output (another job of the run can replace an artifact, but not a job's
  outputs) and the files against `SHA256SUMS`, adds the fork's package to it, and makes a **draft
  pre-release** for the built commit with `bathysphere-<ver>-x86_64.tar.gz`, `bathysphere-<ver>-src.tar.gz`,
  `bathysphere-<ver>-test-plugin.bpk`, the fork's `<id>-<version>.bpk` and `SHA256SUMS`. Its notes name
  the test plugin, say what is missing (the fork's package, or its Hasheous key), say how to install, link
  `docs/device-test.md` at that commit, and carry `SHA256SUMS` and `build-info.txt`. Its summary repeats
  `SHA256SUMS` with the fork's package. It refuses a version whose tag or release (a draft too)
  exists already: delete the old draft first.

The workflow never pushes a tag or a commit. A draft is visible only to people with write access; the
tag `v<ver>` is made at the built commit when the owner publishes the draft, which is the release's
publication (RULES.md rule 19). The repository is public, and so are the run's logs and its artifacts
(to anyone signed in to GitHub): the build's files go to the release job as an artifact kept for one day
(built from public source), and the fork's package, with the Hasheous key, goes encrypted, with AES-256
and a key derived from the token and the run id, so only the jobs that hold the token can read it.
Inputs reach the shell steps only through `env`, and every action is pinned to a commit. A fork that
does not pack fails the run, and no draft is made.

**The secret.** The fork's repository is private, so the fork job reads it with the repository secret
`ENHANCEDGV_FORK_TOKEN`: a fine-grained personal access token (GitHub, Settings, Developer settings,
Personal access tokens, Fine-grained tokens) with resource owner Featherwolf, repository access "Only
select repositories" with Featherwolf/EnhancedGV-Bathysphere alone, and the repository permission
"Contents: Read-only" (GitHub adds "Metadata: Read-only" itself); nothing else, and an expiry date. Add it
in this repository: Settings, Secrets and variables, Actions, New repository secret, name
`ENHANCEDGV_FORK_TOKEN`. Without it the release is made without the fork, and its notes say so. GitHub
gives repository secrets to runs that someone with write access starts, never to pull requests from
forks.

**The Hasheous key.** EnhancedGV's backend reads its Hasheous app key from the file `hasheous_client_key`
in its folder, which is the package's root: the key Hasheous issued to EnhancedGV's registered
application, which unlocks Hasheous' IGDB proxy (covers, screenshots and genres of non-Steam games without
the user's own IGDB account). The fork job takes it from the repository secret `ENHANCEDGV_HASHEOUS_KEY`:
the key alone, the same value as EnhancedGV's own `HASHEOUS_CLIENT_API_KEY` secret (add it as above, with
that name). Only the step that writes it into the package gets the secret, after the build and before
the pack, and it runs no program: no code of the fork, no npm and no build script. It checks the key as the
backend does (8 to 512 of `A-Z a-z 0-9 . _ ~ + / = -`, spaces around it ignored) and fails the run
otherwise, without printing it. It writes only a new file in the `dist/` build made, never through a
link: a fork that planted one there fails the run. GitHub hides the secret's value in the logs; the key travels only inside
the fork's encrypted package, never in the build's files or the source tarball. Without the secret the
fork's package has no key (IGDB artwork for non-Steam games then needs the user's own IGDB account), and
the notes say so. The key is in the package: anyone who has the package can read it, as with
EnhancedGV's own releases. It identifies the app, not a user, and Hasheous can replace it. Catalog
packages still carry no build-time secrets (SPEC §9.3); this is a developer-mode package (§9.4).

**The test plugin.** `bathysphere-<ver>-test-plugin.bpk` is Device Test Plugin, hostd's end-to-end Decky fork
(`crates/bathys-hostd/tests/fixtures/e2e/decky`) of the built commit, so `docs/device-test.md` can try
on a device what EnhancedGV does not use: a plugin page in Steam, Steam's side menus closing,
`Navigation.NavigateBack`, a Steam event and a Steam write. Its write sets a game's resolution to Default,
Steam's own setting (the checklist says which game and how to undo it).

The workflow is checked with actionlint 1.7.12 (`actionlint_1.7.12_linux_amd64.tar.gz`, SHA-256
`8aca8db96f1b94770f1b0d72b6dddcb1ebb8123cb3712530b08cc387b349a3d8`) and shellcheck.

## What the build does

1. Reads the version, the commit and its time (`SOURCE_DATE_EPOCH` = the commit time).
2. Writes `bathysphere-<ver>-src.tar.gz`: `git archive` of HEAD with the prefix `bathysphere-<ver>/`,
   compressed with `gzip -n`.
3. Stages the source in `<target dir>/bathys-release/src`: the source tarball itself for a clean
   tree, or the tracked and untracked (not ignored) files of the working tree with
   `--allow-dirty`. Everything is built from there, so the repository is never written to.
   Unchanged files keep their time stamps between runs so cargo's rebuild check stays right.
4. `npm ci`, then builds `packages/sdk`, `packages/renderer`, `packages/shim`, `packages/shim-l3`
   and `apps/web` with their own `build` scripts, and copies the L3 anchor packs
   `packages/shim-l3/anchors/webpack.json` and `vite.json` to `share/bathysphere/l3/<id>.json`
   (`steamui-webpack.json`, `steamui-vite.json`) after checking that each is a
   `bathysphere.l3-anchors/1` pack for its bundler.
5. One `cargo build --locked` per line of `artifacts.tsv`, so each binary gets the features of its
   own package only (built together, hostd would get wasmtime and the image decoders through
   feature unification). Build paths are remapped (`--remap-path-prefix` for the staged source,
   the target dir, `CARGO_HOME`, `RUSTUP_HOME`, the repository and `$HOME`; `-ffile-prefix-map`
   for C code), so no build-machine path ends up in a binary. `BATHYS_COMMIT` is the commit's
   first 12 hex digits: bathys-doctor puts it in every report (`kit.commit`), so a tester's report
   names its build. Not the full id: the doctor's privacy pass turns any run of 32 or more hex
   digits in a report into `[hex]`, and the report would then fail its own check.
   The toolchain, C compilers included, is recorded next to the artifacts.
6. `build-python.sh` gives the pinned Python (built, or from its cache), which is copied to
   `share/bathysphere/python/`. The Decky bridge (`packages/decky/python/*.py`, not its tests) goes
   to `share/bathysphere/decky/`, compiled by that Python with unchecked-hash `.pyc` in
   `__pycache__/`, so the times install.sh gives the files do not make them stale.
7. `notices.mjs` writes `THIRD-PARTY-NOTICES.txt`.
8. Assembles `bathysphere-<ver>-x86_64/`, writes `PAYLOAD.sha256`, packs it with
   `tar --sort=name --owner=0 --group=0 --numeric-owner --mtime=@$SOURCE_DATE_EPOCH` and `gzip -n`,
   writes `SHA256SUMS`, and runs `check-release.sh`. The files are moved to `--out` only when the
   check passes; after any failure nothing new is left in `--out`.

## Release contract

`bathysphere-<ver>-x86_64.tar.gz` unpacks to one directory, `bathysphere-<ver>-x86_64/`:

| Path | What |
|---|---|
| `install.sh`, `uninstall.sh`, `bathys-verify-clean` | The installer scripts (mode 0755), run as `bash install.sh`. |
| `install-helper.sh`, `uninstall-helper.sh` | The root helper's scripts (mode 0755), run as `sudo bash install-helper.sh` (SPEC §9.4). |
| `README.txt` | Instructions for testers. |
| other files listed in `installer/dist-files` | Copied from `installer/` to the same relative path. |
| `VERSION` | One line: `<ver>`. |
| `PAYLOAD.sha256` | `sha256sum` lines with relative paths for every regular file except itself, sorted by path. `install.sh` checks it before it copies anything. |
| `SOURCE-NOTE` | Only in a `--allow-dirty` build (version `<ver>-dirty`): says the binaries are not from the published source. |
| `bin/bathys`, `bin/bathys-hostd`, `bin/bathys-sandbox` | Static x86_64-unknown-linux-musl (no `PT_INTERP`, no `NEEDED`), mode 0755. |
| `bin/bathys-overlay` | x86_64 glibc (Home and overlay; loads GL and libudev at run time), at or below the glibc ceiling, mode 0755. |
| `bin/bathys-helper` | The root helper (SPEC §12), x86_64 glibc and libpam, at or below the glibc ceiling and Linux-PAM 1.4, mode 0755. `install-helper.sh` installs it; `install.sh` does not copy it. |
| `share/bathysphere/runtime.wasm` | The plugin runtime (`bathys-runtime`, wasm32-wasip1, `release-wasm`). |
| `share/bathysphere/media.wasm` | The media worker (`bathys-media`, wasm32-wasip1, `release`). |
| `share/bathysphere/web/` | The `apps/web` build (served by hostd). |
| `share/bathysphere/shim/shim.js`, `shim-l3.js` | The L2 and L3 bundles hostd injects into Steam. |
| `share/bathysphere/python/` | The pinned Python (SPEC §5.5): `bin/python3.14` (mode 0755; x86_64 glibc, at or below the glibc ceiling, needing only glibc's libraries), `lib/python314.zip` (the standard library, stored) and the empty `lib/python3.14/lib-dynload/`. Nothing else. |
| `share/bathysphere/decky/` | The Decky bridge and stand-ins (`bridge.py`, `decky.py`, ...) and their `.pyc` in `__pycache__/`. |
| `share/bathysphere/l3/steamui-webpack.json`, `steamui-vite.json` | The L3 anchor packs (`bathysphere.l3-anchors/1`, SPEC §7.3) compat-ci verifies, byte for byte `packages/shim-l3/anchors/webpack.json` and `vite.json`. hostd hands the packs that apply to the running Steam build to shim-l3; without them L3 (the Quick Access tab, the game-page section) never starts. Nothing else is in `l3/`. |
| `LICENSES/` | The repository's `LICENSES/*.txt` and `THIRD-PARTY-NOTICES.txt`. |

No symlinks, hard links, devices, absolute paths or `..`; owner and group 0; every mtime is
`SOURCE_DATE_EPOCH`; files 0644 or 0755, directories 0755. `bathysphere-<ver>-src.tar.gz` is
`git archive` of the commit the binaries were built from, top directory `bathysphere-<ver>/`.
`SHA256SUMS` has one `sha256sum` line for each tarball (the release workflow adds one for the test plugin
and one for the fork's package). The installed layout is `$prefix/bin/` and `$prefix/share/bathysphere/` as in the tarball, the
unit at `$XDG_CONFIG_HOME/systemd/user/bathysphere-hostd.service` and the install manifest at
`$XDG_STATE_HOME/bathysphere/install-manifest.json`.

`check-release.sh` checks all of this, plus: `PAYLOAD.sha256` and `SHA256SUMS` verify; the source
tarball is `git archive` of the commit in its header (the same bytes, or with another git version
the same entries and contents; compared with the repository the script is in or `--repo`, and
`--publish` fails if it cannot compare); a doctor report made by the shipped `bin/bathys`
(`doctor --profile v1 --report`, as a tester runs it, in an empty home folder) names that commit
in `kit.commit`, which also shows the report step works (on a machine that is not x86_64 this
is only a warning);
the shipped installer files equal `installer/` in the source tarball; a `SOURCE-NOTE` comes with
a version ending in `-dirty` and the other way round; the three musl binaries are static;
bathys-overlay's and bathys-helper's interpreter is `/lib64/ld-linux-x86-64.so.2`, their `NEEDED`
lists are within libc, libm, libgcc_s (and the old libdl, libpthread, librt names) and libudev for
the overlay, libpam for the helper, their highest `GLIBC_` version is within the ceiling, and the
helper's highest `LIBPAM_` version is 1.4 at most; every ELF file under `share/bathysphere/python/`
passes the same checks against glibc's own libraries only (libc, libm, ld-linux and the old libdl,
libpthread, librt and libutil names), a program there in a `bin/` folder and a library without an
interpreter; `share/bathysphere/python/` holds exactly the layout above; its interpreter, run
from the unpacked release with an empty environment, prints no warning, keeps every `sys.path`
entry inside `python/`, imports ctypes, sqlite3, ssl, hashlib, zlib, bz2, lzma and decimal, and
finds its stdlib zip stored, not compressed (only a warning on a machine that is not x86_64);
the bridge's `decky` stand-in is compiled for that Python; `THIRD-PARTY-NOTICES.txt` covers
CPython and every library `python-sources.tsv` in the source tarball pins; no shipped file
contains `/home/`, `/root/`, `@users.noreply` or
any build-machine path `build-release.sh` passes with `--forbid` (the repository, the staged
source, the target dir, `CARGO_HOME`, `RUSTUP_HOME`, the Python cache, `$HOME/` and the git
e-mail); no ELF section is compressed (that check reads raw bytes); `THIRD-PARTY-NOTICES.txt` names
every crate whose source path appears in a binary; and `share/bathysphere/l3/` holds exactly
`steamui-webpack.json` and `steamui-vite.json`, each the `bathysphere.l3-anchors/1` pack of its
bundler and the same bytes as `packages/shim-l3/anchors/` in the source tarball (only a warning
for a dirty build).

Some code literals contain `/home/` or `/root/` on purpose: the doctor's redaction of
`/home/<user>` and `/var/home/<user>`, the report check that refuses a home path, Steam's own
`~/.steam/root/` in the doctor checklist, the overlay's `/home/deck/plugin.bpk` placeholder, and
the Steam style file `src/js/steampal/home/quickaccess/...` the Vite anchor pack names.
`strings-allowlist.txt` lists each with its exact count per file; any other count fails, so a new
occurrence (or a real build path) is always looked at. `test-check-release.sh <release dir>` runs
`check-release.sh` against broken copies (a symlink, a hard link, wrong modes or owner, an mtime,
a path outside the top directory or with `..`, bad hashes, a build path, an e-mail, a dynamic
musl binary, a low glibc ceiling, an extra library in the overlay or the helper, a helper that
needs a newer Linux-PAM, a missing helper, dist-files without `install-helper.sh`, a crate missing
from the notices, a Python that is not executable, needs another library or has a compressed
stdlib zip, a file in its `lib-dynload/`, its OpenSSL missing from the notices, a wrong
`VERSION`, a missing or extra file, a missing, swapped, old-format or changed L3 anchor pack, a shim-l3.js that still carries placeholders,
`--publish` on a dirty build, a `-dirty` name without its
`SOURCE-NOTE`, a build path in a compressed section, a source tarball that lacks files, is not a
git archive or is of another commit than the binaries, a source tarball that cannot be compared
with git under `--publish`).

`test-build-release.sh <target dir>/bathys-release/artifacts` tests `build-release.sh` itself in
about five minutes, without compiling the workspace: cargo gets `BATHYS_COMMIT`, a test build is
named `-dirty`, `build-info.txt` names the C compilers (the Python's too) and, after
`--skip-build`, the rustc that built the artifacts, rquickjs-sys builds offline with the script's
environment, `--skip-build` refuses a changed recipe or a new commit, a full build ships exactly the
two anchor packs and refuses a source pack of another schema, zig links bathys-helper with a folder
that holds only the build machine's `libpam.so.0`, cargo-zigbuild is given the zig that was
checked, a cargo-zigbuild or zig of another version than the pins stops the build, a failed check
leaves nothing behind, binaries built from another commit fail the check of a clean build, and
`build-python.sh`'s builds do not see the caller's `CFLAGS`.

## Files that are not shipped yet

- `share/bathysphere/media-groups.json`: no source file exists. Without it hostd uses the
  built-in groups (`MediaGroups::builtin()` in `crates/bathys-proto`), which are exactly the v1.1
  `@steam-media` group of SPEC §3.2 (27 Valve hosts). Behaviour is the same as with the file.
- `share/bathysphere/root.json`: no catalog root exists yet (the key ceremony has not happened).
  Without it the store client refuses to configure (`StoreError::Config` → hostd `NoCatalog`,
  `ENOTSUP`) and the catalog is simply unavailable. Goal 1 installs plugins as developer-mode
  local packages (`bathys install --file`), which do not need it.

## glibc ceiling

bathys-overlay links glibc because it loads the GL driver and libudev of the device, and
bathys-helper because PAM loads its modules with `dlopen`. They must run on the oldest supported
system, SteamOS 3.7 stable. The ceiling is **GLIBC_2.40**:

- Valve's package mirror for SteamOS 3.7,
  `https://steamdeck-packages.steamos.cloud/archlinux-mirror/core-3.7/os/x86_64/` (repository
  database `core-3.7.db`): `glibc 2.40+r16+gaa533d58ff-2` (built 2024-08-05).
- The same mirror's `holo-3.7` repository (`holo-3.7.db`): `glibc 2.41+r47+g046b33800c3e-1`
  (built 2025-04-21). SteamOS lists holo before core, so current 3.7 devices run 2.41.
- Read on 2026-11-28. SteamOS 3.6 had 2.39 (`core-3.6`), 3.8 has 2.41 (`core-3.8`).

The ceiling is the lower of the two 3.7 versions, so it holds whichever repository a 3.7 image
took glibc from. CachyOS is a rolling release with a newer glibc. To change the ceiling, edit
`GLIBC_CEILING` in `build-release.sh` (check-release.sh takes `--glibc-ceiling`).

With cargo-zigbuild installed, bathys-overlay is built for `x86_64-unknown-linux-gnu.2.40`: zig
links against glibc 2.40's symbol versions whatever the build machine has, and links its own
compiler_rt and LLVM libunwind statically (so the binary needs no `libgcc_s`; both are in the
notices). The result needs `libc.so.6`, `libm.so.6`, `libudev.so.1` and `ld-linux-x86-64.so.2`,
and at most `GLIBC_2.39` (Rust's standard library refers to `pidfd_spawnp` and `pidfd_getpid`
weakly; everything else is 2.35 or older). Without cargo-zigbuild, the build uses the host glibc
and `check-release.sh` fails the release if any `GLIBC_` version above the ceiling is needed (a
host with glibc up to 2.40 passes).

bathys-helper is built the same way. zig links only libraries in the folders it is given, so
`build-release.sh` gives it `<target dir>/bathys-release/libpam/`, which holds nothing but a link
to the build machine's `libpam.so.0` (`cc -print-file-name`); `build-info.txt` names its package.
Linux-PAM versions its symbols: the helper needs `LIBPAM_1.0` and `LIBPAM_1.4`
(`pam_start_confdir`), so it runs with Linux-PAM 1.4 or later whichever version built it, and
`check-release.sh` fails a helper that needs a later one. The zig build needs `libc.so.6`,
`libm.so.6`, `libpam.so.0` and `ld-linux-x86-64.so.2`, and at most `GLIBC_2.39`.

zig links code of its own into both, and bathys-helper runs as root, so the zig toolchain is pinned
like rustc: `CARGO_ZIGBUILD_VERSION` and `ZIG_VERSION` at the top of `build-release.sh`. With
cargo-zigbuild installed, a build with another version of it or of zig stops before it compiles
anything (`BATHYS_RELEASE_NO_ZIG=1` builds against the host glibc instead), and cargo-zigbuild is
given the zig that was checked (`CARGO_ZIGBUILD_ZIG_COMMAND`, which cargo-zigbuild 0.24.1 takes
before `python3 -m ziglang` and a zig on `PATH`). To move a pin, change it there and in "Build
machine" (with the new wheel's SHA-256 from PyPI), and check that cargo-zigbuild still takes
`CARGO_ZIGBUILD_ZIG_COMMAND`.

The Python is always built with the host's C compiler against the host's glibc, as the Rust
binaries are without cargo-zigbuild: built on Ubuntu 24.04 (glibc 2.39) it needs at most
`GLIBC_2.38`.

## The pinned Python

`build-python.sh` builds the interpreter of SPEC §5.5 from `python-sources.tsv`, and
`build-release.sh` copies its `python/` to `share/bathysphere/python/`. Run it alone for an
interpreter to test with: it prints its folder, and `BATHYS_PYTHON=<folder>/python/bin/python3.14`
runs backends on it. Not below `/tmp`, though: a backend's sandbox mounts its own `/tmp` over it.

| Source | Version | How the pinned file was checked (2026-12-05) |
|---|---|---|
| CPython | 3.14.10, the newest 3.14 bugfix release | python.org's Sigstore bundle, signed by the 3.14 release manager (hugo@python.org) |
| OpenSSL | 3.5.10 (the 3.5 LTS line, which CPython 3.14's own installers use) | OpenSSL's PGP signature, key B146 647E 45A7 B339 47AB 226B 2A2C 87D1 6169 2D40 |
| SQLite | 3.54.1 | the SHA3-256 on sqlite.org's download page |
| libffi | 3.8.2 | not signed upstream: the asset of the GitHub release v3.8.2 |
| zlib | 1.4 | Mark Adler's PGP signature (5ED4 6A67 21D3 6558 7791 E2AA 783F CD8E 58BC AFBA) and zlib.net's SHA-256 |
| bzip2 | 1.0.8 | Mark Wielaard's PGP signature (EC3C FE88 F6CA 0788 774F 5C1D 1AA4 4BE6 49DE 760A) and sourceware's `sha512.sum` |
| xz | 5.8.5 | Lasse Collin's PGP signature (3690 C240 CE51 B467 0D30 AD1C 38EE 757D 6918 4620) |

To move a pin, check the new file the same way and put its version, SHA-256 and URL in
`python-sources.tsv`; the cache key changes with it. A new minor version (3.15) also changes
`Paths::python` in `crates/bathys-proto` and is a host change (§5.5).

How it is built:

- The libraries are static archives compiled with `-fPIC`. OpenSSL: `no-shared no-module` (its
  legacy provider is then in libcrypto) and `no-apps no-docs no-tests`; its prefix `/build/openssl`
  only names where modules would be loaded from (none are built), and `OPENSSLDIR` is `/etc/ssl`,
  for the device's CA certificates outside the sandbox (a backend has no network, §5.5). SQLite has
  FTS4, FTS5 and R*Tree, like python.org's builds.
- CPython: `MODULE_BUILDTYPE=static` (every stdlib extension module built in, so no `.so` to
  install or bind), `--disable-test-modules`, `--without-system-libmpdec` (decimal uses the libmpdec
  2.5.1 CPython 3.14 bundles, deprecated and due to go in 3.16, when mpdecimal joins
  `python-sources.tsv`), `--with-openssl`, `py_cv_module_<name>=n/a` for the modules whose library
  is not pinned, and pkg-config limited to the pinned libraries, so nothing of the build machine's
  is linked in. `-Wl,--exclude-libs,ALL` keeps the libraries' symbols out of the interpreter's
  dynamic symbol table, which exports only Python's own API: a plugin's C extension that brings its
  own OpenSSL keeps it (cryptography 51 with its OpenSSL 4.1.1 works beside the interpreter's
  3.5.10). No PGO or LTO: a PGO profile depends on the timing of the test run, so the build would
  not be reproducible.
- The standard library is one zip: `Lib/` without `test/`, `idlelib/`, `tkinter/`, `turtledemo/`,
  `turtle.py`, `ensurepip/`, `curses/` and `site-packages/`, plus the generated `_sysconfigdata`
  (with the build folder written as `/build`), each `.py` with its `.pyc` (unchecked hash, compiled
  with `PYTHONHASHSEED=0`), entries sorted, dated 1980-01-01, mode 0644 and stored, not
  compressed. One file instead of about 1,100: the installer records and copies each file, and
  with a folder a reinstall would spend a minute on its bookkeeping. Decky Loader's own
  PyInstaller build loads its stdlib from an archive too. Stored entries let the string checks read
  every file; the tarball's gzip compresses them anyway. The frozen modules (`os`, `codecs`, ...)
  are inside the interpreter; their `__file__` names `lib/python3.14/<name>.py`, which does not
  exist.
- The interpreter is stripped (`--strip-all` keeps the dynamic symbols C extensions link against).
- The builds get nothing from the caller's environment but `PATH`, `HOME` and `TMPDIR`:
  configure, make and OpenSSL's Configure would take `CFLAGS` and the like from it, and
  `build-release.sh` exports `CFLAGS` for cargo.

On 4 vCPUs with the sources cached, a clean build takes 3 min 18 s (7 min of CPU). `python/` is
40.7 MB, 14.1 MB gzipped: `python3.14` 18.8 MB, with 92 built-in modules, needing `libc.so.6` and
`libm.so.6` only; `python314.zip` 21.9 MB, 553 modules (10.5 MB of source, 11.3 MB of `.pyc`). Two
builds in different folders, one of them inside `build-release.sh`, gave the same files, byte for
byte.

The cache is `$BATHYS_RELEASE_CACHE`, default `~/.cache/bathysphere-release`: `sources/<sha256>/`
holds each download, checked again before every use, and `python-<version>-<key>/` each build, its
key a hash of `build-python.sh`, `python-sources.tsv` and the C compiler, linker and C library. It
can be deleted at any time. CI's main job builds no Python; its tests run backends on the runner's
Python.

## Third-party notices

`notices.mjs` lists, for each shipped file:

- Rust crates: `cargo tree -e normal,no-proc-macro --target <target> -p <package>` for each line
  of `artifacts.tsv`, so dev, build and proc-macro dependencies are not listed. Licence texts are
  the `LICENSE*`, `LICENCE*`, `COPYING*`, `NOTICE*`, `COPYRIGHT*`, `PATENTS*` and `UNLICENSE*`
  files in the crate (and Cargo's `license-file`).
- Native code: crates with a `links` key or a build dependency on cc, cmake, bindgen,
  pkg-config or nasm-rs must be in the reviewed `NATIVE` table in `notices.mjs` (QuickJS-ng in
  rquickjs-sys, libwebp in libwebp-sys, AWS-LC in aws-lc-sys, ring's BoringSSL code, Wasmtime's C
  helpers; libudev-sys and x11-dl only load device libraries). For crates that compile C, licence
  texts are searched in the whole crate, so the vendored library's own files are included.
  An unreviewed native crate stops the build.
- Toolchain libraries: the Rust standard library (`share/doc/rust/COPYRIGHT-library.html` of the
  toolchain), and from `notices/`: musl's `COPYRIGHT` (v1.2.5,
  `https://git.musl-libc.org/cgit/musl/plain/COPYRIGHT?h=v1.2.5`), wasi-libc's licence files
  (tag `wasi-sdk-33`, `https://github.com/WebAssembly/wasi-libc`), LLVM libunwind's
  `LICENSE.TXT` (tag `llvmorg-22.1.0`). Update these when the Rust toolchain moves to a new musl
  or wasi-sdk.
- Zig's compiler_rt and start-up code and LLVM libunwind, when zig links the glibc binaries (zig's
  `LICENSE` is read from next to the zig binary).
- npm packages: esbuild runs over the same entry points as the package builds, with a metafile,
  and every input file is attributed to its package. Workspace bundles (`@bathysphere/renderer`'s
  `dist/`) are followed into their own sources. Today only Bathysphere's own packages are
  bundled (React and the other devDependencies are not); their NOTICE files, which cover code
  adapted from EnhancedGV (BSD-3-Clause), are reproduced.
- CPython and the libraries built into it: one entry per line of `python-sources.tsv`, with its URL
  and SHA-256 and the licence files `build-python.sh` copied from its source: CPython's `LICENSE`
  and `Doc/license.rst` (which lists the software CPython incorporates, libmpdec, expat and
  mimalloc among it), HACL*'s MIT notice (the first comment of its files), OpenSSL's
  `LICENSE.txt`, libffi's, zlib's and bzip2's `LICENSE`, and xz's `COPYING` and `COPYING.0BSD`.
  SQLite is in the public domain and has none. The note on CPython names the glibc and GCC start-up
  files it is linked with.

A package whose licence needs its text (anything but Unlicense, CC0-1.0, 0BSD, MIT-0, BSL-1.0,
Zlib, WTFPL, SQLite's blessing) and that ships no licence file stops the build, unless
`licence-allowlist.txt` lists it with a comment saying why and where its text comes from: another
crate of the same upstream repository (`text=crate:wasmtime@51.0.0`), a copy of the upstream file
in `notices/` (`text=file:egui-LICENSE-MIT.txt`, taken at the commit in the crate's
`.cargo_vcs_info.json`), or a file inside the package (`text=path:fonts/OFL.txt`). 24 crates are
listed today (the egui, gilrs and Wasmtime families and a few others).

mp4parse (in media.wasm) is MPL-2.0: its notice entry links the exact published source on
crates.io, which MPL-2.0 section 3.2 asks for.

## Reproducibility

The binary tarball is meant to be byte for byte reproducible from the same commit with the same
toolchain (rustc, cargo-zigbuild and zig, the C compiler, linker and C library that build the
Python, node and the npm lockfile, GNU tar, gzip):

- `SOURCE_DATE_EPOCH` is the commit time; tar sorts names, sets owner 0, one mtime and fixed modes;
  `gzip -n` drops the name and time; `PAYLOAD.sha256` and the notices are sorted.
- Build paths are remapped to fixed names, so the checkout and target directories do not matter.
- Different toolchains give different binaries. `rust-toolchain.toml` pins rustc,
  `build-release.sh` cargo-zigbuild and zig, and `python-sources.tsv` the Python's sources.
  `build-info.txt` records what built the artifacts: rustc, cargo, node and npm, cargo-zigbuild and
  zig, the C compilers that end up in the binaries (musl-gcc for ring and AWS-LC, clang and
  wasi-libc for QuickJS and libwebp) with their Debian packages where dpkg knows them, and in its
  `python:` lines the `cc`, `ld` and C library that built the Python. It goes into the pre-release
  description.
- The binaries carry the commit (`BATHYS_COMMIT`, 12 hex digits), so builds of two commits always
  differ.
- The source tarball comes from `git archive`, whose output can change between git versions;
  it is checked against `SHA256SUMS`, not reproduced.

Tested on 2026-11-28 (rustc 1.97.0, cargo-zigbuild 0.24.1, zig 0.17.1, node 22.23.5, GNU tar 1.35,
gzip 1.12): two builds of the same tree, one incremental in one target directory and one from
scratch in another, gave byte-identical binaries and wasm modules and the same SHA-256 for
`bathysphere-0.1.0-x86_64.tar.gz`. A full build from scratch takes about 10 minutes on 4 cores
and about 4 GB in the target dir. That was before the release shipped the Python, whose builds
were compared on their own (see "The pinned Python").

## Sizes (0.1.0)

| File | Size |
|---|---|
| `bathysphere-0.1.0-x86_64.tar.gz` | 30.7 MB (89 MB unpacked) |
| `bathysphere-0.1.0-src.tar.gz` | 4.4 MB |
| `bin/bathys-hostd` | 41.6 MB |
| `bin/bathys-sandbox` | 19.5 MB |
| `bin/bathys-overlay` | 13.5 MB |
| `bin/bathys-helper` | 5.0 MB (shipped since the packaging step, built with zig) |
| `bin/bathys` | 9.9 MB |
| `share/bathysphere/media.wasm`, `runtime.wasm` | 2.8 MB, 1.4 MB |
| `share/bathysphere/shim/shim-l3.js`, `shim.js`, `web/` | 433 KB, 95 KB, 262 KB |
| `LICENSES/THIRD-PARTY-NOTICES.txt` | 1.25 MB (396 crates, 278 distinct texts) |
| `share/bathysphere/python/` (new after 0.1.0) | 40.7 MB, 14.1 MB gzipped (see "The pinned Python") |

The sizes above are 0.1.0's, whose musl binaries kept their symbol tables. They are now linked
without them (`strip = "symbols"` for bathys-cli, bathys-hostd and bathys-sandbox in the
workspace `Cargo.toml`), which saves about 23 % (hostd 41.6 to 32.2 MB, sandbox 19.5 to 14.7 MB,
bathys 9.9 to 7.8 MB); their crash backtraces then show addresses instead of function names.
runtime.wasm and media.wasm keep their name sections (`strip = "debuginfo"` in the release
profile, which release-wasm inherits), so wasmtime's trap backtraces still name their functions.
zig already strips bathys-overlay.

With the Python and the root helper, the binary tarball is 44.9 MB, 118 MB unpacked (a build on
2026-12-05).
