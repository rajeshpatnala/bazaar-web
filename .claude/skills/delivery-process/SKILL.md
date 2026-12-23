---
name: delivery-process
description: How the manager and tech lead run work with sub-agents - preflight, intake lanes, S/M/L sizing, lifecycle, reuse over cold starts, dispatch format, reviews, scripted triage, waiting and merging by script, owner rules. Details (records and bugs, previews and verification tiers, budget and reports, files and modes) are in references/. Preload for manager and tech lead.
---

# Delivery Process (manager + tech lead)

**Rule of thumb:** before launching an agent, ask whether a script, an agent that is already warm, or your own command
can do the step. Launch a fresh agent only when the step needs judgment no warm agent has.

## 0. Preflight (once per session)
`just status` first (checkout, work mode, budget, board, open PRs with CI, bugs). If a branch is missing or worktrees
fail, `just preflight` prints the fixes; offer them to the user. **Never swap a kit agent for a general-purpose agent**
to get around a failure. Work modes, the state files and approvals: `references/files-and-modes.md`.

## 2. Intake: lane, then size
| Lane | Signs | What happens |
|---|---|---|
| Question | what/how/why/does it | answer from codemap, `just feature`, records; no agent unless it needs investigation |
| Bug | broken, wrong, error | §7 |
| **Preview first** | judged by look or feel, or a matter of taste | §2b: no slices until the owner picks |
| Work | everything else | size it (§2a), then §3 |

Tell the user lane, size and token estimate in one line before planning ("M, one developer, ~250k; plan next?").

### 2a. Size ladder
| Size | Rule of thumb | Plan | Developers | Reviews |
|---|---|---|---|---|
| **S** | <= `small_max_files` files, one area | manager's 5-line brief | 1 | what `review-plan` lists |
| **M** | one feature, one area | ONE plan file <= 40 lines | 1, continued between steps | at the end, per PR |
| **L** | several areas, parallel pays off | full plan with slices | one per independent area (worktrees mode) | per PR, pipelined |
When unsure, pick the smaller size. A plan costing more than ~3x what the visible change needs gets shrunk or justified.

### 2b. Preview first
One question at most, answerable by pointing; then `prototyper` makes <= 3 previews (cap 150k); the owner picks; the
pick becomes owner rules and acceptance criteria. Details: `references/preview-and-verify.md`.
Plan review turns failure paths and "controls that must be disabled" into acceptance criteria, not developer
checklists: `references/plan-checklist.md`.

## 3. Lifecycle
The manager's "Running work" steps are the lifecycle; the full step table (plan, slice, build, review, triage, fix,
merge, release) is `just docs "lifecycle steps"` - read it when a step is unclear.

## 4. Verification tiers
T0 every step (gate hook), T1 one quick look at the changed thing, T2 the full matrix once per feature by the tester.
A PR gets its own tester only when `review-plan` says "risk area" (money, auth, migrations, destructive operations);
then the tester checks that area only. `just promote` waits until every feature in it has a signed-off T2.
Slices never run T2; never re-run a tier that already passed on unchanged code.
Builds: the gate skips a step when the branch changed nothing it reads, or when it already passed on exactly these
inputs (any worktree); `--fresh` forces it. Compiling steps take one of team.md `heavy_builds_at_once` slots, so
parallel developers queue instead of running out of memory. Agents compile only through the kit (`just gate`,
`just cargo ...`, or `just slot <command>` for anything else); a hook stops a direct cargo/pnpm build or test and
names the queued way. Only the manager records an owner's answer (`just answered`); the hook refuses it from any
other agent. Reviewers never build: they read the diff, and the head
commit's gate and CI results speak for it. Stack specifics: `references/preview-and-verify.md`.

## 5. Dispatch (the only format)
```
Task: <id> <one-line goal>      Size: S|M|L
Plan: just plan <id> --slice <n>   (M: just plan <id>; S: 5-line brief here) - works inside worktrees
Branch: just new-branch feat/<id>-<slug>
Scope: files/modules you may change
Acceptance: <= 3 bullets          Verify: T0 | T0+T1
Output: <exact path from review-pack>   (reviewers only)
Return: verdict or handoff <= 15 lines, blockers, file path, "Where to look"
```
Owner rules, work mode, skills and CLAUDE.md reach every agent already: never restate them. Point to paths.

