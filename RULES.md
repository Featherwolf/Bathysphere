# Rules

The non-negotiables for developing Bathysphere. When a plan, a review, a request or a plugin's
needs disagree with them, these win. They change only by an edit to this file.

## What Bathysphere is for

1. Plugin logic runs in the host's sandbox (SPEC §5), never inside Steam and never as root. Root
   work is a declared action that a small privileged helper runs after the user approves it, with
   the exact command shown, on first use; hardware goes through a Hw1 provider (§11).
2. Plugins describe UI as declarative trees (§6) and the host draws them. No plugin code, React or
   DOM goes into Steam's UI.
3. Each feature uses the most stable layer that can deliver it: L0, then L1, L2, L3 (§0). In-Steam
   code uses only the seams in §7; anything else is an L3 point, quarantined and health-gated.
4. A plugin can do only what its manifest declares and the user consented to; widening a
   permission asks again (§3.3). Network access follows §5.4.
5. No telemetry. Reports are redacted (§10.1, PRIVACY.md).
6. A Steam update may pause an L3 point. It must never break the host, Steam or another plugin.

## Decky compatibility

7. Decky plugins run with their full features and as few changes by their developers as possible:
   their React frontends and Python backends run in the sandbox, with Decky's APIs provided by
   the host. Whatever the platform needs for that gets built. A plugin changes only where it
   meets a genuine incompatibility with rules 1–6, and the porting report says what to change.
   Bathysphere versions of plugins are forks.
8. Steam's internals are reached only through reviewed seams: SteamClient functions on the
   plugin-callable list, and host points for the common UI patches (game page, Quick Access,
   library menu, routes). Arbitrary patching of Steam's UI is not offered.
9. Compatibility never costs speed: each compatibility layer has a measured latency budget, and a
   test fails when it is exceeded.
10. It is measured: the share of plugins in Decky's plugin database that run, and the share of
    their features that work, unchanged. A change made for porting names the plugins it unblocks.

## Code

11. Fewest lines that do the job. Of two edits that do the same thing, take the shorter. No
    speculative options, layers or abstractions; delete dead code instead of keeping it.
12. Every fix comes with a test that fails without it. A failing test is fixed at its cause, never
    skipped or loosened.
13. The spec (docs/spec/SPEC.md) changes with the code. Generated schemas and fixtures are
    regenerated, never edited by hand.
14. One reviewer per change. The sandbox, broker, consent, egress, store signatures and hardware
    guards also get an adversarial review.
15. Licences follow LICENSING.md; every new source file starts with an SPDX line.

## Process

16. Commits are authored by Featherwolf, without AI trailers. No model names in commits, pull
    requests or code.
17. Changes reach main through pull requests the owner merges, unless the owner says otherwise.
    Nothing is posted publicly and nobody is contacted on the project's behalf.
18. Between milestones, run the tests of what changed; run everything at the end of a wave.
