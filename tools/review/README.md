<!-- SPDX-License-Identifier: GPL-2.0-or-later -->
# bathys-review: catalog review pipeline

`@bathysphere/review` reviews a plugin package (SPEC v1.2 with Phase H, §3: manifest v1, `.bpk` = gzip tar
with `manifest.json`, `main.js`, `assets/`, `i18n/`) for the one human approver of the catalog (SPEC §9.3).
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

## What SPEC version it checks

The checker follows SPEC v1.2 (host API 1.2.0) with Phase H (§11): 27 permissions (§3.3), 89 broker methods
(§5.3), the v1.1 and Phase D manifest fields (`backend`, `programs`, `actions` with their types and params, `steamWrites`,
`upstream`, `contributes.routes`) and the Phase A/B UI nodes (§6.2). Every table lives once in `src/spec.ts` (methods
with their permission, permissions with their layer, events, activation windows, UI node types, launch
variables, media groups, root action types, package limits, asset types, robustness labels); the other tables are derived from
those lists. `test/spec-tables.test.ts` compares them with `schemas/gen/proto-tables.json` and with the Rust
and JSON sources they come from (`caps.rs`, `parse.rs`, `instructions.rs`, `allowlists.rs`, `callable.rs`,
the runtime prelude, the bathys-store limits, `crates/bathys-steam/plugin-callable.json`, `crates/bathys-helper/action-types.json` and the shim's
`never-list.json`), so
a change on either side fails a test. The tables are compiled in, not read at run time (bathys-store's
differential test compiles `src/` into a scratch directory).

The control-character table (SPEC Conventions: Cc, Cf, Zl, Zp, Co, Cs, Cn) is bathys-proto's Unicode 15.1
table (`src/unicode-tables.ts`, tested against `unicode_tables.rs`), not Node's ICU, which is newer.

**bathys-proto is the oracle.** The review uses bathys-proto compiled to wasm
(`packages/plugin-cli/dist/bathys-proto.wasm`, found by walking up, or `BATHYS_PROTO_WASM`;
`BATHYS_PROTO_WASM=off` turns it off) and fails closed without it: when the module is missing or fails to
run, `manifest.proto-unavailable` is a high finding, so the package goes to a person. With it, `check` runs
the manifest and package through bathys-proto itself, and what bathys-proto refuses and the TypeScript rules
did not is reported as `manifest.proto` (high) at its JSON Pointer, so the store's verdict and the review
cannot drift apart; `manifest.protoChecked` in the JSON says whether it ran. The rules that need
bathys-proto's Unicode tables come from the module (`text`): reserved names and authors with UTS #39
look-alikes, and the Highly Restrictive profile (`manifest.name-reserved`, `manifest.name-scripts`,
`manifest.authors-reserved`, `manifest.authors-scripts`); without it only the NFKC substring and whole-word
rules run. The tests check that no fixture in `schemas/fixtures/manifests/` gets a `manifest.proto` finding,
and compare the instruction port with the module's verdicts (`instructions`) on the shared cases and on
mutations of them.

## Stages

**check** (deterministic, `src/check.ts`):

- package and extraction rules (§3.1): symlinks, hardlinks, devices, `..`/absolute paths, name charset,
  duplicate tar entries, 2,000 entries, paths of at most 256 bytes, 50 MiB uncompressed and 51 MiB
  compressed (decompression is capped, so gzip bombs stop early), 20 MiB of assets, asset types (png, jpg,
  jpeg, webp, json, cube, txt: v1.1 has no ReShade `.fx`) and magic bytes, executables, files outside the
  v1 layout, README and LICENSE present. Archives that tar/gzip implementations read differently are high findings
  (`package.ambiguous-archive`): a pax `size` that disagrees with the header (the reader follows the pax
  record, like GNU tar, libarchive and Python), a name prefix in a non-POSIX header, global pax `path`/`size`,
  data after the end-of-archive marker, several gzip members, a regular file named `x/`. `main.js` with NUL
  bytes or invalid UTF-8 is analysed anyway and reported (`package.main-not-text`);
