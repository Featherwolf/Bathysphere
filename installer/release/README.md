<!-- SPDX-License-Identifier: GPL-2.0-or-later -->
# Release builder

This folder builds the Goal-1 pre-release of SPEC §9.4: the files a tester downloads, checks and
installs. It runs on a maintainer machine or in CI, never on the device.

| File | What |
|---|---|
| `build-release.sh` | Builds the three release files and runs `check-release.sh` on them. |
| `check-release.sh` | Checks a built release against the contract below. Run it again on what you upload. |
| `notices.mjs` | Writes `LICENSES/THIRD-PARTY-NOTICES.txt` (called by `build-release.sh`). |
| `artifacts.tsv` | The compiled files: cargo package, binary, target and profile of each. |
| `licence-allowlist.txt` | Reviewed licence gaps: crates that ship no licence file, and where their text comes from. |
| `strings-allowlist.txt` | Reviewed code literals that contain `/home/` or `/root/` (counted per file). |
| `notices/` | Upstream licence texts: toolchain libraries (musl, wasi-libc, libunwind) and crates that ship none. |
| `test-check-release.sh` | Breaks copies of a built release in 39 ways and checks that `check-release.sh` catches each. |
| `test-build-release.sh` | Runs `build-release.sh` in a scratch clone with a stand-in `cargo build` (copies a real build's artifacts) and checks what it does. |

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
and bathys-helper against the host glibc even if cargo-zigbuild is installed), `BATHYS_RELEASE_MIN_FREE_GB` (default
6; a full build needs about 4 GB in the target dir).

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
- cargo-zigbuild and zig (preferred, see below): `cargo install --locked cargo-zigbuild` and
  `pip install ziglang` (or zig on `PATH`).
- GNU tar (1.28 or later), gzip, sha256sum, binutils (`readelf`), git.

Network: `npm ci --prefer-offline` and `cargo --locked` need the npm and crates.io registries,
or warm caches. Nothing else is downloaded. Without `WASI_SDK`, rquickjs-sys's build script would
fetch wasi-sdk 24 (119 MB, with curl and no checksum) for runtime.wasm, although nothing in it is
used: `.cargo/config.toml` compiles QuickJS with the system clang and the wasi-libc sysroot in
`/usr`, and the Rust bindings are the ones rquickjs-sys ships. `.cargo/config.toml` sets
`WASI_SDK=/usr` (and `build-release.sh` exports it as well), that same toolchain, so every build
works offline and runtime.wasm is the same.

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
6. `notices.mjs` writes `THIRD-PARTY-NOTICES.txt`.
7. Assembles `bathysphere-<ver>-x86_64/`, writes `PAYLOAD.sha256`, packs it with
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
| `share/bathysphere/l3/steamui-webpack.json`, `steamui-vite.json` | The L3 anchor packs (`bathysphere.l3-anchors/1`, SPEC §7.3) compat-ci verifies, byte for byte `packages/shim-l3/anchors/webpack.json` and `vite.json`. hostd hands the packs that apply to the running Steam build to shim-l3; without them L3 (the Quick Access tab, the game-page section) never starts. Nothing else is in `l3/`. |
| `LICENSES/` | The repository's `LICENSES/*.txt` and `THIRD-PARTY-NOTICES.txt`. |

No symlinks, hard links, devices, absolute paths or `..`; owner and group 0; every mtime is
`SOURCE_DATE_EPOCH`; files 0644 or 0755, directories 0755. `bathysphere-<ver>-src.tar.gz` is
`git archive` of the commit the binaries were built from, top directory `bathysphere-<ver>/`.
`SHA256SUMS` has one `sha256sum` line for each tarball. The installed layout is `$prefix/bin/` and
`$prefix/share/bathysphere/` as in the tarball, the unit at
`$XDG_CONFIG_HOME/systemd/user/bathysphere-hostd.service` and the install manifest at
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
helper's highest `LIBPAM_` version is 1.4 at most; no shipped file contains `/home/`, `/root/`, `@users.noreply` or
any build-machine path `build-release.sh` passes with `--forbid` (the repository, the staged
source, the target dir, `CARGO_HOME`, `RUSTUP_HOME`, `$HOME/` and the git e-mail); no ELF section
is compressed (that check reads raw bytes); `THIRD-PARTY-NOTICES.txt` names every crate
whose source path appears in a binary; and `share/bathysphere/l3/` holds exactly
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
from the notices, a wrong
`VERSION`, a missing or extra file, a missing, swapped, old-format or changed L3 anchor pack, a shim-l3.js that still carries placeholders,
`--publish` on a dirty build, a `-dirty` name without its
`SOURCE-NOTE`, a build path in a compressed section, a source tarball that lacks files, is not a
git archive or is of another commit than the binaries, a source tarball that cannot be compared
with git under `--publish`).

