# Tests (reference)

These are the scripts used to verify the app. They are developer tools, not a polished test framework: they assume a local
PostgreSQL 16 with a role `erp`/`erp` that can create databases, the app built at `target/debug/erp`, port 3000 free, and
they print PASS/FAIL lines.

- `*.js` (till, run, users, scan, contacts, reports, audit): drive the real UI in jsdom against a running server
  (`npm i jsdom`). Each needs its database seeded first (`seed.sh`, `seed_audit.sh`, or the inline setup in the suite scripts).
- `browser_test.py` + `browser_run.sh`: the real-browser suite (Selenium + headless Firefox, `pip install selenium`);
  edit the Firefox/geckodriver paths at the top.
- `ratelimit_attacks.sh`: login rate-limit attack scenarios. `split_roles_suite.sh`: runs the suites under the restricted
  database roles.
- `mfa_test.py` + `mfa_run.sh` + `mfa_split.sh`: two-factor API suites (independent Python TOTP; main/enforce/idle sections; the
  split script runs them as the restricted database role). `mfa.js`: 2FA in jsdom. `browser_mfa.py`: 2FA in real Firefox.
- `nginx_test.sh`, `caddy_test.sh`, `timing.sh`, `roles_test.sh`: proxy, login-timing/session-cleanup and database-role checks.
- Backup/restore tests are in the shell history of the verification, summarised in `GOING-LIVE.md`; the scripts themselves are
  in `scripts/`.
