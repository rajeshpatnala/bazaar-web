---
name: gen-api-needs-openapi
description: In a fresh worktree `pnpm -C web gen:api` fails (no web/openapi.json); run `just openapi`, which writes it and then runs gen:api
metadata:
  type: project
---

Seen 2026-12-10 (PR 292): `web/openapi.json` is not tracked, so `pnpm -C web gen:api` alone fails with ENOENT in a new worktree. `just openapi` builds it from the server and regenerates `web/src/api/schema.d.ts`.

**Why:** briefs say "run `pnpm -C web gen:api`", and that is not enough in a worktree.

**How to apply:** use `just openapi` whenever a route's utoipa doc or responses change. Also: inline `python3 - <<EOF` scripts are blocked by the command guard, so use Edit for file changes. Related: [[pre-pr-char-cap]].
