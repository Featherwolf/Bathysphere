<!-- SPDX-License-Identifier: GPL-2.0-or-later -->
# Bathysphere plugin catalog

This repository is a Bathysphere plugin catalog: a TUF repository of reviewed plugin packages
(SPEC §9), the pipeline that builds and reviews submissions, and the jobs that sign and publish
them. It was created from `store-template/` in the Bathysphere repository. This file is for
maintainers. Plugin authors read [SUBMITTING.md](SUBMITTING.md). The root keys are covered in
[KEY-CEREMONY.md](KEY-CEREMONY.md) and the rules for maintainers in [GOVERNANCE.md](GOVERNANCE.md).

## Layout

The default branch (`main`) holds the pipeline and the submissions:

```
submissions/<id>.json          one file per plugin: {id, source:{repo, commit}, build:{cmd?}}
schemas/submission.schema.json the submission format (ci/validate-submission.mjs checks the same rules)
maintainers.json               who maintains the catalog (GOVERNANCE.md)
ci/                            every step the workflows run; dry-run.sh runs the same scripts
ci/pins.env                    Bathysphere commit, build image digest, Node and Rust versions
.github/workflows/             submission, release, timestamp, revoke (and deploy, which they call)
dry-run.sh, dry-run/, tests/   the local dry run and the tests it runs
```

The `published` branch is the catalog: the `bathys-catalog` repository directory. Only the
workflows write to it, except for key ceremonies (see KEY-CEREMONY.md):

```
bathys-catalog.json            expiry policy, keys of the `plugins` delegation
metadata/                      1.root.json … N.root.json, root.json, timestamp.json, snapshot.json, targets.json, plugins.json
targets/index/catalog.json     every plugin (SPEC §9.1)
targets/index/revocations.json revoked plugin versions and Hw1 provider versions
targets/packages/<id>/<id>-<version>.bpk
targets/icons/<id>.png
staged/                        a root waiting for offline signatures (not served)
```

Each commit on `published` is one signing, so its history is the audit log. The hosting target
serves only `metadata/` and `targets/`. Clients set `catalogUrl` to that base URL and trust the root
that hostd ships (`$prefix/share/bathysphere/root.json`, SPEC §2), which is this catalog's
`metadata/1.root.json`.

## How a plugin gets in

1. An author opens a pull request that adds or changes `submissions/<id>.json`.
2. **submission.yml** runs on the pull request. It checks that the request changes exactly that
   file, validates it, fetches the source at the pinned commit, builds the package in a sandbox
   with no network, runs tools/review's deterministic stage, and runs the store check, which opens
   the package with the store's strict reader and publishes it into a throw-away catalog. It
   uploads the deterministic report as an artifact. The author sees only the check status.
3. A maintainer looks at the pull request. If it is worth a full review, they start the
   **trusted review**: Actions > submission > Run workflow, branch `main`, the pull request
   number, with or without the LLM stage. That run uses main's workflow and scripts, builds the
   same way, and runs the LLM review in the `llm-review` environment. Its artifact
   `trusted-review-<id>-<sha16>` holds `report.md`.
4. The maintainer reads `report.md` and asks the author questions on the pull request. When
   satisfied, they approve and merge it.
5. **release.yml** starts on the merge. It finds the trusted review of exactly the merged file
   bytes, and rebuilds the package from source in a job without secrets. Its `publish` job then
   waits in the `release` environment until a maintainer approves the deployment (with two
   maintainers, one who did not merge). After approval it checks that the rebuild matches the
   reviewed package byte for byte, records the approver as `review.approvedBy`, signs with the
   release keys, and pushes to `published`.
6. **deploy.yml** serves the new `published` state from GitHub Pages or R2, then mirrors the
   live catalog like a client would and verifies it against the pinned root.

Updates follow the same path. A new submission commit is reviewed as a diff against the last
approved version (tools/review `--prev`), and the version must be higher than every published one.

