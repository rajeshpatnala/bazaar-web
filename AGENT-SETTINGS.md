# Agent settings guide

Every setting for your agent team lives in one file: **`.agents/team.md`**. This guide explains each one, with examples.

## How to change a setting

1. Open `.agents/team.md` and change the value in the table.
2. Run `just agents-sync`.
3. Restart Claude Code (close it and open it again in your repo).

Or tell the manager in chat, for example *"set code-reviewer max_turns to 25"*. It edits the same file and runs step 2 for you; you still restart.

Good to know:
- `-` means "use the Claude Code default".
- Numbers can have commas: `150,000` and `150000` are the same.
- `just agents-settings` prints every setting with its allowed values.
- `just agents-check` tells you whether the agents match `team.md` (and points out typos).
- Wrong values are refused with a message saying what's allowed; nothing changes until you fix them.
- Upgrading the kit keeps your values.

Which settings need step 2 and a restart:

| Section | Run `just agents-sync`? | Restart Claude Code? |
|---|---|---|
| Agents, Agents - advanced, Session, Context | yes | yes |
| Review policy, Budget, Branches, Parallelism, Approvals | no (read live) | no |

---

## Agents (one row per agent)

```
| agent         | model             | effort | max_turns | max_tokens_per_run |
|---------------|-------------------|--------|-----------|--------------------|
| code-reviewer | claude-sonnet-5-5 | medium | 15        | 150,000            |
```

### `model`
Which Claude model the agent runs on.
- Values: `sonnet`, `opus`, `haiku`, `fable`, a full model id such as `claude-sonnet-5-5`, or `inherit` (same as the main session).
- Example - cheaper, faster reviewer: `| code-reviewer | haiku | ... |`
- Example - strongest model for planning: `| tech-lead | opus | ... |`

### `effort`
How hard the agent thinks on each step. Higher = better reasoning, more tokens, slower.
- Values: `low`, `medium`, `high`, `xhigh`, `max`.
- Example - developers on tricky work: `| dev-data | claude-sonnet-5-5 | high | ... |`
- Example - build-runner only runs commands: `| build-runner | claude-sonnet-5-5 | low | ... |`
- Defaults: `high` for tech-lead and architect (planning, triage, design); `medium` for the manager (it mostly routes,
  runs commands and relays, and takes the most turns of any agent) and everyone else. If the manager starts sizing or
  classifying requests badly, set it back to `high`.

### `max_turns`
The most steps an agent can take on one task. A step is one action: reading a file, running a command, searching, writing a file. When it hits the limit, the agent stops and hands back what it has; the manager continues it or asks you. **This is the hard limit.**
- Values: a whole number, or `-` for no limit.
- Raise it when an agent keeps stopping before finishing real work. Lower it when an agent wanders on small tasks.
- Example: `| code-reviewer | claude-sonnet-5-5 | medium | 25 | 150,000 |`

### `max_tokens_per_run`
A token cap for one launch of the agent. Claude Code can't stop an agent part-way on tokens, so the kit enforces it between launches: each run's usage is measured automatically from its transcript (`just budget-report`), and if it went over the cap the manager tells you and gives that agent smaller work next time (or asks you to raise the cap). Budget forecasts also use it as the ceiling per launch. Defaults sit near real usage: developers 400,000, tech lead and architect 200,000, testers and cicd 300,000, reviewers 150,000.
- Values: a whole number of at least 1,000, or `-` for no cap.
- Example - keep reviews cheap: `| code-reviewer | ... | 100,000 |`
- Pair it with `max_turns`: turns stop a run, the token cap shapes the next one.

## Agents - advanced (one row per agent)

```
| agent         | context_window | cache_ttl | memory  | permission_mode |
|---------------|----------------|-----------|---------|-----------------|
| code-reviewer | -              | -         | project | -               |
```

