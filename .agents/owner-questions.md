# Waiting on the owner

Written by `just ask-owner`, closed by `just answered`. The work listed under "holds" waits for the answer; everything else carries on.

- [x] Q1 (asked 2026-11-30T00:32, reminded 2026-11-30T00:32, answered 2026-11-30T00:39): Reviews found safety gaps in the tool upgrade; how should we handle them before saving it? | holds: KIT-UPGRADE-4 | answer: lets merge 215, we ll upgrade the kit again, to fix the loopholes
- [x] Q2 (asked 2026-11-30T01:50, reminded 2026-11-30T01:50, answered 2026-11-30T02:06): The line limiting Rust builds is gone from your rules file. Should I save that removal to the project? | holds: nothing | answer: new upgrade will take care of limiting rust builds, so dont worry about now, go ahead and merge it with other rust changes, dont create a small PR, and build rust again
- [x] Q3 (asked 2026-11-30T03:01, reminded 2026-11-30T03:01, answered 2026-11-30T03:31): A team tool bug stops demo mode part 2 from picking up the tester's tests. How should we get past it? | holds: LIVE-S45B | answer: Fix the tool first; I'll continue tomorrow