## Trust model

| Run | Workflow file from | Secrets | Runs submission code | Its output is used for |
|---|---|---|---|---|
| submission, `pull_request` | the pull request (it can change it) | none, read-only token | yes, in the sandbox | the author's check status only |
| submission, `workflow_dispatch` (build, review jobs) | main | none | build job only, in the sandbox | the trusted review |
| submission, `llm-review` job | main | `ANTHROPIC_API_KEY` | no (reads the package as data) | the trusted review |
| release `plan`, `rebuild` | main | none | rebuild only, in the sandbox | the comparison |
| release `publish`, revoke | main | targets, plugins, snapshot and timestamp keys | no | the catalog |
| timestamp | main | snapshot and timestamp keys | no | the catalog |
| deploy | main | Pages token or R2 token | no | hosting |

Some rules hold everywhere:

- **No job that holds a secret ever runs submission code.** Submission code runs only in the
  sandbox (below), in jobs without secrets, on GitHub-hosted runners that are discarded afterwards.
  The release job trusts the reviewed artifact only when it came from a successful
  `workflow_dispatch` run of `submission.yml` on main in this repository (`ci/gh-find-review.sh`).
- **What is published is what was reviewed.** The release rebuilds from the same commit with the
  same command and image. `ci/compare-builds.sh` requires the same sha256. `bathys-catalog
  add-package` requires the review's `contentSha256`, id and version to match the package. A
  report with high or critical findings needs the approver's explicit `allow_findings`.
- **The review and the install see the same files.** The store check runs bathys-store's strict
  reader, which refuses every archive construct that tar and gzip readers interpret differently:
  pax size against header size, GNU prefix junk, global pax headers, data after the end of the
  archive, several gzip members, duplicate entries, non-regular entries and the path rules. A
  package the store would refuse at install is refused at submission.
- **The keys can only do their own job.** The online keys (snapshot, timestamp) cannot change
  which packages or revocations exist. The release keys are usable only after a maintainer approves
  the run. The root keys are offline on hardware tokens, 3 of 5 (KEY-CEREMONY.md).
- **A push to `published` cannot steer the signing.** Before every signing,
  `ci/check-published.mjs` proves that the branch is what the keys signed. It checks the root chain
  from the first root pinned on main (`CATALOG_ROOT_SHA256` in `ci/pins.env`), the signatures on
  targets.json and plugins.json, and that the unsigned `bathys-catalog.json` names exactly the
  signed `plugins` delegation keys. Otherwise someone who can push to the branch could plant a
  delegation key of their own, and the next release would sign it.
- **The hosting target is not trusted.** Clients verify everything with TUF. A compromised host
  can serve old or no files, which clients detect as a rollback or a freeze. It cannot serve
  different ones.

Residual risks, named here so nobody assumes they are covered:

- A container escape on the runner could forge artifacts of its own run. The trusted review is
  uploaded with `overwrite: false` after the build job has finished, and a run that fails is never
  accepted. Even so, an escape in a trusted run's build job could pair a fake report with the real
  package. Keep the build image and runner current.
- The LLM stage can be fooled. tools/review fails closed (refusals, errors and truncation route
  to human review), but a maintainer decides, not the model.
- A plugin's dependencies come from the registry exactly as its lockfile pins them. The build
  cannot reach the network, but the code in those dependencies is in the package and is reviewed
  only as part of it.

## The sandbox (how the network is off)

`ci/sandbox-build.sh` runs each step in a new container from `BUILD_IMAGE`, a node image pinned
by digest:

1. **dependencies:** `npm ci --ignore-scripts` with network. The registry is fixed to
   registry.npmjs.org, user and global npm config are off, and no lifecycle script runs.
   `ci/check-lockfile.mjs` has already refused git, file, http and other-registry dependencies,
   and `ci/fetch-source.sh` refused a project `.npmrc`. So this step only downloads tarballs the
   lockfile pins by sha512.
