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
- LIVE plan slice 44, part b3 (pinned bar): a slim sticky bar holds the kill switch status, read time and stop button; nothing else is pinned (owner, 2026-11-28). Wide page content now scrolls in `.shell-page`, because a scrolling `main` stops the bar from sticking. `useKillSwitchView` sees any kill switch write in flight and owns the only state-to-tag map. The confirm now follows the hotkey focus rule however it was opened: the box of the dialog underneath, else the bar's Engage button, else (disabled) the bar. The one panel instance stays the only hotkey owner. A failed engage or release, or the session-ended text, takes focus when no dialog is open, so the page scrolls to it. AC44b-2: passed in a browser (LIVE slice 50, see the T2 block).
- LIVE plan slice 45b (demo mode data, `web/src/demo/`, values in `demo/samples/`): in demo mode (`pnpm dev:demo`) approve always answers `rejected`, "Demo only: nothing was sent or recorded.", in every state, and leaves the approvals list unchanged. The kill switch follows the real route's engage and release codes (first reason kept, typed release phrase, 500-byte cap, escaped reason). One invented alarm, and one invented pending approval whose times are computed once, when the demo module loads. All state is in memory only: a reload releases the demo kill switch and restarts the times. The overview answered from the shared mocks until slice 45e.
- LIVE plan slice 45e (demo overview and approvals): the demo overview is invented (every figure known, a negative day profit or loss, PAPER). The approvals list has two rows, one 30 s from expiry and one fresh, stamped at the first read and kept until a reload (this replaces 45b's one row stamped at module load). A row past its expiry stays listed. Each row takes symbol, side and quantity from a demo idea whose preview is allowed. No screen route answers from the shared account or order mocks; tests walk every demo body for money strings and every `demo/samples` file for an outside source.
- LIVE plan slice 45d (demo ideas and preview): demo mode has five invented ideas (RELIANCE, HDFCBANK, INFY, HINDUNILVR, MARUTI), including a low-evidence one (INFY) and a data-delayed one (HDFCBANK). Each paper preview is built from its own idea, with fixed charges and total; only its times are computed. Allowed sizes plus charges (never counted below `min_charges_slippage_buffer`) fit the per-order limits of `config/risk.toml`; the delayed idea's preview is `block` (names G15, prices shown 20 minutes old) and so is the low-evidence one (names G01; the demo has no override step); an allowed preview says no safety rules are run; an unknown idea id is a 404 `not_found`.

## Screen states (LIVE slices 35a1, 35a2)
- Blocked idea: a "Blocked" tag and the server's reason then "(rule <rule>)" as plain text; no Quantity, no Max loss, no Review button; entry, stop and target stay. A blocked idea carrying a size, or an open idea without one, makes the whole answer a shape error ("Could not load ideas.").
- Review shows only on an unblocked card of the latest good answer; the click looks the idea up in the latest answer, so one now blocked or gone opens nothing. The dialog still fetches a fresh preview and the server decides. A failed refetch keeps the last cards, their "As of" time and the error note.
- Unavailable: an answer with `unavailable { code, reason }` and no ideas shows only a panel: "Login required" (code `kite_login_required`, with "Log in to Kite again to see today's ideas.") or "Ideas are not available right now", then the reason as text. Unavailable with ideas is a shape error.
- Stale: if any idea has `data_delayed`, a note "Some prices are delayed, so these figures may be out of date." sits under the "As of" time; the browser computes no age.
- Unknown figure (overview): `capital` or `day_pnl` null with its `unknown_reasons` text shows "Unknown" and the reason as plain text, never Rs 0. A null without a reason, a reason for a present figure, a blank or multi-line reason, a figure without exactly 2 decimals or a signed `capital` is a shape error ("Could not load the overview."), which also removes an earlier card. Any failed overview read hides the card until a good answer.
- Provisional until slice 35b replaces them with generated types: `Idea.blocked`, nullable `Idea.quantity` and `max_loss`, `IdeasResponse.unavailable`, nullable `Overview.capital` and `day_pnl`, `Overview.unknown_reasons`. Deferred to 35b (RISK-248-3): a delayed idea that is not blocked still shows its size and Review; 35b decides, with the server's A3 behaviour, whether `data_delayed && !blocked` becomes a shape error or hides the size and Review. The server's gate verdict in the review dialog still decides.

## Demo mode scenarios (LIVE slices 45c, 45e, 35a2)
- `?demo=` or the banner's "Demo scenario" select: `normal`; `slow` (each answer 3 s late); `fail` (503 `demo_unavailable` on known `/api` routes except `GET /api/v1/auth/me`, unknown routes stay 501); `stale` (every `as_of` 20 minutes old, `data_delayed` true, every paper preview blocked as delayed); `expire` (a preview expires 15 s after it is answered, a listed approval 15 s after the first answer with its id).
- Demo isolation (LIVE slice 49): MSW's `onUnhandledFrame` lets through only same-origin Vite dev sockets (`isViteDevSocket`: root path, same host, matching ws/wss); every other socket, `/api` and `/auth` included, errors. The owner checks HMR and reload in a browser at BZ-590.
- `login` (ideas answer `unavailable` `kite_login_required` with no cards; the overview's `day_pnl` is unknown with a reason) and `unavailable` (ideas answer `unavailable` `no_scan`); every other route answers as normal. Demo mode also lists a sixth idea, TCS, blocked by rule G07 with no size and no preview (404 "This demo idea is blocked, so there is nothing to review.").
- Any other, empty or repeated value shows normal with "Unknown demo scenario: showing normal". The select changes the URL and reloads, which resets all demo state; nothing is stored in the browser.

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

## T2 browser check (LIVE slice 50)
Run on 2026-12-11 at commit `1b275ec` in Google Chrome 158.0.8127.88, headless, driven with real mouse and key events (DevTools protocol), mobile viewport emulation at pixel ratio 2. App: demo mode only, `VITE_DEMO=1 vite --mode demo --port 5187 --strictPort --host 127.0.0.1` in `web/`; every request went to that address.

| Check | Viewport | Result | Seen |
|---|---|---|---|
| AC-501: kill switch with the alarms banner; state OFF, ENGAGED, UNKNOWN; page top and bottom; Ideas | 320x568, 720x800 | pass | Bar, state and button uncovered, no sideways page scroll; click, Tab then Enter, and Ctrl+Shift+K open the confirm; Release reachable. At 320x568 the alarms banner itself starts below the first screen. |
| AC-502: the reason never blocks engaging (empty, over 500 bytes, Enter) | 320x568 | pass | Engaged; the reason reads "unspecified". |
| AC-502: engage, release and stacked dialogs clear the disclaimer | 320x568 | pass | Dialog ends 9 px above the demo footer. The engage and release dialogs open scrolled, with the title out of view. |
| AC-502: buttons stay still while typing, engage dialog | 320x568 | fail | At byte 501 the warning appears above the box, the dialog scrolls and Cancel and Engage now move up 35 px; they stay there after deleting back. |
| AC-502: buttons stay still while typing, engage dialog | 720x800 | pass | No movement. |
| AC-502: buttons stay still while typing, release dialog with no saved reason | 320x568 | fail | Still up to 500 bytes. At 501 "That is too long to be the phrase." pushes the buttons down 42 px, partly under the dialog's edge; they return when cleared. The missing reason was injected into the page's read, because the demo cannot produce it. The "No saved reason" text shows and Confirm stays disabled until the phrase is typed. |
| AC-502: Esc in the reason or phrase box, alone and stacked on release or order review | 320x568 | pass | Only the top dialog closes; nothing is sent; Enter right after does nothing; the typed reason is dropped. |
| AC-503: `normal` and unknown, empty or repeated values | 320x568 | pass | TCS blocked (G07) with no size or Review; blocked previews cannot be approved; approve answers "Not approved". Bad values show the "Unknown demo scenario" notice. |
| AC-503: `stale` | 320x568 | pass | "Data delayed" and the delayed note; all five previews not passed (G15), Approve disabled. |
| AC-503: `fail` | 320x568 | pass | Kill switch and alarms UNKNOWN; overview and ideas "Could not load"; no Review. A failed engage says so and the state stays UNKNOWN. |
| AC-503: `login` | 320x568 | pass | Day profit or loss "Unknown" with its reason; ideas "Login required", no cards. |
| AC-503: `unavailable` | 320x568 | pass | "Ideas are not available right now", no cards. |
| AC-503: `slow` | 320x568 | pass | While loading: "Checking the kill switch. Do not assume it is off.", no Review, no Approve. |
| AC-503: `expire` | 320x568 | pass | Approve disabled after 15 s with "These figures have expired"; nothing sent. |

Also seen: at 320 px the Home overview is 17 px wider than its box, so figures are clipped on the right.

Not run: a real phone, touch or on-screen keyboard; a headed browser; Safari or Firefox; 200% text size; a screen reader; sleep and wake; the rest of RISK-211-5 and RISK-211-6, including Ctrl+Shift+K in the owner's own browser.

## Deferred
- RISK-239-1 (LIVE slice 37, approvals list UI): a listed row is shown without its verdict; approving it must always open the review dialog first (AC-362).
- RISK-239-2 (backlog, when AC-364 reaches the demo): every demo preview answers `approval_id` `demo-preview-1`, and under `?demo=expire` each answer gets its own 15 s window; then either issue a new `approval_id` per preview answer or keep the first expiry per `approval_id`.
- RISK-239-3 (LIVE slice 37, AC-371): demo approve answers the generic `rejected` for an expired listed row instead of the `approval_expired` Problem; include the listed expired row a2 (`000000000000000000000000000000a2`) in `demo_approve_names_refusal_rule`.
- RISK-239-4 (LIVE slices 37a/38a, when positions get demo data): make the demo overview's `open_positions` 1 and `day_pnl` -420.00 consistent with the demo positions (the route answers 501 `not_in_demo` today).
- LIVE slice 43 (before slice 33): RISK-196-1 and RISK-196-4, server engage count; a stale release gets 409 and Confirm is disabled when the count moved.
- DONE (LIVE slice 44, part a): reason input on Engage (500-byte cap), RISK-196-3 resend tests, RISK-196-5 unsaved-engage wording.
- SEC-262-3, RISK-262-3, CR-262-1: defer: slice 43b (stale_release_code_is_kill_switch_changed), owner Q134 for SEC/RISK
- RISK-262-1: defer: slice 43b (count_free_release_is_unreachable), owner Q134
- RISK-262-2: defer: slice 43b (confirm_disabled_when_count_changes, plus tripped-day exit case), owner Q134
- RISK-287-1: `defer: backlog owner Q211 accepted; slice 41b (count_free_release_is_unreachable)`
- RISK-287-2: `defer: backlog owner Q211 accepted; slice 41b (tripped_day_exit_makes_open_release_stale)`
- RISK-287-3: `defer: backlog owner Q211 accepted; slice 49 (demo_load_id_is_random)`
- RISK-287-4: `defer: backlog owner Q211 accepted; slice 41b (kill-switch handbook release body)`
- RISK-287-5: `defer: backlog owner Q211 accepted; slice 41b (ac433_stale_release_code_is_kill_switch_changed)`
- RISK-287-6: `defer: backlog owner Q211 accepted, keep field text; slice 41b (ac433_over_long_count_is_422)`
- DONE (LIVE slice 43c): RISK-287-7, CR-287-6, a lost kill switch reply is 500 "result unknown", never "Nothing was done".
- DONE (LIVE slice 43a): SEC-208-1, the engage log line no longer carries the reason value; it logs the actor, already_engaged and reason_len.
- PR 205 nits (target: the next `web/` slice that touches the alarms banner or token tests): CR-205-1 (the `muted` on `red-bg` contrast case tests a pair no style uses); CR-205-2 (confirm `AlarmDto` and `GET /api/v1/alarms` are in the generated types; covered by the CI typecheck); CR-205-3 (the alarm error boundary has no reset, so "Alarms unknown" stays until reload).
- DONE (LIVE slice 44, part b1): RISK-205-5 (a re-mounted banner could paint an old empty list as no alarms for one frame); `useTooOld` is now old on the first frame.
- T2: sleep and wake of a real computer with the kill switch on screen (UNKNOWN until the next read).
- DONE (LIVE slice 50, see the T2 block): RISK-205-3, the kill switch with the alarms banner at 320x568.
- CR-208-1, OPEN (T2 fail, LIVE slice 50): at 320x568 Cancel and Engage now move 35 px when the too-long warning appears. The dialog does clear the disclaimer.
- RISK-208-4 (checked, LIVE slice 50): Esc in the reason box closes only the top dialog and drops the typed text. Still to decide: whether the first Esc should clear the box instead.
- DONE (PR 103): add "not SEBI registered" to the disclaimer in `crates/core/src/disclaimer.rs` and `web/src/shared/disclaimer.ts` together.
- Swap provisional types for generated schema types (F13 server slice).
- WebSocket events replacing polling mocks (F13 server slice).
- CR-124-4: per-idea validation deferred to BZ-509 (generated types)
- Owner to confirm the disclaimer wording, the read-only live note and the "Ideas to consider today" copy.
- RISK-194-3: kill state and stop button inside the order dialog, Approve disabled while engaged or unknown (LIVE slice 37); kill hotkey DONE (LIVE slice 44, part b2).
- DONE (LIVE slice 44, part b3; passed in a browser in LIVE slice 50, see the T2 block): RISK-194-4, compact stop and status kept visible at 320x568 and 720 px.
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
- 2026-12-11: LIVE slice 50 (real-browser check of the kill switch, its dialogs and the demo scenarios).
- 2026-11-26: LIVE plan slice 34 part 1 (kill switch state and engage).
- 2026-11-26: fix: in the order review dialog, an early expiry timer re-arms, and the timer is set for at most one second before it re-reads the clock, and the Approve click re-reads it and sends nothing once expired. A running, paused or failed re-preview keeps Approve disabled, and neither the preview nor the approve request is queued when the browser reports offline. Browser sleep and tab throttling were not tried in a real browser; the server's expiry check remains the authority.
- 2026-11-26: LIVE plan slice 34 part 2 (typed-phrase release).
- 2026-11-26: LIVE plan slice 34 part 3 (alarms banner).
- 2026-11-28: LIVE plan slice 44 part a (optional engage reason).
- 2026-11-28: LIVE plan slice 44 part b1 (stale kill switch reading and unreachable alert).
- 2026-12-07: LIVE plan slice 43a (server kill-switch engage count, SEC-208-1 log line).
- 2026-12-10: LIVE plan slice 43c (lost kill switch reply is an unknown result; release-body helper and 409 key ahead of 43b, for the review size cap).
- 2026-12-10: LIVE plan slice 43b (release checks the engage count). Done: RISK-231-3, RISK-231-5 (never on the Deferred list). Its Deferred lines (slice 43, 43b) close in a docs follow-up: the review size cap.
