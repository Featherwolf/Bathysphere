# Rules

The non-negotiables for developing Bathysphere. When a plan, a review, a request or a plugin's
needs disagree with them, these win. They change only by an edit to this file.

## What Bathysphere is for

1. Plugin logic runs in the host's sandbox (SPEC §5), never inside Steam and never as root. Root
   work is an instruction card the user runs, or an unprivileged helper behind a declared
   interface (Hw1, §11).
2. Plugins describe UI as declarative trees (§6) and the host draws them. No plugin code, React or
   DOM goes into Steam's UI.
3. Each feature uses the most stable layer that can deliver it: L0, then L1, L2, L3 (§0). In-Steam
   code uses only the seams in §7; anything else is an L3 point, quarantined and health-gated.
4. A plugin can do only what its manifest declares and the user consented to; widening a
   permission asks again (§3.3). Network access follows §5.4.
5. No telemetry. Reports are redacted (§10.1, PRIVACY.md).
6. A Steam update may pause an L3 point. It must never break the host, Steam or another plugin.

## Decky compatibility

7. Compatibility comes from the codemod, the SDK and host features that fit rules 1–6. A Decky API
   that cannot fit them gets no equivalent; the porting report says what to do instead. Never
   loosen the sandbox, consent or the layers to make a port work.
8. It is measured: the share of plugins in Decky's plugin database that convert, build and render.
   A change made for porting names the plugins it unblocks.

## Code

9. Fewest lines that do the job. Of two edits that do the same thing, take the shorter. No
   speculative options, layers or abstractions; delete dead code instead of keeping it.
10. Every fix comes with a test that fails without it. A failing test is fixed at its cause, never
    skipped or loosened.
11. The spec (docs/spec/SPEC.md) changes with the code. Generated schemas and fixtures are
    regenerated, never edited by hand.
12. One reviewer per change. The sandbox, broker, consent, egress, store signatures and hardware
    guards also get an adversarial review.
13. Licences follow LICENSING.md; every new source file starts with an SPDX line.

## Process

14. Commits are authored by Featherwolf, without AI trailers. No model names in commits, pull
    requests or code.
15. Changes reach main through pull requests the owner merges, unless the owner says otherwise.
    Nothing is posted publicly and nobody is contacted on the project's behalf.
16. Between milestones, run the tests of what changed; run everything at the end of a wave.