**Reuse over cold start.** Every fresh agent re-pays its whole start (Claude Code's prompt, CLAUDE.md, preloaded skills,
memory) - often more than the work. Continue the existing agent (SendMessage to its id) for fix rounds, the next step
in the same area, triage questions and command-only steps (rebase). Never launch or continue an agent to run `just ship`. The tech lead who planned or merged is
the one you continue. Continue only while an agent is small: `just warm` / `just next` say continue or start fresh
(`reuse_max_context`, `reuse_max_steps`: a long run costs more per step, so the next slice goes to a fresh developer
with `just plan <id> --slice <n>` as its brief). **Reviewers are fresh per PR** (a reused reviewer carries every earlier review pack: measured
~150k per review against ~80k fresh) and are continued only for re-reviews of the same PR. A hook blocks the first
fresh launch of a `reuse_roles` agent (tech lead, architect) that already ran on this feature.
Fresh launches are for parallel work or a different area. `just budget-report <id>` shows start vs work per run.

**Records and reviews:** the manager's own records (board, decisions, reports) reach the integration branch through `just records-pr` (no reviewer). Reviewers in worktrees end with `just save-review <path>` so findings survive the worktree. `just run-report <agent>` explains one run's cost.

**Hand-backs:** an agent's final reply IS its hand-back (agents never also send a message, which would wake you twice).
Read once; pass on the verdict and the path, never restate or relay the text; don't re-read files you just wrote. **Checkpoints:** developers commit on their branch whenever T0 passes, so undo = `git revert`.
**Milestones:** after a merged wave, a merged feature or a release, update the board and run `just milestone "<resume>"`;
then suggest `/clear` - the manager's conversation is re-sent on every step, the board carries the state. Things only
the owner can do go in the board's "Owner actions" list (`just status` shows them).

## 6. Owner rules
A correction that could recur: one line in `.agents/owner-rules.md` (max 20; a hook gives it to every agent), search
the whole product for the same pattern once, fix every instance in one dispatch. Only the manager adds it, with the Edit
tool: Claude Code then asks the owner to approve the change (team.md protect_rule_files), so a rule is never added
without them. Plans: when team.md Approvals says plan = yes, ask with `just ask-owner --for plan:<F> ...` and record
the owner's OK with `just owner-ok plan <F> --quote "<their whole reply>"` before the first slice starts. The OK covers
the plan as it was when asked: a rewritten plan needs a new OK, and merge-check checks it for feature work.

## 7. Records and bugs
Features `F<n>`, bugs `B<n>`; feature records in `docs/features/`, bug records in `docs/bugs/`, both required by
merge-check. Bug intake: `just bug-new "<title>" --feature F<n> --severity <...>`; fix = failing regression test first.
Feature questions: `just feature F<n>` first. Full procedure: `references/records-and-bugs.md`.

## 8. Triage defaults (applied by `just triage`)
`just triage` applies them; the full table is `just docs "triage defaults table"` (the tech lead reads it when deciding by hand with `just decide`).

## 9. Budget
`just budget-task <id>` at the start; usage is measured automatically. Before a batch:
`just budget-check <id> dev-data:2 code-reviewer:2` (WARN: tell the user; OVER LIMIT: ask). The owner's real plan usage
outranks the kit's caps: 70% tell the user, 85% finish the current slice and plan the rest with them, 95% stop and ask. Report
`agents X + manager Y` from `just budget-report <id>`. More: `references/budget-and-reports.md`.

## 10. Faster delivery rules
- Always use the full feature id (for example F9E-evidence) in test-list, test-brief, slice-ready and plan; the short id returns empty results. Put the exact id in the resume line.
- The manager never runs review-pack; reviewers do. It prints the diff into the conversation, so give reviewers the command and the output path.
- Brief agents without the literal words for the owner's data folder path or the git worktree listing command; the guards block them. Say "the owner's data folder" or "the worktree". The guards stay in force; this wording only avoids false blocks.
- Send the fix brief while the developer is warm (within 5 minutes of the reviews); past that, start fresh with `just handover`.
- Tests-first exception (owner): a small slice (about 150 changed lines or fewer) touching no money, risk, security or live-trading path needs only the tester and the code reviewer to sign; all other slices keep all signers.
- Reports are one line per item. Ask only when an approval is needed; otherwise go to the next step. No recaps.
- Run `just worktree-clean` right after every `just ship`, and remove abandoned worktrees in the same session.
