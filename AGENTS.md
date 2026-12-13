# Working on Bathysphere

How to pick up work on this repository, for people and coding agents alike. Read it before
changing anything. It is kept current with each step.

## Read first

- `RULES.md`: the non-negotiables. They win over anything else, this file included.
- `docs/spec/SPEC.md`: what to build. It changes with the code (rule 15).
- `LICENSING.md` and `CONTRIBUTING.md`.

## The goal

Run the majority of Decky plugins, with their full features, as Bathysphere forks that need as
few changes by their developers as possible, while keeping Bathysphere's security and stability
wins. Whatever the platform needs for that gets built; a plugin changes only where it meets a
genuine incompatibility (rule 8). EnhancedGV and other plugins are forked for their Bathysphere
versions. After that: how developers get approved, and the template and documentation they need
to make Bathysphere plugins easily.

## The owner's instructions

The owner is Featherwolf. These hold alongside RULES.md:

- Measure, then fix the gaps found, keeping Bathysphere's original aim. Keep code minimal; of two
  edits that do the same thing, take the shorter (rule 13).
- Never copy Decky's code (rule 9). Decky's APIs, including the Python `decky` module, are
  stand-ins written from their public definitions. Run the clean-room check before each commit.
- EnhancedGV's own repository is reference only: don't push to it, open pull requests or file
  issues there.
- Post nothing publicly and contact no one (rule 19). Notes for the owner go in pull request
  descriptions, never in comments.
- Ask the owner before creating a GitHub repository.
- Commit as Featherwolf, with no AI trailers (rule 18):
  `git -c user.name=Featherwolf -c user.email=179754133+Featherwolf@users.noreply.github.com commit`.
  No "Generated with" lines in pull request descriptions, and no model names anywhere.
- Open pull requests as drafts; the owner marks them ready and merges. Ask before anything
  destructive or outward-facing.
- Consent messages are brief, standardized and easy for anyone to understand.
  `docs/consent-faq.md`, generated from `crates/bathys-proto/consent-lines.json`, explains each
  one and will be published on the website.
- Catalog plugins may use any OSI-approved open-source licence (rule 7).
- Must work fully: EnhancedGV, CSS Loader, Audio Loader and Lossless Scaling (decky-lsfg-vk), and
  plugins that bring in other services, such as music players and YouTube videos. The roadmap
  has their steps.
- One reviewer per change. Security-critical code also gets an adversarial review: the sandbox,
  broker, consent, egress, store signatures, hardware guards and the root helper (rule 16).

## How work is organized

Work goes in steps, each on one branch with one draft pull request. The pull request's
description is the step's status page, in these parts: **Status**, **What's in it**, **Your
calls** (decisions, each with the default chosen), **Tests** (each command and its result),
**Review** and **Next**. When a step is ready, update the roadmap below in the same pull request.

**Hand over**, when told to or before stopping mid-step: commit what you have to the step's branch
(a work-in-progress commit is fine), push, and update the description's Status and Next, so the
work can be picked up from GitHub alone.

**Take over**, when told to: check `git status`, `git log` and the open draft PRs (`gh pr list`),
then continue the current step from its PR's Next list. Work a tool left uncommitted is still in
the folder.

## Setting up a machine

Development happens in cloud sessions on Ubuntu 24.04, like CI; the owner's PC works too, in WSL2
with Ubuntu 24.04. The sandbox needs Linux, with bubblewrap, Landlock and user namespaces.
`tools/dev-setup.sh` installs what CI installs, uses the checkout it runs in (or clones the
repository to `~/Bathysphere`) and fetches the Decky sources to `~/decky-legal`. Run it again any
time:

```sh
curl -fsSL https://raw.githubusercontent.com/Featherwolf/Bathysphere/main/tools/dev-setup.sh | bash
```

## Building and testing

CI (`.github/workflows/ci.yml`) runs these, with fmt and clippy, the cargo tests (in four parts)
and the npm tests on separate machines at once. Locally, run them in this order:

```sh
npm ci --no-audit --no-fund && npm run build --workspaces --if-present && npm run build-tests -w packages/shim
npm run build-tests -w packages/shim-l3
cargo build --locked -p bathys-runtime --target wasm32-wasip1 --profile release-wasm
cargo build --locked -p bathys-media --target wasm32-wasip1 --release
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked --no-fail-fast
npm test --workspaces --if-present
node examples/scripts/check.mjs
python3 -m pytest tools installer/release -q
python3 -m pytest packages/decky/python/tests -q
```

`tools/hw-conformance` and `packages/plugin-cli/wasm` each run their own `cargo fmt --check` and
`cargo test --locked`. Between milestones, run the tests of what changed, and everything at the
end of a step (rule 20).

- The sandbox tests need bubblewrap, Landlock and unprivileged user namespaces.
  `BATHYS_TEST_REQUIRE_SANDBOX=1` makes them fail instead of skip when those are missing.
