<!-- SPDX-License-Identifier: GPL-2.0-or-later -->
# Governance

## Maintainers

`maintainers.json` on the default branch lists the catalog maintainers by GitHub login. The
pipeline reads it from there, never from a pull request:

- `ci/governance.sh author <login>` decides whether a pull request may go through the submission
  pipeline;
- `ci/gh-approver.sh` accepts a release or revocation approval only from a listed maintainer.

Keep the required reviewers of the `release` and `llm-review` environments in step with the file.
A maintainer is added or removed by a pull request to `maintainers.json`, approved by another
maintainer when there is one. A maintainer who leaves is also removed from the environments'
reviewers and from the repository. If they held a root token, it is rotated out (KEY-CEREMONY.md).

## One maintainer and two

SPEC §9.3: **public submissions open only when a second maintainer exists.**

| | one maintainer | two or more |
|---|---|---|
| who may submit | the maintainer only (`governance.sh author` refuses others) | anyone |
| who approves a release | the maintainer (self-review allowed: there is nobody else) | a maintainer other than the one who started the run (environment "Prevent self-review", checked again by `gh-approver.sh`) |
| a maintainer's own plugin | approved by themselves, and their review notes say so | approved by another maintainer |
| LLM review | optional per run | `llm-review` requires a reviewer |

The switch is automatic: adding the second maintainer to `maintainers.json` opens public
submissions. Before merging that change, turn on "Prevent self-review" for `release` and add both
as required reviewers. Review the draft STORE-TERMS.md and publish it with the catalog's contact
for reports.

## Decisions

- **Approving a plugin** means a maintainer has read the trusted review's report, the permission
  table and every high or critical finding, and is satisfied the plugin does what its description
  says. A model's recommendation is advice. A finding the approver accepts needs `allow_findings`
  and a sentence on the pull request saying why.
- **Declining** is a comment on the pull request with the reason. Authors may answer and update.
  A second decline on the same grounds closes the request.
- **Revoking** is for malware, undisclosed data collection, broken security, legal takedowns, or
  an author's own request. Use `disable` unless the installed files themselves are harmful
  (`uninstall`). Each revocation's reason is shown to users, so keep it factual. Revocation is
  never used to settle disputes with authors.
- **Host changes are not catalog decisions.** Additions to `launch-vars.json` and
  `plugin-callable.json` are Bathysphere host changes, reviewed by a maintainer in the Bathysphere
  repository, never through this pipeline (SPEC §9.3). A plugin that needs one waits for that host
  release.
- **Conflicts of interest**: with two or more maintainers, nobody approves a plugin they wrote,
  sponsor or are paid for.

## Transparency

The `published` branch history is the record of every signing, and the commit messages name each
approver. Package metadata carries `review.approvedBy`, `review.date`, `review.reportTarget` and
`sourceCommit` (SPEC §9.1). Key ceremonies are recorded in the repository (KEY-CEREMONY.md
"The record"). Changes to the pipeline (`ci/`, workflows, pins, `maintainers.json`) go through
pull requests that a code owner reviews.
