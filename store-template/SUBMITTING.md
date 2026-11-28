<!-- SPDX-License-Identifier: GPL-2.0-or-later -->
# Submitting a plugin

The catalog builds your plugin from its public source, reviews the package, and publishes it
after a maintainer approves (SPEC §9.3). You submit a pull request that adds one file. Read the
catalog terms (STORE-TERMS.md in the Bathysphere repository) first: submitting means you accept
them.

Public submissions open when the catalog has a second maintainer. Until then the pipeline accepts
only maintainers' own pull requests (GOVERNANCE.md).

## The submission file

`submissions/<id>.json`, where `<id>` is your manifest's `id`:

```json
{
  "$schema": "../schemas/submission.schema.json",
  "id": "io.github.alice.battery-notes",
  "source": {
    "repo": "https://github.com/alice/battery-notes",
    "commit": "4f1c2e7a9b0d3c5e6f708192a3b4c5d6e7f80912"
  },
  "build": {}
}
```

- `id`: the manifest's id, reverse-DNS (`^[a-z0-9]+(\.[a-z0-9-]+){2,}$`, at most 128 characters).
- `source.repo`: your public repository as an `https://` URL: a public host, and a path of 2 to 8
  segments with no credentials, port, query or fragment. A trailing `.git` is fine. The manifest's
  `source` must be this URL or a path below it.
- `source.commit`: the full commit id (40 hex characters, or 64 for SHA-256 repositories). A branch
  or tag is not accepted, so the code that is reviewed is the code that is built.
- `build.cmd` (optional): the build command, run with `sh -c` in the repository root. The default
  is `npx --no bathys-plugin pack`, which uses your locked `@bathysphere/plugin-cli` dev
  dependency. Printable ASCII, at most 1,024 bytes.
- nothing else: unknown fields, duplicate keys and other file names are refused.

The full format is `schemas/submission.schema.json`. `node ci/validate-submission.mjs <file>`
checks a file the way CI does.

An update is a pull request that changes `source.commit` (and `build.cmd` if it changed) in your
existing file. Raise the manifest's `version` above every published version, because published
versions are immutable. Updates are reviewed as a diff against your last approved version, so a
small, well-described change is reviewed faster. Mention it in CHANGELOG.md.

## Build contract

What the catalog does with your repository (`ci/fetch-source.sh`, `ci/sandbox-build.sh`):

1. It fetches exactly `source.commit` (shallow, no tags, no submodules, no git LFS content:
   LFS pointer files stay pointer files) and removes `.git`.
2. It refuses the tree if it has git submodules, a `.npmrc`, `.yarnrc`, `.yarnrc.yml` or
   `.pnpmfile.cjs`, a committed `node_modules/` or `.bpk`, or more than 512 MiB of files.
3. If there is a `package.json`, it needs a `package-lock.json` (lockfile version 2 or 3). Every
   dependency in the lockfile must come from registry.npmjs.org with an sha512 integrity, or be an
   npm workspace folder inside your repository. Git, file, http and other-registry dependencies
   are refused.
4. It runs `npm ci --ignore-scripts` in a container (`node:22` on Debian bookworm, pinned by
   digest) with network but no lifecycle scripts. Nothing from your dependencies runs here.
5. It runs your build command in a new container with **no network** (only a loopback
   interface). It runs as an unprivileged user with a read-only root file system; `/src` (your
   repository) and `/tmp` (4 GiB) are writable. Limits are 2 CPUs, 6 GiB of memory and 30
   minutes. The environment holds only `HOME=/tmp/home`, `CI=true`, `LANG=C.UTF-8`, `TZ=UTC`,
   `SOURCE_DATE_EPOCH` (your commit's time), `BATHYS_SUBMISSION_ID` and npm settings. There are no
   tokens and no secrets.
6. The build must leave **exactly one** `.bpk` file in the tree, outside `node_modules/`.
   `bathys-plugin pack` writes `<id>-<version>.bpk` in the repository root.
7. The release builds again in the same way and must get the **same bytes**. `bathys-plugin pack`
   is deterministic. A custom build must be too: no timestamps or random values in the output,
   sorted archive entries, and nothing that depends on the time or the machine.

Packages carry no build-time secrets. A value your plugin needs at run time comes from the user
(the `secrets` permission) or is public in your source. Developer-mode local packages (SPEC §4) are
not built by the catalog and may differ from what it publishes.

## What is checked

- the store's rules for the package (SPEC §3.1): regular files and directories only, the name
  rules, at most 2,000 entries, 50 MiB uncompressed, assets at most 20 MiB, and an archive that
  every tar and gzip reader reads the same way (pack with `bathys-plugin pack` and this is never
  a problem);
- the manifest (SPEC §3.2), with README.md and LICENSE in the package;
- tools/review: permissions you declare against what your code uses, network hosts, data flows,
  dynamic code, obfuscation, UI deception, hidden text, build-machine supply chain, and for
  updates the diff;
- an LLM review of the package, when a maintainer runs it. The model's findings are advice to the
  maintainer, who decides.

The check on your pull request says whether the submission validated, built and passed the
store check. It does not show review findings. A maintainer writes to you on the pull request
about anything the review raised. You can run the same deterministic review yourself:
`bathys-review check <your.bpk>` (tools/review in the Bathysphere repository). To reproduce the
build, run `ci/fetch-source.sh` and `ci/sandbox-build.sh` from this repository with Docker.

## After publication

Your package is signed and listed in the catalog. Devices that have not installed it are offered
it, at once or by staged rollout. The maintainers can revoke a version at any time. Revocation
disables it (or uninstalls it) on every device at its next catalog refresh. Report security
problems in your plugin to the maintainers privately (this repository's Security tab, "Report a
vulnerability"), and answer reports about it.
