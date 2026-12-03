# Contributing

Thanks for helping. A few rules keep the project healthy and legally clean. The platform's
non-negotiables are in [RULES.md](RULES.md).

## Developer Certificate of Origin

Every commit must be signed off (`git commit -s`), which certifies the Developer Certificate of
Origin 1.1 (https://developercertificate.org/): you wrote the change, or otherwise have the right to
submit it under the licence of the directory it touches (see `LICENSING.md`).

## AI-assisted contributions

Welcome. Code is judged by what it does, not by who or what wrote it. You are still responsible for
every line you submit: understand it, test it, and sign off on it.

## Before you open a pull request

- The tests of what you changed pass. Every suite (`cargo test --workspace`, `npm test --workspaces`,
  `python3 -m pytest tools`) runs at the end of each wave.
- New source files start with an SPDX licence line.
- In-Steam code (`packages/shim*`) passes `tools/compat-ci` lint: L2 code may use only the stable
  seams listed in `docs/spec/SPEC.md`; anything else lives in `packages/shim-l3`.
- Reviews follow [RULES.md](RULES.md): one reviewer per change, plus an adversarial review for the
  sandbox, broker, consent, egress, store signatures and hardware guards.

## Conduct

Be kind and assume good faith. Harassment, discrimination or personal attacks are not tolerated, and
maintainers may remove comments, commits or contributors that break this.
