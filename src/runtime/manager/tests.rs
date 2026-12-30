use super::*;
use crate::model::{AgentConfig, Lab, TaskSession, TurnUsage};
use std::path::PathBuf;

const CRASHED: &str = "the CLI crashed";

struct RunningCli {
    turn_id: TurnId,
    session_id: Option<String>,
    cancelled: oneshot::Receiver<()>,
    exit: oneshot::Sender<()>,
}

struct Bench {
    runner: Arc<TurnRunner>,
    clis: mpsc::UnboundedReceiver<RunningCli>,
    events: mpsc::UnboundedReceiver<RuntimeEvent>,
    request: TurnRequest,
}

fn cli_that_exits_on_command(started: mpsc::UnboundedSender<RunningCli>) -> CliLauncher {
    Box::new(move |req, events, cancel_rx, cli_started| {
        cli_started.store(true, Ordering::Release);
        let (cancelled_tx, cancelled) = oneshot::channel();
        let (exit, mut exit_rx) = oneshot::channel();
        let _ = started.send(RunningCli {
            turn_id: req.turn_id,
            session_id: req.agent.session_id.clone(),
            cancelled,
            exit,
        });
        Box::pin(async move {
            let _events = events;
            tokio::select! {
                _ = cancel_rx => {
                    let _ = cancelled_tx.send(());
                    let _ = exit_rx.await;
                    Err(TURN_CANCELLED.to_string())
                }
                _ = &mut exit_rx => Err(CRASHED.to_string()),
            }
        })
    })
}

fn bench() -> Bench {
    let store = Store::open_in_memory().unwrap();
    let lab = Lab::new("Lab", PathBuf::from("/tmp/manager-test"), [0.0, 0.0]);
    let agent = AgentConfig::new(lab.id, "Builder", "Eng", Provider::Claude);
    store.upsert_lab(&lab).unwrap();
    store.upsert_agent(&agent).unwrap();
    let (started, clis) = mpsc::unbounded_channel();
    let (event_tx, events) = mpsc::unbounded_channel();
    let runner = TurnRunner {
        launch_cli: cli_that_exits_on_command(started),
        store,
        event_tx,
        repaint_ctx: Arc::new(Mutex::new(None)),
        slots: Arc::new(TurnSlots::default()),
        hermes_queue: Arc::default(),
        hermes_limits: HermesLimits::default(),
        terminal_agents: Mutex::new(HashSet::new()),
        session_policy: Mutex::new(SessionPolicy {
            idle_reset_secs: 300,
            min_context_tokens: 30_000,
            auto_compact_tokens: 0,
        }),
        compact_cooldowns: Mutex::new(HashMap::new()),
        agy_profile_root: PathBuf::from("/tmp/manager-test-agy-profiles"),
    };
    let request = TurnRequest {
        turn_id: TurnId::default(),
        agent,
        lab,
        linked_dirs: Vec::new(),
        prompt: "go".to_string(),
        user_prompt: "go".to_string(),
        permission_override: None,
        timeout_secs: None,
        is_workflow: false,
        behavior_reminder: None,
        worker_reminder: None,
        raw_prompt: false,
        force_system_prompt: false,
        auto_compact_window: None,
        browser_mcp: None,
        capability_limits: None,
        agy_profile_dir: None,
        task_session: None,
        hermes: None,
    };
    Bench {
        runner: Arc::new(runner),
        clis,
        events,
        request,
    }
}

impl Bench {
    fn start(&self, change: impl FnOnce(&mut TurnRequest)) -> TurnId {
        let mut req = self.request.clone();
        req.turn_id = TurnId::fresh();
        change(&mut req);
        let turn_id = req.turn_id;
        let runner = self.runner.clone();
        tokio::spawn(async move { runner.run_turn(req).await });
        turn_id
    }

    async fn next_cli(&mut self) -> RunningCli {
        timeout(Duration::from_secs(5), self.clis.recv())
            .await
            .expect("no CLI was started")
            .unwrap()
    }

    async fn wait_until_registered(&mut self, turn: TurnId) {
        let registered = async {
            while let Some(ev) = self.events.recv().await {
                if matches!(ev, RuntimeEvent::StatusChanged { turn_id, .. } if turn_id == turn) {
                    return;
                }
            }
        };
        timeout(Duration::from_secs(5), registered)
            .await
            .expect("the turn never registered");
    }

    fn seen_events(&mut self) -> Vec<RuntimeEvent> {
        std::iter::from_fn(|| self.events.try_recv().ok()).collect()
    }

    fn make_session_stale(&self) {
        let mut stats = AgentUsageStats::empty(self.request.agent.id);
        stats.last_active = Some(Utc::now() - chrono::Duration::seconds(600));
        stats.last_context_tokens = 50_000;
        self.runner.store.upsert_usage_stats(&stats).unwrap();
    }
}

async fn let_other_tasks_run() {
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
}

fn failures(events: &[RuntimeEvent]) -> Vec<(TurnId, &str)> {
    events
        .iter()
        .filter_map(|ev| match ev {
            RuntimeEvent::TurnFailed { turn_id, error, .. } => Some((*turn_id, error.as_str())),
            _ => None,
        })
        .collect()
}

fn session_resets(events: &[RuntimeEvent]) -> Vec<TurnId> {
    events
        .iter()
        .filter_map(|ev| match ev {
            RuntimeEvent::SessionReset { turn_id, .. } => Some(*turn_id),
            _ => None,
        })
        .collect()
}

fn session_reset_reasons(events: &[RuntimeEvent]) -> Vec<(TurnId, SessionResetReason)> {
    events
        .iter()
        .filter_map(|ev| match ev {
            RuntimeEvent::SessionReset {
                turn_id, reason, ..
            } => Some((*turn_id, *reason)),
            _ => None,
        })
        .collect()
}