2. **build:** the submission's `build.cmd` (default `npx --no bathys-plugin pack`) with
   `docker run --network none`. The container gets a network namespace of its own that holds only
   the loopback interface: no other interface, no route and no DNS. It cannot reach the internet,
   the runner, the Docker host or the cloud metadata address. Before the build, a probe in the same
   kind of container must find only `lo` in `/proc/net/dev` and fail to connect to 1.1.1.1:443.
   Otherwise the job stops.

Both steps run as the runner's unprivileged uid with every capability dropped, `no-new-privileges`
and a read-only root file system. Only `/src` and a 4 GiB tmpfs `/tmp` are writable. Limits are 2
CPUs, 6 GiB of memory (no swap), 2,048 pids, 15 minutes for dependencies and 30 for the build. The
containers get no environment from the job: no token, no secret and no runner variables. Build
output goes to `build.log` in the artifact, never raw to the job log, because a line could be a
workflow command. On failure the log tail is printed with every line prefixed. Locally,
`BATHYS_SANDBOX=bwrap` gives the same two steps with bubblewrap (`--unshare-net` for the build).

## Keys and environments

Create these environments under Settings > Environments. The workflows refuse to work without
them.

| Environment | Used by | Protection | Secrets / variables |
|---|---|---|---|
| `llm-review` | submission `llm-review` job | deployment branches: `main` only; required reviewers optional (a spend gate) | secret `ANTHROPIC_API_KEY` |
| `release` | release `publish`, revoke | deployment branches: `main` only; **required reviewers: the maintainers**; with two or more maintainers, **prevent self-review** | secrets `TUF_TARGETS_KEY`, `TUF_PLUGINS_KEY`, `TUF_SNAPSHOT_KEY`, `TUF_TIMESTAMP_KEY` |
| `online` | timestamp | deployment branches: `main` only; no reviewers (runs unattended) | secrets `TUF_SNAPSHOT_KEY`, `TUF_TIMESTAMP_KEY` |
| `github-pages` | deploy (Pages) | created by GitHub; deployment branches: `main` | none |
| `r2` | deploy (R2) | deployment branches: `main` only | secrets `R2_ACCESS_KEY_ID`, `R2_SECRET_ACCESS_KEY` |

"Deployment branches: `main` only" means the policy "Selected branches and tags" with one
**branch** rule `main` and no tag rule: a tag named `main` must not match it (see the tag ruleset
under Repository settings).

Each key secret is a PKCS#8 PEM Ed25519 private key (`openssl genpkey -algorithm ed25519`),
created during the key ceremony. The private key files are deleted afterwards and only their
public keys are kept. Put no key in repository-level secrets: those reach every workflow on every
branch. The `release` environment holds copies of the online keys because a release re-signs
snapshot and timestamp too. `ci/gh-approver.sh` refuses a run whose approval GitHub did not record
(an environment without required reviewers), and an approver who is not in `maintainers.json`.

Repository variables (Settings > Secrets and variables > Actions > Variables):

| Variable | Default | Meaning |
|---|---|---|
| `CATALOG_HOSTING` | `pages` | `pages` or `r2` |
| `CATALOG_URL` | (none) | the public base URL (the `catalogUrl` users set); enables deploy's live check |
| `R2_ACCOUNT_ID`, `R2_BUCKET` | | R2 hosting |
| `LLM_MAX_CHARS` | `400000` | LLM input cap: bundle size in characters (a larger bundle is truncated and routed to human review) |
| `LLM_MAX_TOKENS` | `32000` | LLM output cap per pass (two passes) |
| `LLM_EFFORT` | `high` | low, medium, high, xhigh or max |
| `LLM_MODEL` | none (required) | the model id the LLM review uses |

## Repository settings

- Settings > Actions > General: "Require approval for all external contributors" for fork pull
  requests. Workflow permissions: read repository contents. Do not allow Actions to create or
  approve pull requests.
