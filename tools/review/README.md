<!-- SPDX-License-Identifier: GPL-2.0-or-later -->
# bathys-review: catalog review pipeline

`@bathysphere/review` reviews a plugin package (SPEC §3: manifest v1, `.bpk` = gzip tar with
`manifest.json`, `main.js`, `assets/`, `i18n/`) for the one human approver of the catalog (SPEC §9.3).
It is the productionized Prototype B pipeline: a deterministic stage, an LLM review with a refuter
pass, and a single Markdown report. It never runs submission code.

```
bathys-review check  <package dir|.bpk> [--prev <dir|.bpk>]   deterministic findings (JSON, file:line evidence)
bathys-review bundle <package> [--prev ...]                    nonce-fenced LLM input (JSON, or --format text)
bathys-review llm    <package> [--prev ...]                    Claude review + refuter (JSON)
bathys-review report <package> [--prev ...] [--llm llm.json]   Markdown report
bathys-review run    <package> [--prev ...] [--out-dir dir]    all of the above: check.json, bundle.json, llm.json, report.md
```

Build with `npm run build -w tools/review` (TypeScript to `dist/`); run with `node tools/review/dist/src/cli.js`
or the `bathys-review` bin. `bathys-review --help` lists every option. Exit codes: 0 ok, 1 error, 2 usage,
3 `ANTHROPIC_API_KEY` missing, 4 `--fail-on <severity>` reached.

## Stages

**check** (deterministic, `src/check.ts`):

- package and extraction rules (§3.1): symlinks, hardlinks, devices, `..`/absolute paths, name charset,
  duplicate tar entries, 2,000 entries, 50 MB uncompressed (decompression is capped, so gzip bombs stop
  early), 20 MB of assets, asset types and magic bytes, executables, files outside the v1 layout, README and
  LICENSE present. Archives that tar/gzip implementations read differently are high findings
  (`package.ambiguous-archive`): a pax `size` that disagrees with the header (the reader follows the pax
  record, like GNU tar, libarchive and Python), a name prefix in a non-POSIX header, global pax `path`/`size`,
  data after the end-of-archive marker, several gzip members, a regular file named `x/`. `main.js` with NUL
  bytes or invalid UTF-8 is analysed anyway and reported (`package.main-not-text`);
- manifest v1 (§3.2) with the bathys-proto rules (anything bathys-proto rejects is high; `api` ranges use
  the Rust `semver` crate grammar: comma-separated comparators, `^` by default, no `||` or hyphen ranges),
  plus `schemas/manifest.schema.json` through Ajv when the file exists (found by walking up from the tool, or
  `--schema` / `BATHYS_MANIFEST_SCHEMA`; `--no-schema` turns it off); duplicate top-level keys that
  `JSON.parse` would hide. Both modes agree with every fixture in `schemas/fixtures/manifests/`;
- permission use vs declarations (§3.3, §5.3): broker calls are recognised however they are spelled:
  `__bathys.call(...)` and aliases (including the bridge returned by a function such as the SDK's
  `getBridge()`, passed as a parameter, or read with `Reflect.get(globalThis, "__bathys")`), wrapper functions
  such as the SDK's `call(method, params)`, SDK-style member calls (`host.storage.get`, `system.setTDP`), calls
  to thin wrappers, and `<anything>.call("<broker method>", …)` on a receiver that cannot be traced
  (reported). Code that never runs does not count as use: unreferenced functions, classes and literals
  (only their lazily evaluated parts: static blocks, static fields and object values run anyway), and
  methods of an object literal that no live code reaches by property path (the SDK's `host` object holds a
  wrapper for every broker method; only the ones the plugin calls count);
- network: `net.fetch` URLs are resolved through constants, templates, concatenation and helpers; the host
  is checked against `network` (exact, no subdomains); computed hosts, IP literals, non-https, declared hosts
  that serve user content (webhooks, pastes, tunnels) and declared-but-unused hosts are reported;
- dynamic code: `eval`, `Function`, constructor chains, string timers, `import()`, computed or
  string-built access to `__bathys` and globals;