fn cli_that_completes_with_session(
    started: mpsc::UnboundedSender<RunningCli>,
    new_session: &'static str,
) -> CliLauncher {
    Box::new(move |req, events, cancel_rx, cli_started| {
        cli_started.store(true, Ordering::Release);
        let (cancelled_tx, cancelled) = oneshot::channel();
        let (exit, mut exit_rx) = oneshot::channel();
        let _ = started.send(RunningCli {
            turn_id: req.turn_id,
            session_id: req.agent.session_id.clone(),
            cancelled,
            exit,
        });
        Box::pin(async move {
            let _events = events;
            tokio::select! {
                _ = cancel_rx => {
                    let _ = cancelled_tx.send(());
                    let _ = exit_rx.await;
                    Err(TURN_CANCELLED.to_string())
                }
                _ = &mut exit_rx => Ok(TurnOutcome {
                    final_text: "ok".to_string(),
                    session_id: Some(new_session.to_string()),
                    usage: TurnUsage::default(),
                    duration_secs: 0.1,
                    permission_blocked: None,
                }),
            }
        })
    })
}

fn bench_with_launcher(
    make_launcher: impl FnOnce(mpsc::UnboundedSender<RunningCli>) -> CliLauncher,
) -> Bench {
    let store = Store::open_in_memory().unwrap();
    let lab = Lab::new("Lab", PathBuf::from("/tmp/manager-test"), [0.0, 0.0]);
    let agent = AgentConfig::new(lab.id, "Builder", "Eng", Provider::Claude);
    store.upsert_lab(&lab).unwrap();
    store.upsert_agent(&agent).unwrap();
    let (started, clis) = mpsc::unbounded_channel();
    let (event_tx, events) = mpsc::unbounded_channel();
    let runner = TurnRunner {
        launch_cli: make_launcher(started),
        store,
        event_tx,
        repaint_ctx: Arc::new(Mutex::new(None)),
        slots: Arc::new(TurnSlots::default()),
        hermes_queue: Arc::default(),
        hermes_limits: HermesLimits::default(),
        terminal_agents: Mutex::new(HashSet::new()),
        session_policy: Mutex::new(SessionPolicy {
            idle_reset_secs: 300,
            min_context_tokens: 30_000,
            auto_compact_tokens: 0,
        }),
        compact_cooldowns: Mutex::new(HashMap::new()),
        agy_profile_root: PathBuf::from("/tmp/manager-test-agy-profiles"),
    };
    let request = TurnRequest {
        turn_id: TurnId::default(),
        agent,
        lab,
        linked_dirs: Vec::new(),
        prompt: "go".to_string(),
        user_prompt: "go".to_string(),
        permission_override: None,
        timeout_secs: None,
        is_workflow: false,
        behavior_reminder: None,
        worker_reminder: None,
        raw_prompt: false,
        force_system_prompt: false,
        auto_compact_window: None,
        browser_mcp: None,
        capability_limits: None,
        agy_profile_dir: None,
        task_session: None,
        hermes: None,
    };
    Bench {
        runner: Arc::new(runner),
        clis,
        events,
        request,
    }
}

#[tokio::test]
async fn a_new_turn_starts_only_after_the_old_cli_has_exited() {
    let mut b = bench();
    let first = b.start(|_| {});
    let old_cli = b.next_cli().await;
    assert_eq!(old_cli.turn_id, first);
    b.wait_until_registered(first).await;

    let second = b.start(|_| {});
    b.wait_until_registered(second).await;
    old_cli.cancelled.await.expect("the old CLI is cancelled");
    let_other_tasks_run().await;
    assert!(b.clis.try_recv().is_err(), "two CLIs run at the same time");
    assert!(failures(&b.seen_events()).is_empty());

    old_cli.exit.send(()).unwrap();
    assert_eq!(b.next_cli().await.turn_id, second);
    assert_eq!(failures(&b.seen_events()), [(first, TURN_CANCELLED)]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_cli_slot_stays_taken_until_the_failure_is_reported() {
    let mut b = bench();
    let turn = b.start(|_| {});
    let cli = b.next_cli().await;
    b.wait_until_registered(turn).await;

    let repaint_ctx = b.runner.repaint_ctx.clone();
    let events_stop_here = repaint_ctx.lock().unwrap();
    cli.exit.send(()).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut seen = Vec::new();
    while seen.is_empty() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(1));
        seen = b.seen_events();
    }
    let next = b.runner.slots.register(b.request.agent.id, TurnId::fresh());
    drop(events_stop_here);

    assert_eq!(failures(&seen), [(turn, CRASHED)]);
    assert!(
        next.unwrap().replaces_running,
        "the slot was free before the failure was reported"
    );
}

#[tokio::test]
async fn a_stale_session_is_kept_only_when_the_turn_replaces_a_running_one() {
    let mut b = bench();
    b.make_session_stale();
    let resume = |req: &mut TurnRequest| req.agent.session_id = Some("sess-1".to_string());
    let first = b.start(|_| {});
    let old_cli = b.next_cli().await;
    b.wait_until_registered(first).await;

    let replacement = b.start(resume);
    b.wait_until_registered(replacement).await;
    old_cli.exit.send(()).unwrap();
    let cli = b.next_cli().await;
    assert_eq!(cli.turn_id, replacement);
    assert_eq!(cli.session_id.as_deref(), Some("sess-1"));
    cli.exit.send(()).unwrap();
    let_other_tasks_run().await;
    let events = b.seen_events();
    assert!(session_resets(&events).is_empty());
    assert_eq!(failures(&events).last(), Some(&(replacement, CRASHED)));

    b.make_session_stale();
    let after_a_pause = b.start(resume);
    assert_eq!(b.next_cli().await.session_id, None);
    assert_eq!(session_resets(&b.seen_events()), [after_a_pause]);
}

