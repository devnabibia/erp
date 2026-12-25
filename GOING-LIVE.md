# Going live

    browser --HTTPS--> reverse proxy (nginx/Caddy) --127.0.0.1--> erp --> PostgreSQL
                       TLS, header hygiene,        rate limits,        restricted role,
                       request limits              CSP, audit          append-only audit log

## Checklist (in this order)

1. **Database + two roles** (below). Never run the app as a superuser or as the table owner.
2. **Install** the binary (`cargo build --release`, copy `target/release/erp` to `/usr/local/bin/erp`), the `deploy/erp.service`
   unit, and `deploy/erp.env.example` as `/etc/erp/erp.env` (mode 600). Set real passwords.
3. **Reverse proxy with HTTPS** (`deploy/nginx-erp.conf` or `deploy/Caddyfile`). The app must listen on `127.0.0.1` only,
   with `TRUST_PROXY=1`. If the app were reachable directly, anyone could forge the client address.
4. **First start** with `ADMIN_PASSWORD` set (10+ characters), sign in, change it in the Account tab and create real users, then remove `ADMIN_PASSWORD` from the env file.
5. **Backups on a timer** (`deploy/erp-backup.*`), copied off the machine, plus the weekly restore test
   (`deploy/erp-verify-restore.*`). Do one manual restore drill before you rely on any of it.
6. **Watch it**: `GET /health` is a liveness check for the HTTP process. `GET /ready` checks database connectivity and required schema, including partial purchase receiving and the return-accounting cost snapshot/account, returning HTTP 503 until those migrations are current. Use `/ready` for operator checks; switch the platform health-check path to `/ready` only after a deployment migration step is configured. Also monitor failed systemd units (backup and restore-test failures must reach a human), disk space, and PostgreSQL itself.

## Database roles

As a PostgreSQL superuser:

    CREATE ROLE erp_owner  LOGIN PASSWORD '...';   -- owns the tables, runs migrations
    CREATE ROLE erp_app    LOGIN PASSWORD '...';   -- what the running app uses
    CREATE ROLE erp_backup LOGIN PASSWORD '...';   GRANT pg_read_all_data TO erp_backup;   -- read-only, for backups
    CREATE DATABASE erp OWNER erp_owner;

Then, as the owner:

    MIGRATE_DATABASE_URL=postgres://erp_owner:...@host/erp erp migrate
    psql -v app=erp_app -v owner=erp_owner -f scripts/db-roles.sql "postgres://erp_owner:...@host/erp"

Set `APP_DATABASE_URL` to the restricted `erp_app` connection string for the running server. Keep `DATABASE_URL` (and optionally `MIGRATE_DATABASE_URL`) as the schema-owner connection used only by the explicit `erp migrate` command. The runtime prefers `APP_DATABASE_URL` and falls back to `DATABASE_URL` for local development.

`erp_app` can read and write data. It cannot change the schema, drop or disable the audit-log triggers, truncate or edit the
audit log, or read the migration table; all of that needs ownership or superuser rights. (Tested: each of those attempts is
refused, and the full UI suites pass running as `erp_app`.) Upgrades: `erp migrate` as the owner first (the systemd unit
does this), then the new binary starts. Re-run `db-roles.sql` after an upgrade only if you want to be sure; new tables are
granted automatically.

## Render deployment

For the Render web service, configure these settings after creating the database roles above:

- **Build command:** `cargo build --release`
- **Start command:** `sh scripts/render-start.sh`
- **Health check path:** `/ready` after the deployment migration step is configured. `/health` only confirms that the process is alive and does not prove that the latest database schema is installed.

Set these two secret environment variables on the Render service:

- `MIGRATE_DATABASE_URL`: schema-owner connection string. Used only by the migration command.
- `APP_DATABASE_URL`: restricted `erp_app` connection string. Used by the running web process.

The start script refuses to run if either variable is missing. It applies pending SQLx migrations with the owner connection, then starts the web server using the restricted app connection. Do not point both variables at the same superuser or table-owner credentials. Keep the existing `DATABASE_URL` only as a temporary compatibility fallback; after verifying the new configuration, remove it so the app cannot silently fall back to owner privileges.

After changing the Render start command and variables, wait for the deployment to finish, then verify both `https://<service-host>/health` and `https://<service-host>/ready` return HTTP 200. If `/ready` returns 503, inspect migration logs and do not open the system to business transactions.

