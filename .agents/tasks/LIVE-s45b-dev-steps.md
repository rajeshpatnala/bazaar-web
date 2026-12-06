# LIVE slice 45b: developer steps (tech lead, 2026-12-01; updated 2026-12-04 for owner Q21)

Developer: a FRESH dev-ui in worktree .claude/worktrees/agent-aa473ade293d69c4e, on local branch
`feat/LIVE-s45b-demo-data` at b26ed33 (not pushed). Earlier worktree agent-a8de387beac9f633d is history only.
Plan id for kit commands: `LIVE-and-base-webapp` (the short id `LIVE` does not find the plan's owner OK).

## Folder rename (owner Q21, 2026-12-04)
The demo values folder `web/src/demo/data/` becomes `web/src/demo/samples/`. The owner's read rule for `data/` stays
as it is and also matched the old code folder, so that folder could not be read. Same file names inside
(`samples/safety.ts`, `samples/approvals.ts`, `samples/time.ts`; later `samples/ideas.ts`, `samples/overview.ts`).

How, within permissions:
1. One Bash call from the worktree root: `git mv web/src/demo/data web/src/demo/samples` (a move, no file is read).
2. Commit it alone: `refactor(web): move demo values to web/src/demo/samples (LIVE s45b)`.
3. Fix the imports outside the folder: `web/src/demo/handlers.ts` lines 13-14 and `web/src/demo/killswitch.test.tsx`
   line 4 (`./data/...` -> `./samples/...`). Then `git diff` and Read work on the new path as usual.
If step 1 (or any read of the new path) is refused: stop, report the exact refusal to the manager, and do NOT read
or copy the files another way (no `git show`, `git cat-file`, `cat`, globs, other worktrees). The fallback is the
owner running step 1 and 2 themselves.

## Test branches (tester-owned; a tester edits them, the developer never does)
- test/LIVE-and-base-webapp-s45b-acceptance: names no old path; no change.
- test/LIVE-and-base-webapp-s45d-acceptance: `web/src/demo/ideas.acceptance.test.ts` lines 22, 24 read
  `src/demo/data` -> `src/demo/samples`. Needed before 45d's `just take-tests`.
- test/LIVE-and-base-webapp-s45e-acceptance: `web/src/demo/overview.acceptance.test.ts` line 231 `dir` ->
  `src/demo/samples`. Keep line 272 (`../../../../data/bars.json`: the owner-data path the check must refuse).
- Path only: no assertion added or changed. test/LIVE-s45b-acceptance and feat/LIVE-s45b-demo-data-full stay as history.

## Earlier findings a fresh developer must know (owner rule: fresh developer handoff)
- SEC-219-1 / AC-462: demo approve never says a paper order was recorded; status "rejected", fixed message.
- AC-463 (L1 ruling): demo kill switch mirrors the real route's codes and fields; state in module memory only.
- B-CR-196-4 / AC-464: no fetch, URL, `import.meta.glob` or owner-data path in demo values; money as 2-decimal strings.
- B-RISK-211-1: n/a here (no dialog or focus code; AC-457 no feature code change).
- UI waits target text only the awaited state renders, never "DEMO" or the dialog's own copy.

## Size: three PRs, each <= 400 counted (owner kept the cap, 2026-12-01)
| PR | branch | content | ACs | approx counted |
|---|---|---|---|---|
| 1 | feat/LIVE-s45b-demo-data | rename, approve override (54efbb8), `samples/safety.ts` kill switch + alarm, `samples/time.ts`, one-row approvals list; handlers for approve/killswitch/alarms/approvals | AC-462, AC-463, AC-458 kill-switch and alarm part | ~300 (rename lines count as moves) |
| 2 | feat/LIVE-s45d-demo-ideas | `samples/ideas.ts`, preview in `samples/approvals.ts`, ideas and paper-preview handlers | AC-458 ideas and preview, AC-459 | ~260 |
| 3 | feat/LIVE-s45e-demo-overview | `samples/overview.ts`, full approvals list, money walker over every demo body, outside-source check over every `demo/samples` file | AC-458 overview and approvals list, AC-464 | ~200 |

## Decisions for PR 1 (tech lead, 2026-12-01, on 955f501; still hold)
- `GET /api/v1/approvals`: ONE fixed pending row (RELIANCE, buy, qty 8, times from `istAt` offsets), typed
  `S["ApprovalListDto"]`, about 12 lines in `samples/approvals.ts`; 45e adds the near-expiry row and first-read stamping.
- `samples/time.ts` lands in PR 1 (safety.ts imports `istAt`).
- `network.acceptance.test.ts`: take the tester's version as is; the developer does not edit it.
- Drop developer tests the tester's tests duplicate by name; keep the unique ones (release phrase equals
  config/risk.toml, unknown idea has no preview, stale idea can be reviewed but not approved, walker rejects other precision).

## Steps
0. Wait for `just slice-ready LIVE-and-base-webapp --slice 45b` = ready (needs the owner's plan OK after the rename edit).
1. Rename as above (own commit). Rebase on develop.
2. `just take-tests` (45b), make them pass, `just pre-pr`; read its size line; past 400 counted, stop and tell the manager.
3. PR 2 and PR 3 the same way from develop after the previous merges (or early start), each after its test branch has the path fix.
4. Each PR keeps every `/api` route answered (AC-451): remove a `web/src/mocks` handler list from `demo/handlers.ts`
   only in the PR that replaces it.
Verify: T0 + T1 per PR. Handoff: "checklists: bz-web-ui Checklist, bz-security Checklist; self-check: ...".

## Follow-up (manager, 2026-12-04)
- 45e must change web/src/demo/approve.acceptance.test.ts line 43 from one approval row to two (tester commit 3839c41 pins toHaveLength(1) for 45b).
