---
name: backlog-agents-unknown
description: `just backlog agents --set` exits with usage because "agents" has no plan, so known_feature() rejects it (2026-12-12)
metadata:
  type: feedback
---

`just backlog agents --set <id> <prio>` fails with the usage line: backlog_cmd keeps only args where
known_feature() is true (F/B id, or a token with its own plan), and the records group "agents" has no plan.
Its review rows (CR-223-1, CR-229-*, CR-238-*, CR-242-*, CR-329-*, CR-334-1 ...) can't get priorities through the kit.

Still true 2026-12-14 (blocks PR 334 merge-check backlog line; merge-check's backlog_overdue does count "agents").

**Why:** a kit step failed; hard rule 7 says stop and report, and hand edits to review files break the kit fingerprint ([[feedback-review-file-edits]]).
**How to apply:** don't retry or hand-edit; report to the manager as a kit flaw with proposed priorities so they can be applied once the kit accepts "agents".