## Backups and restore

    DATABASE_URL=postgres://erp_backup:...@host/erp BACKUP_DIR=/var/backups/erp ./scripts/backup.sh
    ADMIN_URL=postgres://admin:...@host/postgres ./scripts/verify-restore.sh
    ADMIN_URL=... ./scripts/restore.sh backups/erp_<timestamp>.dump erp_restored    # new database; add --replace to overwrite

- `backup.sh` takes a consistent snapshot while the app runs, checks the file is readable, writes a SHA-256 next to it and
  prunes by age. A failed dump leaves nothing that looks like a backup.
- `restore.sh` refuses a damaged file (checksum), never overwrites without `--replace`, and drops a half-restored database.
- `verify-restore.sh` restores into a throwaway database and runs `scripts/integrity.sql`: stock never negative, sales add
  up, refunds don't exceed sales, closed tills reconcile, the audit-log protection is intact, an admin exists. Run the same
  SQL against production whenever you like: `psql "$DATABASE_URL" -At -F'|' -f scripts/integrity.sql`.
- **Copy backups off the machine** (rclone/rsync/object storage; there is a commented hook in `erp-backup.service`). A backup
  on the same disk as the database is not a backup. Backups are not encrypted by the scripts and contain password hashes:
  keep them on encrypted storage or encrypt them (age, gpg) before they leave.
- Restore point: you lose at most the time since the last backup (daily by default). For continuous protection use
  PostgreSQL WAL archiving / point-in-time recovery; that is not set up here.
- After a restore, run `MIGRATE_DATABASE_URL=... erp migrate` as the schema owner before starting the app. The web server deliberately does not apply migrations at startup; start it only after the migration command succeeds.

## Two-factor authentication and sessions

- **How it works.** Any user can turn on 2FA in the Account tab: add the shown key to an authenticator app (Google
  Authenticator, Authy, 1Password, ...; choose "enter a setup key"), type the code, and save the ten recovery codes that are
  shown once. From then on, signing in asks for a 6-digit code (RFC 6238) or a recovery code. Each code works once, a code
  from 30 seconds either side of now is accepted, and wrong codes count toward the login rate limit like wrong passwords.
  Turning 2FA off needs the password and a code, so a stolen session alone cannot remove it.
- **Make it compulsory** with `REQUIRE_MFA=admin,manager` (roles, or `all`). Those users can sign in but can only reach the
  Account tab and sign-out until they have enrolled.
- **Lost phone.** An admin resets someone else's 2FA from the Users tab (their sessions end and they enrol again). If the
  **only admin** loses their phone and recovery codes, nobody can reset them through the app; use the break-glass SQL as the
  schema owner (the app role can run it too), then they sign in with the password and enrol again:

      UPDATE users SET totp_enabled=false, totp_secret=NULL, totp_last_step=0 WHERE username='admin';
      DELETE FROM mfa_recovery_codes WHERE user_id=(SELECT id FROM users WHERE username='admin');
      DELETE FROM sessions WHERE user_id=(SELECT id FROM users WHERE username='admin');
      INSERT INTO audit_log(action, entity, details) VALUES ('mfa.break_glass','user','{"by":"operator, via SQL"}'::jsonb);

  Keep at least two admins, and keep recovery codes somewhere safe, to avoid needing this.
- **Idle timeout.** A session also ends after `IDLE_TIMEOUT_SECS` (default 7200 = 2 hours) without any request, on top of the
  12-hour maximum. Activity keeps it alive; the UI returns to the sign-in screen when it lapses.

## Configuration reference

| Variable | Meaning |
|---|---|
| `APP_DATABASE_URL` | restricted `erp_app` role used by the running application |
| `DATABASE_URL` | schema-owner connection used by `erp migrate` when `MIGRATE_DATABASE_URL` is not set |
| `MIGRATE_DATABASE_URL` | optional explicit schema-owner role used only for `erp migrate` |
| `BIND` | listen address, default `0.0.0.0:3000`; use `127.0.0.1:3000` behind a proxy |
| `TRUST_PROXY=1` | believe `X-Real-IP` / `X-Forwarded-Proto` from the proxy. Only behind a proxy that overwrites them |
| `ADMIN_PASSWORD` | first start only; 10+ characters, not obvious, otherwise a random one is generated and printed once |
| `REQUIRE_TILL=1` | refuse sales (and cash refunds) when the user has no open till |
| `CSP_MODE` | `enforce` (default), `report-only`, `off` |
| `HSTS=1` | send HSTS even if the proxy doesn't forward the scheme |
| `LOGIN_BLOCK_SECS` | rate-limit block length, default 900 |
| `REQUIRE_MFA` | roles that must use two-factor authentication, e.g. `admin,manager` or `all` |
| `IDLE_TIMEOUT_SECS` | sign users out after this long without activity, default 7200 |

