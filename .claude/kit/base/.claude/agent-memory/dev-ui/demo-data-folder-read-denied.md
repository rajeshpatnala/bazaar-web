---
name: demo-data-folder-read-denied
description: a code folder named data/ is refused to Read/diff by the owner-data rule; demo values now live in web/src/demo/samples
metadata:
  type: project
---

On 2026-12-04 (slice 45b) a code folder `web/src/demo/data/` was refused to Read and git diff (likely the `Read(./data/**)` rule matching any `data` folder). Owner Q21 renamed it to `web/src/demo/samples/`, which reads normally.

**Why:** the rule protects the owner's `data/`; agents may not change permission settings or read files another way.

**How to apply:** never name a code folder `data`. If a read or command is refused, stop and tell the manager; do not rerun or reword it.
