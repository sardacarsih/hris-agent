# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## What this is

HRIS Agent: a Windows x64 egui desktop app (window title **HRIS Trigger**, binary `hristrigger.exe`, crate `hristrigger`) that pulls attendance punches from Woowtime PostgreSQL or Microsoft Access, imports them into Oracle HRD, and publishes daily/monthly recaps to MySQL or HTTP APIs. README, docs, UI strings and `.env.example` comments are in Indonesian; keep that language for user-facing text.

Two crates:
- `/` — the x64 desktop app (Rust 2024, `windows_subsystem = "windows"`).
- `access/` — `hris-access.exe`, a separate **i686** binary that reads Jet `.mdb` files via the 32-bit ODBC driver. The desktop spawns it as a child process (`engine::run_reader`, 60 s timeout) with `<path.mdb> <count-client|count-estate|client|estate>` and parses its stdout. It has its own `Cargo.lock`.

## Commands

All commands assume Windows, PowerShell 7, and the MSVC toolchain named explicitly (CI does the same):

```powershell
pwsh -NoProfile -File .\build.ps1          # builds both crates, copies exe + .env.example + README.md into dist\
cargo +stable-x86_64-pc-windows-msvc test --locked --release
cargo +stable-x86_64-pc-windows-msvc test --locked --release <test_name_substring>   # single test
cargo +stable-x86_64-pc-windows-msvc fmt --check
cargo +stable-x86_64-pc-windows-msvc fmt --manifest-path access/Cargo.toml --check
cargo +stable-x86_64-pc-windows-msvc clippy --locked --release --all-targets --all-features -- -D warnings
cargo +stable-x86_64-pc-windows-msvc clippy --release --locked --manifest-path access/Cargo.toml --target i686-pc-windows-msvc --all-targets -- -D warnings
```

CI (`.github/workflows/windows.yml`) fails on fmt or any clippy warning in either crate.

### Test tiers

- **Unit tests**: plain `cargo test` above. Tests live in `#[cfg(test)] mod tests` blocks plus `src/tests.rs` and `src/realtime/tests.rs`.
- **Local integration** (`#[ignore = "requires tests/fixtures.ps1..."]`): run `build.ps1` first (needs `dist\hris-access.exe`), with 32-bit Jet and `initdb`/`pg_ctl`/`psql` (PostgreSQL ≥ 9.3) on `PATH`, then `pwsh -NoProfile -File .\tests\fixtures.ps1`. It builds the test exe, creates a temp MDB and disposable PostgreSQL cluster, sets `HRIS_FIXTURE=1`, and runs the ignored tests. Switches: `-WoowtimeSchema` (varchar IDs / timestamps without TZ), `-Benchmark`, `-OutboxMySql` (needs `HRIS_FIXTURE_OUTBOX_MYSQL`). `tests/reconcile.ps1` tests pre-activation reconciliation.
- **Staging** (Oracle/MySQL, never run in CI): `src/staging.rs`, compiled only with `--features staging` (mounted under `db::staging` via `#[path]`). Needs `HRIS_TEST_ORACLE_DSN`, `HRIS_TEST_ORACLE_PASSWORD` (schema `HRIS_TRIGGER_TEST` seeded by `tests/oracle.sql`) and `HRIS_TEST_MYSQL`:
  `cargo +stable-x86_64-pc-windows-msvc test --locked --release --features staging -- db::staging:: --ignored`

Releases: pushing a new version tag (`v1.2.3`, `-rc.N` → prerelease) triggers CI to publish a GitHub Release. `package.ps1 -Version <v>` builds the ZIP locally and only allows the four `dist\` files.

## Architecture

**Modes** (`model::Mode`): `Daily` (Kanpus harian), `Monthly` (Kanpus bulanan), `Estate` (Kebun), `Client` (upload `lognewclient.dat`), `Inbox` (server receives uploaded file). Each mode has a different source, schedule and destination — see the README "Alur data" table. A `Plan` = mode + unit + period.

**Two Kanpus pipelines**, selected by `HRIS_SYNC_MODE`:
- `trigger` (new configs): `src/realtime/` — a PostgreSQL `LISTEN` on `HRIS_PG_CHANNEL` wakes a worker that claims up to 500 events from a durable outbox table in Woowtime (`sql/outbox_*.sql`, installed by a DBA via `tools/outbox/*.sql`, must work on PostgreSQL 9.3). Per-event Oracle commit progress is kept in SQLite; only changed recaps are written to MySQL (`db::publish_changes`). `realtime::monitor` also runs the monthly schedule (WIB, fixed +07:00). See `docs/outbox.md`.
- `polling` (default when unset): `engine.rs` reads a 15-minute window, reconciles the day every 5 minutes, and narrows Oracle recaps to affected IDs.

**Job flow**: `ui.rs` (egui `App`) dispatches an `engine::Job` on a background thread via `engine::execute`. `Job::writes()` decides which jobs need write mode (`HRIS_LIVE=YES`) and the single-writer lock (`state::Writer`, a Windows named mutex). Order is always: read source → verify IDs against `HRD_KARYAWAN` for the unit → insert into Oracle (dedupe on ID + time at 1 s precision) → commit → publish to MySQL/API. Because Oracle commits before publishing, a failed publish leaves a `Pending` row in `state/sync.sqlite` (`state::Store`, stages in `state::Stage`) that the UI resolves with **Pulihkan** (retry) or **Sudah diterima** (acknowledge). Pending jobs are bound to a destination identity (`state::route`).

**Recap SQL**: Oracle report templates are `include_str!`'d from `sql/` — `office.sql` (Kanpus daily and monthly share it), `fbn.sql`, `estate.sql`. Changes there must keep `tests/baseline/*.sql` and `tests/oracle.sql` comparisons passing. Batches to Oracle and MySQL are capped at 500 rows. Monthly MySQL publish replaces the whole KANPUS month and is validated (active roster, all non-Sunday dates) before commit.

**DB layer** (`db.rs`, `db/mysql.rs`, `db/postgres.rs`): sqlx (MySQL/Postgres/SQLite) on a shared Tokio runtime wrapped by `db::timed` (180 s), plus the synchronous `oracle` crate (OCI 64-bit, 120 s call timeout). `http.rs` holds the API contract: 2xx plus a recognised success body (`{"status":true}`, or `ok`/`success`/`true`/`1` for legacy/upload); HTTPS only except `127.0.0.1`.

**Config** (`config.rs`): `.env` next to the exe wins over process env vars. `HRIS_LIVE=NO` is read-only mode; keep `HRIS_REPLACE_MONTH=NO` (YES blocks monthly import).

## Safety invariants to preserve

- Never add bulk deletes in Oracle; imports are insert-if-missing only.
- Polling mode blocks automatic cycles when a correction removes previously seen ID/time/machine rows — don't weaken that check.
- `state/`, `.env`, and attendance files contain personal data; never commit or package them.
