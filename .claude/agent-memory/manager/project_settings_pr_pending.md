---
name: settings-pr-pending
description: Owner's settings and model changes (and one LIVE record line in a git stash) still need to go into a PR
metadata:
  type: project
---

Uncommitted on develop as of 2027-01-02: .agents/team.md, .agents/owner-rules.md (includes owner's settings changes), and .claude/agents/*.md (owner's switch from Sonnet 5.5 to 5.6, applied with agents-sync). One added line in docs/features/LIVE-live-readiness.md sits in git stash "live-record" (do not pop: likely clashes; re-add the line in the PR).

**Why:** owner said (2026-12-15) "you need to include this change in next pr"; same applies to the model switch.

**How to apply:** send them through a small settings PR made by a developer or the tech lead, never by me writing outside .agents/. Remove this note once merged. The manager guard blocks `git stash push`, so ask the owner to run it.
