---
name: size-cap-no-waiver
description: pre-pr hard-refuses a PR over max_slice_changed_lines; the kit has no tech-lead size waiver - only an owner-approved team.md change or a split
metadata:
  type: feedback
---

kit.py pre_pr (~1857): `counted > cap` prints FIX FIRST and merge-check then fails "pre-PR check passed". There is no
waiver, decision or approval that bypasses it; the cap comes only from team.md max_slice_changed_lines /
risky_slice_max_lines (both 520 on 2026-12-10). Team settings are the owner's.

**Why:** 2026-12-10 PR 280 (582 lines, finished): manager asked for a sanctioned waiver; none exists.
**How to apply:** draft one owner question (raise the cap once for this PR and restore it after merge, or split it),
check it with ask-check, and hand it to the manager. Also: `just decide` refuses even `reject:` on RG-/SEC- ids, not
only defers. See [[safety-defer-needs-owner]].
Caps later 400/300 (team.md, 2026-12-10). Counted = production + developer test lines at half; tester-branch test files
are free (`tester_files`). Moving tests out makes pre-pr FIX FIRST (AC untested), so split the production code instead:
4b (504) -> 4c inert private disk steps + their in-crate failure tests (new AC-48, `expect(dead_code)` until used) and
4b the store on top, keeping 4b's id, tester branch and signed list (brief `.agents/handoffs/LIVE-s4b-split.md`).
2026-12-12 (PR 335, 11a1): manager reported "696 > 400" but that is the envelope header figure (tester files
included); dry-run at the local ref passed the gate (~300 real). Check first: `just pre-pr --feature LIVE --branch
<local feat branch> --slice <n> --dry-run` - envelope printed = size OK. Local ref can lag origin (fix pushed
elsewhere); pre-pr reads the local ref, never `--branch origin/...` (fails on plan id).
2026-12-12 (PR 339): FIX FIRST "691 > 300" came from running pre-pr on a `worktree-agent-*` branch: the kit finds
the tester branch from the head's NAME, so tester files counted as developer lines. Fix: `git branch fix/<slice>-rN
<head sha>` and run pre-pr on that name (same head, size gate passed). Also: `just backlog --set` inside a zsh
for-loop with `set --` failed every call; run one command per item.
2026-12-12 (F9E 15b0, 363 > 300): all of `crates/cli/**` is a risk-guardian glob, so every cli slice gets the 300 cap
even with live path "no". A ~260 production estimate leaves no room for the developer's unit tests (at half). Fix was
the inert-first split again (15b0c: helpers + their unit tests, `expect(dead_code)`); the 15b0 row edit kept its signed
test list AGREED and slice-ready passed with no HELD.
