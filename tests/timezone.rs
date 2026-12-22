use agent_lab::db::Store;
use agent_lab::model::{MemoryEntry, MemorySource, Workflow, WorkflowTrigger};
use agent_lab::overseer::memory::render_for_snapshot;
use agent_lab::runtime::scheduler::{compute_next_run, resync_cron_next_runs};
use chrono::{DateTime, Utc};
use uuid::Uuid;

#[test]
fn times_follow_the_local_time_zone() {
    std::env::set_var("TZ", "America/New_York");

    cron_uses_local_offset_in_winter_and_summer();
    cron_skips_times_missing_in_spring();
    cron_fires_once_when_clocks_fall_back();
    cron_at_two_is_skipped_in_spring();
    cron_at_two_fires_once_in_fall();
    memory_dates_are_local();
    resync_recomputes_only_future_enabled_cron_runs();
}

fn utc(s: &str) -> DateTime<Utc> {
    s.parse().unwrap_or_else(|e| panic!("{s}: {e}"))
}

fn cron(expression: &str) -> WorkflowTrigger {
    WorkflowTrigger::Cron {
        expression: expression.to_string(),
    }
}

fn assert_next(expression: &str, from: &str, expected: &str) {
    let next = compute_next_run(&cron(expression), utc(from)).unwrap();
    assert_eq!(next, Some(utc(expected)), "`{expression}` from {from}");
}

fn cron_uses_local_offset_in_winter_and_summer() {
    assert_next("0 10 * * *", "2027-01-01T00:00:00Z", "2027-01-01T15:00:00Z");
    assert_next("0 10 * * *", "2027-07-01T00:00:00Z", "2027-07-01T14:00:00Z");
}

fn cron_skips_times_missing_in_spring() {
    assert_next("30 2 * * *", "2027-03-13T12:00:00Z", "2027-03-15T06:30:00Z");
    assert_next(
        "*/15 * * * *",
        "2027-03-14T06:45:00Z",
        "2027-03-14T07:00:00Z",
    );
}

fn cron_fires_once_when_clocks_fall_back() {
    assert_next("30 1 * * *", "2027-11-07T04:00:00Z", "2027-11-07T05:30:00Z");
    assert_next("30 1 * * *", "2027-11-07T05:30:00Z", "2027-11-08T06:30:00Z");
    assert_next("30 1 * * *", "2027-11-07T06:10:00Z", "2027-11-08T06:30:00Z");
    assert_next(
        "*/15 * * * *",
        "2027-11-07T05:45:00Z",
        "2027-11-07T07:00:00Z",
    );
}

fn cron_at_two_is_skipped_in_spring() {
    assert_next("0 2 * * *", "2027-03-13T06:59:59Z", "2027-03-13T07:00:00Z");
    assert_next("0 2 * * *", "2027-03-13T07:00:00Z", "2027-03-15T06:00:00Z");
    assert_next("0 2 * * *", "2027-03-14T06:59:59Z", "2027-03-15T06:00:00Z");
}

fn cron_at_two_fires_once_in_fall() {
    assert_next("0 2 * * *", "2027-11-07T05:59:59Z", "2027-11-07T07:00:00Z");
    assert_next("0 2 * * *", "2027-11-07T06:59:59Z", "2027-11-07T07:00:00Z");
    assert_next("0 2 * * *", "2027-11-07T07:00:00Z", "2027-11-08T07:00:00Z");
}

fn memory_dates_are_local() {
    let at = utc("2027-01-01T02:00:00Z");
    let entry = MemoryEntry {
        id: 1,
        agent_id: Uuid::new_v4(),
        note: "late evening note".into(),
        locked: false,
        source: MemorySource::Overseer,
        created_at: at,
        updated_at: at,
    };
    let rendered = render_for_snapshot(&[entry], false);
    assert!(rendered.contains("2026-12-31"), "{rendered}");
}

fn resync_recomputes_only_future_enabled_cron_runs() {
    let store = Store::open_in_memory().unwrap();
    let now = utc("2027-01-01T00:00:00Z");
    let stale = utc("2027-01-01T10:00:00Z");
    let overdue = utc("2026-12-31T10:00:00Z");
    let interval = WorkflowTrigger::Interval { minutes: 30 };

    let cases = [
        (
            "future",
            true,
            cron("0 10 * * *"),
            stale,
            utc("2027-01-01T15:00:00Z"),
        ),
        ("overdue", true, cron("0 10 * * *"), overdue, overdue),
        ("disabled", false, cron("0 10 * * *"), stale, stale),
        ("interval", true, interval, stale, stale),
    ];
    for (name, enabled, trigger, saved, _) in &cases {
        let mut wf = Workflow::new(*name);
        wf.enabled = *enabled;
        wf.trigger = trigger.clone();
        wf.next_run_at = Some(*saved);
        store.upsert_workflow(&wf).unwrap();
    }

    resync_cron_next_runs(&store, now);

    let stored = store.load_all_workflows().unwrap();
    for (name, _, _, _, expected) in &cases {
        let wf = stored.iter().find(|w| w.name == *name).unwrap();
        assert_eq!(wf.next_run_at, Some(*expected), "{name}");
    }
}