#[tokio::test]
async fn a_timed_out_turn_ends_only_after_its_cli_has_exited() {
    let mut b = bench();
    let turn = b.start(|req| req.timeout_secs = Some(1));
    let cli = b.next_cli().await;

    timeout(Duration::from_secs(5), cli.cancelled)
        .await
        .expect("the timeout never fired")
        .expect("the CLI was dropped instead of awaited");
    let_other_tasks_run().await;
    assert!(failures(&b.seen_events()).is_empty());

    cli.exit.send(()).unwrap();
    let_other_tasks_run().await;
    assert_eq!(
        failures(&b.seen_events()),
        [(turn, "Agent turn timed out after 1s")]
    );
}

#[tokio::test]
async fn a_failed_turn_counts_as_activity_without_changing_counts() {
    let mut b = bench();
    let agent_id = b.request.agent.id;
    let resume = |req: &mut TurnRequest| req.agent.session_id = Some("sess-1".to_string());

    let first = b.start(resume);
    let cli = b.next_cli().await;
    assert_eq!(cli.turn_id, first);

    let old_time = Utc::now() - chrono::Duration::seconds(600);
    let mut seeded = AgentUsageStats::empty(agent_id);
    seeded.input_tokens = 1_200;
    seeded.output_tokens = 300;
    seeded.total_turns = 2;
    seeded.last_context_tokens = 50_000;
    seeded.last_active = Some(old_time);
    b.runner.store.upsert_usage_stats(&seeded).unwrap();

    cli.exit.send(()).unwrap();
    let_other_tasks_run().await;
    assert_eq!(failures(&b.seen_events()), [(first, CRASHED)]);

    let after = b
        .runner
        .store
        .load_all_usage_stats()
        .unwrap()
        .into_iter()
        .find(|s| s.agent_id == agent_id)
        .unwrap();
    assert!(
        after.last_active.is_some_and(|t| t > old_time),
        "failed turn must update last_active"
    );
    assert_eq!(after.input_tokens, 1_200);
    assert_eq!(after.output_tokens, 300);
    assert_eq!(after.total_turns, 2);
    assert_eq!(after.last_context_tokens, 50_000);

    let follow_up = b.start(resume);
    let next = b.next_cli().await;
    assert_eq!(next.turn_id, follow_up);
    assert_eq!(next.session_id.as_deref(), Some("sess-1"));
    assert!(session_resets(&b.seen_events()).is_empty());
    next.exit.send(()).unwrap();
}

#[tokio::test]
async fn a_turn_refused_before_cli_starts_does_not_touch_stats() {
    let mut b = bench();
    let agent_id = b.request.agent.id;
    let old_time = Utc::now() - chrono::Duration::seconds(600);
    let mut seeded = AgentUsageStats::empty(agent_id);
    seeded.total_turns = 1;
    seeded.last_context_tokens = 50_000;
    seeded.last_active = Some(old_time);
    b.runner.store.upsert_usage_stats(&seeded).unwrap();
    b.runner.terminal_agents.lock().unwrap().insert(agent_id);

    let refused = b.start(|_| {});
    let_other_tasks_run().await;
    let events = b.seen_events();
    let failed = failures(&events);
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].0, refused);

    let after = b
        .runner
        .store
        .load_all_usage_stats()
        .unwrap()
        .into_iter()
        .find(|s| s.agent_id == agent_id)
        .unwrap();
    assert_eq!(after.last_active, Some(old_time));
    assert_eq!(after.total_turns, 1);
}

#[tokio::test]
async fn fresh_drops_a_recent_session_and_emits_one_reset() {
    let mut b = bench();
    let agent_id = b.request.agent.id;
    let mut stats = AgentUsageStats::empty(agent_id);
    stats.last_active = Some(Utc::now());
    stats.last_context_tokens = 50_000;
    b.runner.store.upsert_usage_stats(&stats).unwrap();
    b.runner
        .store
        .update_agent_session(agent_id, Some("sess-1"))
        .unwrap();

    let turn = b.start(|req| {
        req.agent.session_id = Some("sess-1".to_string());
        req.task_session = Some(TaskSession::Fresh);
    });
    let cli = b.next_cli().await;
    assert_eq!(cli.turn_id, turn);
    assert_eq!(cli.session_id, None);
    assert_eq!(
        session_reset_reasons(&b.seen_events()),
        [(turn, SessionResetReason::NewTask)]
    );
    let stored = b
        .runner
        .store
        .load_all_agents()
        .unwrap()
        .into_iter()
        .find(|a| a.id == agent_id)
        .unwrap();
    assert_eq!(stored.session_id, None);
    cli.exit.send(()).unwrap();
}

#[tokio::test]
async fn fresh_without_a_session_emits_no_reset() {
    let mut b = bench();
    let turn = b.start(|req| {
        req.agent.session_id = None;
        req.task_session = Some(TaskSession::Fresh);
    });
    let cli = b.next_cli().await;
    assert_eq!(cli.turn_id, turn);
    assert_eq!(cli.session_id, None);
    assert!(session_resets(&b.seen_events()).is_empty());
    cli.exit.send(()).unwrap();
}

#[tokio::test]
async fn continue_keeps_a_stale_session() {
    let mut b = bench();
    b.make_session_stale();
    let turn = b.start(|req| {
        req.agent.session_id = Some("sess-stale".to_string());
        req.task_session = Some(TaskSession::Continue);
    });
    let cli = b.next_cli().await;
    assert_eq!(cli.turn_id, turn);
    assert_eq!(cli.session_id.as_deref(), Some("sess-stale"));
    assert!(session_resets(&b.seen_events()).is_empty());
    cli.exit.send(()).unwrap();
}

