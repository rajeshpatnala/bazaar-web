---
name: lean-review-trial
description: Owner-requested trial (2026-12-06) of reviewer-written must-test lists before coding, to cut review rounds; details in .agents/handoffs/review-lean-trial.md
metadata:
  type: project
---

Owner wants fewer review rounds (PR 254 hit round 8). Trial started on slice 4: security reviewer writes a must-test list, tester writes tests from it, developer builds against them, reviewers check once.

Order (owner corrected 2026-12-06): tester writes tests together with reviewers (parallel to each other) to build the final list; only then the developer starts. Never run the developer in parallel with the tester.

Refined 2026-12-06: testers and reviewers build the tests together and review as they go; only when all approve do they go to the developer; the same agents stay on call for developer questions, then review the code (pass/fail) and the developer fixes.

**Why:** owner said "i cannot allow these many reviews" and would not wait for slice 8.

**How to apply:** read .agents/handoffs/review-lean-trial.md at session start; keep reviews minimal; report list-vs-review findings to the owner. Pending owner proposals are listed there.

Owner 2026-12-06: write the kit recommendation with numbers after slice 3b (not slice 4, not 3c). Numbers: rounds per PR (3a = 8), list-caught vs review-found findings.