### `context_window`
When the agent's conversation reaches this many tokens, Claude Code summarises it to make room. Smaller = each step re-sends less, so long tasks cost less, at the price of losing detail sooner.
- Values: 100,000 to 1,000,000, or `-`. Needs Claude Code 2.1.296 or newer.
- Example - developers on long tasks: `| dev-data | 200,000 | ... |`

### `cache_ttl`
How long the agent's prompt cache stays warm. With `1h`, launching the same agent again within an hour re-uses the cache and costs less (cache writes cost a little more). Ignored while you're on usage credits.
- Values: `5m`, `1h`, or `-` (5 minutes).
- The tech lead has `1h` (owner, 2026-11-30): it is the agent continued most, and with 5 minutes its whole conversation was written again after almost every pause. Reviewers and testers stay at 5 minutes: they write a lot of new context, and 1-hour writes cost about twice as much.

### `memory`
Where the agent keeps notes it learns between runs.
- Values: `project` (in the repo, shared with your team), `local` (in the repo, not committed), `user` (in your home folder, all projects), `none`.
- Example - stop the tester remembering anything: `| tester | - | - | none | - |`

### `permission_mode`
How tool approvals work for this agent.
- Values: `default` / `manual` (asks as usual), `acceptEdits` (file edits allowed without asking), `auto`, `dontAsk` (anything not pre-approved is refused instead of asked), `plan` (read and plan only, no changes).
- `bypassPermissions` is refused by the kit. The safety hooks (secrets, branch guards) run in every mode.
- Example - an architect that can only read and plan: `| architect | - | - | project | plan |`

## Session (applies to every agent; written to `.claude/settings.json`)

```
| setting           | value  |
|-------------------|--------|
| max_output_tokens | 16,000 |
```

| Setting | Values | What it does | Example use |
|---|---|---|---|
| `max_output_tokens` | 1,000-128,000 | Longest single reply any agent writes. Higher leaves less room before summarising | Lower to 16,000 to stop very long replies |
| `max_thinking_tokens` | 1,024-128,000 | Thinking budget per reply on models with a fixed budget | Lower to save tokens on routine work |
| `subagent_model` | model name | Model for any agent whose `model` is `-` | `haiku` as a cheap default |
| `max_parallel_agents` | 1-200 | How many agents run at once (default 20) | `6` to keep costs and laptop load down |
| `compact_at_percent` | 1-100 | Summarise earlier, at this % of the context window (can only lower) | `70` for leaner long conversations |
| `context_window` | 100,000-1,000,000 | One window for every agent; overrides the per-agent column | `200,000` for everyone |
| `file_read_max_tokens` | 1,000-200,000 | Largest chunk one file read returns | Lower if agents read huge files |
| `command_output_max_chars` | 1,000-150,000 | Largest command output an agent sees (default 30,000) | Lower to `15,000` for noisy builds |

If one of these seems to have no effect, it may need to be set in your shell before starting Claude Code instead (for example `export CLAUDE_CODE_MAX_OUTPUT_TOKENS=16000`); `just agents-settings` shows each variable name.

---

## Other sections (read live, no sync or restart needed)

### Context
| Setting | Default | Values | What it does |
|---|---|---|---|
| `preload_all_stack_skills` | `no` | `yes`, `no` | `no`: tech lead and reviewers load developer skills only when needed (cheaper). `yes`: they preload all of them. This one does need `just agents-sync` + restart |