`test-build-release.sh <target dir>/bathys-release/artifacts` tests `build-release.sh` itself in
about five minutes, without compiling the workspace: cargo gets `BATHYS_COMMIT`, a test build is
named `-dirty`, `build-info.txt` names the C compilers and, after `--skip-build`, the rustc that
built the artifacts, rquickjs-sys builds offline with the script's environment, `--skip-build`
refuses a changed recipe or a new commit, a full build ships exactly the two anchor packs and
refuses a source pack of another schema, zig links bathys-helper with a folder that holds only the
build machine's `libpam.so.0`, a failed check leaves nothing behind, and binaries built from
another commit fail the check of a clean build.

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

A package whose licence needs its text (anything but Unlicense, CC0-1.0, 0BSD, MIT-0, BSL-1.0,
Zlib, WTFPL) and that ships no licence file stops the build, unless `licence-allowlist.txt` lists
it with a comment saying why and where its text comes from: another crate of the same upstream
repository (`text=crate:wasmtime@51.0.0`), a copy of the upstream file in `notices/`
(`text=file:egui-LICENSE-MIT.txt`, taken at the commit in the crate's `.cargo_vcs_info.json`), or
a file inside the package (`text=path:fonts/OFL.txt`). 24 crates are listed today (the egui,
gilrs and Wasmtime families and a few others).

mp4parse (in media.wasm) is MPL-2.0: its notice entry links the exact published source on
crates.io, which MPL-2.0 section 3.2 asks for.

## Reproducibility

The binary tarball is meant to be byte for byte reproducible from the same commit with the same
toolchain (rustc, cargo-zigbuild and zig, node and the npm lockfile, GNU tar, gzip):

- `SOURCE_DATE_EPOCH` is the commit time; tar sorts names, sets owner 0, one mtime and fixed modes;
  `gzip -n` drops the name and time; `PAYLOAD.sha256` and the notices are sorted.
- Build paths are remapped to fixed names, so the checkout and target directories do not matter.
- Different toolchains give different binaries. `build-info.txt` records what built the
  artifacts: rustc, cargo, node and npm, cargo-zigbuild and zig, and the C compilers that end up
  in the binaries (musl-gcc for ring and AWS-LC, clang and wasi-libc for QuickJS and libwebp), with
  their Debian packages where dpkg knows them. It goes into the pre-release description.
- The binaries carry the commit (`BATHYS_COMMIT`, 12 hex digits), so builds of two commits always
  differ.
- The source tarball comes from `git archive`, whose output can change between git versions;
  it is checked against `SHA256SUMS`, not reproduced.

Tested on 2026-11-28 (rustc 1.97.0, cargo-zigbuild 0.24.1, zig 0.17.1, node 22.23.5, GNU tar 1.35,
gzip 1.12): two builds of the same tree, one incremental in one target directory and one from
scratch in another, gave byte-identical binaries and wasm modules and the same SHA-256 for
`bathysphere-0.1.0-x86_64.tar.gz`. A full build from scratch takes about 10 minutes on 4 cores
and about 4 GB in the target dir.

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

The sizes above are 0.1.0's, whose musl binaries kept their symbol tables. They are now linked
without them (`strip = "symbols"` for bathys-cli, bathys-hostd and bathys-sandbox in the
workspace `Cargo.toml`), which saves about 23 % (hostd 41.6 to 32.2 MB, sandbox 19.5 to 14.7 MB,
bathys 9.9 to 7.8 MB); their crash backtraces then show addresses instead of function names.
runtime.wasm and media.wasm keep their name sections (`strip = "debuginfo"` in the release
profile, which release-wasm inherits), so wasmtime's trap backtraces still name their functions.
zig already strips bathys-overlay.
