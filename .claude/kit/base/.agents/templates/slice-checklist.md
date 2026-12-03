# Slice checklist (standard lines)

The tech lead copies this into the plan once per slice with `just slice-checklist <F> --slice <n> --write`, then
answers every line. An answer is either the acceptance criterion that covers it (`AC-3`, written in the plan's
Acceptance criteria section as `- AC-3: Given ..., when ..., then ...`) or `n/a: <why it doesn't apply>`.
The manager runs `just slice-ready <F> --slice <n>` before launching the developer; a blank line, an unknown AC or a
missing line sends the slice back to the tech lead. Lines the reviews later show were missing are added with
`just checklist-learn` (they go to .agents/checklists/slice-learned.md, which upgrades never overwrite).

| # | check | answer |
|---|---|---|
| C1 | Failure paths: what happens on an error, a timeout, a retry and a half-finished write | |
| C2 | Controls that must be disabled: when must a button, action or job NOT run (late or early timer, clock change, sleeping or offline device, a refresh that failed or is still running, a re-check at the moment of the click, a queued action) | |
| C3 | Limits and edge cases: empty, zero, maximum, duplicate, out of order, two at once | |
| C4 | Live or money path: can this reach real orders, real money, real data or production, and what stops it | |
| C5 | Security: input from outside, secrets, who is allowed to do this | |
| C6 | Data: what is stored, changed or deleted, and can it be undone | |
| C7 | Guard proof: each guard above has a test that fails when the guard is removed | |
