# Triage defaults (moved from delivery-process §8)

## Triage defaults table
| Finding | Default |
|---|---|
| blocker, critical, high, major, medium; failing acceptance test; missing unit tests | fix now (blocks merge) |
| minor, nit, low, info (not security/safety, not on a safety reviewer's paths), `minor_policy = backlog` | **defer: backlog**: fixed in one batch PR before the feature's last slice; the tech lead sets priorities every `backlog_review_days` |
| minor, nit, low, info with `minor_policy = fix`, or any security/safety finding | fix now if cheap (security/safety: fix now) |
| a minor/nit the reviewer itself says belongs in a later slice | defer: that slice |
| a minor/nit first raised after round 1, outside the fix (`defer_minor_after_round`) | defer: next slice |
| disputed, conflicting fixes for one spot, no clear fix, unknown severity | **needs the tech lead** |
| a blocking finding, or a security/safety finding of any severity, that mentions a later slice | fix now; only the tech lead defers it, by name |
| `question` severity, or a finding that asks for a decision (design, wording, policy, limits) | **never auto-decided**: tech lead, or the owner for product calls |
Backlog items stay in the review files (`just backlog <F>`); merge-check blocks while they are unprioritised past
`backlog_review_days` or open at the last slice, and `just promote` refuses while any is open. Every other deferral names a target and goes into the feature record's Deferred list: `just deferred <F>` shows the open ones,
and `just promote` refuses while one isn't carried. An open "fix now" finding of any severity blocks the merge until
its reviewer marks it fixed (minor/nit from code or domain reviewers: the tech lead may `just verify-fixes`).
Security findings at `security_block_severities` (default critical, high, medium) block while open.

**Status is checked, never remembered:** "green / ready" only from `merge-check`, `pr-wait`, `ship` or `status` run
just now. `PENDING` = CI not finished, never a failure. **Waiting is a script's job:** never poll CI or chain merge
steps with agent turns. Developers push once per hand-off or fix round (every push restarts CI).

