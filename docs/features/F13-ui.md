# F13 - UI screens, wave 1 (preview B, light premium, mocked API)

Status: building (UI wave 1; slice 0 of 5: shell and tokens)
Summary: a light, beginner-friendly shell with a permanent disclaimer, then an "Ideas to consider today" screen, a paper-order review dialog and a paper overview, all driven by MSW mocks.
Owner area: `web/` (nothing in `crates/`). Plan: `.agents/plans/F13-ui-slice1.md`. Preview: `previews/B-light-premium.html`.

## Acceptance criteria
- Any route (incl. not-found, session-ended, error) shows the disclaimer as a fixed footer: no props, no dismiss, no condition.
- Mode=paper: header shows the PAPER badge and a non-interactive "Live: off (set on the server)" note; no control can change the mode.
- Every amount goes through `formatInr` (Indian grouping, string/BigInt); every timestamp through `formatIst` / `formatIstIso`, whatever the browser zone.
- `/ideas`: cards with symbol, Buy/Sell tag, Entry/Stop/Target/Max loss, "Why this idea?"; loading, empty, error states; copy never says "will", "guaranteed" or "sure".
- "Review paper order": accessible dialog (focus trap, Esc, labelled) with PAPER badge, quantity, total, charges, max loss, time IST, "Not now" / "Approve paper order"; Approve sends the CSRF header and shows a result; no live wording.
- Each slice: unit tests, a11y basics (labels, roles, AA token contrast, reduced motion).

## What was built
- Slice 0: `web/src/styles/tokens.css` (CSS variables from preview B), `styles.css`, `app/AppShell.tsx`, `app/ModeBadge.tsx` (badge, read-only live note, server time in IST), `shared/ui/Disclaimer.tsx` (fixed footer), `formatIstIso`, aggregate `mocks/handlers.ts` with empty `ideas`/`orders`/`account` stubs, placeholder `/ideas` route.
- Slice 1 (BZ-502): `shared/ui/` Card, Tag, Button, Disclosure, Modal (labelled, Esc, Tab trap, focus return), Money (via `formatInr`), StateViews (Loading/Empty/Error), styled by `shared/ui/ui.css` from tokens only.
- Slice 2 (BZ-503): `/ideas` screen: `features/ideas/` (provisional `types.ts`, `queries.ts`, `IdeasPage.tsx` with `IdeaCard`), mock `GET /api/v1/ideas` in `mocks/ideas.ts`; shows symbol, Buy/Sell, max loss first, entry/stop/target, quantity, low-evidence, regime and data-delayed badges, Why panel; loading/empty/error states.
- Slice 3 (BZ-504): "Review paper order" button on each idea opens `features/orders/ReviewOrderDialog.tsx` (PAPER badge, quantity, max loss, total, charges, IST time; "Not now" / "Approve paper order"). Approve is the only caller of `POST /api/v1/approvals/{id}/approve`, with the `X-CSRF-Token` header (`getCsrfToken` in `api/client.ts`); result shown in the dialog. Mock routes in `mocks/orders.ts`; provisional types in `features/orders/types.ts`. No place-order route, no mode control.
- Slice 3 contract (PR 126 fix round, CR-126-1): `POST /ideas/{id}/paper-preview` returns `{approval_id, execution_mode, as_of, version, gate:{verdict,reasons}, expires_at, order:{...}, low_evidence}`; approve is `POST /approvals/{approval_id}/approve` with body `{version}` and header `Idempotency-Key` (one uuid per dialog open, reused on retry). The dialog fails closed unless `execution_mode` is `paper`, disables Approve on a non-allow verdict, an expired preview or a server refusal (with "Review again"), never says "nothing was recorded" after an unconfirmed failure, and the disclaimer sits above the scrim. Calls go through `apiJson` in `api/client.ts` (CSRF, 401 hook, timeout).
- TODO(BZ-512): server re-runs the DecisionGate on approve, binds the approval to the exact order, version and expiry, and makes the Idempotency-Key return the first outcome.
- TODO(BZ-509): replace the provisional types in `features/orders/types.ts` and `features/ideas/types.ts` and the `apiJson` calls with the generated schema types and `api`.
- Slice 4 (BZ-505): `app/Home.tsx` overview of the practice account (capital, day profit or loss, open positions, ideas count, regime and data-delayed badges, IST as-of; empty state "No high-quality setups today") from mock `GET /api/v1/overview` (`mocks/account.ts`, provisional `features/overview/`); main navigation (Home, Ideas; the paper-order review opens from each idea) in `app/AppShell.tsx`.