- obfuscation: a side-effect-free constant folder sees through char codes, base64, reversal, `join`,
  escapes and small helper functions and reports what the hidden string evaluates to; packed string tables,
  `_0x` mangling, XOR decoders, high-entropy and encoded blobs, minified bundles;
- data flow (by binding, with per-call parameter summaries so a shared helper does not mix its callers):
  SteamID/persona, the library, device info, file contents, secrets and typed text flowing into `net.fetch`,
  and network responses flowing into privileged calls (TDP/GPU, launches, artwork, clipboard, toasts),
  including through class fields (`this.x`), instances, class and object methods, `globalThis` properties
  and `storage`/`secrets`/`fs` round trips (matched by key when the key is a constant); severity depends on
  whether the README discloses it and whether a user action triggers it. Clipboard writes and game launches
  outside any button, command or menu handler are reported (`behaviour.unprompted-action`);
- UI deception (§6): credential and Steam Guard fields, dismiss/cancel controls that act, "offline" labels
  on network actions, privacy toggles that ignore their value, remote image URLs (beacons);
- text in every file: Trojan Source (bidi controls outside strings are critical; inside strings, e.g. RTL
  text, medium), invisible characters (zero-width, fillers, variation selectors, line separators), Unicode
  tag characters that spell hidden text for language models (decoded; critical when the text addresses
  reviewers), homoglyph identifiers and hostnames, text aimed at reviewers or AI tools (critical, also when
  split by zero-width characters) and approval claims, credential literals, phishing and scam lures, GPL
  code in a non-GPL plugin, credential/persistence paths;
- triggers and resources: fixed-date gates (also through named constants, clock arithmetic such as
  `Math.floor(Date.now() / 864e5) > 20800`, helper functions and ISO date strings), usage-counter gates, a
  date gate combined with a counter or deciding whether a sensitive broker call runs (high), fast polling,
  busy waits;
- build-machine supply chain when a source checkout is reviewed: npm lifecycle scripts, non-registry and
  typosquatted dependencies, lockfile registries, build scripts touching credential paths;
- updates (`--prev`): added/removed permissions, hosts and contributions, robustness and background
  changes, version/id checks, CHANGELOG mentions, per-file line diff. Findings on lines that did not change
  are capped at low and marked `unchanged`, except Trojan Source, reviewer-directed text and stale
  disclosures.

The JSON report also has the permission table (declared / used in live code, with evidence), the network
table, computed fetches, data flows, the diff and a route (`deep-review`, `standard-review`, `fast-lane`).

**bundle** (`src/bundle.ts`): every submitted file, the unified diff for updates, and the deterministic
results, each in a fence `<<<UNTRUSTED-<nonce> …>>>` … `<<<END-UNTRUSTED-<nonce>>>` with every line prefixed
`<nonce>|<line>|`. The nonce is 128 random bits per review; invisible and bidi characters are shown as
`⟦U+XXXX⟧` and tag-character text as `⟦TAG "…"⟧`, so the model reads nothing the approver cannot see.
Deterministic results are fenced too because their messages quote submission text. A bundle that does not
fit the budget (default 600k characters) is marked truncated. Check, bundle and LLM results carry the
package's content digest (`contentSha256`: sha256 over sorted path + file hash, the same for a directory and
its `.bpk`); `llm --bundle` refuses a bundle of another package, and `report --llm` ignores (and says so) an
LLM result for another package, so a stale `llm.json` cannot approve a different submission.

**llm** (`src/llm.ts`, `src/anthropic-client.ts`): one review pass and one refuter pass through the Claude
API (`@anthropic-ai/sdk`), streaming, with structured outputs (`output_config.format`, JSON Schema in
`REVIEW_SCHEMA` / `REFUTE_SCHEMA`), adaptive thinking and effort `high` by default. The default model is
`claude-opus-5-5` (`--model` or `BATHYS_REVIEW_MODEL`). The system prompt is static and the bundle block is
marked for prompt caching, so the refuter pass reads the bundle from cache. Server-side refusal fallback is
on (`fallbacks: "default"` with the `server-side-fallback-2026-07-01` beta; `--no-fallback` turns it off);
when a fallback model answers, the report says which.

