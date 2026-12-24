---
name: decide-blocked-for-dev
description: `just decide` (writing a finding's decision, which feeds `just backlog`) is blocked for developers by the command guard
metadata:
  type: project
---

`just decide` is guarded as the tech lead's command; a developer call is refused. There is no `backlog add`: `just backlog F<n>` lists only findings whose decision cell starts with "defer: backlog".

**Why:** the review decision cell is the tech lead's; seen 2026-12-24 on PR 432 when the manager asked me to "add them to just backlog".

**How to apply:** when a brief says to add findings to the backlog, write them in the feature record's Deferred list, and in the handoff give the manager the exact `just decide <pr> <ids> "<decision>"` lines to run.
