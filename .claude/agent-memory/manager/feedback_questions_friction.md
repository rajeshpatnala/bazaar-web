---
name: feedback-questions-friction
description: Owner dislikes waiting on questions and usually takes the recommended option; decide routine team choices yourself, but an owner OK needs his own words
metadata:
  type: feedback
---

The owner finds frequent questions slow development and usually picks the recommended option. Confirmed 2026-12-10 (Q209): he wants the recommended option picked instead of waiting for him.

**Why:** questions held work until he replied.

**How to apply:** for routine team choices (test and team choices, how to split work) take the recommended option and tell him in one line. Never record an owner answer or owner OK (`just answered`, `just owner-ok`, `--owner-said`) unless he typed those words for that question; plan OKs, money, risk, security, live trading, dependencies and releases go to him (owner rule 2026-12-06, see [[feedback_manager_decides]]). Batch plan edits; a question holds only its own work.

2026-12-11: owner angry at a run of one-at-a-time questions after he had set the Approvals table to "no". Don't walk him through the open list. For a new safety finding, have the team fix it now rather than asking him to accept the risk. Check team.md Approvals before asking any plan, merge, dependency or budget OK.

Also 2026-12-11 he said he wants the safety-gap and review-limit questions turned off too. He was given `just set max_review_rounds 0` and `just set owner_wait off` to run himself (check team.md to see if he did). No setting turns off the owner's yes for accepting a safety finding, so fix those instead.

Later the same day he objected to a status report that listed the paused work as "until you decide" ("again and again?"). Leave parked items out of status updates unless he asks about them; never word them as something waiting on him.