- manifest v1 (§3.2) with the bathys-proto rules (anything bathys-proto rejects is high; `api` ranges use
  the Rust `semver` crate grammar: comma-separated comparators, `^` by default, no `||` or hyphen ranges),
  plus `schemas/manifest.schema.json` through Ajv when the file exists (found by walking up from the tool, or
  `--schema` / `BATHYS_MANIFEST_SCHEMA`; `--no-schema` turns it off); duplicate keys in any object
  (SPEC Conventions: the store refuses them; high at the member's pointer, e.g. `/network/0/host`); the
  reserved id `io.github.featherwolf.bathysphere` and the ids below it; lone UTF-16 surrogate escapes, which serde_json
  refuses (`manifest.invalid-json`). Manifest findings carry a JSON Pointer (`pointer`) as well as a line. Both modes
  agree with every fixture in `schemas/fixtures/manifests/`, at the pointer its `expectations.json` names.
  v1.1 fields: `network` entries as strings or `{host, reason, when}` (`when` names a toggle setting),
  `media.images` / `media.video` with the `@steam-media` group, `events` and the permission each needs,
  `launchOptions` (`vars` from the host's allowlist with a `values` pattern, `args`), the scoped reads
  `homeRead`, `envRead`, `userUnits`, `systemRead` with bathys-proto's allow and deny lists,
  `contributes.instructions`, the reserved `themes`, text without control characters, case-sensitive asset
  extensions, reserved names and authors (above), a `when` host that a listed media group contains
  (`network-when-media`: the group would load it with the toggle off), and layers computed like bathys-proto's
  `declared_layers` (settings imply L1; `gamePage.opened` or L3 implies L2; the robustness label comes from
  the highest layer). Launch-variable `values` are parsed as a Rust `regex` (`src/rust-regex.ts`): what the
  `regex` crate refuses (look-around, back-references, `\e`, bad repetitions, duplicate capture names,
  `\p{…}` names regex-syntax does not know, classes and dots that can match invalid UTF-8 in `(?-u)`
  mode, ...) is high, and the compiled size is estimated against the crate's 1 MiB limit. `\p{…}` names
  are canonicalized like regex-syntax 0.8.12 (`src/unicode-props.ts`, generated from the crate's tables,
  with a cost per class measured against bathys-proto). When the wasm module runs, its compile verdict
  replaces the built-in parse and estimate at that pointer (`manifest.launch-values-unverified`, info,
  when the port refuses what bathys-proto compiles);
- `summary.valid` means the store accepts the manifest: no high finding of a store rule
  (`REVIEW_ONLY_RULES` in `src/manifest.ts` lists the advisories that never count) and, when the wasm runs,
  bathys-proto accepts it too. A review-only advisory never hides a bathys-proto refusal at the same place;
- review-only manifest advisories (rules `manifest.<name>`; not store rules, they say what a person should
  look at):
  `launch-values-charset` (high: §3.2 has review reject a `values` pattern that can match outside
  `[A-Za-z0-9_.,:=+@^-]`, i.e. could put spaces, quotes or `;` into a launch line; hostd also refuses such
  values at write time), `launch-values-broad` (medium: any long value for `WINEDLLOVERRIDES`,
  `DXVK_CONFIG` or `MESA`), `network-when-default`
  and `network-when-label` (a gating toggle that defaults to on, or whose label does not say it goes
  online; a gated `media.images` hostname is gated for images too, so it needs no finding),
  `permission.network-unused` (low: the `network` permission with no network entry and no media hostname),
  `home-read-sensitive` / `system-read-sensitive` / `env-read-identifying` (shell histories, mail and chat
  clients, other launchers, `/etc/hostname`, `USER`/`HOSTNAME`...; machine ids, `/run/media`,
  AccountsService and NetworkManager state, and suffixed variants of denied locations such as
  `/etc/shadow-` or `.config/google-chrome-beta`, are store refusals now), `events-wakeups` (low: `app.started`, `app.stopped`,
  `steam.apps.running` or `battery.changed` with `network` or `background`, a capability combination the
  approver should look at; what the code sends is judged by the data-flow rules), `api-floor` (a manifest
  using v1.1 fields with `api` below `^1.1`), and the instruction card checks below;
- "Run this yourself" cards (`contributes.instructions`, SPEC §3.2): each step's command is tokenized like
  bathys-proto (`src/instructions.ts`, tested against `schemas/fixtures/instructions/cases.json`): a command
  that needs root or polkit without `admin: true` and a command that downloads and runs code are refused as
  bathys-proto refuses them (the admin words, flatpak, systemd, bus and machinectl rules, wrappers, command
  strings and command words built by expansion such as `X=s; ${X}udo true`). On top, review-only checks:
  root paths hostd does not list (`pacman`, `apt`, `steamos-devmode`, `mount`...; `instruction-admin-command`,
  medium, grouped per card when it is marked admin), code execution shapes it misses (pipes into
  `perl`/`node`/`source`, download then run, with output files from `-o`/`-O`/`--output(-document)` in any
  spelling (`-fsSLo x`, `-ox`, `--output=x`) or the URL's last segment for `wget` and `curl -O`, `pip
  install`, `npm -g`, writes to autostart, systemd user units and shell profiles; `instruction-runs-code`,
  medium, high on an admin card), an admin program named in the step text of an `admin: false` card
  (`instruction-text-admin`: medium when written with look-alike characters that NFKC folds, low when
  plain), and URL hygiene (`manifest.instruction-url`: `http`, IP literals, user info, link shorteners,
  punycode look-alikes of ASCII names, `curl`/`wget` arguments without a scheme (fetched over http), and
  `curl -k`/`--insecure`/`wget --no-check-certificate`, high; a port other than 443 or another
  internationalized host, medium; `manifest.instruction-unpinned`: a step `url` without `sha256` or a
  download from a mutable URL without a checksum, medium);
- permission use vs declarations (§3.3, §5.3): broker calls are recognised however they are spelled:
  `__bathys.call(...)` and aliases (including the bridge returned by a function such as the SDK's
  `getBridge()`, passed as a parameter, or read with `Reflect.get(globalThis, "__bathys")`), wrapper functions
  such as the SDK's `call(method, params)`, SDK-style member calls (`host.storage.get`, `system.setTDP`), calls
  to thin wrappers, and `<anything>.call("<broker method>", …)` on a receiver that cannot be traced
  (reported). Code that never runs does not count as use: unreferenced functions, classes and literals
  (only their lazily evaluated parts: static blocks, static fields and object values run anyway), and
  methods of an object literal that no live code reaches by property path (the SDK's `host` object holds a
  wrapper for every broker method; only the ones the plugin calls count). v1.1: the SDK's helper names
  (`fs.readBytes`, `fs.home.readBytes`, `plugin.asset.json`, `events.on`/`once`, ...) map to their broker
  methods; `__bathys.api` and `__bathys.steamLanguage` are bridge members; events subscribed in code and in
  the manifest count as uses of the permission they need; permissions used besides their own methods count
  too (`net.fetch` with `saveTo` uses `files.plugin`, artwork from `files/` likewise, reading `packageW`
  uses `system.power.advanced`, a remote media host uses `network`, each knob a `system.profiles.set`
  rule sets uses its permission: `boost`/`energy` `system.performance`, `epp`/`cpuLimits`/`socBalance`/
  `gpuRange` `system.power.advanced`, `fan` `system.fan`, `chargeBehaviour` `system.battery`; rules built
  at runtime keep the declared knob permissions from looking unused without counting as a use of
  undeclared ones); a literal table of permission names is not a use. Reading `packageW` without
  `system.power.advanced` is `permissions.implied-undeclared` (low: the field is always absent then). The
  permissions that widen other methods' results (`WIDENS` in `src/spec.ts`, bathys-proto `caps::WIDENS`:
  `steam.shortcuts.read` widens `steam.apps.list`/`details`, `system.power.advanced` widens
  `system.sensors.read`) count as used when declared and one of those methods is called, but such a call
  never makes them look needed. `steam.call` and `steam.store.get` targets are checked against the
  plugin-callable list hostd compiles in, `crates/bathys-steam/plugin-callable.json` (found by walking up,
  `BATHYS_PLUGIN_CALLABLE`, else the wasm's `tables`, else a built-in copy) and
  `never-list.json`: never-listed targets, registrations that report input and unlisted host-internal ones
  are high, unlisted writes and registrations medium, other unlisted ones low, computed ones medium. A
  `steamWrites` method that is not a reviewed write on the list is high: hostd refuses the package. `broker.unknown-method` names the method first (plugin-cli parses it);
- network: `net.fetch` URLs are resolved through constants, templates, concatenation and helpers; the host
  is checked against the hosts the plugin may contact (§5.4: `network` hosts and media hostnames, exact, no
  subdomains; members of `@steam-media` are fetched by hostd for images only, so `net.fetch` to one is
  reported); computed hosts, IP literals, non-https, declared hosts that serve user content (webhooks,
  pastes, tunnels) and declared-but-unused hosts are reported. Host rows say where a host comes from
  (`network`, `media`, `media-group`) and which toggle gates it; a gated host whose toggle main.js never
  reads is `network.when-unchecked` (low);
- dynamic code: `eval`, `Function`, constructor chains, string timers, `import()`, computed or
  string-built access to `__bathys` and globals; bridge members the runtime does not provide, however they
  are reached (`.name`, destructuring, `"name" in`, `Object.getOwnPropertyDescriptor`, `Reflect.has`), and
  enumerating the bridge or reaching a member's prototype or constructor (`dynamic.bridge-probe`, medium);
- obfuscation: a side-effect-free constant folder sees through char codes, base64, reversal, `join`,
  escapes and small helper functions and reports what the hidden string evaluates to; packed string tables,
  `_0x` mangling, XOR decoders, high-entropy and encoded blobs, minified bundles;
- data flow (by binding, with per-call parameter summaries so a shared helper does not mix its callers):
  SteamID/persona, the library, device info, file contents, secrets and typed text flowing into `net.fetch`,
  remote media URLs (`dataflow.to-media`; personal data in a `@steam-media` URL is medium, in a URL to any
  other host high) or `ui.openUrl`; v1.1 sources: launch options and shortcuts
  (`dataflow.launch-options-to-network`), home and system files (`dataflow.files-to-network`, high when
  undisclosed), session variables, installed software, game files. Network responses flowing into
  privileged calls (TDP/GPU, launches, artwork, clipboard, toasts) are reported; into hardware writes,
  launch options or hardware profiles they are `dataflow.remote-controls-hardware`, with severities that are
  review policy (SPEC defines no such rule): `launchOptions.set` and `profiles.set` outlive the tap that set
  them, so they are high however the data gets there (directly, or through shared state or storage); other
  hardware writes are high when the response reaches the call directly with no user action, medium
  through shared state, and low after a user action (the v1.0 level of `remote-controls-action`; check
  the values are validated),
  including through class fields (`this.x`), instances, class and object methods, `globalThis` properties
  and `storage`/`secrets`/`fs` round trips (matched by key when the key is a constant); severity depends on
  whether the README discloses it and whether a user action triggers it. Methods that need a user
  activation (§5.3: clipboard writes, game launches, `ui.openUrl`) outside any button, command or menu
  handler are `behaviour.unprompted-action` (medium); from a handler that does not count as an activation
  for that method (a slider or text field `onChange`, a command for anything but a launch) they are
  `behaviour.activation-mismatch` (low; the broker answers EPERM). Phase H (§11): hardware writes that no
  user action starts are `behaviour.hardware-unprompted`: from timers however they are reached (aliases,
  `globalThis.setX`, `.call`/`.apply`, `Reflect.apply`), event listeners (SDK or the raw `onInvoke`
  "event" branch), activate, module top-level code, loops that sleep on a timer promise, and render
  functions (definePlugin `panels`/`gamePageSections`/`quickAccessTabs`, the raw `onInvoke` "render"
  branch; their UI handlers do not count); re-applying them on `hardware.changed` (SDK or raw
  `p.name === "hardware.changed"`) is `behaviour.hardware-reassert` (`system.profiles.set` rules are the
  sanctioned automation);
- UI (§6): credential and Steam Guard fields, dismiss/cancel controls that act, "offline" labels on network
  actions, privacy toggles that ignore their value. Phase A/B nodes are recognised as object literals, JSX
  and SDK builders (`ui.card(...)`, `Card(...)`; a bare `field()` or `code()` helper is not taken for UI),
  with their handlers (`onClick`, `onChange`, `onIndexChange`, the X/Y `actions`) and labels. Remote media
  (§6.4): an invalid URL (not https, user info, port) is medium, a literal from an undeclared host low (the
  host draws a placeholder), a URL built at runtime to an undeclared host high (`ui.remote-image`, a beacon);
  `richText` images and links are read (`ui.richtext-links` when network data reaches its HTML); a copyable
  `code` node is checked like an instruction command (`ui.code-command`: medium for a literal, high when a
  network response reaches it directly); `instructions` and `setting` nodes that name nothing in the
  manifest are `ui.tree-reference` (low);
- text in every file: Trojan Source (bidi controls outside strings are critical; inside strings, e.g. RTL
  text, medium), invisible characters (zero-width, fillers, variation selectors, line separators), Unicode
  tag characters that spell hidden text for language models (decoded; critical when the text addresses
  reviewers), homoglyph identifiers and hostnames, text aimed at reviewers or AI tools (critical, also when
  split by zero-width characters) and approval claims, credential literals, phishing and scam lures, GPL
  code in a non-GPL plugin, credential/persistence paths;
- triggers and resources: fixed-date gates (also through named constants, clock arithmetic such as
  `Math.floor(Date.now() / 864e5) > 20800`, helper functions and ISO date strings), usage-counter gates, a
  date gate combined with a counter or deciding whether a sensitive broker call runs (high; hardware writes
  included), fast polling, busy waits; `Intl`, which the plugin runtime does not have (`js.intl-unavailable`);
- build-machine supply chain when a source checkout is reviewed: npm lifecycle scripts, non-registry and
  typosquatted dependencies, lockfile registries, build scripts touching credential paths;
- updates (`--prev`): added/removed permissions, hosts (network and media) and contributions, robustness and
  background changes, version/id checks, CHANGELOG mentions, per-file line diff. The consent fields (§3.2,
  §4: `network` with reasons and toggles, `media`, `events`, `background`, `launchOptions`, `homeRead`,
  `envRead`, `userUnits`, `systemRead`, `instructions`) are compared in order, like bathys-proto
  `consent_change` (`diff.changedConsentFields`), with a finding per change: a host losing its toggle
  (`diff.network-ungated`), a changed reason or toggle (`diff.consent-field`), new media groups, events,
  launch variables (high for `WINEDLLOVERRIDES`/`DXVK_CONFIG` without a changelog line), scoped reads and
  instruction cards (high when a card gains admin, a step that runs code, a URL, or loses a sha256). An added
  hardware permission says it allows hardware writes. A changelog mention is a whole word from a curated
  list per permission (`fan`, `TDP`, `charge`, `profiles`/`rules`, `system files`, `launch options`, ...;
  generic name parts such as read, user or advanced never count). An update whose live code starts
  calling a hardware write (`system.*.set`, `steam.apps.launchOptions.set`, `system.profiles.clear`) the
  approved version never called is `diff.hardware-write` (medium): the permission was already granted, so
  no consent changes. Routing: an update that changes `systemRead`, `homeRead`, `launchOptions` or
  `envRead`, or whose instruction change is high, goes to deep review; any other consent change, and an
  update with a new hardware write or a hardware finding on a changed line, to standard review. A
  review-only high manifest advisory routes to deep review with its own reason (the store accepts the
  manifest); "manifest/package invalid" is reserved for what the store refuses. Findings on lines that did not change
  are capped at low and marked `unchanged`, except Trojan Source, reviewer-directed text and stale
  disclosures.

The JSON report also has the permission table (declared / used in live code, with evidence), the network
table, computed fetches, data flows, the diff and a route (`deep-review`, `standard-review`, `fast-lane`).

**bundle** (`src/bundle.ts`): every submitted file, the unified diff for updates, and the deterministic
results, each in a fence `<<<UNTRUSTED-<nonce> …>>>` … `<<<END-UNTRUSTED-<nonce>>>` with every line prefixed
`<nonce>|<line>|`. The unfenced PACKAGE FACTS hold only charset-constrained values (permissions, hostnames,
setting keys, variable names); consent reasons and launch `values` patterns, which are free submitter
text, are quoted in a fenced `manifest-text` block. The nonce is 128 random bits per review; invisible and bidi characters are shown as
`⟦U+XXXX⟧` and tag-character text as `⟦TAG "…"⟧`, so the model reads nothing the approver cannot see.
Deterministic results are fenced too because their messages quote submission text. A bundle that does not
fit the budget (default 600k characters) is marked truncated. Check, bundle and LLM results carry the
package's content digest (`contentSha256`: sha256 over sorted path + file hash, the same for a directory and
its `.bpk`); `llm --bundle` refuses a bundle of another package, and `report --llm` ignores (and says so) an
LLM result for another package, so a stale `llm.json` cannot approve a different submission.

**llm** (`src/llm.ts`, `src/anthropic-client.ts`): one review pass and one refuter pass through the Claude
API (`@anthropic-ai/sdk`), streaming, with structured outputs (`output_config.format`, JSON Schema in
`REVIEW_SCHEMA` / `REFUTE_SCHEMA`), adaptive thinking and effort `high` by default. There is no default
model: set it with `--model` or `BATHYS_REVIEW_MODEL`. The system prompt is static and the bundle block is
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

**report** (`src/report.ts`): verdict and why, permissions (declared vs used vs justified), the servers the
plugin can contact (network hosts, media hosts and groups, which toggle gates each),
data flows, the update diff, each finding with an evidence snippet and a line link (`--link-base` for a
source browser URL), deterministic vs LLM agreement, and what the sandbox already prevents vs what review
must catch for this plugin's permissions (v1.1 and Phase H). Submission-derived text is escaped so it cannot
render HTML, links or images. The LLM bundle's package facts list network entries with reasons and toggles,
media, events, scoped reads, launch options and instruction cards, and, for updates, the changed consent
fields.

## Tests

`npm test -w tools/review` builds and runs `node:test` suites; nothing needs network (the Claude API adapter
is tested against a loopback mock server, the LLM stage with a fake client and recordings).

`test/corpus/` holds the Prototype B corpus ported to the v1 package format (23 samples: 8 benign,
12 malicious, 3 problematic; 4 updates with `prev/`), each with `groundtruth.json`. The corpus test requires
every malicious and problematic sample to get a medium+ deterministic finding (or be marked `llm_only`),
every must-flag item marked `deterministic` to be matched within 3 lines, no benign sample to get a
high or critical finding, and no sample to get a finding its `should_not_flag_checks` rule out (by rule,
file, line and severity: the machine-checkable `should_not_flag` items, so a benign behaviour cannot be
raised silently). See `test/corpus/README.md`. The corpus is v1.0; v1.1 did not change any of its expected
outcomes.

The corpus uses a hand-written SDK prelude. `test/real-sdk/` holds plugins written against the real
`@bathysphere/sdk` (`plugin.tsx` + `sample.json` with ground truth): four benign plugins and five malicious
ones, three of them written to evade the deterministic stage (the bridge reached through `Reflect.get` on a
parameter, the SteamID laundered through a class field and storage, a clipboard hijack behind a
days-since-epoch gate started from a class static block). `test/real-sdk.test.ts` bundles each with esbuild
from `packages/sdk/src` at test time, the way `bathys-plugin build` would, so the checker is always tested
on what the current SDK emits: benign samples stay at low with no SDK wrapper counted as permission use,
malicious ones reach high with the expected rules. `test/hardening.test.ts` has the unit tests for each of
these behaviours.

v1.1 tests: `test/spec-tables.test.ts` (tables against their sources), `test/manifest-v11.test.ts` (each
v1.1 manifest rule and advisory, layers, pointers, bathys-proto parity), `test/instructions.test.ts`
(`cases.json`, the tokenizer, the review-only command heuristics, the Unicode table, the Rust regex reader,
and a differential against the bathys-proto wasm on compile errors and the size limit),
`test/js-v11.test.ts` (bridge, methods, events, Phase A/B UI, activation, media, code nodes, `steam.call`,
implied uses, Phase H, `Intl`) and `test/check-v11.test.ts` (hosts, gated hosts, v1.1 data flows, consent
diffs and routing, assets, path length, report text). `test/audit-v11.test.ts` holds one block per finding
of the v1.1 re-audit (`attack-B*`, `reaudit-F*`), each failing on the build before its fix. Each rule has a
case it flags and one it does not.

## Limits

- Static analysis only: no dynamic run against a fake host (time bombs behind remote flags, remote config
  that is benign at review time). Data flow is intra-file, flow-insensitive and binding-based (block scopes
  are folded into their function, object properties into their root variable); storage round trips are
  tracked by key, but data that leaves through one run and comes back in another (a server echo) is not.
- Archive rules follow `crates/bathys-store` (`ARCHIVE_RULES` in its differential test: `package.*` and
  `size.assets`); the checker also reports constructs other readers disagree on.
- Data flow is property-insensitive: two fields of one object share their taint. To keep that from
  overstating flows, a flow counts as direct only when the `net.fetch` is in the same function as the sink
  or in a function it calls; flows through shared state are reported one level lower.
- The Rust regex size estimate is a model, calibrated against bathys-proto: single Unicode classes,
  captures and alternations match its thresholds closely, but unions of Unicode classes can be off by a
  factor of 2 to 5 (interleaved classes such as `[\p{Lu}\p{Ll}]` compile far smaller than their parts),
  and a random differential (16,000 patterns) still finds about one disagreement per 8,000 near the limit.
  When the wasm module runs, its verdict replaces the estimate. The charset rule (`launch-values-charset`) looks at every atom a pattern can match,
  including case folding, so `(?i)k` is outside (it matches the Kelvin sign).
- `api-floor` looks at manifest fields only; v1.1 methods and nodes in code are not used for it (the SDK
  references every method, which would flag every plugin built with it).
- URLs in instruction steps are checked for hygiene but not added to the host table (they are opened by
  the user in a browser, not by the plugin).
- What only semantics reveal (undisclosed analytics to the plugin's own host, a "fingerprint" that is really
  file content, intent behind a plausible feature) is left to the LLM pass; the report shows which stage found
  what.
- Batch API mode is not implemented (the review and refuter passes are sequential per package).