- Ruleset for `main`: require a pull request with one approval and code-owner review
  (`.github/CODEOWNERS` covers `.github/`, `ci/`, `schemas/`, `tests/`, `maintainers.json` and the
  pins). Block force pushes and deletion. Do not make the submission checks required: they run
  only on pull requests that touch `submissions/`.
- Ruleset for tags (target: all tags): restrict creation to admins, and in any case block tags
  named like a branch (`main`, `published`). A workflow run on a tag reports the tag's name as its
  branch: a `workflow_dispatch` of a modified submission.yml on a tag `main` would otherwise look
  like a trusted review run. `ci/gh-find-review.sh` also accepts only runs whose commit is in
  `main`'s history, so this is a second line, not the only one.
- Ruleset for `published`: block force pushes and deletion. The workflows only fast-forward it
  (`ci/with-published.sh`), and maintainers push the results of key ceremonies. Its content is
  protected by the signatures and by `ci/check-published.mjs`, not by who may push: a bad push
  makes the next signing job refuse to run, and clients detect a rollback or freeze.
- Settings > Pages (Pages hosting): Source "GitHub Actions".
- Security: enable private vulnerability reporting, the channel STORE-TERMS.md names for reports
  about plugins.

## Hosting

Both targets serve `metadata/` and `targets/` of the `published` branch (`ci/stage-site.sh`).
Consistent snapshots are off in bathys-catalog, so metadata files are replaced in place.

**GitHub Pages** (`CATALOG_HOSTING=pages`, the default). The URL is
`https://<owner>.github.io/<repo>/`, or a custom domain with HTTPS enforced. A deploy switches the
whole site at once, so clients never see a mix of old and new files. GitHub serves with
`Cache-Control: max-age=600`, so clients can see an older timestamp for up to 10 minutes. That is
harmless, because a timestamp is valid for a day. Limits: a site of at most 1 GB, and a soft
bandwidth limit of 100 GB a month. A popular catalog outgrows it.

**Cloudflare R2** (`CATALOG_HOSTING=r2`). Create a bucket and connect a custom domain (public
access through the domain, not the r2.dev URL). Create an R2 API token with "Object Read & Write"
on that bucket only, and put it in the `r2` environment. Set `R2_ACCOUNT_ID` and `R2_BUCKET`.
`ci/deploy-r2.sh` uploads with the S3 API (the AWS CLI on the runner), in an order that keeps
clients consistent: packages and icons, then the index files, then N.root.json, `plugins.json`,
`targets.json`, `snapshot.json` and `timestamp.json` last. Packages are cached for a year (a
version is never re-published). Metadata and index files are `no-cache`. Nothing is ever deleted.
A client that refreshes during the upload can still see a new index file under old metadata.
That shows as a transient integrity error, and the next refresh succeeds.

Moving between targets: deploy to the new one, check it with the live check, then tell users the
new `catalogUrl`. hostd accepts a URL change because trust comes from the root, not from the host.

## LLM review and its spend limits

The LLM stage runs only in trusted runs that a maintainer starts, never on pull requests:

- per run: input at most `LLM_MAX_CHARS` characters (the bundle), output at most `LLM_MAX_TOKENS`
  per pass, two passes (review and refuter, the refuter reading the bundle from the prompt cache),
  and a 30-minute job timeout;
- one LLM job at a time in the repository (job concurrency group `llm-review`);
- one LLM review per submission file: a second needs the `force_llm` input;
- the `llm-review` environment can require a reviewer, so every LLM run is approved;
- on the Anthropic side, give the key its own workspace with a monthly spend limit and no other
  use. That limit is the backstop when everything above fails.

The key reaches only the step that calls the API. tools/review never prints it and scrubs it from
errors. The model's verdict and findings stay in the artifact (`llm.json`, `report.md`). The job
log says only whether the stage ran.

## What is public

