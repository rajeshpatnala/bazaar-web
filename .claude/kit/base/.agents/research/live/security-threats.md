# F14 - security review - design-live (threat model for live trading, no PR)

Verdict: BLOCK
Commit: 3340509514e0c23e016cc95b17aa3818511fc4af
Round: 1

BLOCK means: do not build or switch on live trading until each high and critical row has acceptance criteria in a slice. Paper work is not blocked.
Scope: current server auth, execution, broker crate (empty) and Track L of `LIVE-and-base-webapp.md`. Local `develop` was 6 commits behind origin.
Not read (access denied, not worked around): `crates/data/` (Kite client, token store; claims about it come from ADR 0002), `crates/core/src/secret.rs`, the secret-setting recipe. Broker, SEBI and Kite facts are "reported" and must be re-verified before live.

## Threats, ranked

| id | severity | category | file:line | issue | impact | fix | verify by | status | tech-lead decision |
|---|---|---|---|---|---|---|---|---|---|
| SEC-F14-1 | critical | secrets | docs/adr/0002-kite-token-storage.md:7 | Token, API key and secret are planned as plain files under `secrets/`, same OS user as browser extensions, dependencies, build scripts and coding agents. The ADR calls the access "read"; a Kite access token is reported to also allow orders. | Any code running as the owner can trade at Kite directly, skipping gate, approval, caps and kill switch. | Run live as a separate macOS user, from a release build outside any agent or dev checkout, secrets in Keychain; supersede ADR 0002. Residual risk stays and is told to the owner. | `live_refuses_secrets_inside_a_git_checkout`, `live_refuses_group_or_world_readable_secrets` | open | |
| SEC-F14-2 | high | authz | crates/execution/src/pipeline.rs:725 | At restart an `approved` but unsent order is sent by actor "system" after TTL, re-gate and guards, with no new click. | After a crash (or an edited database row) a real order can go out while the owner is not looking. | In any live mode never resume: end it blocked and ask for a new approval. | `live_restart_never_sends_approved_order` | open | |
| SEC-F14-3 | high | dos | crates/execution/src/pipeline.rs:306 | Kill engage is a command in the same FIFO queue as submit and decide; the latch is set only when it is processed. Each earlier decide can take several I/O timeouts. The 30 s HTTP timeout does not remove a queued command. | Approvals queued ahead of the Kill press are still sent; the UI may show a timeout while an order goes out. | Set the shared latch at the handle before queueing; re-check it just before the broker POST; drop decides whose caller is gone. | `engage_latches_while_decide_is_in_flight`, `queued_approval_after_engage_sends_nothing` | open | |
| SEC-F14-4 | high | authn | crates/server/src/security.rs:427 | Cookies are not port-scoped: the browser also sends this one to other servers on the same host name. A local process holding it can forge Host and Origin, read the CSRF token from `/auth/me` and approve. No logout, no step-up for approve; session 2 h idle, 12 h total. | Another local web app, or anyone at an unlocked screen, can approve live orders or release the kill switch. | Live approve, kill release and Kite login need a second proof not carried by the cookie (Q2); add logout and "end all sessions"; short idle limit in live. | `live_approve_with_cookie_and_csrf_only_is_refused`, `logout_ends_session` | open | |
| SEC-F14-5 | high | authz | crates/server/src/main.rs:136 | `BAZAAR_CONFIG_DIR` and `BAZAAR_DATA_DIR` (also via the dotenv fallback, main.rs:129) choose `risk.toml` (mode, limits, phrase) and the database. A fresh data folder has no kill switch, order counts, breaker history or audit. Ceilings and `compliance.toml` are owner-editable files. | One env line or file edit can change the mode, raise limits or silently reset every safety state. | Live: no dotenv, fixed paths outside the repo; go-live record binds data folder id, broker user id and hashes of risk and compliance files; mismatch or empty database refuses; upper limits also compiled in. | `live_refuses_env_selected_dirs`, `changed_risk_file_after_go_live_refuses`, `fresh_database_is_not_live` | open | |
| SEC-F14-6 | high | data-store | crates/server/src/state.rs:76 | No broker send exists yet. Idempotency replies are memory only; I found nothing that stops two instances or two data folders on one broker account. | Duplicate real orders; daily caps counted twice. | Single-instance lock per broker account; order tag persisted before send; never resend; unresolved Unknown engages kill; reconcile at start counts broker-side orders toward caps. | `second_instance_refuses_to_start`, `timeout_after_send_never_resends`, `unknown_order_engages_kill` | open | |
| SEC-F14-7 | high | authn | crates/server/src/security.rs:30 | The coming Kite callback is session-exempt; only the nonce protects it. Nothing yet pins which broker account the returned token belongs to. | Login forgery or wrong-account token; request token in a log; orders on an unintended account. | Single-use 5 min nonce minted only from a session route; strict query; never log it; compare returned user id with the configured one; failure keeps no token. | `callback_without_nonce_403`, `callback_replay_403`, `callback_wrong_user_stores_nothing`, `callback_logs_no_query` | open | |
| SEC-F14-8 | high | supply-chain | .claude/settings.json:1 | Live order code will be written and built by agents on the owner's machine. Hooks match command text and file names; they are guardrails, not isolation. No CODEOWNERS file was found (GitHub branch rules not checked). | A bad change or dependency can add a send path or read secrets during build or test. | Human review required on broker, execution, risk config, CI and lockfiles; owner builds the live binary from a reviewed tag; no broker secrets in any account where agents build. | `default_build_links_no_broker`, `only_broker_crate_has_order_post` | open | |
| SEC-F14-9 | medium | data-store | docs/adr/0003-audit-anchor.md:1 | Audit chain and checkpoint are unkeyed; order payloads are reloaded from the database. | Same-user tampering can hide or invent history. | Bind each approval to a hash of the shown snapshot; reconcile against the broker order book as the outside record; export a daily checkpoint off the machine. | `payload_changed_after_approval_snapshot_refuses`, `broker_order_without_local_intent_engages_kill` | open | |
| SEC-F14-10 | medium | authz | crates/server/src/dto/mod.rs:87 | Decision body is only approve or decline. The planned typed symbol and quantity guards against mistakes; it is not authentication. | A browser-only check would be skippable; repeated clicks become habit. | Server verifies typed symbol, quantity, mode and snapshot hash; one order at a time; no bulk approve. | `live_approve_wrong_typed_qty_refused`, `live_approve_stale_snapshot_refused` | open | |
| SEC-F14-11 | medium | logging | crates/server/src/main.rs:64 | `RUST_LOG` can raise third-party HTTP logging to trace. | Authorization header or form bodies may reach logs (not tested here). | Live pins HTTP, TLS and broker log targets whatever the filter says. | `trace_filter_leaks_no_token` | open | |
| SEC-F14-12 | medium | transport | crates/broker/src/lib.rs:1 | Order client, reply parsing and network rules are unwritten. Static IP rule is reported. | Redirect or proxy leaks the token; an odd reply read as success; IP rejection loops. | Own POST client: exact host, HTTPS, no redirect, proxy or retry, timeouts, size caps; unrecognised reply is Unknown; auth or IP error engages kill and clears login; no third-party relay. | `order_post_follows_no_redirect`, `unrecognised_reply_is_unknown`, `ip_rejection_engages_kill` | open | |
| SEC-F14-13 | medium | authn | crates/server/src/main.rs:214 | Launch URL with token is printed and passed to `open` as an argument (briefly visible to local processes, stays in scrollback and history). While the server is down another process can take port 8787 and receive the cookie or callback. | A race for the first session; a look-alike page. | Live: treat an already-used launch link or a busy port as an alarm; Bazaar pages never ask for broker password or TOTP. | `busy_port_refuses_start` | open | |
| SEC-F14-14 | low | authz | config/risk.toml:77 | The kill release phrase is a fixed, known text. | Stops accidents only. | Cover release with the Q2 step-up; do not present the phrase as security. | `live_release_needs_step_up` | open | |
| SEC-F14-15 | question | authz | .agents/plans/LIVE-and-base-webapp.md:216 | Owner decisions Q1 to Q6 below. | Blocks the dependent slices. | Answer before F14 slices are dispatched. | decision record | open | |