#[tokio::test]
async fn none_task_session_keeps_today_idle_rule() {
    let mut b = bench();
    let agent_id = b.request.agent.id;
    let mut stats = AgentUsageStats::empty(agent_id);
    stats.last_active = Some(Utc::now());
    stats.last_context_tokens = 50_000;
    b.runner.store.upsert_usage_stats(&stats).unwrap();

    let recent = b.start(|req| {
        req.agent.session_id = Some("sess-1".to_string());
        req.task_session = None;
    });
    let cli1 = b.next_cli().await;
    assert_eq!(cli1.turn_id, recent);
    assert_eq!(cli1.session_id.as_deref(), Some("sess-1"));
    assert!(session_resets(&b.seen_events()).is_empty());
    cli1.exit.send(()).unwrap();
    let_other_tasks_run().await;
    let _ = b.seen_events();

    b.make_session_stale();
    let stale = b.start(|req| {
        req.agent.session_id = Some("sess-1".to_string());
        req.task_session = None;
    });
    let cli2 = b.next_cli().await;
    assert_eq!(cli2.turn_id, stale);
    assert_eq!(cli2.session_id, None);
    let reasons = session_reset_reasons(&b.seen_events());
    assert_eq!(reasons.len(), 1);
    assert_eq!(reasons[0].0, stale);
    assert!(matches!(reasons[0].1, SessionResetReason::Idle { .. }));
    cli2.exit.send(()).unwrap();
}

#[tokio::test]
async fn fresh_turn_saves_the_newly_created_session() {
    let mut b = bench_with_launcher(|tx| cli_that_completes_with_session(tx, "sess-new"));
    let agent_id = b.request.agent.id;
    b.runner
        .store
        .update_agent_session(agent_id, Some("sess-old"))
        .unwrap();

    let turn = b.start(|req| {
        req.agent.session_id = Some("sess-old".to_string());
        req.task_session = Some(TaskSession::Fresh);
    });
    let cli = b.next_cli().await;
    assert_eq!(cli.turn_id, turn);
    assert_eq!(cli.session_id, None);
    cli.exit.send(()).unwrap();
    let_other_tasks_run().await;

    let stored = b
        .runner
        .store
        .load_all_agents()
        .unwrap()
        .into_iter()
        .find(|a| a.id == agent_id)
        .unwrap();
    assert_eq!(stored.session_id.as_deref(), Some("sess-new"));
}

