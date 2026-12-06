# Lean-review trial (owner request 2026-12-06) - read this first in a new session

Why: PR 254 (slice 3a) reached review round 8; owner: "I cannot allow these many reviews".

## The trial (running on slice 4, then 3c)
1. A reviewer (security) writes a must-test list from the plan BEFORE any code: .agents/handoffs/LIVE-s4-must-test-list.md (done).
2. Tester writes the tests, working WITH the reviewers in parallel to build the final list and tests (owner correction 2026-12-06: not in parallel with the developer). Brief: `just test-brief LIVE-and-base-webapp --slice 4` + the draft list; `just slice-ready` first.
3. Only when the tests and final list are agreed does dev-data start: it builds the code against the tester's tests (`just take-tests`). The developer does NOT start before that.
4. Reviewers check ONCE at the end; the tester's tests are reviewed on 3c.
5. Measure: what the list caught vs what later reviews found; rounds used. Report to owner.

## Proposals still to ask the owner (one at a time, his approval needed)
- Let "APPROVE WITH MINORS" pass under the backlog policy.
- Do not count docs-only or nit-only rounds.
- Lower line cap for sensitive-path slices.

## Open items
- PR 254: quant must re-save plain APPROVE (QUAN-254-7 ruled `defer: slice 3c (ac31_paces_calls_to_config_rate)`); tester re-checks tests-core at 091ddc2; plan OK must be asked as `plan:LIVE`; then tech lead `just approve 254`, then `just ship 254`.
- Slice 3b built on feat/LIVE-s3b-kite-retry; `just catch-up` after 254 merges. Tech lead must rule on the paused-time vs wiremock flake risk before 3c.
- Slice 6 checklist; slice 8 needs owner input O13 (Kite quote rate limit).

## Owner's refined design (2026-12-06, supersedes steps 2-4 above where they differ)
- Testers and reviewers build the tests TOGETHER and review them as they go; only when all approve is the set shared with the developer.
- The same agents stay on call for the developer's questions during the build.
- When the developer is ready, the same reviewers review the code and report pass/fail; the developer fixes; repeat. Fast path, few PR rounds.
- Kit gap: agents cannot message each other (only via the manager), so "working together" needs a shared file or a team feature.

## Kit recommendation (owner, 2026-12-06: "very very imp")
Section 10 of .agents/recommendations.md holds the proposal. After the slice 4 trial, add the results there
(rounds per PR, list-vs-review findings) and tell the owner. Owner chose: write it after the trial.

## Owner instruction (2026-12-06): write the trial recommendation AFTER SLICE 3b, with numbers
Not after slice 4. Numbers to include: review rounds per PR (3a baseline = 8), findings the must-test list caught vs findings later reviews found, lines/time per round. Add to section 10 of .agents/recommendations.md and tell the owner. Also still to add there: `just deferred LIVE` (27 findings "not in the feature record", blocks `just promote`), kit shortcut to update a PR branch behind develop, worktree-removal limits.