## What already protects (keep, and re-test with live on)

| area | in place today |
|---|---|
| Network | binds 127.0.0.1 only, no host flag; Host allowlist; Origin required on non-GET and upgrades; no CORS; 1 MiB body cap and request timeout |
| Browser | one-time 256-bit launch token (10 min); HttpOnly, SameSite=Strict cookie; per-session CSRF; strict CSP, nosniff, no-referrer, no-store on API; request logs carry method and path only |
| Order path | no place-order route; `ApprovedOrder` is made only inside `execution`; approval has TTL, fresh-quote re-gate, drift check, atomic single decision; send timeout becomes Unknown and is not resent |
| Safety stops | persisted kill switch with in-process latch, unreadable means engaged; breaker engages it; rate limiter, daily order cap and per-order rupee cap; reduce-only checked against held less pending exits |
| Mode | `paper` default, from `risk.toml`, no HTTP write; `auto` unlock evidence all false; `live-trading` not a default feature; `crates/broker` is empty |
| Records | hash-chained audit with checkpoint, checked before the port is bound; new data folder 0700 |
| Build | cargo deny, `pnpm audit`, gitleaks, pinned CI actions, weekly run; CI has no broker keys |

## Missing (not built)
Kite login and callback route, order client, `LiveExecutor`, broker order store, reconcile, go-live record, step-up proof, logout, instance lock, live restart rules, real `config/compliance.toml` (placeholder), static IP decision, incident drill.

