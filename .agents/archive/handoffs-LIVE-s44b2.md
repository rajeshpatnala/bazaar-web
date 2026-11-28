# LIVE-s44b part 2: hotkey and pinned bar (fresh dev-ui)

## State
- Part 1 is merged: PR 210 (db5b26d on develop): stale reading shows UNKNOWN, "cannot reach" alert clears.
- Local, unpushed branch `feat/LIVE-s44b2-killswitch-hotkey` (commits 6bf3226, 4b50d0b; 361 changed lines)
  holds AC44b-1 and AC44b-2. It is stacked on the old part 1: move only those two commits onto develop
  (expect a conflict in `web/src/features/safety/KillSwitchPanel.tsx`; PR 210 added `useKillSwitchView.ts`).
- Criteria and reject-if: `.agents/plans/ROADMAP.md` row 44 (line 157) and AC44b-1, AC44b-2 (lines 192-193).
- Owner decisions: Ctrl+Shift+K (also while typing; opens the confirm only); one slim pinned bar, nothing else pinned.

## Still required in part 2
- RISK-210-5 (risk-guardian vetoes without it): derive "sending" inside `useKillSwitchView`
  (`useIsMutating` with a mutation key) and share one state-to-tag map, so the bar can never show OFF
  while the panel shows UNKNOWN "Sending". Details: `.agents/reviews/LIVE/pr-210/risk.md`.
- RISK-210-4 follow-up: repeat the "old reading" test against the pinned bar (see the F13 record).
- CR-210-5: the F13 record's follow-up line also names RISK-210-5.

## Size
361 lines are already used, so these additions will likely pass the 400 changed-line stop. If so, open two PRs:
first hotkey + dialog stacking (AC44b-1), then the pinned bar with the items above (AC44b-2). Open only the
first now and report what is left.

## Earlier major findings in this area (do not repeat)
- CR-194-1: the 10 s time limits had no tests.
- RISK-194-1: SessionGate dropped the kill switch panel when a later probe failed.
- RISK-194-2: a guard test was loosened.
- PR 210 had no major findings.

## For T2, not provable here
Firefox may keep Ctrl+Shift+K for itself; the pinned bar layout (narrow, 720 px) is not checked in a real browser.
