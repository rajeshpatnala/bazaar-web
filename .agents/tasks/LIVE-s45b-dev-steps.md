# LIVE slice 45b: developer steps (tech lead, 2026-12-01)

Developer: dev-ui (continue the 45b developer, worktree .claude/worktrees/agent-a8de387beac9f633d).
slice-ready 45b: ready (L1 answered; no code change needed for L1).

## Size: one PR is not possible
Branch now: 303 production + 451 dev test lines = 528 counted. With the tester's 872 test lines taken
(`just take-tests`, required because parallel_tests = on) it is about 960 counted. Cap 400 (owner rule, pre-pr refuses).
Split into three PRs, in this order, each <= 400 counted:

| PR | branch | content | ACs | approx counted |
|---|---|---|---|---|
| 1 | feat/LIVE-s45b-demo-data (rework) | approve override (commit 54efbb8) + `data/safety.ts` kill switch + alarm, handlers for approve/killswitch/alarms only; ideas, overview, approvals and preview stay on the mock handlers | AC-462, AC-463, AC-458 kill-switch and alarm part | ~300 |
| 2 | feat/LIVE-s45d-demo-ideas | `data/ideas.ts`, `data/time.ts`, preview in `data/approvals.ts`, ideas and paper-preview handlers | AC-458 ideas and preview, AC-459 | ~260 |
| 3 | feat/LIVE-s45e-demo-overview | `data/overview.ts`, approvals list, money walker over every demo body, outside-source check over all `demo/data` files | AC-458 overview and approvals list, AC-464 | ~200 |

## Decisions for PR 1 (tech lead, 2026-12-01, on 955f501)
- Serve `GET /api/v1/approvals` in 45b: ONE fixed pending row (RELIANCE, buy, qty 8, times from `istAt` offsets),
  typed `S["ApprovalListDto"]`, about 12 lines in `data/approvals.ts`. 45e adds the near-expiry row and the
  first-read stamping. This makes the 2 failing ac462 tests and 45d's ac459 read work.
- Accept `data/time.ts` in PR 1 (safety.ts imports `istAt`).
- Reject the developer's `network.acceptance.test.ts` edit: take the tester's a9a73c1 version as is (it conflicts
  otherwise, and the tester owns the file).
- Size budget: about 155 production + 232 tester-test counted = about 390 of 400. To stay under it, drop
  `killswitch.test.tsx` lines the tester's tests already cover. Run `just pre-pr` and read its size line; past 400,
  stop and tell the manager.

## Steps
0. Slices 45d and 45e are in the plan table with answered checklists (owner kept the 400 cap, 2026-12-01). Blocked
   until a tester re-cuts test/LIVE-s45b-acceptance into three branches named
   test/LIVE-and-base-webapp-s45b-acceptance, -s45d-acceptance and -s45e-acceptance (`just take-tests` finds only that
   form), moving whole
   `it` blocks by the AC they test, adding no new assertions. Put shared helpers in `web/src/demo/test/` (counted at half).
1. Rebase on develop (1 behind). Drop the developer tests the tester's tests duplicate by name
   (money walker, covers_every_state, preview_matches_idea, text_makes_no_claims, no_outside_source,
   kill_switch_keeps_state, kill_switch_edges, kill_reason_escaped, kill_state_memory_only, approve_says_nothing_recorded,
   approve_leaves_list_unchanged). Keep the unique ones: release phrase equals config/risk.toml, unknown idea has no
   preview, stale idea can be reviewed but not approved, walker rejects other precision.
2. PR 1: `just take-tests` (45b), make them pass, `just pre-pr`, open. Then PR 2 and PR 3 the same way, each from develop
   after the previous one merges (or early start on it).
3. Each PR keeps every `/api` route answered (AC-451): remove a `web/src/mocks` handler list from `demo/handlers.ts` only
   in the PR that replaces it.
Verify: T0 + T1 per PR. Handoff: "checklists: bz-web-ui Checklist, bz-security Checklist; self-check: ...".
