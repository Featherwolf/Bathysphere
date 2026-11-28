<!-- SPDX-License-Identifier: GPL-2.0-or-later -->
# bathys-store

The store side of SPEC §3.1, §4 and §9: the `.bpk` format, the installed-plugin store, the TUF
catalog client, and `bathys-catalog`, the catalog admin tool maintainers run in CI.

| module | what |
|---|---|
| `package` | strict `.bpk` reader (`Archive::read`, `Package::open`), deterministic writer (`write::pack`, `write::pack_dir`), read-only extraction. Builds without default features, also for `wasm32-wasip1`. |
| `installed` | `data/plugins/<id>/<version>/`, `current` and `previous` links, per-version records, crash recovery |
| `client` | TUF client on `tough` 0.24: refresh, catalog, resolve, verified downloads, revocations |
| `backend` | `StoreBackend` (async, object-safe) and `Store` = client + installed store |
| `revocation` | strict `revocations.json` (including `providers`) and provider refusals |
| `admin` | repository tooling behind `bathys-catalog` (keys, key ceremony, publish, verify, serve) |

## Package format (§3.1)

`Package::open` accepts exactly one gzip member (reserved flags, a second member or any trailing
byte are refused; CRC-32 and ISIZE are checked; decompression stops at 50 MiB; a DEFLATE
back-reference to before the start of the stream is refused as zlib refuses it: the member is
decoded in one call into one buffer, which keeps miniz_oxide out of its streaming mode, where it
would read such a reference as zeros from its window) holding a tar that
every common reader (GNU tar, libarchive, Python's `tarfile`, tar-rs, tools/review) reads the same
way, then applies the §3.1 rules: regular files and directories only, names `[A-Za-z0-9._/-]`
with one optional leading `./`, no absolute paths, no empty, `.` or `..` segments, paths at most
256 bytes, at most 2,000 entries (the root entry counts, as in tools/review), 50 MiB
uncompressed, `assets/` at most 20 MiB, no duplicate paths (also not ASCII-case-insensitively),
no path that is both a file and a directory. `manifest.json` must be at most 1 MiB (checked before
it is parsed: a `serde_json::Value` takes up to 16 times its text), repeat no key within an
object (parsers keep the last value, a reader of the text may see the first) and validate with
bathys-proto,
every package path it names must exist, and `main` must be UTF-8 without NUL bytes.

Tar rules: POSIX ustar or GNU headers (not mixed, no v7), unsigned checksums, octal numbers only
(no base-256), nothing after a field's terminating NUL, no link name on files. POSIX `x` headers:
once per entry, strict records, no repeated key (checked with a set: thousands of distinct
`SCHILY.xattr.*` keys per header stay linear), a `size` equal to the header size, a `path` that
is the header name or is longer than 100 bytes with the header holding its first 100 and no
prefix (what GNU tar and Python write), only keys that do not
change name, type, size or content (times, owners, `SCHILY.xattr.*`, `LIBARCHIVE.xattr.*`, …).
No `g` headers. GNU `L` long names only in GNU archives, exactly name + NUL, with the header name
equal to its first 100 bytes; no `K`. The archive ends with an end-of-archive block and only zero
blocks after it.

`tests/archive.rs` runs a differential test against tools/review's own reader (compiled from
`tools/review/src` into the cargo target dir): its 27-sample corpus packed by our writer, GNU tar
(gnu, pax, ustar) and Python's tarfile (pax, gnu, ustar) — 189 archives — must be accepted by both
with identical files, and 76 hand-built tricky archives must never be accepted by the store when
the review flags them. The store is deliberately stricter than the review on 28 of them (each
marked `Stricter` in the test, e.g. a `git archive` global header, a pax path unrelated to the
header name, two pax headers for one entry, GNU prefix-area timestamps, base-256 sizes, missing
end-of-archive, zeros after the gzip member, case-insensitive duplicates). The test needs `node`
and `node_modules/.bin/tsc`; without them it prints `SKIPPED` (set `BATHYS_REQUIRE_NODE=1` to make
that a failure).

## Installed store

```text
data/plugins/<id>/<version>/               read-only (0555/0444)
data/plugins/<id>/current  -> <version>
data/plugins/<id>/previous -> <version>    rollback target
data/plugins/<id>/.version-<version>.json  {source: catalog|file, sha256}
```