## Required acceptance criteria for later slices

Any Unknown refuses and names the rule. Test names are those in the table above unless new here.

| slice (Track L) | criterion | tests |
|---|---|---|
| L0 contract and ADR | Supersede ADR 0002 for live (storage, OS user, true token power); copy this list into the F14 record; order calls only in `crates/broker` | `only_broker_crate_has_order_post` |
| Kite login (Track A, before real use) | SEC-F14-7; token never in DTO, log or error; expiry or auth error clears it and blocks sends | `callback_*`, `expired_token_sends_nothing` |
| Kite orders | SEC-F14-11, -12; default build links no order code; tests use a local fake only | `default_build_links_no_broker`, `order_post_follows_no_redirect`, `trace_filter_leaks_no_token` |
| LiveExecutor and order store | Tag persisted before send; failed write sends nothing; latch checked just before POST; caps survive restart; SEC-F14-6 | `tag_write_failure_sends_nothing`, `queued_approval_after_engage_sends_nothing`, `live_caps_survive_restart` |
| Tracker and reconcile | Mismatch, unknown order or unreadable book engages kill; nothing sent before the first clean reconcile; broker positions cap reduce-only quantity; kill cancels open broker entry orders and alarms on each failure | `no_send_before_clean_reconcile`, `exit_qty_capped_by_broker_position`, `broker_cancel_failure_alarms` |
| Restart and kill ordering | SEC-F14-2, -3 | `live_restart_never_sends_approved_order`, `engage_latches_while_decide_is_in_flight` |
| compose_live and go-live | Human-only recipe, denied to agents in settings and hooks; SEC-F14-1, -5; every compliance item fresh with evidence; go-live expires and any file or build change voids it | `live_refuses_env_selected_dirs`, `stale_compliance_item_refuses`, `go_live_voided_by_changed_file` |
| Mode and typed confirmation UI | Mode server-sent and read-only; unknown disables approve; SEC-F14-4, -10, -14 | `no_route_writes_mode`, `unknown_mode_disables_approve`, `live_approve_with_cookie_and_csrf_only_is_refused` |
| T2 on fake broker | Drills: kill during a send, crash before and after POST, token expiry mid-day, IP rejection, tampered database, second instance. Refusal tests assert the rule; money tests check every field | tester plan |
| Every F14 PR | security-reviewer and risk-guardian; owner review per SEC-F14-8 | |

## Your own safety steps (owner, plain words)

1. Know the limit: if a bad program runs on your Mac under your login, Bazaar cannot stop it from using your Zerodha login token.
2. Use a separate Mac user only for live trading. No coding agents, new packages or random apps there. Turn on FileVault and screen lock; lock when you step away.
3. In that user, use a browser with no extensions, only for Bazaar and Zerodha.
4. Turn on two-factor login at Zerodha and your email. Type your Zerodha password and code only on Zerodha's own page.
5. Keep only money you can afford to lose in the trading account, and start with small limits.
6. Before day one, practise on your phone: log out all sessions, cancel orders, exit positions, and disable the API app in the Kite developer console.
7. Never share screenshots or terminal text showing the launch link or keys. Never open port 8787 to the internet through a tunnel or router.
8. Each trading day compare Zerodha's order book and contract note with Bazaar. For an order you do not recognise: log out all sessions at Zerodha, then change the API secret, then investigate.
9. Before going live, re-read the current SEBI, NSE and Zerodha API rules and get Zerodha's written answers.

## Questions for the owner

| id | question | options | recommendation |
|---|---|---|---|
| Q1 | Where does live run? | A: your normal login. B: separate Mac user with an owner-built release. C: separate small machine | B (C if you will keep it updated) |
| Q2 | Extra proof for live approve and kill release? | A: typed symbol and quantity only. B: plus a live passphrase, per approval or per short window (say 5 min). C: Touch ID or passkey | B per approval first; C later (more work). A alone is not enough. Engaging the kill switch never needs it |
| Q3 | Where do broker secrets live? | A: files in `secrets/`. B: macOS Keychain in the live user. C: type the API secret at each daily login | B (reported to need a new dependency) |
| Q4 | Static IP (reported SEBI requirement) | A: static IP from your internet provider. B: a server you control (threat model must be redone). C: stay on paper | A after verifying; never a third-party relay |
| Q5 | Approved but unsent order after a restart | A: block and approve again. B: auto-resume as paper does | A |
| Q6 | Who reviews live code? | A: agent reviewers only. B: plus you or a trusted person approve broker, risk, CI and dependency changes and build the release | B, with one outside human review before the first real order |

Disclaimer: software security review only; not investment or legal advice; implies no SEBI registration or approval.
