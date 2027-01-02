# Owner rules

Standing decisions by the project owner. They apply to every task and every part of the product, not only where
they were first said. A hook adds this list to every agent automatically, so dispatch prompts don't repeat it.

The manager adds a rule whenever the owner corrects something that could happen again ("no pinned scroll",
"every section fits the screen", "amounts always show two decimals"), then checks the whole product for the same
problem in one go. One line per rule, newest last, at most 20; merge or retire old ones rather than growing the list.

<!-- example:
- No pinned/sticky/scroll-jacking effects.
- Every section (heading + cards) fits the visible viewport on desktop.
-->
- Until paper trading works end to end (owner, 2026-12-16): the manager decides process questions (plans, size exceptions, dependencies) itself, taking the recommended option, and tells the owner afterwards in one line; the decision is recorded as the owner's answer under this rule. Money, risk and security review findings in paper-trading work are also decided with the recommended option (owner, 2026-12-24: "loosen it and take recommended for paper trading"); each decision is logged in `.agents/decisions.md` for the owner to read afterwards. Live-trading questions, settings that loosen a check, and accepting a safety risk still wait for the owner's own words. Unchanged: the product safeguards in CLAUDE.md (every order needs an in-app user approval, paper is the default mode, live trading is never a default feature, no real data or credentials).
- Never delete branches (local or remote) after a merge: the merge command must not pass the delete-branch flag; feature branches are kept as history (owner, 2026-11-18).
- Before coding, read `.agents/known-pitfalls.md` and the checklists named in your slice row (area done checklist, code-review checklist, risk-guardian PR checklist on its paths) (owner, 2026-11-23).
- Before a PR, self-review your diff against those checklists and the slice's failure modes; the handoff says "checklists: <sections>; self-check: <gaps fixed / none>" (owner, 2026-11-23).
- No slice is dispatched while its failure modes or policy decisions (plan template) are open (owner, 2026-11-23).
- Past 500 changed lines, stop: open what is done as its own PR and tell the manager (owner, 2026-11-23).
- At the end-of-feature test run (T2), the tester checks that every refusal test asserts which rule refused and every money test checks all fields that move (known-pitfalls #5) (owner, 2026-11-23).
- Consecutive slices in the same area go to the same developer while its context is under reuse_max_context (team.md); a fresh developer gets a handoff listing the earlier slices' major findings (owner, 2026-11-23).
    
- No cap on how many agents work at once (developers, testers alongside, early starts): only heavy builds and tests wait in the kit's build queue, one at a time (team.md heavy_builds_at_once). Never hold an agent back to protect memory (owner, 2026-11-29).
- Before opening a PR, the developer runs `just pre-pr` and clears every acceptance criterion that has no test; the PR is not opened with "FIX FIRST" open (owner, 2026-12-06).
- When a review finding is deferred, the tech lead's decision names the exact slice and test (`defer: slice N (test_name)`); the manager copies that wording unchanged into the fix brief and the feature record (owner, 2026-12-06).
- Tests first: before a developer starts, the tester and the slice's reviewers build the tests together in one shared list and each signs it; never run the developer and the tester at the same time; the same reviewers review the code once, pass or fail (owner, 2026-12-06). Exception (owner, 2026-12-24: "fix all"): a small slice (about 150 changed lines or fewer) that touches no money, risk, security or live-trading path needs only the tester and the code reviewer to sign; every other slice keeps all signers.
- "Approve with minors" passes and its minor points go to the backlog; a review round that re-checks only docs, tests or nit/minor points doesn't count toward the round limit (owner, 2026-12-06).
- A slice on a live path or on money/live-trading code stops at 300 changed lines on its first push; once it has had a review, fixes may take it up to 75 lines further (375) (owner, 2026-12-06; buffer 2026-12-10).
- Low-risk changes (docs, dev shortcuts, package version updates, CI-only changes after the security review) are approved by the tech lead; money, risk, security, live trading, rule files, new dependencies and plans stay with the owner; nothing merges automatically (owner, 2026-12-06).
- While the owner is offline the team keeps building slices of approved plans and doing research, parks questions on the work they hold, and stops at the budget limit or any money, risk or security decision (owner, 2026-12-06).
- PR titles are plain English the owner can understand at a glance: keep the `type(scope):` prefix, then say what changes in everyday words; no slice numbers, status codes, code names or ids (those go in the description). Bad: "27b3 first_outcome on 409 and ReplyLost decision_unconfirmed". Good: "feat(server): show a clear message when a trade decision reply is lost or repeated" (owner, 2026-12-10).
