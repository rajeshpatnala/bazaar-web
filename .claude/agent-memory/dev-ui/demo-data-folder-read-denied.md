---
name: demo-data-folder-read-denied
description: web/src/demo/data/* was refused to Read and git diff (permission deny, 2026-12-04); report it, never read around it
metadata:
  type: project
---

On 2026-12-04 (slice 45b) Read of `web/src/demo/data/*` failed with "directory that is denied by your permission settings", and git diffs naming it were denied. Likely cause (inferred): the `Read(./data/**)` rule in `.claude/settings.json`, from commit 4f5cd38, matching any `data` folder.

**Why:** the rule protects the owner's `data/`; agents may not change permission settings or read the files another way.

**How to apply:** check whether Read works there before planning edits; if still denied, stop and tell the manager (owner fixes the rule or the folder is renamed). Do not print them via cat, git show or `pre-pr --dry-run`'s diff section.
