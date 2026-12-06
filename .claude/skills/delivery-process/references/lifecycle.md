# Lifecycle steps (moved from delivery-process §3 to keep the manager's every-step text short)

## Lifecycle steps
```
1 Intake    lane + size + estimate; `just budget-task <id>`
2 Plan      S: manager brief. M/L: tech lead, ONE plan file (L adds slices) incl. feature record draft.
            Architect only for new services/stores, cross-cutting or irreversible choices. Criteria have ids
            (AC-n); live-path slices get a pre-mortem from risk/quant, written as criteria
3 Approve   plan summary + `just budget-check` to the user (if plan approval = yes)
4 Build     Tech lead fills the slice checklist (`just slice-checklist <id> --slice <n> --write`), manager runs
            `just slice-ready` before launching (sent back if a line is unanswered). M: one developer, continued.
            L: one developer per independent slice. A slice that depends on one still in review may start early
            once that one passed its pre-PR check (`early_start`; `new-branch --after`, then `just catch-up` after
            the merge). Tests first (`tests_first = team`): BEFORE the developer, `just test-list open`, then the
            tester (`just test-brief`) and the slice's reviewers build the must-test list and the tests together in
            that one file and each signs (`just test-list sign`); the developer is launched only once
            `just test-list status` says AGREED (the launch hook checks), takes the tests (`just take-tests`) and
            asks questions in the same file. Never developer and tester at the same time. T0+T1 per step (§4). Before the PR the developer runs
            `just pre-pr` (one call against the criteria); FIX FIRST -> fix, then rerun; the PASS line goes in the
            PR description and merge-check requires it
5 Review    `just next` says what each open PR needs. Small PR -> `just envelope <pr>` first: every required
            review in one tool-free call, findings written to the usual files (re-reviews too). Exit 4 (can't
            run here) -> one `combined-reviewer` with the prompt it prints. Exit 3 or a big PR -> launch
            exactly the reviewers `review-plan` names, ALL IN ONE MESSAGE (in parallel, each fresh, each with
            the path `review-pack` prints), so they come back together; in the background, `just review-wait
            <pr>` wakes you once. Risk/safety reviewers marked `envelope: false` always review their own
            paths. Docs-only PRs: `light`. The tester still runs when required. With tests first, the SAME
            reviewers who signed the tests review the code once: pass or fail against the agreed tests and plan;
            the agreed tests are not reviewed again unless the developer changed them
6 Triage    `just triage <id> --ref <pr-N|branch>` applies the defaults (`just docs "triage defaults table"`) and approves only once every
            required review is in. The tech lead only for what it lists under "needs tech lead"
7 Fix loop  `just fix-list <pr>` IS the developer's prompt (only the fix-now findings + the fix-round rules);
            continue the SAME developer. Round 2+: `just fix-scope <pr>`, then only reviewers with open items
            re-check (fixes-only when review_rounds = fixes-only); a round with only minor/nit left from
            code/domain reviewers is closed by the tech lead reading the fix diff and `just verify-fixes`
8 Verify    after the last slice: ONE tester runs T2 for the whole feature
9 Merge     approval: `just triage` writes it when nothing needs judgment; else the tech lead decides and ends
            with `just approve <pr>`. Reviews and approvals name the commit they covered: a push after them
            means a re-review (merge-check says so). Then the MANAGER runs `just ship <pr>` in the background -
            no agent is launched just to merge. It waits for CI in the script, merge-check, merge, updates the
            integration branch and codemap
10 Release  user asks -> promotion PR -> `just promote` (asks the user) -> release PR -> tag
11 Report   fixed format (references/budget-and-reports.md); retrospective for L, over-budget or rework;
            after the feature's last merge `just efficiency F<n>` + <= 15 lines of observations (efficiency_review)
```
Slicing (L): independently mergeable, owns distinct files, `min_slice_lines`-`max_slice_changed_lines` estimated lines
(`est. lines` column; `just plan` flags misses); slice 0 = shared contracts and formulas every later slice uses. New
code stays unused until the slice that connects it; that slice is marked `live path: yes` and gets the safety review.
Ask the owner for every input the plan needs (data, calendars, rates, decisions) at plan time, in one batch.
A question that comes up later holds only the work it is about (`just ask-owner --holds <work>`); everything else
carries on, and the owner is reminded of open questions until `just answered`.
Assign by dominant skill: `dev-data`, `dev-quant`, `dev-backtest`, `dev-execution`, `dev-api`, `dev-ui`, `dev-core`, `cicd`, or an agent added later.

