# Slice 4 must-test list (BZ-406a1, AC-41..46) - written by security-reviewer, saved by manager 2026-12-06

Refusal tests assert a typed reason category plus the file name, not `is_err`. Fakes and temp dirs only.

| id | AC | when | test name | asserts | guards against |
|---|---|---|---|---|---|
| T1 | 41 | 0600 files in 0700 dir, one trailing newline | ac41_credentials_read_and_newline_trimmed | one newline trimmed, inner spaces kept | wrong trim |
| T2 | 41 | key file missing, empty, blank, 4097 bytes | ac41_missing_or_blank_credential_refused | category missing/blank/too_large + file name; 4096 passes | blank secret, unbounded read |
| T3 | 41 | file 0640/0644/0604; dir 0750/0755 | ac41_wide_permissions_refused | category file_mode or dir_mode; modes unchanged | world-readable creds |
| T4 | 41,43 | credential or token path is a symlink (good or dangling); dir is a symlink | ac41_symlink_credential_refused, ac43_symlink_token_is_error | category symlink, not "missing"; target untouched | symlink redirect |
| T5 | 42 | save into missing dir, umask 000 and 077 | ac42_saved_file_is_0600_in_0700_dir | file 0600, dir 0700; JSON version 1, access_token, IST RFC 3339 expires_at | wrong modes |
| T6 | 42 | existing dir 0755, then save | ac42_wide_existing_dir_refused_not_changed | dir_mode; dir still 0755; no temp, no kite_token | silent chmod |
| T7 | 42 | old token saved, then write/fsync/rename fails | ac42_failed_rename_keeps_old_token | TokenError per step; old bytes identical; load returns old; no temp left; failed cleanup returns both errors | partial token, leftover temp |
| T8 | 42 | temp file created under umask 000 | ac42_temp_file_born_0600 | temp 0600 at creation | brief world-readable temp |
| T9 | 42 | stale temp name exists as file or symlink | ac42_stale_temp_symlink_not_followed | replaced safely or errors; symlink target untouched | write through planted symlink |
| T10 | 42 | two threads save A and B 50 times | ac42_two_saves_never_mix | file always parses, equals A or B whole; no temp left | torn token/expiry |
| T11 | 43 | no file | ac43_no_file_is_none | Ok(None), nothing created | login loop |
| T12 | 43 | bad JSON, truncated, version 0/2, blank token, bad expires_at, missing field, over 4 KiB, unreadable | ac43_corrupt_token_file_is_error_not_repaired | one case per rule with category; bytes and mtime unchanged | corrupt read as "no token" |
| T13 | 43 | token file 0644/0660; dir 0755 | ac43_wide_permissions_is_error | file_mode or dir_mode; not rewritten or chmod'd | wide file trusted |
| T14 | 44 | fake Clock at expiry -1s, at, +1s | ac44_expired_token_not_returned | before: Some with all fields equal; at/after: Ok(None), file still present; Clock called | expired token, off-by-one |
| T15 | 44 | clock back then forward between loads | ac44_expiry_judged_each_load | re-judged each load; no SystemTime/Utc::now in store | cached validity |
| T16 | 45 | clear: file present, missing, removal fails | ac45_clear_failure_is_error | removed; Ok(()); TokenError with file still there | false "cleared" |
| T17 | 45 | clear with sibling files | ac45_clear_removes_only_kite_token | kite_api_key, kite_api_secret untouched | wrong file deleted |
| T18 | 45 | unique fake sentinels, every error path, captured log subscriber | ac45_no_secret_in_debug_errors_or_logs | Debug/Display of store, creds, errors and all log lines hold no sentinel; errors name file + category only | secret leak |
| T19 | 43 | load on every refused case, compare dir | ac43_load_never_mutates | listing, bytes, modes, mtimes identical | repair or delete on read |
| T20 | 46 | each guard removed in turn (mode at creation, dir check, symlink, size cap, version, expiry, temp cleanup, save lock) | ac46_* one per guard | the guard's test fails without it | vacuous tests |

Every test: refusal asserts which rule refused AND that the guarded side effect did not happen; every moving field checked (bytes, file mode, dir mode, temp presence, dir listing, both token fields, no sentinel in error text); double failure reports both errors with old token intact; fresh temp dir with explicit chmod and unique fake secrets; non-unix = TokenError (compile-gated).

Not in this slice: server wiring, network/Kite login, token refresh, Keychain/EnvStore, real secrets dir, encryption at rest, Windows ACLs, changes to core TokenStore/Secret/AccessToken, UI.
