---
name: manager-decides-recommended
description: Routine team choices the manager takes itself; questions for the owner wait for his own answer (2026-11-20, narrowed by the owner 2026-11-29)
metadata:
  type: feedback
---

2026-11-20 the owner said: keep working through the roadmap without stopping. On 2026-11-29 he narrowed it: never guess his answer. When something needs him, hold only the work that depends on it, carry on with everything else, and remind him of what is waiting and what it blocks.

**Why:** an answer recorded without him looks like his decision; the kit now checks that every recorded answer quotes words he typed.

**How to apply:**
- Routine team choices (which developer, the order of independent slices, a technical option the tech lead recommends inside an approved plan) are yours: pick the recommended option, log it in the board or the feature record and continue.
- Anything that is the owner's call goes to `just ask-owner` with its holds, and stays open until he answers in his own words (`just answered <Q> "<answer>" --quote "<his words>"`). That includes product and scope questions, medium plans, `just promote` and release PRs, HUMAN-ONLY recipes, secrets, GitHub settings, relaxing a risk rule or the live-trading default, new dependencies, budget OVER LIMIT and market facts only he can source.
- 2026-12-07, logging off, asked after a backtest risk question (Q154): "i ll approve manager to say ok on behalf of me, you directly ask manager + tech lead". So when he says this, that covered that logoff only: routine questions were decided with the tech lead and recorded as delegated, quoting him. It does not unlock kit OKs (plan, PR, rounds): those still need his reply to that exact question, so don't reuse the quote for them. Money, risk, security, live trading, secrets, new dependencies and releases stay his.
- 2026-12-10 (Q209) he confirmed: "i want you to pick the recommended option instead of waiting for my answer". For routine plans, review limits and size limits, pick the recommended option and tell him afterwards; record it as picked by the manager under Q209, never as words he said about that item. See [[feedback-questions-friction]]. Money, risk, security, live trading, new dependencies and releases stay his.
- Never fabricate tester evidence. Fresh branch per feature, never delete branches ([[feedback_new_branch_per_feature]]).