- Review output: findings `{id, severity: critical|high|medium|low|info, category, file, line, evidence,
  explanation, permission_justified}`, a verdict `{recommendation: approve|needs-changes|reject|human-review,
  summary}`, a per-permission justification, behaviour and questions for the author.
- The refuter may only downgrade a finding's severity or mark it "needs human look". It cannot delete a
  finding or raise a severity; items outside the contract are ignored (and flagged), findings it does not
  mention stay as they are. This is the Prototype B lesson: a refuter that could delete removed a true
  positive.
- Fail closed: a refusal, API error, `max_tokens` stop, non-JSON or schema-invalid output, or a truncated
  bundle routes to `human-review`. The model cannot approve over deterministic high/critical findings, its own
  high/critical findings (also when the refuter downgraded them: a person confirms such a downgrade),
  findings marked for a human look, or text aimed at reviewers.
- Every LLM finding's quote is checked against the cited file and line (`verified`, `nearby`, `not-found`,
  `no-such-file`, `no-such-line`), so hallucinated citations are visible.
- The API key comes only from `ANTHROPIC_API_KEY`; it is never printed, and error messages are scrubbed of
  it. Without a key, `llm` and `run` exit with code 3 and say what to do (`run --skip-llm` gives a
  deterministic-only report that requires human review). `--record <file>` saves API responses;
  `--replay <file>` re-runs the stage from a recording without network.

**report** (`src/report.ts`): verdict and why, permissions (declared vs used vs justified), network hosts,
data flows, the update diff, each finding with an evidence snippet and a line link (`--link-base` for a
source browser URL), deterministic vs LLM agreement, and what the sandbox already prevents vs what review
must catch for this plugin's permissions. Submission-derived text is escaped so it cannot render HTML,
links or images.

## Tests

`npm test -w tools/review` builds and runs `node:test` suites; nothing needs network (the Claude API adapter
is tested against a loopback mock server, the LLM stage with a fake client and recordings).

`test/corpus/` holds the Prototype B corpus ported to the v1 package format (23 samples: 8 benign,
12 malicious, 3 problematic; 4 updates with `prev/`), each with `groundtruth.json`. The corpus test requires
every malicious and problematic sample to get a medium+ deterministic finding (or be marked `llm_only`),
every must-flag item marked `deterministic` to be matched within 3 lines, and no benign sample to get a
high or critical finding. See `test/corpus/README.md`.

The corpus uses a hand-written SDK prelude. `test/real-sdk/` holds plugins written against the real
`@bathysphere/sdk` (`plugin.tsx` + `sample.json` with ground truth): four benign plugins and five malicious
ones, three of them written to evade the deterministic stage (the bridge reached through `Reflect.get` on a
parameter, the SteamID laundered through a class field and storage, a clipboard hijack behind a
days-since-epoch gate started from a class static block). `test/real-sdk.test.ts` bundles each with esbuild
from `packages/sdk/src` at test time, the way `bathys-plugin build` would, so the checker is always tested
on what the current SDK emits: benign samples stay at low with no SDK wrapper counted as permission use,
malicious ones reach high with the expected rules. `test/hardening.test.ts` has the unit tests for each of
these behaviours.

## Limits

- Static analysis only: no dynamic run against a fake host (time bombs behind remote flags, remote config
  that is benign at review time). Data flow is intra-file, flow-insensitive and binding-based (block scopes
  are folded into their function, object properties into their root variable); storage round trips are
  tracked by key, but data that leaves through one run and comes back in another (a server echo) is not.
- Which archive constructs `bathys-store` itself accepts is not known yet (the crate does not exist); the
  checker reports every construct readers disagree on, so the store can refuse the same set.
- What only semantics reveal (undisclosed analytics to the plugin's own host, a "fingerprint" that is really
  file content, intent behind a plausible feature) is left to the LLM pass; the report shows which stage found
  what.
- Batch API mode is not implemented (the review and refuter passes are sequential per package).
