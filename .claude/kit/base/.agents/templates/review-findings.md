# <feature-id> - <code review | tests: area> - <branch>

Verdict: REQUEST CHANGES | APPROVE | APPROVE WITH MINORS | SIGN-OFF | ISSUES
Commit: <the review pack's "Reviewed commit">
Round: 1

| id | severity | file:line | issue | why it matters | suggested fix | status | tech-lead decision |
|---|---|---|---|---|---|---|---|
| CR-<pr>-1 | blocker | | | | | open | |

<!-- severity: blocker | major | minor | nit | question (a decision for a person: design, wording, policy, limits;
     `just triage` never auto-decides a question)
     status: open | fixed | not fixed | disputed (also: accepted risk | deferred | verified). An empty or unknown
     status counts as open, and save-review refuses it.
     A `|` inside a cell is written `\|`; save-review refuses a row whose cells don't match the header
     decision (tech lead): fix now | defer: <slice or feature, e.g. slice 4> | defer: backlog | reject: <reason>
     (minor/nit points off safety paths go to `defer: backlog` and are fixed in one batch before the last slice)
     Behaviour blocker/major: end the suggested fix with Verify by: `test_name` (the test that fails today);
     a "fixed" status is refused while that test is not in the change. Prose and status must agree.
     Every finding goes in the table (bullets are not counted). Round 2+: update statuses in place. -->
