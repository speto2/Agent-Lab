# ADR 0007: Local-Time Cron Matching and Startup Resync

- **Status:** Accepted
- **Date:** 2026-12-22
- **Area:** `src/runtime/scheduler.rs`, `src/main.rs`

## Context

1. Times are stored in UTC, and cron expressions were also evaluated in UTC, so `0 10 * * *` ran at 5 or 6 AM in US Eastern time.
2. Passing `chrono::Local` to the `cron` crate is not safe. With cron 0.15.0 and chrono 0.4.46, `Local.from_local_datetime` gives wrong results at exactly 02:00 on daylight saving change days: `Single` for a time that does not exist in spring, and `Ambiguous` for an unambiguous time in fall.
3. A `next_run_at` saved before this change, or under another machine time zone, would fire once at the old time.

## Decision

1. **Storage stays UTC.** `compute_next_run` and `preview_cron_runs` take and return UTC. Only cron matching and display use the machine's local time zone.
2. **Match on clock readings (`next_cron`, `resolve_local`).** The `cron` crate iterates over local clock readings carried in a `Utc` wrapper. Each reading is then converted to an instant, and rejected unless it converts back to the same reading.
3. **Daylight saving.** A reading that does not exist is skipped. A reading that occurs twice uses the earlier instant. Results are always later than the starting time.
4. **Startup resync (`resync_cron_next_runs`).** Future runs of enabled cron workflows are recomputed before `spawn_runtime`, because the scheduler's first tick is immediate. Overdue runs are left alone, so they still fire once.

## Consequences

- A daily job set between 02:00 and 02:59 does not run on the spring change day.
- Sub-hourly jobs pause for the repeated hour in fall.
- Cron expressions saved before this change now mean local time.
- If the machine's time zone changes while the app runs, the saved next run fires at its old time, then follows the new zone.
- `tests/timezone.rs` sets the process-wide `TZ` variable, so it must keep exactly one `#[test]`.