### Parallelism
| Setting | Default | What it does |
|---|---|---|
| `work_mode` | `worktrees` | `worktrees`: developers run in parallel, each in its own git worktree. `in-place`: one developer at a time in your checkout, for repos where worktrees fail. `just preflight` recommends one; switch with `just work-mode in-place` |
| `max_review_rounds` | 3 | Fix-and-recheck rounds before the manager asks you; merge-check refuses a PR past it until you OK the extra rounds (the manager asks for "up to round N"; `just owner-ok rounds <pr> --quote "<your reply>"`); `-` = no limit |
| `max_slice_changed_lines` | 500 | Largest piece of work one developer gets |
| `risky_slice_max_lines` | 300 | Lower limit for a slice marked live path or touching money/live-trading paths (the safety reviewers' paths); owner, 2026-12-06 |
| `risky_slice_fix_buffer_lines` | 75 | Extra lines that lower limit allows once the change has had a review, for the fixes; owner, 2026-12-10 |
| `approve_with_minors` | `pass` | `pass`: "APPROVE WITH MINORS" (PASS / SIGN-OFF WITH MINORS) counts as approving; its open minor points go to the backlog. Security points and any blocker/high/major or unrecorded safety point still block; a risk review's minor/nit passes only as `defer: backlog (owner Qn)` after the owner answered Qn (asked with that finding id) with the accept option; the reviewer's own `defer: backlog` never counts. `block`: as before |
| `light_rounds_count` | `no` | `no`: a review round that re-checked only docs, tests, nothing, or only nit/minor points doesn't count toward `max_review_rounds`. `yes`: every round counts |
| `lead_approves_low_risk` | `yes` | `yes`: low-risk changes are the tech lead's to approve after review: docs, dev shortcuts, package version updates, and CI-only changes once the security review passed. Money, risk, security, live trading, rule files, new dependencies and plans stay yours. Nothing merges automatically |
| `small_max_files` | 3 | Work touching at most this many files in one area is size S: no plan, one developer, gate only |
| `checkpoint_commits` | `yes` | Developers commit on their feature branch each time the gate passes, so "undo that step" is a `git revert`, not another agent run |
| `reuse_roles` | `tech-lead, architect` (+ the kit's consulting agents) | agent names, comma-separated | Agents the manager continues instead of relaunching; a hook blocks the first fresh launch within `reuse_window_minutes` (90) and names the warm agent |
| `reuse_window_minutes` | 90 | How long after a run the reuse hook looks back for the same agent. It only points at an agent whose cache is still warm: within `reuse_idle_minutes` (or 60 minutes for an agent with `cache_ttl 1h`) |
| `reuse_idle_minutes` | 5 | An agent idle longer than this (its cache has expired) is not continued: continuing would write its whole conversation to the cache again at full price. Start a fresh one with `just handover` as the brief (owner, 2026-11-30). Agents with `cache_ttl 1h` count as warm for 60 minutes |
| `reuse_max_context` | 80,000 | Past this size a warm agent is restarted with a short handoff instead of continued (`just warm`; owner, 2026-11-30) |
| `reuse_max_steps` | 60 | Past this many steps a developer's next slice goes to a fresh developer with the slice brief (`just warm`, `just next`): long runs cost more per step |
| `min_slice_lines` | 150 | `just plan` flags slices estimated below this (each PR pays its own reviews); `0` turns the flag off |
| `efficiency_review` | `yes` | After a feature's last merge the manager runs `just efficiency` and adds a few observations (no agent) |
| `heavy_builds_at_once` | 1 | Compiling commands that may run at once across the checkout and all worktrees; others wait for a slot (`0` = no limit). Keeps parallel agents from running out of memory |
| `build_debug` | `full` | `lines`: kit-run Rust builds keep only file-and-line debug data (about half the memory, same speed; failing tests still show file and line). `full`: cargo's default |
| `build_jobs` | `-` | Cap on cargo's parallel jobs and test threads for kit-run builds (`-` = one per CPU). Lower = less memory per build |
| `build_wait_minutes` | 30 | How long a gate waits for a build slot before it stops |
| `rustc_wrapper` | `auto` | `auto`: use sccache when it is installed; `sccache`: always; `none`: never. Any other wrapper comes only from your own `RUSTC_WRAPPER` environment variable |
| `read_whole_kb` | 24 | A file bigger than this (KB) can't be read whole, by Read or by `cat`/`nl`/`less` in the shell: agents use `just codemap find`, `just plan --slice`, `just section`, grep -n, or Read with offset/limit (`0` = off) |
| `read_max_lines` | 400 | Longest part of a big file one `sed -n A,Bp`, `head` or `tail` may print (owner, 2026-11-30: whole-file `cat`/`sed` were about 6% of spend) |
| `owner_rules_skip` | `build-runner` | Agents that don't get the owner rules at start, because they never decide how the app behaves (`-` = everyone gets them) |
| `preview_first` | `yes` | Look-and-feel work gets a cheap preview you pick from before anything is built (frontend kits: clickable demo pages) |

### Review policy
| Setting | Default | Values | What it does |
|---|---|---|---|
| `security_review` | `sensitive-or-large` | `always`, `sensitive-or-large` | When a security review runs (sensitive = auth, config, SQL/migrations, dependencies, CI, Dockerfile) |
| `tester_review` | `feature` | `feature`, `always`, `behaviour-change`, `large` | When a tester runs. `feature`: full test pass once per feature, plus targeted runs on PRs that touch risk areas |
| `require_feature_t2` | `yes` | `yes`, `no` | Promotion to the release branch waits for each feature's test pass |
| `large_pr_lines` | 150 | number | Size at which a PR counts as large |
| `tester_min_source_lines` | 20 | number | Smallest code change that gets a tester |
| `review_pack_max_diff_lines` | 1,200 | number | How much diff reviewers see in one go |
| `require_feature_record` | `yes` | `yes`, `no` | Feature PRs need `docs/features/F<n>-*.md` before they merge |
| `require_bug_record` | `yes` | `yes`, `no` | `fix/B<n>` PRs need `docs/bugs/B<n>-*.md` with a regression test |
| `envelope_reviews` | `yes` | `yes`, `no` | Small PRs (`envelope_max_lines`, default 400 counted lines, tests at half) are reviewed by one tool-free Claude call covering every required review, instead of reviewer agents: ~5-15k tokens instead of ~30k+ per reviewer. Big or always-full files (migrations, CI, auth, secrets, lock files, agent files) still get reviewer agents |
| `envelope_max_lines` | 400 | number | Largest PR (counted lines, tests at half) the one-call review takes |
| `envelope_command` | `claude` | path or name | The `claude` program for one-call reviews (found automatically inside a session) |
| `require_merge_approval` | `yes` | `yes`, `no` | Feature PRs merge only once approved: by `just triage` when nothing needs judgment, else by the tech lead (`just approve`) |
| `review_rounds` | `full` | `full`, `fixes-only` | `fixes-only`: from round 2 a reviewer gets its earlier findings plus only the changes since its review (`just review-pack`, envelope); it reads all of that fix diff and elsewhere reports only blocking problems. Changes no finding asked for are listed and reviewed fully |
| `defer_minor_after_round` | `off` | `off`, `1`, `2` | `1`: a minor/nit first raised after round 1, outside the fix, is deferred to the next slice by `just triage` instead of opening another round. Never applies to security or safety findings, or to problems in the fix itself |
| `nit_policy` | `defer` | `defer`, `fix` | `defer`: a nit from the code or test reviewer is deferred to the next slice (carried in the feature record's Deferred list) by `just triage` in every round, so it costs no fix round or re-review. `fix`: nits are fixed now if cheap. Security and safety findings and blocking severities are never auto-deferred |
| `unreviewed_fix_max_lines` | 20 | number | How many lines of a small fix may merge without a re-review (carry-forward). Only for fix-now minor/nit findings from the code/test reviewers, at the lines they cite. Never on `.claude/**`, policy files (team.md, owner-rules, templates), risk-guardian / quant / security-sensitive paths, or a file with a security or safety finding in the PR. `0` = off: every fix gets a re-review |
| `security_block_severities` | `critical, high, medium` | severities, comma-separated | Security findings at these severities block a merge while open |
| `require_reviewed_commit` | `yes` | `yes`, `no` | Every review file and approval names the commit it covered; merge-check refuses when the branch has its own changes after it (re-review), or its history was rewritten (full re-review) |
| `pre_pr_check` | `required` | `required`, `off` | The developer runs `just pre-pr` before opening a PR: one tool-free call checks the change against the acceptance criteria and the slice checklist. FIX FIRST = fix and run again. Merge-check requires a PASS on the branch for feat/fix PRs. It never counts as a review |
| `slice_checklist` | `required` | `required`, `off` | The tech lead answers a checklist per slice (`just slice-checklist`): every line is an acceptance criterion or `n/a: reason`. A developer is launched only when `just slice-ready` passes |
| `minor_policy` | `backlog` | `backlog`, `fix` | `backlog`: minor, low and nit points go to the feature's backlog instead of a fix round (never security, safety, live or money paths, questions or blocking points). The tech lead sets priorities (`just backlog`); one batch PR fixes them before the feature's last slice |
| `backlog_review_days` | 3 | number | Merge-check refuses a feature's PRs while a backlog point has waited this many days without a priority |
| `recheck_one_call` | `yes` | `yes`, `no` | Second-round checks by the code and security reviewers run as one tool-free call on the fix only (when it is small); the safety reviewer re-checks its own paths itself |
| `recheck_max_lines` | 150 | number | Largest fix (counted lines) that the one-call re-check takes; bigger fixes go back to reviewer agents |
| `light_review_docs` | `yes` | `yes`, `no` | Docs-only PRs (never agent, CI or settings files) need no reviewer launch; the tech lead reads the diff |

Check what a PR will get: `just review-plan <pr>`.

### Speed
| Setting | Default | Values | What it does |
|---|---|---|---|
| `owner_wait` | `hold-dependent` | `hold-dependent`, `off` | A question for you holds only the work it names (`just ask-owner --holds`); the rest carries on. Held work can't start or merge until `just answered`. The manager reminds you of open questions; it never answers one for you |
| `owner_remind_hours` | 12 | number | How long after a question was last mentioned to you the manager mentions it again, when you next write |
| `worktree_build_copy` | `target` | folder names, comma-separated, or `-` | Build folders a new worktree gets as an instant, space-free copy of the main checkout's before its first build (APFS on a Mac, reflink on Linux; elsewhere nothing happens). Only `target`, `node_modules` or `dist` |
| `worktree_idle_hours` | 2 | number | Automatic worktree cleanup only removes a worktree unused for this many hours; locked ones and ones git can't read are always kept |
| `early_start` | `yes` | `yes`, `no` | A slice may start while the slice it builds on is in review, once that one passed its pre-PR check; it opens its PR only after that slice merged and `just catch-up` moved it on top |
| `parallel_tests` | `off` | `on`, `off` | A tester writes the slice's acceptance tests from its criteria while the developer builds it; the developer takes them (`just take-tests`) and must pass them. Off when `tests_first` is `team` (never developer and tester at the same time; owner, 2026-12-06) |
| `tests_first` | `team` | `team`, `off` | `team`: before a developer starts, the tester and the slice's reviewers build the tests together in one shared list (`just test-list`), each signs it, and only then is the developer launched (the launch hook checks). The developer's questions go to the same list; the same reviewers review the code once at the end (pass/fail) |
| `owner_remind_idle_hours` | 24 | number | A question that holds back no work is mentioned to you at most this often (holding ones: `owner_remind_hours`) |
| `offline_mode` | `approved-work` | `approved-work`, `off` | While you are away (`just offline on --until <when>`), the team keeps building slices of plans you approved, does research and merges what the tech lead may merge; it never answers for you, approves plans, changes rules, adds dependencies or takes money, risk or security decisions. `just offline summary` when you are back |

### Budget
| Setting | Default | What it does |
|---|---|---|
| `per_task_tokens` | 9,000,000 | Budget for one task across all agents (`unlimited` to remove) |
| `per_day_tokens` | 45,000,000 | Budget for one day |
| `warn_percent` | 80 | When the manager warns you a budget is nearly used |
| `usd_per_million_tokens` | `-` | Your blended price, to show dollar estimates |
| `manager_clear_at` | 80,000 | Manager conversation size at which the manager writes the board's Resume note and starts fresh (`just milestone`, `/clear`; owner, 2026-11-30: its history was 17% of all spend) |
| `budget_measure` | `cost-eq` | `tokens`: caps count each run's final context (well below the real cost). `cost-eq`: caps count what runs really cost, the manager included - raise `per_day_tokens` about 3x when you switch |
| `manager_restart` | `after-merge` | `after-merge`: after each merged PR the manager writes the board's Resume note and starts fresh from the board. `off`: only at `manager_clear_at` |
| `model_price_weights` | `opus 1.67, sonnet 1, haiku 0.33` | Price of a token on each model relative to the others, for `just efficiency`'s price-weighted view |

See usage any time: `just budget` (today) or `just budget <task>`; `just budget-report <task>` breaks it down per agent.
Every run also shows its **cold start** (what the agent loaded before doing any work) separately from its work; `just budget-starts` lists the typical start per agent type. A large start is the reason to continue agents rather than relaunch them, and to keep preloaded skills small.
Usage is **measured, not estimated**: a hook reads every agent's transcript when it finishes and books it against the
current task (`just budget-task F12`), and the manager's own session is measured the same way.

### Branches
| Setting | Default | What it does |
|---|---|---|
| `integration_branch` | `develop` | Branch feature PRs merge into |
| `release_branch` | `main` | Branch that only moves with your approval (`just promote`) |
| `require_ci_checks` | `yes` | Whether GitHub CI must pass before a merge |
| `delete_merged_branches` | `no` | `yes` deletes a work branch after `just ship` merges it; the integration and release branches never |
| `records_extra_globs` | `-` | More paths `just records-pr` may commit without review (comma-separated globs, e.g. `docs/strategy/**`): notes only, never code or settings |
| `kit_auto_merge` | `yes` | On an upgrade, instruction files (.md) you edited are merged with the kit's new version instead of getting a .md.kit copy. Lines only you changed stay; where you and the kit changed the same lines, the kit's upgrade log decides: decisions you approved and safety fixes replace your lines (the report shows what, backups kept), normal improvements keep yours and become a question for you, suggestions are listed to take or leave. Report: `.agents/reports/kit-merge-<time>.md`; `just kit-merge` lists the questions. `no` = the old .kit copies |

### Safety locks (2026-11-30)
Each lock closes a way around the other rules. An agent can change one only with `just set <name> <value> --owner-said "<your words>"`, quoting a message you typed; you can edit them by hand any time.

| Setting | Default | Allowed | What it does |
|---|---|---|---|
| `owner_answer_proof` | `quote` | `quote`, `off` | `just answered` and agent-run `just set` must quote words from a message you actually typed (kept by a hook, checked against Claude Code's own record); a question closed any other way still holds its work |
| `reviews_from_kit_only` | `yes` | `yes`, `no` | merge-check counts a review, approval or pre-PR result only if `save-review`, `approve`, triage, `verify-fixes`, the envelope or `pre-pr` wrote it; a file written or edited by hand counts for nothing |
| `owner_ok_rule_changes` | `yes` | `yes`, `no` | A PR that changes agents, hooks, kit scripts, settings, the justfile, team.md, stack.json, owner rules, templates or CI can merge only after you OK it (`just owner-ok <pr> --quote "<your words>"`) |
| `protect_rule_files` | `yes` | `yes`, `no` | Agents can't edit the rule files in the main checkout directly (team.md, stack.json, owner rules and questions, settings, hooks, agents, kit, justfile, the kit's records, other agents' notes, Claude Code's own settings); changes go through a PR. When the manager edits team.md, stack.json, owner rules, agent files or skills, Claude Code asks you first |
| `role_commands` | `yes` | `yes`, `no` | Commands stay with their role: owner answers, settings and hiring with the manager; approve and verify-fixes with the tech lead; each review file saved by its own reviewer; your HUMAN-ONLY commands with you |
| `allow_builtin_agents` | `no` | `yes`, `no` | `no`: the manager can launch only the team's own agents (not general-purpose or a second manager) |
| `push_hook` | `yes` | `yes`, `no` | Git's own hooks (installed at session start, `just doctor` checks them) refuse an agent's push to, move or deletion of the integration or release branch, and tag pushes, however git was called. Your own terminal is never affected |
| `kind_matches_change` | `yes` | `yes`, `no` | A chore/docs/ci/build/test branch can't change production code (that would skip the tester, pre-PR check and feature record), and feat/fix/refactor/perf branches need a feature or bug id |
| `required_ci_checks` | `-` | check names | CI checks that must each pass (SUCCESS) before a merge, e.g. `gate`; with `-` at least one check must pass (all skipped is not green) |

**Your words count once (2026-12-01).** One reply answers one request. A short reply such as "yes" or "2" counts only
for the question asked just before it (for an OK: Claude's message just before your reply must name the plan, PR,
branch or setting), and only once. A reply that names what it approves ("OK the F14 plan") always counts, once. A
message counts only when Claude Code's own record of the conversation has it, so words typed into a command never do.

**What these locks can't stop (known limits).** They read commands as text, and run inside git for the protected
branches. A script file run by an interpreter (`python3 tool.py`, `bash x.sh`) is not read, so a determined or
misled agent could still change a rule file, the kit's records in the git folder, or Claude Code's conversation
records that way. They stop mistakes and casual workarounds, not a deliberate attack from inside your own machine.
The real safeguards stay outside the agents' reach: GitHub branch protection (turn it on), your own review of what
merges, and keeping real secrets out of the project folder and environment. The first-run trust of old records
happens once, at install (`kit.py trust-start`); after that a missing or deleted record trusts nothing.

### Approvals
Says what the manager asks you before. Rows marked `always` can't be turned off.

---

## Recipes

**Cheapest reasonable setup**
```
| code-reviewer     | haiku | low    | 15 | 100,000 |
| security-reviewer | haiku | medium | 15 | 100,000 |
| build-runner      | haiku | low    | 10 | 50,000  |
```
Session: `max_parallel_agents | 6`, `compact_at_percent | 70`.

**Stronger planning, same cost elsewhere**
```
| tech-lead | opus | high | 40 | 600,000 |
| architect | opus | high | 30 | 500,000 |
```

**Developers keep stopping before they finish**
Raise `max_turns` for that developer (e.g. 80 -> 120) and its `max_tokens_per_run` to match (e.g. 400,000 -> 600,000).

**Security review on every PR**
Review policy: `security_review | always`.

**Reviews cost too much**
Lower `max_tokens_per_run` for the reviewers, keep `preload_all_stack_skills | no`, set `cache_ttl | 1h` for reviewers, and check `just review-plan <pr>` to see which reviews ran.

---

## Troubleshooting

| Symptom | Fix |
|---|---|
| Change had no effect | Did you run `just agents-sync` and restart Claude Code? |
| `ERROR ... must be one of ...` | A typo or unsupported value; the message lists what's allowed |
| `ERROR unknown column` | Column name misspelt; `just agents-settings` lists the real names |
| `agents-check` shows DIFF | Someone edited an agent file directly; run `just agents-sync` to bring it back in line |
| Manager says OVER AGENT CAP | An agent used more than its `max_tokens_per_run`; raise the cap or let the manager split the work |
| Session setting ignored | Set the variable in your shell before starting Claude Code (see Session above) |
