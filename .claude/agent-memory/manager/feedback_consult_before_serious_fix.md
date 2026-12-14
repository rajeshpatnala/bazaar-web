---
name: consult-before-serious-fix
description: Owner agreed to try, on the next few serious review findings, a fix plan checked by the finding reviewer before the developer codes
metadata:
  type: feedback
---

For a serious (major/high or safety) review finding: developer writes a short fix plan (what changes, what else it affects) in a shared note; the reviewer who raised it checks it and names the proving tests; then the developer codes; the same reviewer checks once. Skip for minor/nit notes. Reviewer never edits code; manager relays.

**Why:** owner asked (2026-12-11) why PRs still take 3-5+ review rounds; one cause was fixes creating new problems. He agreed to this trial ("yeah, this is better"). It is a trial, not a standing owner rule.

**How to apply:** use it in the next few serious fix rounds, then report rounds for those PRs against the 2.5 average since the limits change (goal below 1.5). See [[first-pass-quality]].
