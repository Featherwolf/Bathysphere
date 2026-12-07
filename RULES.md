# Rules

The non-negotiables for developing Bathysphere. When a plan, a review, a request or a plugin's
needs disagree with them, these win. They change only by an edit to this file.

## What Bathysphere is for

1. Plugin logic runs in the host's sandbox (SPEC §5), never inside Steam and never as root. Root
   work is a declared action of a reviewed type (§12) that a small privileged helper runs after an
   administrator approves it in Home, which describes it in plain words; hardware goes through a
   Hw1 provider (§11).
2. Plugins describe UI as data the host checks and draws: §6 trees, and for plugins that choose
   them, inside Steam, element trees and plugin CSS (§6.8, §6.9) kept to the plugin's own area. No
   plugin code or React runs in Steam's UI.
3. Each feature uses the most stable layer that can deliver it: L0, then L1, L2, L3 (§0). In-Steam
   code uses only the seams in §7; anything else is an L3 point, quarantined and health-gated.
4. A plugin can do only what its manifest declares and the user consented to; widening a
   permission asks again (§3.3). Network access follows §5.4.
5. No telemetry. Reports are redacted (§10.1, PRIVACY.md).
6. A Steam update may pause an L3 point. It must never break the host, Steam or another plugin.
7. Catalog plugins are open source: an OSI-approved licence, public source that the catalog builds
   from, and no closed binaries or deliberately obfuscated code. What a user installs in developer
   mode is their own choice.

## Decky compatibility

8. Decky plugins run with their full features and as few changes by their developers as possible:
   their React frontends and Python backends run in the sandbox, with Decky's APIs provided by
   the host. Whatever the platform needs for that gets built. A plugin changes only where it
   meets a genuine incompatibility with rules 1–7, and the porting report says what to change.
   Bathysphere versions of plugins are forks, and a fork keeps its plugin's licence and notices.
9. Decky's interfaces are reimplemented from their public definitions (names, signatures,
   constants), never by copying Decky's code: decky-loader is GPL-2.0, @decky/ui and @decky/api
   are LGPL-2.1. The plugin template's `decky.pyi` (BSD-3-Clause) may be used with its notice.
   "Decky" names only what Bathysphere is compatible with; the project is not affiliated with
   Steam Deck Homebrew.
10. Steam's internals are reached only through reviewed seams: SteamClient functions on the
    plugin-callable list, and host points for the common UI patches (game page, Quick Access,
    library menu, routes). Arbitrary patching of Steam's UI is not offered.
11. Compatibility never costs speed: each compatibility layer has a measured latency budget, and a
    test fails when it is exceeded.
12. It is measured: the share of plugins in Decky's plugin database that run, and the share of
    their features that work, unchanged. A change made for porting names the plugins it unblocks.

## Code

13. Fewest lines that do the job. Of two edits that do the same thing, take the shorter. No
    speculative options, layers or abstractions; delete dead code instead of keeping it.
14. Every fix comes with a test that fails without it. A failing test is fixed at its cause, never
    skipped or loosened.
15. The spec (docs/spec/SPEC.md) changes with the code. Generated schemas and fixtures are
    regenerated, never edited by hand.
16. One reviewer per change. The sandbox, broker, consent, egress, store signatures and hardware
    guards also get an adversarial review.
17. Licences follow LICENSING.md; every new source file starts with an SPDX line.

## Process

18. Commits are authored by Featherwolf, without AI trailers. No model names in commits, pull
    requests or code.
19. Changes reach main through pull requests the owner merges, unless the owner says otherwise.
    Nothing is posted publicly and nobody is contacted on the project's behalf.
20. Between milestones, run the tests of what changed; run everything at the end of a wave.