On a public repository, logs, job summaries and artifacts can be read by anyone with a GitHub
account. The pipeline posts nothing beyond the standard check status: no comments, no labels, and
no summary with findings. Release summaries hold only ids, versions, hashes and links. The check
status of a pull request says whether the submission validated, built and passed the store check,
not what the review found, so it is no oracle for tuning a submission against the review.
Artifacts hold the reports; artifacts of a public repository are readable by signed-in users, so
treat reports as public too, and write questions to authors with that in mind. Trusted reviews are
kept 90 days (the most GitHub allows). Download the ones you want to keep longer.
`review.reportTarget` in each package's signed metadata names the run and artifact.

## What the pipeline refuses

Each refusal is a check in `dry-run.sh`:

- a pull request that changes anything besides one `submissions/<id>.json`, deletes one, or
  renames one;
- a submission that does not validate: unknown fields, a branch or short commit instead of a full
  commit id, a non-https or local repository URL, a file name that differs from the id, duplicate
  keys;
- a non-maintainer's submission while the catalog has one maintainer (GOVERNANCE.md);
- a source tree with git submodules, a `.npmrc`/`.yarnrc`, committed `node_modules/` or `.bpk`,
  package.json without package-lock.json, or lockfile entries outside registry.npmjs.org;
- a commit the repository does not have;
- a build that needs the network, leaves no `.bpk`, or leaves more than one;
- a package the store refuses (archive rules, manifest, README and LICENSE), a manifest id that is
  not the submission's, a manifest `source` that is not the submitted repository, or a version not
  above every published one;
- a release whose rebuild differs from the reviewed package, whose review is of another
  submission file, whose report has high or critical findings or whose LLM stage recommends
  `reject` or `needs-changes` without `allow_findings`, or whose approver is not a maintainer;
- a "trusted review" from a run that is not a successful maintainer dispatch of submission.yml
  in this repository at a commit of `main` (pull request runs, failed runs, forks, runs on a tag
  named `main`; `tests/gh-scripts.sh` with a fake `gh`), and an approval from a non-maintainer,
  from the maintainer who started the run (two or more maintainers), or none;
- catalog changes signed with the online keys only, and keys an environment does not hold;
- any signing on top of a `published` branch that is not what the keys signed: a foreign plugins
  key in `bathys-catalog.json`, a plugins.json signed by another key, or a replaced first root.

## Operations

- **Pins.** `ci/pins.env` names the Bathysphere commit whose tools/review and bathys-catalog run,
  the build image digest, the Node and Rust versions, and `CATALOG_ROOT_SHA256`, the sha256 of the
  first root (set at the key ceremony). It ships with `BATHYSPHERE_COMMIT` all
  zeros, and every job refuses to run until a maintainer pins a reviewed commit that contains
  tools/review and crates/bathys-store. Change pins in a reviewed pull request. A different
  `BUILD_IMAGE` gives different `.bpk` bytes (other tar and gzip builds), so dispatch new trusted
  reviews for submissions waiting on a release. If Docker Hub rate-limits pulls, copy the image to
  ghcr.io with `docker buildx imagetools create --tag ghcr.io/<owner>/node:<tag>
  <BUILD_IMAGE>` (the digest stays the same) and pin `ghcr.io/<owner>/node:<tag>@sha256:<digest>`.
- **Action pins.** Every action is pinned to a full commit with its tag as a comment. To update one,
  look up the new tag with `git ls-remote https://github.com/<owner>/<action> refs/tags/<tag>
  'refs/tags/<tag>^{}'`, using the peeled `^{}` commit when there is one. Then run
  `python3 tests/lint-workflows.py --remote`, which checks every pin against `git ls-remote`.
- **Timestamps.** timestamp.yml runs every 6 hours and a timestamp lasts 24. A red timestamp run
  needs attention within the day. GitHub disables scheduled workflows in public repositories after
  60 days without activity. If that happens, re-enable it under Actions > timestamp, and set an
  external monitor on `<catalog>/metadata/timestamp.json` (`signed.expires`).