Every operation holds a `flock` on `data/plugins/.lock`. Extraction goes to a `.tmp-*` directory
in the same plugin directory, files are created with `O_EXCL`, synced and made read-only, the
record is written, then one `rename` commits the version. Links are swapped with
rename-over-temporary-symlink, rollback with `RENAME_EXCHANGE`, replacing a version's files with
`RENAME_EXCHANGE` (or a recoverable move-aside). Uninstall renames to `.trash-*` first.
`InstalledStore::open` runs recovery (leftovers removed, a moved-aside version restored,
`previous` repaired); it never deletes a version directory. Links are read, never traversed.

`install` is the one-call path (extract, make current, keep only current and previous).
`add_version`, `set_current`, `remove_version` and `remove_plugin` are the steps hostd's
registry drives itself.

## Catalog client

Trust starts from the pinned root at `$prefix/share/bathysphere/root.json` (§2), or tough's
stored `state/tuf/root.json` when that is newer and self-signed. `refresh()` runs the TUF
workflow with expiry enforced and the datastore in `state/tuf/`, checks the versions against
`state/tuf/bathys-trusted.json` (this crate's own atomic version floor, which also covers a
missing or damaged tough datastore), downloads `index/catalog.json` and `index/revocations.json`,
parses every package target's custom metadata strictly (exact fields, `TargetCustom::validate`,
target name = `packages/<id>/<id>-<version>.bpk`) and cross-checks catalog entries against it
(mismatching versions are dropped with a warning). The verified index files are cached in
`state/tuf/bathys-cache/`, so revocations apply at start and the catalog can be shown offline.

