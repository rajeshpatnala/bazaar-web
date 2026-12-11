---
name: only-own-session-prs
description: Owner: review, ship and chase only the PRs this manager session created; leave PRs from other sessions alone
metadata:
  type: feedback
---

Only work on PRs that this session's team created. Do not review, triage, ship or chase PRs opened by other sessions (owner, 2026-12-07).

**Why:** the owner saw this session spending effort on every open PR, including ones other sessions own.

Repeated the same day: "always focus on the current session", never review or share tasks from other sessions.

**How to apply:** at each `just next` or `just status`, act only on PRs whose branch and developer this session launched. Do not mention other sessions' PRs, tasks or questions to the owner either, even when a hook or `just status` lists them as waiting; speak up only if one blocks our own work.
- [My PR list](../../.agents/my-session-prs.md) — file of PRs this session created; update on every launch
