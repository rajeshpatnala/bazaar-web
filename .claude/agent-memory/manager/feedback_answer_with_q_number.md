---
name: feedback-answer-with-q-number
description: Owner will answer owner questions as "QXXX: 1" so the kit records them; show the Q number when asking
metadata:
  type: feedback
---

Owner replies to questions in the form "Q<n>: <answer>" (agreed 2026-12-09). The kit records a short reply only against the question asked just before it, and refuses batch replies.

**Why:** many bare "1" replies failed to record because a newer question existed; each cost a round trip.

**How to apply:** when asking an owner question, end with "Reply like Q<n>: 1" using the id from `just ask-owner`. Record with `just answered Q<n> --quote "<whole reply>"` (the quote naming Q<n> is accepted out of order). Never ask a second question before the first is recorded.
