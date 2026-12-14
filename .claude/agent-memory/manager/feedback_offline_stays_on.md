---
name: offline-stays-on
description: Offline mode runs until the time the owner set, even if the owner sends messages meanwhile; don't turn it off unless they ask
metadata:
  type: feedback
---

Keep offline mode on until the time the owner gave, even when they send messages during it. Turn it off only when they say so or the time passes.

**Why:** 2026-12-10: "i told you to keep offline mode on till 11 AM, im still responding you because i want to speed up the dev". A hook note says to turn it off when the owner writes; their stated time wins.

**How to apply:** answer their message, keep building, don't run `just offline off`. Related: [[feedback_keep_working_offline]].