- LIVE plan slice 34, part 1 (kill switch state and engage): `features/safety/` (`KillSwitchPanel` in `app/AppShell.tsx`, inside `SessionGate`, above every route and outside the route error boundary). Generated types with runtime checks; `GET /api/v1/killswitch` polled every 5 s (hidden tab too) with a 10 s timeout, stopping on 401. Engage is offered in every state, behind one confirm step. The POST reply is never shown as the state: success or failure, the cache is cleared and re-read; a failed read shows UNKNOWN even with cached data; no answer, 408 or a server fault reads "result is unknown". The kill reason renders as text only (SEC-130-2). Mocks in `mocks/safety.ts`. Look: current, tokens only (owner O15).
- LIVE plan slice 34, part 2 (release and reason): release is offered only on a confirmed engaged state and needs the typed phrase, which only the server checks; confirm is disabled if the state or reason changes under the open dialog, and stays disabled until the dialog is reopened. The phrase is not kept in the mutation cache. The reason shown is the server's stored one (the first engage's, "unspecified" when blank). An engage clicked during a release is sent at once and again when the release request ends.
- LIVE plan slice 34, part 3 (alarms banner, `SafetyBar`, below the kill switch so alarms never push Engage down): `GET /api/v1/alarms` with the same polling rules and runtime checks; text only with IST time; says "Checking alarms" before the first answer; an unreadable list says "Alarms unknown" (also while a retry runs, when no list was ever read) and keeps the last list labelled out of date. A read 15 s old (one poll plus its time limit), or a clock set back, also reads as unknown, checked every second even when no new result arrives. A crash in the banner shows "Alarms unknown" and leaves the kill switch and disclaimer in place.
- LIVE plan slice 44, part a (engage reason): the engage dialog has an optional reason box, below its buttons, so the first focus and Tab order are unchanged; the dialog is anchored at the top so the warning does not move the buttons. Enter in the box engages like Engage now (not while composing text or on key repeat; owner, 2026-11-28). After a failed engage the box offers the same reason again until Cancel. Spell check is off, and the hint says the reason is recorded in logs and history. Up to 500 UTF-8 bytes is sent as typed (a lone half of a character pair is replaced). Over 500 bytes, a warning says it will not be saved, and Engage now stays enabled and sends a blank reason (owner, 2026-11-28); the box is not cut. The resend during a release carries the same reason. With no saved reason, the release dialog says the last engage may not have been saved.
- LIVE plan slice 44, part b1 (stale reading and unreachable alert): OFF and ENGAGED show the IST time of the last good read (outside the live region, so it is not announced on each poll). A read 15 s old, a clock set back, or an old cached read shows UNKNOWN; the age is worked out from the read's stamp, rechecked at least every second and when the tab is shown again (`useTooOld`, shared with the alarms banner). The session probe has a 10 s time limit and repeats every 5 s while it fails (not after a 401). The "cannot reach" alert clears when a probe succeeds, or while a kill switch read newer than the first failure is the latest result and is not too old (same 15 s and clock rules); a session-ended latch stays.
- LIVE plan slice 44, part b2 (hotkey): Ctrl+Shift+K (also while typing) opens the engage confirm above any open dialog; it never engages and no key releases (owner, 2026-11-28). Like the button, it does nothing while an engage is being sent or the session gate hides the panel. `Modal` now renders into the body and only the top dialog takes keys; titles keep their old size. When a hotkey-opened confirm closes, focus never returns to the control that had it: it goes to the box of the dialog underneath, or to the panel's Engage button when none is open (to the panel's box while an engage is being sent, as the button is then disabled) (PR 211 review).
- LIVE plan slice 44, part b3 (pinned bar): a slim sticky bar holds the kill switch status, read time and stop button; nothing else is pinned (owner, 2026-11-28). Wide page content now scrolls in `.shell-page`, because a scrolling `main` stops the bar from sticking. `useKillSwitchView` sees any kill switch write in flight and owns the only state-to-tag map. The confirm now follows the hotkey focus rule however it was opened: the box of the dialog underneath, else the bar's Engage button, else (disabled) the bar. The one panel instance stays the only hotkey owner. A failed engage or release, or the session-ended text, takes focus when no dialog is open, so the page scrolls to it. AC44b-2: code done, pending T2.