#[test]
fn touch_usage_stats_skips_save_when_load_fails() {
    let dir = std::env::temp_dir().join(format!("agent-lab-touch-err-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("state.db");
    let store = Store::open(&db_path).unwrap();
    let lab = Lab::new("Lab", dir.clone(), [0.0, 0.0]);
    let agent = AgentConfig::new(lab.id, "Builder", "Eng", Provider::Claude);
    store.upsert_lab(&lab).unwrap();
    store.upsert_agent(&agent).unwrap();

    let mut seeded = AgentUsageStats::empty(agent.id);
    seeded.input_tokens = 9_999;
    seeded.total_turns = 7;
    store.upsert_usage_stats(&seeded).unwrap();

    let raw = rusqlite::Connection::open(&db_path).unwrap();
    raw.execute(
        "INSERT INTO usage_stats (agent_id, input_tokens, output_tokens, thinking_tokens,
            cache_read_tokens, total_turns, total_tool_calls, total_duration_secs,
            last_active, last_context_tokens)
         VALUES ('corrupt-row', 'not-an-int', 0, 0, 0, 0, 0, 0.0, NULL, 0)",
        [],
    )
    .unwrap();

    let (started, _clis) = mpsc::unbounded_channel();
    let (event_tx, _events) = mpsc::unbounded_channel();
    let runner = TurnRunner {
        launch_cli: cli_that_exits_on_command(started),
        store,
        event_tx,
        repaint_ctx: Arc::new(Mutex::new(None)),
        slots: Arc::new(TurnSlots::default()),
        hermes_queue: Arc::default(),
        hermes_limits: HermesLimits::default(),
        terminal_agents: Mutex::new(HashSet::new()),
        session_policy: Mutex::new(SessionPolicy::default()),
        compact_cooldowns: Mutex::new(HashMap::new()),
        agy_profile_root: PathBuf::from("/tmp/manager-test-agy-profiles"),
    };
    runner.touch_usage_stats(agent.id);

    let (input_tokens, total_turns): (i64, i64) = raw
        .query_row(
            "SELECT input_tokens, total_turns FROM usage_stats WHERE agent_id = ?1",
            [agent.id.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(input_tokens, 9_999);
    assert_eq!(total_turns, 7);
}

#[tokio::test]
async fn completed_turn_skips_usage_save_on_load_failure_and_still_completes() {
    let dir = std::env::temp_dir().join(format!("agent-lab-complete-err-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("state.db");
    let store = Store::open(&db_path).unwrap();
    let lab = Lab::new("Lab", dir.clone(), [0.0, 0.0]);
    let agent = AgentConfig::new(lab.id, "Builder", "Eng", Provider::Claude);
    store.upsert_lab(&lab).unwrap();
    store.upsert_agent(&agent).unwrap();

    let mut seeded = AgentUsageStats::empty(agent.id);
    seeded.input_tokens = 9_999;
    seeded.output_tokens = 450;
    seeded.total_turns = 7;
    seeded.last_context_tokens = 12_345;
    store.upsert_usage_stats(&seeded).unwrap();

    let raw = rusqlite::Connection::open(&db_path).unwrap();
    raw.execute(
        "INSERT INTO usage_stats (agent_id, input_tokens, output_tokens, thinking_tokens,
            cache_read_tokens, total_turns, total_tool_calls, total_duration_secs,
            last_active, last_context_tokens)
         VALUES ('corrupt-row', 'not-an-int', 0, 0, 0, 0, 0, 0.0, NULL, 0)",
        [],
    )
    .unwrap();

    let (started, mut clis) = mpsc::unbounded_channel();
    let (event_tx, mut events) = mpsc::unbounded_channel();
    let runner = Arc::new(TurnRunner {
        launch_cli: cli_that_completes_with_session(started, "sess-ok"),
        store,
        event_tx,
        repaint_ctx: Arc::new(Mutex::new(None)),
        slots: Arc::new(TurnSlots::default()),
        hermes_queue: Arc::default(),
        hermes_limits: HermesLimits::default(),
        terminal_agents: Mutex::new(HashSet::new()),
        session_policy: Mutex::new(SessionPolicy {
            idle_reset_secs: 300,
            min_context_tokens: 30_000,
            auto_compact_tokens: 0,
        }),
        compact_cooldowns: Mutex::new(HashMap::new()),
        agy_profile_root: PathBuf::from("/tmp/manager-test-agy-profiles"),
    });

    let turn_id = TurnId::fresh();
    let req = TurnRequest {
        turn_id,
        agent: agent.clone(),
        lab,
        linked_dirs: Vec::new(),
        prompt: "go".to_string(),
        user_prompt: "go".to_string(),
        permission_override: None,
        timeout_secs: None,
        is_workflow: false,
        behavior_reminder: None,
        worker_reminder: None,
        raw_prompt: false,
        force_system_prompt: false,
        auto_compact_window: None,
        browser_mcp: None,
        capability_limits: None,
        agy_profile_dir: None,
        task_session: None,
        hermes: None,
    };

    let runner_task = runner.clone();
    let handle = tokio::spawn(async move { runner_task.run_turn(req).await });
    let cli = timeout(Duration::from_secs(5), clis.recv())
        .await
        .expect("no CLI was started")
        .unwrap();
    cli.exit.send(()).unwrap();
    let outcome = handle.await.unwrap();
    assert!(outcome.is_ok(), "turn must still complete");

    let seen: Vec<RuntimeEvent> = std::iter::from_fn(|| events.try_recv().ok()).collect();
    assert!(
        seen.iter().any(|ev| matches!(
            ev,
            RuntimeEvent::TurnCompleted {
                agent_id,
                turn_id: tid,
                ..
            } if *agent_id == agent.id && *tid == turn_id
        )),
        "TurnCompleted must still be emitted"
    );

    let (input_tokens, output_tokens, total_turns, last_context_tokens): (i64, i64, i64, i64) = raw
        .query_row(
            "SELECT input_tokens, output_tokens, total_turns, last_context_tokens
             FROM usage_stats WHERE agent_id = ?1",
            [agent.id.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(input_tokens, 9_999);
    assert_eq!(output_tokens, 450);
    assert_eq!(total_turns, 7);
    assert_eq!(last_context_tokens, 12_345);
}

#[tokio::test]
async fn mid_turn_switch_to_full_keeps_profile_dir_during_auto_compact_and_cleans_up_after() {
    let dir = std::env::temp_dir().join(format!("agent-lab-compact-clean-{}", Uuid::new_v4()));
    let profile_root = dir.join("agy-profiles");
    std::fs::create_dir_all(&profile_root).unwrap();

    let store = Store::open_in_memory().unwrap();
    let profile = crate::model::CapabilityProfile::new("Lean");
    store.upsert_capability_profile(&profile).unwrap();
    let lab = Lab::new("Lab", dir.clone(), [0.0, 0.0]);
    store.upsert_lab(&lab).unwrap();
    let mut agent = AgentConfig::new(lab.id, "Worker", "Eng", Provider::Agy);
    agent.capability_profile_id = Some(profile.id.clone());
    store.upsert_agent(&agent).unwrap();

    let profile_dir = profile_root.join(agent.id.to_string());
    let (started_tx, mut started_rx) = mpsc::unbounded_channel::<(String, oneshot::Sender<()>)>();
    let root_for_cli = profile_root.clone();
    let launcher: CliLauncher = Box::new(move |req, _events, _cancel_rx, cli_started| {
        cli_started.store(true, Ordering::Release);
        let prompt = req.prompt.clone();
        let agent_id = req.agent.id;
        let pdir = root_for_cli.join(agent_id.to_string());
        std::fs::create_dir_all(pdir.join(".agents")).unwrap();
        let (exit_tx, exit_rx) = oneshot::channel();
        let _ = started_tx.send((prompt.clone(), exit_tx));
        Box::pin(async move {
            let _ = exit_rx.await;
            Ok(TurnOutcome {
                session_id: Some("conv-compact-1".to_string()),
                final_text: "ok".to_string(),
                usage: TurnUsage {
                    context_tokens: if prompt == "/compact" { 50 } else { 200 },
                    ..TurnUsage::default()
                },
                duration_secs: 0.1,
                permission_blocked: None,
            })
        })
    });

    let (event_tx, mut events) = mpsc::unbounded_channel();
    let runner = Arc::new(TurnRunner {
        launch_cli: launcher,
        store: store.clone(),
        event_tx,
        repaint_ctx: Arc::new(Mutex::new(None)),
        slots: Arc::new(TurnSlots::default()),
        hermes_queue: Arc::default(),
        hermes_limits: HermesLimits::default(),
        terminal_agents: Mutex::new(HashSet::new()),
        session_policy: Mutex::new(SessionPolicy {
            idle_reset_secs: 0,
            min_context_tokens: 0,
            auto_compact_tokens: 100,
        }),
        compact_cooldowns: Mutex::new(HashMap::new()),
        agy_profile_root: profile_root,
    });

    let req = TurnRequest {
        turn_id: TurnId::fresh(),
        agent: agent.clone(),
        lab,
        linked_dirs: Vec::new(),
        prompt: "go".to_string(),
        user_prompt: "go".to_string(),
        permission_override: None,
        timeout_secs: None,
        is_workflow: false,
        behavior_reminder: None,
        worker_reminder: None,
        raw_prompt: false,
        force_system_prompt: false,
        auto_compact_window: None,
        browser_mcp: None,
        capability_limits: Some(crate::model::CapabilityLimits {
            plugins: ["ponytail"].into_iter().map(String::from).collect(),
            ..crate::model::CapabilityLimits::default()
        }),
        agy_profile_dir: None,
        task_session: None,
        hermes: None,
    };

    let runner_task = runner.clone();
    let handle = tokio::spawn(async move { runner_task.run_turn(req).await });

    let (first_prompt, first_exit) = timeout(Duration::from_secs(5), started_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(first_prompt, "go");
    assert!(profile_dir.exists());

    let mut full_agent = agent.clone();
    full_agent.capability_profile_id = None;
    store.upsert_agent(&full_agent).unwrap();
    runner.try_cleanup_agy_profile(agent.id);
    assert!(profile_dir.exists());

    first_exit.send(()).unwrap();

    let (compact_prompt, compact_exit) = timeout(Duration::from_secs(5), started_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(compact_prompt, "/compact");
    assert!(
        std::iter::from_fn(|| events.try_recv().ok())
            .any(|ev| matches!(ev, RuntimeEvent::TurnCompleted { .. })),
        "TurnCompleted should have fired before compact"
    );
    runner.try_cleanup_agy_profile(agent.id);
    assert!(
        profile_dir.exists(),
        "profile folder must not be deleted while auto-compact is running"
    );

    compact_exit.send(()).unwrap();
    handle.await.unwrap().expect("turn ok");
    assert!(
        !profile_dir.exists(),
        "profile folder must be removed once auto-compact finishes and slot is free"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn consecutive_workflow_steps_on_one_agent_keep_step_twos_profile_dir() {
    use crate::model::{Workflow, WorkflowStep};

    let dir = std::env::temp_dir().join(format!("agent-lab-wf-clean-{}", Uuid::new_v4()));
    let profile_root = dir.join("agy-profiles");
    std::fs::create_dir_all(&profile_root).unwrap();

    let store = Store::open_in_memory().unwrap();
    let profile = crate::model::CapabilityProfile::new("Lean");
    store.upsert_capability_profile(&profile).unwrap();
    let lab = Lab::new("Lab", dir.clone(), [0.0, 0.0]);
    store.upsert_lab(&lab).unwrap();
    let mut agent = AgentConfig::new(lab.id, "Worker", "Eng", Provider::Agy);
    agent.capability_profile_id = Some(profile.id.clone());
    store.upsert_agent(&agent).unwrap();

    let mut wf = Workflow::new("Two-step");
    wf.enabled = true;
    wf.steps = vec![
        WorkflowStep::new(0, agent.id, "step-1"),
        WorkflowStep::new(1, agent.id, "step-2"),
    ];
    store.upsert_workflow(&wf).unwrap();

    let profile_dir = profile_root.join(agent.id.to_string());
    let (started_tx, mut started_rx) = mpsc::unbounded_channel::<(String, oneshot::Sender<()>)>();
    let root_for_cli = profile_root.clone();
    let launcher: CliLauncher = Box::new(move |req, _events, _cancel_rx, cli_started| {
        cli_started.store(true, Ordering::Release);
        let prompt = req.prompt.clone();
        let pdir = root_for_cli.join(req.agent.id.to_string());
        std::fs::create_dir_all(pdir.join(".agents")).unwrap();
        std::fs::write(pdir.join("marker.txt"), &prompt).unwrap();
        let (exit_tx, exit_rx) = oneshot::channel();
        let _ = started_tx.send((prompt, exit_tx));
        Box::pin(async move {
            let _ = exit_rx.await;
            Ok(TurnOutcome {
                session_id: Some("conv-wf-1".to_string()),
                final_text: "step done".to_string(),
                usage: TurnUsage::default(),
                duration_secs: 0.1,
                permission_blocked: None,
            })
        })
    });

    let (event_tx, _events) = mpsc::unbounded_channel();
    let runner = Arc::new(TurnRunner {
        launch_cli: launcher,
        store: store.clone(),
        event_tx: event_tx.clone(),
        repaint_ctx: Arc::new(Mutex::new(None)),
        slots: Arc::new(TurnSlots::default()),
        hermes_queue: Arc::default(),
        hermes_limits: HermesLimits::default(),
        terminal_agents: Mutex::new(HashSet::new()),
        session_policy: Mutex::new(SessionPolicy::default()),
        compact_cooldowns: Mutex::new(HashMap::new()),
        agy_profile_root: profile_root,
    });

    let wf_task = tokio::spawn(execute_workflow(
        wf,
        String::new(),
        "Manual".to_string(),
        store.clone(),
        runner.clone(),
        event_tx,
    ));

    let (p1, exit1) = timeout(Duration::from_secs(5), started_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(p1.contains("step-1"), "{p1}");
    exit1.send(()).unwrap();

    let (p2, exit2) = timeout(Duration::from_secs(5), started_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(p2.contains("step-2"), "{p2}");

    let mut full_agent = agent.clone();
    full_agent.capability_profile_id = None;
    store.upsert_agent(&full_agent).unwrap();
    runner.try_cleanup_agy_profile(agent.id);
    assert!(
        profile_dir.join("marker.txt").is_file(),
        "Step 2's profile folder must not be deleted while Step 2 is running"
    );

    exit2.send(()).unwrap();
    wf_task.await.unwrap();
    assert!(!profile_dir.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn cleanup_with_wait_pid_waits_until_process_exits() {
    struct KillOnDrop(std::process::Child);
    impl Drop for KillOnDrop {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    let dir = std::env::temp_dir().join(format!("agent-lab-wait-pid-{}", Uuid::new_v4()));
    let profile_root = dir.join("agy-profiles");
    let store = Store::open_in_memory().unwrap();
    let lab = Lab::new("Lab", dir.clone(), [0.0, 0.0]);
    store.upsert_lab(&lab).unwrap();
    let agent = AgentConfig::new(lab.id, "Worker", "Eng", Provider::Agy);
    store.upsert_agent(&agent).unwrap();

    let profile_dir = profile_root.join(agent.id.to_string());
    std::fs::create_dir_all(profile_dir.join(".agents")).unwrap();

    let sentinel_id = Uuid::new_v4();
    let sentinel_dir = profile_root.join(sentinel_id.to_string());
    std::fs::create_dir_all(sentinel_dir.join(".agents")).unwrap();

    let handle = spawn_runtime_with_profile_root(store, false, profile_root.clone());

    let mut child = KillOnDrop(
        std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap(),
    );
    let pid = child.0.id();
    assert!(pid_is_alive(pid));

    handle.send(RuntimeCommand::CleanupAgyProfile {
        agent_id: agent.id,
        wait_pid: Some(pid),
    });
    handle.send(RuntimeCommand::CleanupAgyProfile {
        agent_id: sentinel_id,
        wait_pid: None,
    });

    let sentinel_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while sentinel_dir.exists() && tokio::time::Instant::now() < sentinel_deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        !sentinel_dir.exists(),
        "runtime command loop should have processed queued cleanup commands"
    );

    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        profile_dir.exists(),
        "profile folder must remain while wait_pid process is still alive"
    );

    let _ = child.0.kill();
    let _ = child.0.wait();
    assert!(!pid_is_alive(pid));

    let cleanup_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while profile_dir.exists() && tokio::time::Instant::now() < cleanup_deadline {
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        !profile_dir.exists(),
        "profile folder must be removed after wait_pid process exits"
    );

    drop(handle);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_provider_that_cannot_run_starts_no_cli_and_keeps_the_session() {
    let provider = Provider::Unsupported;
    let mut bench = bench();
    let agent = AgentConfig {
        provider,
        session_id: Some("keep-me".to_string()),
        ..bench.request.agent.clone()
    };
    bench.runner.store.upsert_agent(&agent).unwrap();
    bench.request.agent = agent;
    let request = TurnRequest {
        turn_id: TurnId::fresh(),
        task_session: Some(TaskSession::Fresh),
        ..bench.request.clone()
    };
    let turn = request.turn_id;

    let result = bench.runner.run_turn(request).await;

    let reason = provider.run_blocker().unwrap();
    assert_eq!(result.unwrap_err(), reason);
    assert!(bench.clis.try_recv().is_err(), "a CLI was started");
    let events = bench.seen_events();
    assert_eq!(failures(&events), vec![(turn, reason)]);
    assert!(events.iter().any(|ev| matches!(
        ev,
        RuntimeEvent::TurnFailed {
            cli_started: false,
            ..
        }
    )));
    let stored = bench.runner.store.load_all_agents().unwrap();
    assert_eq!(stored[0].session_id.as_deref(), Some("keep-me"));
}

#[tokio::test]
async fn the_real_launcher_refuses_providers_that_cannot_run() {
    let launch = launch_cli_with_profile_root(PathBuf::from("/tmp/manager-test-agy-profiles"));
    let provider = Provider::Unsupported;
    let mut request = bench().request;
    request.agent.provider = provider;
    let (events, _rx) = mpsc::unbounded_channel();
    let (_cancel, cancel_rx) = oneshot::channel();
    let started = Arc::new(AtomicBool::new(false));

    let result = launch(request, events, cancel_rx, started.clone()).await;

    assert_eq!(result.unwrap_err(), provider.run_blocker().unwrap());
    assert!(!started.load(Ordering::Acquire));
}

#[tokio::test]
async fn a_workflow_step_of_a_provider_that_cannot_run_fails_with_the_reason() {
    use crate::model::{RunStatus, Workflow, WorkflowStep};

    let mut bench = bench();
    let lab_id = bench.request.lab.id;
    let agent = AgentConfig::new(lab_id, "Nova", "Worker", Provider::Unsupported);
    let store = bench.runner.store.clone();
    store.upsert_agent(&agent).unwrap();
    let mut workflow = Workflow::new("Nightly");
    workflow.steps.push(WorkflowStep::new(1, agent.id, "go"));
    let (event_tx, _events) = mpsc::unbounded_channel();

    let run = execute_workflow_with_depth(
        workflow,
        String::new(),
        "Manual".to_string(),
        0,
        store,
        bench.runner.clone(),
        event_tx,
    )
    .await;

    assert_eq!(run.status, RunStatus::Failed);
    assert_eq!(
        run.step_runs[0].error.as_deref(),
        Provider::Unsupported.run_blocker()
    );
    assert!(bench.clis.try_recv().is_err(), "a CLI was started");
}

fn hermes_bench(launcher: Option<CliLauncher>, limits: HermesLimits) -> Bench {
    let mut b = bench();
    b.request.agent.provider = Provider::Hermes;
    b.runner.store.upsert_agent(&b.request.agent).unwrap();
    let runner = Arc::get_mut(&mut b.runner).unwrap();
    runner.hermes_limits = limits;
    if let Some(launcher) = launcher {
        runner.launch_cli = launcher;
    }
    b.save_hermes_settings("");
    b
}

impl Bench {
    fn save_hermes_settings(&self, server: &str) {
        use crate::ui::theme::{AppSettings, APP_SETTINGS_KEY};
        let settings = AppSettings {
            hermes_provider: "home-server".to_string(),
            hermes_server: server.to_string(),
            ..AppSettings::default()
        };
        let raw = serde_json::to_string(&settings).unwrap();
        self.runner
            .store
            .set_setting(APP_SETTINGS_KEY, &raw)
            .unwrap();
    }

    fn other_agent(&self) -> AgentConfig {
        let agent = AgentConfig::new(self.request.lab.id, "Other", "Eng", Provider::Hermes);
        self.runner.store.upsert_agent(&agent).unwrap();
        agent
    }

    async fn wait_for_status(&mut self, is_it: impl Fn(&AgentStatus) -> bool) {
        let shown = async {
            while let Some(ev) = self.events.recv().await {
                if matches!(ev, RuntimeEvent::StatusChanged { status, .. } if is_it(&status)) {
                    return;
                }
            }
        };
        timeout(Duration::from_secs(5), shown)
            .await
            .expect("the status was never shown");
    }
}

fn hermes_limits(loading: Duration, lost_turn: Duration) -> HermesLimits {
    HermesLimits {
        loading,
        poll: Duration::from_millis(20),
        lost_turn,
    }
}

async fn model_server(state: Arc<Mutex<&'static str>>) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let _ = stream.read(&mut [0; 1024]).await;
            let state = *state.lock().unwrap();
            let answer = format!("HTTP/1.1 200 OK\r\n\r\n{{\"models\":{{\"qwen4\":\"{state}\"}}}}");
            let _ = stream.write_all(answer.as_bytes()).await;
        }
    });
    address
}

#[tokio::test]
async fn a_model_that_never_loads_stops_the_turn_and_frees_the_queue_after_its_cli_exited() {
    let limits = hermes_limits(Duration::from_secs(1), Duration::from_secs(60));
    let mut b = hermes_bench(None, limits);
    let server = model_server(Arc::new(Mutex::new("loading"))).await;
    b.save_hermes_settings(&server);
    let stuck = b.start(|_| {});
    let cli = b.next_cli().await;
    let other = b.other_agent();
    let next = b.start(|req| req.agent = other);

    timeout(Duration::from_secs(5), cli.cancelled)
        .await
        .expect("the loading limit never fired")
        .unwrap();
    let_other_tasks_run().await;
    assert!(
        b.clis.try_recv().is_err(),
        "the next turn started too early"
    );

    cli.exit.send(()).unwrap();
    assert_eq!(b.next_cli().await.turn_id, next);
    let events = b.seen_events();
    let [(turn, error)] = failures(&events)[..] else {
        panic!("{events:?}");
    };
    assert_eq!(turn, stuck);
    assert!(error.starts_with("qwen4 did not finish loading within 1s"));
}

#[tokio::test]
async fn the_limit_of_a_step_starts_when_the_server_reports_the_model_ready() {
    let limits = hermes_limits(Duration::from_secs(60), Duration::from_secs(60));
    let mut b = hermes_bench(None, limits);
    let state = Arc::new(Mutex::new("loading"));
    let server = model_server(state.clone()).await;
    b.save_hermes_settings(&server);
    let turn = b.start(|req| req.timeout_secs = Some(1));
    let mut cli = b.next_cli().await;
    b.wait_for_status(|s| matches!(s, AgentStatus::Loading { .. }))
        .await;
    let too_early = timeout(Duration::from_millis(1300), &mut cli.cancelled).await;
    assert!(too_early.is_err(), "loading counted toward the step limit");

    *state.lock().unwrap() = "ready";
    b.wait_for_status(|s| *s == AgentStatus::Thinking).await;
    timeout(Duration::from_secs(5), cli.cancelled)
        .await
        .expect("the step limit never started")
        .unwrap();
    cli.exit.send(()).unwrap();
    let_other_tasks_run().await;
    assert_eq!(
        failures(&b.seen_events()),
        [(turn, "Agent turn timed out after 1s")]
    );
}

#[tokio::test]
async fn a_silent_step_without_a_known_model_state_still_runs_into_its_limit() {
    let limits = hermes_limits(Duration::from_millis(100), Duration::from_secs(60));
    let mut b = hermes_bench(None, limits);
    let turn = b.start(|req| req.timeout_secs = Some(1));
    let cli = b.next_cli().await;
    timeout(Duration::from_secs(5), cli.cancelled)
        .await
        .expect("the step limit never started")
        .unwrap();
    cli.exit.send(()).unwrap();
    let_other_tasks_run().await;
    assert_eq!(
        failures(&b.seen_events()),
        [(turn, "Agent turn timed out after 1s")]
    );
}

#[tokio::test]
async fn a_lost_turn_holds_the_queue_only_for_its_limit() {
    let hold = Duration::from_millis(300);
    let (started, mut starts) = mpsc::unbounded_channel();
    let launcher: CliLauncher = Box::new(move |req, events, _cancel_rx, _cli_started| {
        let _ = started.send((req.turn_id, std::time::Instant::now()));
        let _ = events.send(RuntimeEvent::HermesTurnLost {
            agent_id: req.agent.id,
            turn_id: req.turn_id,
        });
        Box::pin(async { Err(CRASHED.to_string()) })
    });
    let b = hermes_bench(Some(launcher), hermes_limits(Duration::from_secs(60), hold));
    let lost = b.start(|_| {});
    let first = timeout(Duration::from_secs(5), starts.recv()).await;
    let (first, lost_at) = first.unwrap().unwrap();
    assert_eq!(first, lost);
    let other = b.other_agent();
    let next = b.start(|req| req.agent = other);
    let second = timeout(Duration::from_secs(5), starts.recv()).await;
    let (second, started_at) = second.unwrap().unwrap();
    assert_eq!(second, next);
    assert!(started_at - lost_at >= hold);
}