- `BATHYS_PYTHON=/absolute/path/to/python3` picks the interpreter for Python backends in tests
  and development. `installer/release/build-python.sh` builds the release's pinned CPython 3.14
  and prints its folder: use `<folder>/python/bin/python3.14`, from a folder that is not below
  `/tmp` (a backend's sandbox mounts its own `/tmp`).
- `e2e_cli` fails when run as root with a build folder other users can't read.

The clean-room check (rule 9) exits 0 when nothing is shared with Decky's sources:

```sh
python3 tools/clean-room/check.py ~/decky-legal/* --root .
```

`~/decky-legal` holds `decky-loader`, `decky-frontend-lib`, `loader-api` and
`decky-plugin-template` from github.com/SteamDeckHomebrew, and the npm packages
`decky-frontend-lib@3.25.0`, `@decky/ui@4.16.5` and `@decky/rollup@1.0.2`. `tools/dev-setup.sh`
fetches them.

## Where things are

- `crates/bathys-proto`: the protocol, manifest and consent catalogue (MIT).
- `crates/bathys-hostd`: the host daemon: registry, supervisor, broker and consent.
- `crates/bathys-sandbox`: the bubblewrap, Landlock and seccomp launcher, in wasm and `--native` mode.
- `crates/bathys-runtime`: the QuickJS runtime that runs plugin JavaScript (MIT).
- `crates/bathys-overlay`: Home and the overlay.
- `crates/bathys-helper`: the root helper that runs approved actions.
- Also in `crates/`: `bathys-cli`, `bathys-doctor`, `bathys-media`, `bathys-steam`, `bathys-store`, `bathys-system`.
- `packages/decky`: the Decky stand-ins, a React frontend and the Python bridge (`python/`).
- Also in `packages/`: `sdk`, `renderer`, `plugin-cli`, `fake-host`, `codemod`, `shim`, `shim-l3`.
- `apps/web`: the web UI.
- `tools/`: `review`, `port-check`, `clean-room`, `compat-ci`, `device-probe`, `hw-conformance`.

## Roadmap

Done:
- Phase 1's spikes and phase 2's spec for Decky compatibility.
- Phase 3 step A: the Decky frontend stand-ins, the Python bridge and the root helper (#14–#16).
- Steps B and B2: host API 1.2.0, the consent catalogue and its FAQ (#19).
- Fixes: #17, #18 and #20–#22.
- Step C1: Python backends end to end, each in its own native sandbox (#24).
- Step C2: root actions through the helper, Home's approval prompt and approvals, and
  tools/review's action-type check (#27).
- Packaging: the release builds the pinned CPython 3.14.10 and ships it with the Decky bridge, and
  ships the root helper with `install-helper.sh` and `uninstall-helper.sh`; the backends' seccomp
  allowlist was re-measured on that Python, and `bathys-plugin pack --decky` packs a fork (#28).
- Step C3, pages and Steam: routes as full pages in Steam (shim-l3's route point) and in Home,
  `ui.navigate` with the reviewed list of Steam pages, `steamWrites` and the plugin-callable list's
  first reviewed writes and registrations with `steam.callback` and the stand-ins' Register* handles,
  and `init.utcOffsets` for the stand-ins' local `Date`; then, from the owner's answers, one
  Bathysphere Quick Access tab, Steam's side menus closing, `Navigation.NavigateBack` and
  `CloseSideMenus`, and the anchor packs verified on the newest beta (#29).
- Step D1, the first downloadable version: a release workflow the owner starts makes a draft
  pre-release built in CI; the EnhancedGV fork (Featherwolf/EnhancedGV-Bathysphere, from EnhancedGV
  0.21.1) and what it needed from the platform (game-page sections through `definePlugin`, the app
  ctx of games not installed, the stand-ins' `navigator`, `requestAnimationFrame`, ref elements and
  `richText`); `bathys doctor --logs`; and the device checklist `docs/device-test.md`. Then, from the
  owner's answers: the release carries a test plugin (hostd's end-to-end Decky fork, with a page, a
  Steam event and a harmless write), and the fork's own CI packs with `bathys-plugin pack --decky`
  instead of making a Decky zip (#30). Then plugin secrets moved to the plugin: the fork makes its own
  draft release, with EnhancedGV's Hasheous key from its own secret, packed with the Bathysphere
  commit it pins, and Bathysphere's release holds no plugin key and no token into the fork.
- For fork developers: the porting guide `docs/porting-decky.md` and `bathys-port-check` (`tools/port-check`), which
  reports what a fork meets in Bathysphere with hostd's checks and shim-l3's paint budget.

In progress: Decky plugins drawn as they look on Decky (under Next), in steps: 2a, bathys-proto's checks of element
trees and plugin CSS and `element-components.json` (#42); 2b, hostd's wiring (#45: manifest `look`, `format:
"elements"`, the checks off the async runtime within a per-plugin budget, the document count, `ui.styles`, `ui.ref`,
`layout` and the `styles` and `ref` pushes), reviewed in six rounds and a check of round 6's fixes; 3, the stand-ins
(#46: element trees from the stand-ins, refs as records through `ui.ref` and `layout`, the renderer's `document`,
`ui.styles` for imported CSS and `document` stylesheets, measured on EnhancedGV, whose trees hostd accepts), with four
rounds of review fixed, the last three with hostd refusing a modal or host dialog again after the user dismissed one,
until a press; 4a, shim-l3 drawing element trees in Steam (Steam's components, plugin CSS, events with their tree's
`rev`, refs and modals), its `elements` point verified on Steam's real UI code and kept in the test packs, a developer
pack's paused by hostd (#47, review rounds 1 to 4 fixed); then 4b, the paint budget and its drops, the 100 ms frame backstop with hostd's look-off
switch, the host layer, menus through Steam's context menu, shim-l3 reporting where it draws, and the point switched
on in the shipped packs and allowed from developer packs; 5, the device test.

Next, in the order the owner agreed:
- The device test with the owner: a draft of the release workflow, the EnhancedGV fork's draft release
  (its `BATHYSPHERE_COMMIT` moved to the release's commit first) and `docs/device-test.md`, on Bazzite
  first, then SteamOS 3.7 or later and CachyOS; the owner tries EnhancedGV, then names more plugins to
  test. It covers what #28 could not try (the helper's hardened service under a real systemd: PAM,
  `systemd-run`, Bazzite's SELinux label), §10.2's budgets on the pinned Python, and EnhancedGV's
  section on Steam's game page, its dialogs and the Bathysphere Quick
  Access tab in Steam's real UI, which #29 and #30 checked against Steam's UI code only; and with the
  release's test plugin, #29's route pages (B going back, the focus hand-off, the bar's self-test and
  icon, the page's size), Steam's side menus closing, `Navigation.NavigateBack`, a Steam event and a Steam write.
  #30 lists EnhancedGV's open gaps: store data for non-Steam shortcuts, and no video `ended` event for
  its gallery.
- Decky plugins drawn as they look on Decky (the owner's call in the device test: identical, with CSS; SPEC §6.8
  and §6.9, specified in #41, where new plugins may choose this look too). The
  stand-ins hand the host each plugin's own elements, inline styles, class names and CSS, and Decky's components;
  in Steam, shim-l3 draws them with Steam's own components, the plugin's CSS checked (nothing loaded from the
  network) and kept to the plugin's own area, and full-screen views and popups go through the host. The first
  measure is EnhancedGV's game-page section on Decky: its rows, media gallery, fullscreen and patch notes.
- Themes, sounds and audio: CSS Loader and Audio Loader must work fully (the owner's requirement).
  After C3 their panels and pages work, but applying a theme or a sound pack needs host points (rules
  2 and 10): checked CSS applied to Steam's UI (`contributes.themes`, reserved in §3.2), checked sound
  files in place of Steam's UI sounds, and audio the host plays for plugins (`Audio` throws `ENOTSUP`,
  §5.6), which Audio Loader's menu music and the corpus's other audio plugins share. Their
  forks then hand these to the host instead of reaching into Steam: CSS Loader's backend drives
  Steam's debugger (127.0.0.1:8080) and serves 127.0.0.1:35821; Audio Loader patches Steam's
  `GamepadUIAudio` module.
- Lossless Scaling (decky-lsfg-vk). It copies a bundled Vulkan layer to `~/.local/lib` and
  `~/.local/share/vulkan/implicit_layer.d`, writes `~/.config/lsfg-vk/conf.toml` and a `~/lsfg`
  script, finds `Lossless.dll` in the Steam library, and asks for `~/lsfg %command%` as launch
  options. The sandbox reaches none of that. It needs the host to install a reviewed layer and turn
  it on per game through declared launch-option vars (§3.2), not a wrapper script.
- Media and services: plugins that play or fetch video from
  outside Steam's media hosts (YouTube in SDH-GameThemeMusic and gameview-music-deck), use
  WebSockets, control media players or audio devices over D-Bus or PipeWire (MusicControl's MPRIS,
  the volume and output plugins), or run local servers. Measure each group, then build host seams
  for them; what stays out is a genuine incompatibility with a stated reason.
- Measuring the corpus: run released Decky plugins (not source checkouts) and fix what fails
  (rule 12). #24 lists what C1's run found: `aiohttp.web`, `PATH` and `LD_LIBRARY_PATH`, and system
  libraries loaded through ctypes. #29 ranks the next plugin-callable entries by the plugins that
  call them (`Apps.RegisterForAppDetails` first) and lists the corpus's calls outside Steam's
  contract (`System.RegisterForOnSuspendRequest` and `System.RegisterForOnResumeFromSuspend`).
- Later: the developer approval process, the plugin template and developer documentation (#28:
  how to build C extensions for CPython 3.14 and glibc 2.40, since the release ships no pip), and
  a CI job that builds the pinned Python and runs the backend tests on it. From #29: fake-host's
  `ui.navigate` (the activation, `route.open`, Steam pages, `back` and `closeSideMenus`), a
  `steam.callback` hook in the SDK's `definePlugin`, and a way for a plugin whose consent
  came before host API 1.2.0 to be asked again (its writes and registrations are `EPERM` until an
  update or a reinstall).

Decisions waiting for the owner are listed under "Your calls" in each pull request, along with
#8's CPU limit and media worker.