- **Expiries.** The `expiry-alarm` job fails when targets or plugins expire within 21 days (run
  release.yml with mode `resign`) or the root within 60 days (a renewal ceremony,
  KEY-CEREMONY.md).
- **Rollout.** release.yml mode `rollout` with `rollout_id`, `rollout_version` and `rollout`
  (percent). A new version can start below 100 with the `rollout` input of a manual publish.
- **Revoking.** revoke.yml (plugin id or Hw1 provider name, semver range, reason users see, disable
  or uninstall). Revocations reach devices at their next refresh and at start. It needs the targets
  key, so it waits for a `release` approval. The maintainer who started it may approve it unless
  the environment prevents self-review. If that is too slow in an emergency, give revoke.yml an
  environment of its own (`revoke`, with a copy of the targets key and without self-review
  prevention) and change its `environment:`.
- **Rotating the plugins key.** Put the new key in `release` as `TUF_PLUGINS_KEY`, then run
  release.yml with mode `rotate-plugins` (KEY-CEREMONY.md). Rotating the targets, snapshot or
  timestamp keys needs a root update.
- **Hostd's pinned root.** After the first ceremony, `metadata/1.root.json` goes into the
  Bathysphere release as `share/bathysphere/root.json`. Root updates later do not need a new
  hostd, because clients walk `N.root.json`.

## Setting up a new catalog

1. Create the repository from this template and complete "Repository settings".
2. Pin `BATHYSPHERE_COMMIT` in `ci/pins.env`. List the maintainers in `maintainers.json`.
3. Hold the key ceremony (KEY-CEREMONY.md). It creates the `published` branch, the
   environment secrets and the `CATALOG_ROOT_SHA256` pin.
4. Create the environments and variables, and run deploy.yml. Set `CATALOG_URL` and check that
   the live check passes.
5. Run timestamp.yml once by hand, then let the schedule take over.
6. Publish a first plugin from a maintainer's own pull request. Public submissions open when
   there are two maintainers (GOVERNANCE.md).

## Dry run

```
./dry-run.sh [--keep] [--sandbox bwrap|docker]
```

It runs every workflow's steps locally with the same `ci/` scripts, against a catalog it creates
in a temporary directory: the key ceremony (one signer through the hardware-token path), two
maintainers, a pull request for a test plugin (`dry-run/plugin/`, built with the default command
through a stand-in `bathys-plugin`), the sandboxed build, the review, the store check, the LLM
stage replayed from `dry-run/llm-recording.json` (no API call), the release with its hash
comparison and approver check, deploy staging and R2 order, `bathys-catalog serve` with a mirror
of what it serves verified against the pinned root, an update reviewed against the previous
version, the timestamp refresh with only the online keys (and a concurrent push), revocations,
re-signing, a rollout change, a plugins key rotation, a lost root key replaced, a timestamp key
rotated through a root update, and every refusal listed above. It needs bash, git, jq, node 22,
openssl, curl, bwrap or docker (with the pinned image), and the Bathysphere checkout around this
directory with tools/review built and bathys-catalog built (`BATHYS_CATALOG` may point at the
binary). It needs neither network nor root.

## Workflow rules

`tests/lint-workflows.py` (run by the dry run) checks them:

- top-level `permissions: {}`, and each job states its own;
- every action is pinned by commit with a tag comment;
- no `${{ }}` inside `run:`: values reach scripts only through `env:`;
- `persist-credentials: false` everywhere except the checkout of `published` in jobs that push;
- secrets only in jobs with an environment, and in workflows that pull requests trigger, a job
  with an environment only under `if: github.event_name == 'workflow_dispatch' …`;
- no `pull_request_target` or `workflow_run` triggers (trusted code next to untrusted data or
  artifacts);
- no caches.

Scripts treat everything from a submission as data. They never evaluate it in the host shell,
and they check it before printing it.