## Disclaimer wording
- Owner approved 2026-11-21: "For education and personal analysis. Not investment advice; not SEBI registered; markets carry risk. Past performance does not guarantee future results." Applied in `crates/core/src/disclaimer.rs`, `web/src/shared/disclaimer.ts`, README, the compliance skill reference and the regime doc comment; byte-equality pinned by `rust_and_ts_disclaimers_are_byte_equal`.

## Decisions
- Preview B, system/Georgia fonts only, no webfonts, no new dependency.
- Disclaimer "not SEBI registered" wording was applied in PR 103 on 2026-11-21 with owner approval, in lockstep in `crates/core/src/disclaimer.rs` and `web/src/shared/disclaimer.ts` (byte-equality test in `crates/cli/tests/workspace.rs`).
- The preview's disabled Live toggle becomes a read-only note: live is chosen on the server, never in the UI.
- Time shown comes from `status.server_time`, never `Date.now()`.
- Types for ideas, order preview and account are provisional (`// PROVISIONAL`) until F13 server slices publish OpenAPI.

## Known limits
- Kill switch and alarms: they appear only after a first successful session probe (`auth/me`), because writes need its CSRF token; a later failed probe keeps them, with a "cannot reach the server" alert, and only a 401 removes them (the session then stays ended until a probe succeeds). Engage does not cancel accepted orders or close open positions. No engage hotkey yet (LIVE slice 44, part b2). An Engage clicked during a release is sent again after the release request ends; a release the server queues later than that (after the browser gave up on it) could still win, which the next read shows as OFF. If the page is closed, reloaded or logged out during the wait, the second engage is not sent (or is refused), so a release that landed after the first one wins.
- Mock data only; no real recommendations; no server routes, WS, charts, dark theme or live-mode UI.

