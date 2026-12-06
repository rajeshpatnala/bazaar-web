dev-ui | LIVE-45c | feat/LIVE-s45c-demo-scenarios (09670b3) | PR: https://github.com/rajeshpatnala/bazaar-web/pull/233
Status: done
Verify: T0 PASS (dev-gate); T1 render tests of the app in demo mode (not verified: no screenshot, ui-shot runs mock mode with no demo banner); T2 pending
Changed: demo/scenario.ts (new), demo/worker.ts, demo/DemoBanner.tsx, main.tsx, shared/ui/ui.css (2 rules, outside listed files)   Tests: demo/scenario.test.tsx, demo/main.test.tsx (19 cases), plus tester's two files
Map: web/src/demo/scenario.ts; query `?demo=`     Record: n/a (none updated)
Where to look: demo mode, banner select "Demo scenario", or add ?demo=fail to the URL
Failure modes: unchecked value -> demo_scenario_parse_is_exact; session lost in fail -> demo_fail_keeps_session_route; refused write changes state -> fail runs no resolver; start hangs/fails -> demo_start_pending_shows_starting_text, demo_start_failure_logs_cause; unknown route -> demo_unknown_route_501_in_every_scenario
Guard proof: parse cases fail without exact match; keeps_session_route without auth/me skip; "fail runs no resolver" with a resolver run added; failure_logs_cause without `return`
Checklists: bz-web-ui Checklist, KP 2, 5; self-check: no gaps; same pattern searched in whole diff: yes
Notes for reviewers: two waiting-only edits to scenarioApp.acceptance.test.tsx (listed in PR). Pre-PR PASS, 4 minor notes left (slow tests use wall-clock windows). Size 466/500.
