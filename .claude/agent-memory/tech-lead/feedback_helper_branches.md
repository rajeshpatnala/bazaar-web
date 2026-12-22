---
name: helper-branches
description: helper branches (fix-round or pre-pr helpers) break merge-check; record-only commits after review still need security/risk/quant re-checks
metadata:
  type: feedback
---

On PR 396 (2026-12-18) these went wrong:
- A fix-round helper branch (`fix/F9E-396-3-table-gone`) fast-forwarded into the PR left its tip inside the PR
  but not in develop. merge-check "started-early slice caught up" then fails. `just catch-up` does nothing here: it
  only works for `--after` starts. Removing the ref needs the owner's OK, because owner rule says never delete branches.
- A pre-pr run on a helper branch is recorded under that helper's ref, not the PR's. Run it on the PR branch itself,
  at the final head.
- carry-forward is code/test reviewers only, and only for lines cited by fix-now minor/nit findings. A new
  docs/features line after the review makes every review stale. `just envelope <pr>` re-checks code and quant in one call;
  security (on an over-size PR), risk and the tester re-check with their own agents.

- PR 401 (2026-12-18): same failure from earlier drafts named without the `-s<slice>` mark (`feat/F9E-evidence-16b1-verdict`,
  `fix/16b1-round`). early_checks (kit.py ~9800) skips only same-slice drafts named `<type>/<work>-s<slice>...` with no
  open PR, and refs whose prefix isn't a commit type (`keep/`, `archive/`). Rebase voids every review (own_changes_since).
  Only route: owner OK to rename into `archive/` (precedent Q324), question in `.agents/q401.txt`.

- PR 413 (2026-12-21): "carries feat/F10-slice10-s5a3b-refuse-buys-ledger-block" came from a LOCAL draft (no PR) whose
  .git/config still had `kitAfter` (started early on 5a3b1, merged as #412); stacked_on(draft) makes early_checks treat
  it as another slice, not a skippable draft. Cheapest route: rename the draft to `archive/...` (`git branch -m`, config
  moves with it): PR branch untouched, reviews stay fresh, no force-push. A rebuild + force-push voids every review.

**Why:** each of these cost a merge-check round.
**How to apply:** fix rounds commit straight onto the PR branch. Put the record line in before the last review round.
Related: [[split-keeps-reviews]], [[verdict-gate]].