`resolve` offers a version only when it is published, compatible with host API 1.1.0, not
revoked and inside its staged rollout (`in_rollout` with the 32-byte `rollout.installSeed`).
`download_and_verify` re-checks that, downloads through tough (length and SHA-256 checked while
streaming), opens the package strictly and requires `TargetCustom::verify_manifest`.
`download_target` does the same without rollout and revocation, for callers that apply those
policies themselves. `revocations()` gives the list and `ProviderRefusals` (hostd's shipped
known-bad provider table ∪ the catalog's `providers`; the catalog can only add refusals;
`check_fn()` has the shape of bathys-system's `Hw1Client::with_revocation`).

Errors (`StoreError`) say what happened: `Offline` (unreachable, retry later), `Expired` (frozen
catalog or wrong clock), `Rollback`, `Signature`, `Integrity` (hashes, lengths, mix-and-match),
`Metadata`, `Clock` (the clock went back; `CatalogClient::reset_clock_floor` after the user fixed
it), `NotOffered`, `Revoked`, `Incompatible`, `Package`, `Mismatch`, `Busy`. `error_code()` maps
to the §5.2 codes.

The transport allows exactly the `catalogUrl` forms of §4 (`https://`, `file:///` without `..`,
`http://` on loopback), keeps every request under the base URL, follows at most 5 redirects and
only to `https`, and never proxies loopback requests. Slow retrieval is bounded (`Timeouts`):
response headers within `grace` (30 s), then a body must average at least `min_rate`
(4 KiB/s) after that grace period, and a whole `refresh()` ends after `refresh` (10 min), so a
mirror that sends a byte every 29 s cannot hold a refresh (and new revocations) off forever; the
per-read timeout alone never trips on that. Endless data is cut by TUF lengths and tough's
metadata size limits.

`download_and_verify` and `download_target` also require the catalog's `media` for the version
(shown before the download, §4) to be the verified manifest's. `install_bytes` with
`InstallSource::Catalog` and `install_verified` require the bytes to be the package target the
verified view signed (SHA-256), not just bytes whose manifest matches the custom metadata: the
"from the catalog" origin decides whether plugin data carries over (§4).

### hostd's contract

`crates/bathys-hostd/src/registry/store.rs` defines hostd's `StoreBackend`. It maps onto this crate
as: `refresh(url)` → `CatalogClient::set_catalog_url` + `refresh`, then `view()` (`catalog`,
`revocations.plugin_revocations()`, `revocations.providers`, `target_customs()`,
`refreshed_at_ms()`); `cached()` → `view()`; `download` → `download_target`; `open_file` →
`Package::open` on the file's bytes; `install` → `InstalledStore::add_version`; `set_current`,
`remove_version`, `remove_plugin`, `installed` (`list`, with `records`) directly. Error classes:
`Offline` → `Network`; `Expired`, `Rollback`, `Signature`, `Integrity`, `Mismatch`, `Clock` →
`Verification`; `Package` → `InvalidPackage`; `Incompatible`; `NotFound`; `Busy`; `Io`; `Config`
→ `NoCatalog`.

## bathys-catalog

`bathys-catalog --help` lists every command. A repository directory holds `bathys-catalog.json`
(expiry policy, the `plugins` delegation's public keys), `staged/` (a root waiting for
signatures), and the served `metadata/` and `targets/` in the §9.1 layout (consistent snapshots
off). Roles: root 3-of-5, `targets` (index files, icons) and the terminating `plugins` delegation
for `packages/*` signed by the release job, `snapshot` and `timestamp` online, timestamp expiring
after 1 day (run `refresh-timestamp` from a scheduled job), snapshot after 7 days
(`refresh-timestamp` also renews it when it expires within 3 days). Metadata is written with
sorted keys. Every command that publishes re-signs only the roles whose content changed, in the
order plugins, targets, snapshot, timestamp, each file replaced atomically.

`add-package <repo> <bpk> --review check.json …` opens the package strictly, requires README.md
and LICENSE, requires the tools/review `check.json` to be about this exact content
(`contentSha256`), id and version, refuses a report with high or critical findings unless
`--allow-findings`, computes the target custom metadata from the manifest, and updates
`catalog.json` and the icon. Published versions are immutable.

### Key ceremony (offline root keys)

1. Each of the five root key holders creates an Ed25519 key on an offline machine and hands over
   only the public key (`openssl genpkey -algorithm ed25519 -out root-N.pem` and
   `openssl pkey -in root-N.pem -pubout -out root-N.pub.pem`, or any PKCS#8 Ed25519 key).
2. A maintainer runs `bathys-catalog init <repo> --ceremony --root-key root-1.pub.pem … (5 times)
   --targets-key … --plugins-key … --snapshot-key … --timestamp-key … --request root-1.req.json`.
   The unsigned root goes to `staged/root.json`; nothing is published.
3. The request is carried to each offline machine. Its holder reads `readable` and checks that
   `sha256` matches the value read out at the ceremony, then runs
   `bathys-catalog sign --request root-1.req.json --key root-N.pem --out sig-N.json`.
4. `bathys-catalog sign <repo> --root-signature sig-1.json --root-signature sig-4.json …` attaches
   them; once 3 of the 5 have signed, `metadata/1.root.json` and `root.json` are written.
5. `bathys-catalog sign <repo> --keys <online keys>` creates the first targets, plugins, snapshot
   and timestamp; `bathys-catalog verify <repo> --root <pinned root.json>` checks the result. The
   same `root.json` is what hostd ships as its pinned root.

Renewing the root (it expires after 365 days) or rotating keys: `bathys-catalog sign <repo>
--stage-root --request root-N.req.json` stages version N+1 with the same keys, or with the
`--root-key`/`--targets-key`/`--snapshot-key`/`--timestamp-key` keys given; it is signed and
attached exactly as above and is published once 3 of its own root keys and 3 of the current
root's keys have signed (TUF 5.3.4). Clients holding an older pinned root walk the chain of
`N.root.json` files. After a timestamp or snapshot key rotation their versions may restart:
clients drop those version floors, as TUF 5.3.11 says.

`init <repo> --generate-keys <dir>` makes all nine keys in software (0600 PEM files, never
replacing existing ones): for tests and local catalogs only.

## Tests

`cargo test -p bathys-store`: unit tests per module; `tests/archive.rs` (tar corpus and the
differential test, with DEFLATE streams written bit by bit in `tests/support/craft.rs`: a
back-reference before the start of the stream, which zlib refuses and a zero-filled window
accepts; plus a pax-key CPU bomb, an oversized manifest, Unicode look-alike names and traversal
through pax and GNU long names); `tests/e2e.rs` (a repository served over local HTTP: publish, install,
update with staged rollout, revocation and the disable signal, restart offline, expired
timestamp, freeze, rollback with an older timestamp and snapshot, an older snapshot alone, a
damaged datastore, mix-and-match of targets and plugins metadata, wrong hash, longer and shorter
targets, an oversized index, a foreign signature, custom metadata that understates the manifest,
signed-but-invalid index files, provider refusals, mirror switch, root renewal, timestamp key
rotation with a version restart; and through a hostile mirror, `tests/support/hostile.rs`: a
trickled, stalled and endless timestamp and package, the refresh deadline, an attacker with only
the timestamp and snapshot keys trying a targets rollback, a dropped delegation, an older
revocation list and a targets.json signed with the wrong key, and catalog-origin installs of
bytes the catalog did not sign); `tests/cli.rs` (the binary: software repository with a real
tools/review report when the tool is built, serve, client install, rollout, revoke, expired
timestamp in verify, the key ceremony and a root renewal).
