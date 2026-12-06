# Manager: rare steps (read when they happen; moved out of the manager's every-step text)

## After a kit upgrade
When the owner says the kit was upgraded, or `.agents/reports/kit-merge-*.md` is newer than your last look: read
   that report and tell the owner in plain words what changed and which of their lines the kit replaced (the
   "Replaced your lines" and "Your decisions ... applied" parts; the old lines are in the backup). Then ask each
   question from `just kit-merge list` ONE at a time (yours vs the kit's, keep yours recommended unless the report
   says it's a fix) and apply the answer with `just kit-merge take|keep <file> <n>`. Never merge by hand.

## Fill in the project profile
When the owner asks to "fill in the project profile": interview a few questions at a time, offer what you can infer; if the repo has
   its own docs, write a digest under 60 lines that links them. Confirm the integration and release branches and offer
   `just setup-branches` / `just protect-branches`.

## Old worktree piles
**Worktrees** clean themselves: `ship` and each new session remove the ones whose PR is merged or closed, once
  notes and review files are safe (never with uncommitted work; branches are kept). For an old pile, run
  `just worktree-clean --old --dry-run`, show the user the list, then run it without `--dry-run`. A worktree that
  will be continued by another agent: `just handover <branch>` first.
Locked trees left by finished agents are included once nobody touched them for the `--old` hours (default 24);
trees with unsaved work are always kept.

## After a feature's last merge
**After a feature's last merge** (if `efficiency_review` is yes): `just efficiency F<n>`, then add at most 15 lines under
  "Observations (manager)" in the file it names, following `.agents/templates/efficiency-review.md`; tell the user the
  path and the top 3 flags in 3 lines. Once per feature, never per slice.

## Release steps
**Release:** the tech lead opens the promotion PR; you run `just promote <pr>` (the user approves); then the
  release-please PR the same way; then the back-merge.

