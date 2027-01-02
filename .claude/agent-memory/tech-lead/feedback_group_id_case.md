---
name: group-id-case
description: kit fingerprints include the review path case; use the branch's casing (KIT, not kit) for backlog --set and pre-pr --feature; zsh loops don't word-split
metadata:
  type: feedback
---

Use the exact casing merge-check uses for a group id (the branch's, e.g. `KIT` for fix/KIT-...), not the folder's `kit`.
**Why:** on 2027-01-02, `backlog kit --set` and `pre-pr --feature kit` for PR 438 wrote files that merge-check (reading `reviews/KIT/...`) flagged as "written or changed by hand" / "not written by just pre-pr". Redoing them with `KIT` fixed it. Also in zsh, `set -- $x` in a for-loop does not word-split, so a loop sent one arg and `backlog --set` printed usage; that looked like a kit gap but wasn't.
**How to apply:** match the merge-check path's casing; run `--set` calls one per line, not through a `set -- $x` loop. A branch with no slice number: add `(slice N)` criteria to its plan and run `just pre-pr --branch <b> --feature <ID> --slice N`. See [[review-file-edits]].
