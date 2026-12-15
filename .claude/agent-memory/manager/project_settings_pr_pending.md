---
name: settings-pr-pending
description: Owner turned owner_answer_proof off on 2026-12-15 and wants that settings change (team.md etc., uncommitted on develop) included in the next PR
metadata:
  type: project
---

Owner ran `just set owner_answer_proof off` (2026-12-15) so "go with recommended options" now closes routine questions. The change sits uncommitted in the working tree of develop (.agents/team.md, .agents/owner-rules.md, .claude/settings.json, plus six .agents/checklists/* files already waiting).

**Why:** owner said "you need to include this change in next pr".

**How to apply:** when the next developer PR or a small kit-settings PR is prepared, make sure these files travel with it (via the developer or tech lead, never by me writing outside .agents/). Check `git status` for them before shipping; remove this note once merged.