## Deferred
- LIVE slice 43 (before slice 33): RISK-196-1 and RISK-196-4, server engage count; a stale release gets 409 and Confirm is disabled when the count moved.
- DONE (LIVE slice 44, part a): reason input on Engage (500-byte cap), RISK-196-3 resend tests, RISK-196-5 unsaved-engage wording.
- SEC-208-1 (Rust, separate slice): remove the reason value from the engage log line in `crates/server/src/routes/killswitch.rs`; the stored history already holds it.
- PR 205 nits (target: the next `web/` slice that touches the alarms banner or token tests): CR-205-1 (the `muted` on `red-bg` contrast case tests a pair no style uses); CR-205-2 (confirm `AlarmDto` and `GET /api/v1/alarms` are in the generated types; covered by the CI typecheck); CR-205-3 (the alarm error boundary has no reset, so "Alarms unknown" stays until reload).
- DONE (LIVE slice 44, part b1): RISK-205-5 (a re-mounted banner could paint an old empty list as no alarms for one frame); `useTooOld` is now old on the first frame.
- T2: sleep and wake of a real computer with the kill switch on screen (UNKNOWN until the next read).
- T2: real-browser check at 320x568 of the kill switch with the alarms banner (RISK-205-3), and of the engage dialog with a too-long reason and the release dialog with no saved reason; that Cancel and Engage now stay still when the warning appears and goes, and the dialog clears the disclaimer (CR-208-1); Esc in the reason box closes the whole dialog (RISK-208-4): decide whether it should clear the box first.
- DONE (PR 103): add "not SEBI registered" to the disclaimer in `crates/core/src/disclaimer.rs` and `web/src/shared/disclaimer.ts` together.
- Swap provisional types for generated schema types (F13 server slice).
- WebSocket events replacing polling mocks (F13 server slice).
- CR-124-4: per-idea validation deferred to BZ-509 (generated types)
- Owner to confirm the disclaimer wording, the read-only live note and the "Ideas to consider today" copy.
- RISK-194-3: kill state and stop button inside the order dialog, Approve disabled while engaged or unknown (LIVE slice 37); kill hotkey DONE (LIVE slice 44, part b2).
- RISK-194-4 (code done in LIVE slice 44, part b3, pending T2; stays open until the T2 browser pass records the result): compact stop and status kept visible, minding the `.shell-main` overflow, checked narrow and at 720 px.
- DONE (LIVE slice 44, part b1): RISK-194-7: show UNKNOWN when the last read is older than about 15 s, or show its IST time.
- DONE (LIVE slice 44, part b1): RISK-194-10: unreachable alert clears once the server answers.
- DONE (LIVE slice 44, part b3): RISK-210-4 (old-reading tests against the pinned bar), RISK-210-5 ("sending" and the tag map live in `useKillSwitchView`), RISK-211-3 (one hotkey owner), RISK-211-8 (CSS tests no longer depend on the working directory or declaration order).
- RISK-211-5, RISK-211-6 (T2 real browser): at 320x568 and 720 px check the order review and the engage confirm stacked on it (disclaimer visible, no figure covered; two scrims dim twice); check that Ctrl+Shift+K opens the confirm in the owner's browser (if unreliable, keep the chord and say so in the panel's Why text). For the pinned bar, at 320x568 and 720 px, also at 200% text size: Tab through Ideas and the order review; no focused control or figure sits under the bar or the bottom disclaimer (if the bar wraps taller than 7.5rem, raise the padding or keep it to two rows); Cancel and Escape while scrolled, and focusing the bar button, do not move the page; a failed engage from the bar scrolls its text into view; a screen reader still finds the "Kill switch" region (`display: contents`; if lost, give the bar the region role and name, RISK-212-5).
- CR-212-3 (next `web/` safety slice): `aria-atomic="true"` on the bar's live region, so a change is read with "Kill switch".
- CR-212-4 (nit, deferred): its `overflow` and `tokens.css` checks are already covered by the RISK-212-2 test fix; nothing else is open unless the reviewer says so.
- CR-194-5: split the two-value `const` in `features/safety/queries.ts` (next UI slice, nit).
- DONE (LIVE slice 42): RISK-194-8, server returns the stored kill reason, from one row read with the state; `null` when the stored switch is off (also if only the latch is set) or unreadable. A repeat engage writes no row, so the reason is the first engage's.
- RISK-194-5 (server part): cancel open orders on kill engage (LIVE slice 41, before slice 33).

## History
- 2026-11-21: slice 0 (shell, tokens, disclaimer, IST helper, stubs).
- 2026-11-21: slice 1 (shared UI components, BZ-502).
- 2026-11-22: slice 2 (ideas screen, BZ-503).
- 2026-11-22: slice 3 (paper-order review dialog, BZ-504).
- 2026-11-22: slice 4 (overview and navigation, BZ-505).
- 2026-11-26: LIVE plan slice 34 part 1 (kill switch state and engage).
- 2026-11-26: fix: in the order review dialog, an early expiry timer re-arms, and the timer is set for at most one second before it re-reads the clock, and the Approve click re-reads it and sends nothing once expired. A running, paused or failed re-preview keeps Approve disabled, and neither the preview nor the approve request is queued when the browser reports offline. Browser sleep and tab throttling were not tried in a real browser; the server's expiry check remains the authority.
- 2026-11-26: LIVE plan slice 34 part 2 (typed-phrase release).
- 2026-11-26: LIVE plan slice 34 part 3 (alarms banner).
- 2026-11-28: LIVE plan slice 44 part a (optional engage reason).
- 2026-11-28: LIVE plan slice 44 part b1 (stale kill switch reading and unreachable alert).