`erp migrate` applies migrations and exits.

## Security model and honest limits

What is in place: TLS and request limits at the proxy; a strict Content-Security-Policy (the page's one script and style are
allowed by hash; no inline handlers, no `eval`, no external loads), plus `nosniff`, no-referrer, frame denial and `no-store`;
all user-supplied text is escaped; passwords hashed with Argon2, sessions stored hashed, 12-hour expiry, expired sessions
deleted hourly; passwords must be 10+ characters and not obvious; login rate limiting (5 failures per address+username, 10 per
address, 30 per username, 15-minute blocks) with a constant-time-ish response for unknown usernames; an append-only audit log
(sign-ins, failures with address, price/stock/user/password/till changes) written in the same transaction as the change; role
checks on every route; least-privilege database roles; bodies capped at 256 KB.

What is **not**, so you can decide:

- **Rate-limit counters are kept in PostgreSQL**, so they survive restarts and are shared by all instances.
- **Two-factor is TOTP only**: no passkeys/WebAuthn, no SMS. The setup shows a key to type in, not a QR code (some apps
  can't scan one from this page anyway; all accept the key). The authenticator secret is stored in the database in plain
  text, because the server must compute codes with it, so anyone who can read the database can generate codes: protect
  database access and backups (and see "app role" below). 2FA is optional unless you set `REQUIRE_MFA`.
- **Sessions are bearer tokens kept in the tab's session storage** (12 hours maximum, 2 hours idle by default). The CSP and
  escaping are what protect them from script injection.
- **The app role can still edit business data**, including the users table, so a compromised application could grant itself
  admin. The schema and the audit log are protected from it, not the data. Ship the audit log to an external system if you
  need to guard against a compromised app or an administrator with database access.
- **Failed sign-ins fill the audit log** (the username typed is stored, cut to 100 characters). Plan to archive old entries.
- **TLS is the proxy's job.** Without HTTPS, bearer tokens and passwords cross the network in clear text.
- **One instance is assumed.** Nothing here has been tested running several copies.
- Backups are unencrypted at rest (see above). Nothing monitors disk space, the database, or failed backups for you.

## What was verified, and how

Verified by running it: two-factor authentication (an independent TOTP implementation in Python checking the Rust one,
plus the RFC 6238 test vectors in `cargo test`): enrolment, code reuse and replay refused, drift window, recovery codes
single-use, six simultaneous sign-ins with one code giving exactly one winner, guessing codes rate limited, turning it off,
admin reset, `REQUIRE_MFA` enforcement, the idle timeout, and the break-glass SQL (63 API checks, also run as the restricted
database role); the whole 2FA journey in real Firefox (11 checks); backup, disaster (database dropped), restore, identical row-for-row fingerprint, app running on the
restored database, tamper/overwrite/injection/truncation refusals, integrity checks catching planted damage; the login limiter
(spoofed headers, proxy mode, recovery, distributed guessing, audit entries); constant-time unknown-user login (22 ms vs
22 ms); password rules; body cap; expired-session cleanup; the restricted database role (every tampering attempt refused,
all UI suites passing as that role); nginx in front of the app with a self-signed certificate (HSTS only when the proxy
says HTTPS, forged `X-Real-IP` overwritten, rate limit, 413, slow-client timeout, redirect); a real headless Firefox 162
running the whole UI under the enforcing CSP (26 checks, stable over six consecutive runs: injected script and external
image blocked, hostile names inert, CSV download, no violations in normal use; with `CSP_MODE=off` the same injected script
runs, so the test is sensitive); Caddy 2.11 in front of the app (the shipped Caddyfile validates; HSTS, forged address
overwritten, body cap); and the jsdom suites (7 suites, 81 checks, plus 18 for 2FA).

Not verified: Chrome, Safari and mobile browsers (only Firefox was available); the systemd
units were checked with `systemd-analyze verify` and given a 3.0 "OK" exposure rating, but not started under systemd; the
Dockerfile; running behind a real certificate authority; PostgreSQL versions other than 16.


## Password reset email

Set `RESEND_API_KEY`, `RESEND_FROM_EMAIL=no-reply@nabibia.co.ke`, and `APP_BASE_URL` on the Render service. Verify the `nabibia.co.ke` sending domain in Resend first. The application applies the password-reset migration through the existing `scripts/render-start.sh` migration step.
