use agent_lab::db::Store;
use agent_lab::model::{
    AgentConfig, AgentStatus, BrowserAccess, EffortLevel, Lab, PermissionMode, Provider,
    StationKind, TaskSession,
};
use agent_lab::runtime::hermes::{
    build_hermes_args, run_hermes_turn, HermesLaunch, HERMES_PROVIDER_MISSING,
    HERMES_TESTED_VERSION,
};
use agent_lab::runtime::protocol::{TurnOutcome, TURN_CANCELLED};
use agent_lab::runtime::{
    spawn_runtime_with_profile_root, RuntimeCommand, RuntimeEvent, RuntimeHandle,
    SessionResetReason, TurnId, TurnRequest,
};
use agent_lab::ui::theme::{AppSettings, APP_SETTINGS_KEY};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot};

const FAKE_HERMES: &str = include_str!("fixtures/fake_hermes.sh");
const FAKE_KEY: &str = "sk-fake-key-5150";

fn scratch_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("agent-lab-hermes-{tag}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

struct Fakes {
    hermes: PathBuf,
    other_version: PathBuf,
}

fn fakes() -> &'static Fakes {
    static FAKES: OnceLock<Fakes> = OnceLock::new();
    FAKES.get_or_init(|| {
        let install = |name: &str, version: &str| {
            let dir = scratch_dir(name);
            let write = |file: &str, body: &str| {
                let path = dir.join(file);
                std::fs::write(&path, body).unwrap();
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
                path
            };
            for other in ["claude", "agy", "git"] {
                write(other, "#!/bin/sh\nexit 0\n");
            }
            let banner =
                format!("Hermes Agent v{version} (2026.9.24) · stable · local d877\nUp to date\n");
            std::fs::write(dir.join("hermes.version"), banner).unwrap();
            write("hermes", FAKE_HERMES)
        };
        let hermes = install("bin", HERMES_TESTED_VERSION);
        let other_version = install("other-bin", "9.0.0");
        let path = format!("{}:/usr/bin:/bin", hermes.parent().unwrap().display());
        std::env::set_var("PATH", path);
        std::env::set_var("HERMES_YOLO_MODE", "1");
        std::env::set_var("Z440_API_KEY", FAKE_KEY);
        Fakes {
            hermes,
            other_version,
        }
    })
}

fn hermes_agent(lab: &Lab) -> AgentConfig {
    AgentConfig::new(lab.id, "Hera", "Worker", Provider::Hermes)
}

fn request(agent: AgentConfig, lab: Lab, prompt: &str) -> TurnRequest {
    let hermes = Some(HermesLaunch::new(
        "home-server",
        &agent,
        agent.permission_mode,
        &lab,
    ));
    TurnRequest {
        turn_id: TurnId::fresh(),
        agent,
        lab,
        linked_dirs: Vec::new(),
        prompt: prompt.to_string(),
        user_prompt: prompt.to_string(),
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
        hermes,
    }
}

fn new_request(prompt: &str) -> TurnRequest {
    let lab = Lab::new("Lab", scratch_dir("lab"), [0.0, 0.0]);
    request(hermes_agent(&lab), lab, prompt)
}

fn args_of(req: &TurnRequest) -> Vec<String> {
    build_hermes_args(req, req.hermes.as_ref().unwrap())
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect()
}

fn recorded(root: &Path, file: &str, n: usize) -> String {
    std::fs::read_to_string(root.join(".fake-hermes").join(format!("{file}.{n}"))).unwrap()
}

fn recorded_args(root: &Path, n: usize) -> Vec<String> {
    recorded(root, "args", n)
        .split('\0')
        .filter(|a| !a.is_empty())
        .map(str::to_string)
        .collect()
}

fn was_started(root: &Path) -> bool {
    root.join(".fake-hermes").exists()
}

async fn wait_for_file(path: &Path) {
    for _ in 0..250 {
        if std::fs::read_to_string(path).is_ok_and(|s| s.ends_with('\n')) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("{} never appeared", path.display());
}

fn is_dead(pid: &str) -> bool {
    std::fs::read_to_string(format!("/proc/{}/stat", pid.trim()))
        .ok()
        .and_then(|stat| Some(stat.rsplit_once(')')?.1.trim_start().starts_with('Z')))
        .unwrap_or(true)
}

async fn run_with(
    program: &Path,
    req: TurnRequest,
) -> (Result<TurnOutcome, String>, Vec<RuntimeEvent>) {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (_cancel, cancel_rx) = oneshot::channel();
    let checked = AtomicBool::new(false);
    let result = run_hermes_turn(req, program, tx, cancel_rx, None, &checked).await;
    let events = std::iter::from_fn(|| rx.try_recv().ok()).collect();
    (result, events)
}

async fn run(prompt: &str) -> (Result<TurnOutcome, String>, Vec<RuntimeEvent>) {
    run_with(&fakes().hermes, new_request(prompt)).await
}

fn bound_sessions(events: &[RuntimeEvent]) -> Vec<&str> {
    events
        .iter()
        .filter_map(|ev| match ev {
            RuntimeEvent::SessionBound { session_id, .. } => Some(session_id.as_str()),
            _ => None,
        })
        .collect()
}

fn asks_for_approval(events: &[RuntimeEvent]) -> bool {
    events.iter().any(|ev| {
        matches!(
            ev,
            RuntimeEvent::PermissionBlocked { .. }
                | RuntimeEvent::StatusChanged {
                    status: AgentStatus::NeedsApproval { .. },
                    ..
                }
        )
    })
}

#[test]
fn a_new_agent_starts_with_the_model_effort_and_mode_of_the_prd() {
    let lab = Lab::new("Lab", PathBuf::from("/work/lab"), [0.0, 0.0]);
    let agent = hermes_agent(&lab);
    assert_eq!(agent.model.as_deref(), Some("qwen4"));
    assert_eq!(agent.effort, Some(EffortLevel::Low));
    assert_eq!(agent.permission_mode, PermissionMode::Bypass);

    assert_eq!(
        args_of(&request(agent, lab, "secret plan")),
        [
            "chat",
            "--provider",
            "home-server",
            "-m",
            "qwen4",
            "--reasoning",
            "low",
            "--yolo",
            "--format",
            "stream-json",
            "--in",
            "/work/lab",
            "--query-file",
            "-",
        ]
    );
}

#[test]
fn only_bypass_turns_approvals_off() {
    for (mode, yolo) in [
        (PermissionMode::AcceptEdits, false),
        (PermissionMode::Auto, false),
        (PermissionMode::Bypass, true),
    ] {
        let mut req = new_request("go");
        req.agent.permission_mode = mode;
        let req = request(req.agent, req.lab, "go");
        assert_eq!(args_of(&req).contains(&"--yolo".to_string()), yolo);
    }
}

#[test]
fn a_resumed_turn_repeats_the_launch_options() {
    let mut req = new_request("go");
    let fresh = args_of(&req);
    req.agent.session_id = Some("local-7".into());
    let resumed = args_of(&req);
    assert_eq!(resumed[..3], ["chat", "--resume", "local-7"]);
    assert_eq!(resumed[3..], fresh[1..]);
}

#[test]
fn an_agent_without_a_model_or_effort_still_passes_both() {
    let mut req = new_request("go");
    req.agent.model = None;
    req.agent.effort = None;
    let args = args_of(&request(req.agent, req.lab, "go"));
    assert!(args.windows(2).any(|w| w == ["-m", "qwen4"]));
    assert!(args.windows(2).any(|w| w == ["--reasoning", "low"]));
}

#[tokio::test]
async fn a_turn_streams_text_and_finds_its_session_id() {
    let req = new_request("Say hello, privately");
    let root = req.lab.root_path.clone();
    let (result, events) = run_with(&fakes().hermes, req).await;
    let outcome = result.unwrap();

    assert_eq!(outcome.final_text, "Hello there.");
    assert_eq!(outcome.session_id.as_deref(), Some("local-0"));
    assert_eq!(outcome.usage.input_tokens, 1000);
    assert_eq!(outcome.usage.output_tokens, 10);
    assert_eq!(outcome.usage.total_tokens, 1010);
    assert_eq!(outcome.usage.cache_read_tokens, 7);
    assert_eq!(outcome.usage.context_tokens, 0);
    assert!((outcome.duration_secs - 1.5).abs() < 1e-9);
    let deltas: Vec<_> = events
        .iter()
        .filter_map(|ev| match ev {
            RuntimeEvent::TextDelta { delta, .. } => Some(delta.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(deltas, ["Hello ", "there."]);
    assert!(bound_sessions(&events).iter().all(|s| *s == "local-0"));
    assert!(!bound_sessions(&events).is_empty());

    assert_eq!(recorded(&root, "prompt", 0), "Say hello, privately");
    let args = recorded_args(&root, 0).join(" ");
    assert!(!args.contains("privately"), "{args}");
    assert!(
        !args.contains("api-key") && !args.contains(FAKE_KEY),
        "{args}"
    );
    assert_eq!(recorded(&root, "yolo_env", 0), "unset");
}

#[tokio::test]
async fn parallel_calls_to_the_same_tool_stay_separate() {
    let (result, events) = run("TWO_TOOLS").await;
    let outcome = result.unwrap();
    assert_eq!(outcome.usage.tool_calls, 2);
    assert_eq!(outcome.final_text, "Looking. Done.");
    let started: Vec<_> = events
        .iter()
        .filter_map(|ev| match ev {
            RuntimeEvent::ToolStarted {
                call_id,
                summary,
                station,
                ..
            } => Some((call_id.as_str(), summary.as_str(), station.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(
        started,
        [
            ("c1", "terminal: ls one", StationKind::ToolTerminal),
            ("c2", "terminal: ls two", StationKind::ToolTerminal),
        ]
    );
    let finished: Vec<_> = events
        .iter()
        .filter_map(|ev| match ev {
            RuntimeEvent::ToolFinished {
                call_id,
                ok,
                summary,
                ..
            } => Some((call_id.as_str(), *ok, summary.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(
        finished,
        [("c2", true, "two files"), ("c1", true, "one file")]
    );
}

#[tokio::test]
async fn a_denied_command_is_shown_with_its_reason_and_asks_for_nothing() {
    let (result, events) = run("DENIED").await;
    let outcome = result.unwrap();
    assert_eq!(outcome.permission_blocked, None);
    assert!(!asks_for_approval(&events));
    assert!(events.iter().any(|ev| matches!(
        ev,
        RuntimeEvent::ToolDenied { call_id, reason, .. }
            if call_id == "d1" && reason.starts_with("BLOCKED: Command flagged as dangerous")
    )));
}

#[tokio::test]
async fn a_gap_in_the_stream_is_filled_from_the_result() {
    let (result, events) = run("REPLAY_GAP").await;
    let expected = "Checking first.\n\nThe answer is 42.";
    assert_eq!(result.unwrap().final_text, expected);
    let streamed: String = events
        .iter()
        .filter_map(|ev| match ev {
            RuntimeEvent::TextDelta { delta, .. } => Some(delta.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(streamed, expected);
}

#[tokio::test]
async fn a_failed_turn_is_an_error_even_after_some_text() {
    for (prompt, expected) in [
        ("TEXT_THEN_ERROR", "model server went away"),
        ("TEXT_THEN_EXIT_1", "exit code 1"),
        ("EXIT_3", "Input required"),
        ("EXIT_130", "interrupted"),
        ("NO_RESULT", "without a result"),
        ("CRASH", "Traceback: it broke"),
    ] {
        let (result, events) = run(prompt).await;
        let err = result.expect_err(prompt);
        assert!(err.contains(expected), "{prompt}: {err}");
        assert!(!err.contains("Session: "), "{prompt}: {err}");
        assert!(!asks_for_approval(&events), "{prompt}");
    }
}

#[tokio::test]
async fn malformed_lines_do_not_end_the_turn() {
    let (result, _) = run("MALFORMED").await;
    assert_eq!(result.unwrap().final_text, "Hello there.");
}

#[tokio::test]
async fn a_refused_or_lost_session_says_how_to_go_on() {
    let mut req = new_request("go");
    let root = req.lab.root_path.clone();
    req.agent.session_id = Some("local-gone".into());
    let (result, _) = run_with(&fakes().hermes, req.clone()).await;
    let err = result.unwrap_err();
    assert!(err.contains("No session found") && err.contains("Start fresh session"));

    std::fs::write(root.join(".fake-hermes/session.local-old"), "other").unwrap();
    req.agent.session_id = Some("local-old".into());
    let (result, _) = run_with(&fakes().hermes, req).await;
    let err = result.unwrap_err();
    assert!(err.contains("--reasoning differs") && err.contains("Start fresh session"));
}

#[tokio::test]
async fn a_large_prompt_reaches_hermes_whole() {
    let prompt = "x".repeat(300_000);
    let req = new_request(&prompt);
    let root = req.lab.root_path.clone();
    run_with(&fakes().hermes, req).await.0.unwrap();
    assert_eq!(recorded(&root, "prompt", 0).len(), prompt.len());
}

struct Stopped {
    events: Vec<RuntimeEvent>,
    took: Duration,
    signal_after_session: Option<Duration>,
}

impl Stopped {
    fn is_uncertain(&self) -> bool {
        !warnings(&self.events).is_empty()
    }
}

async fn stop(prompt: &str) -> Stopped {
    stop_after(prompt, Duration::ZERO).await
}

async fn stop_after(prompt: &str, pause: Duration) -> Stopped {
    let req = new_request(prompt);
    let state = req.lab.root_path.join(".fake-hermes");
    let pid_file = state.join("pid");
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (cancel, cancel_rx) = oneshot::channel();
    let turn = tokio::spawn(async move {
        let checked = AtomicBool::new(true);
        run_hermes_turn(req, &fakes().hermes, tx, cancel_rx, None, &checked).await
    });
    wait_for_file(&pid_file).await;
    tokio::time::sleep(pause).await;
    let asked = Instant::now();
    cancel.send(()).unwrap();
    let result = tokio::time::timeout(Duration::from_secs(20), turn).await;
    let took = asked.elapsed();
    assert_eq!(result.unwrap().unwrap().unwrap_err(), TURN_CANCELLED);
    assert!(is_dead(&std::fs::read_to_string(&pid_file).unwrap()));
    let time = |file: &str| -> Option<u64> {
        let raw = std::fs::read_to_string(state.join(file)).ok()?;
        Some(raw.trim().parse().unwrap())
    };
    let signal_after_session = time("signal_at")
        .zip(time("session_at"))
        .map(|(signal, session)| Duration::from_nanos(signal - session));
    Stopped {
        events: std::iter::from_fn(|| rx.try_recv().ok()).collect(),
        took,
        signal_after_session,
    }
}

const SETTLED: Duration = Duration::from_secs(1);

#[tokio::test]
async fn a_stop_right_after_the_session_waits_until_hermes_can_be_interrupted() {
    for prompt in ["HANG_AFTER_SESSION", "SESSION_COMES_LATE"] {
        let stopped = stop(prompt).await;
        let waited = stopped.signal_after_session.expect(prompt);
        assert!(waited >= SETTLED, "{prompt}: {waited:?}");
        assert!(waited < SETTLED * 2, "{prompt}: {waited:?}");
        assert_eq!(bound_sessions(&stopped.events), ["local-0"], "{prompt}");
        assert!(!stopped.is_uncertain(), "{prompt}");
    }
}

#[tokio::test]
async fn unreadable_stderr_does_not_hide_the_session() {
    let stopped = stop("BAD_BYTES_ON_STDERR").await;
    assert!(stopped.took < SETTLED * 2, "{:?}", stopped.took);
    assert!(!stopped.is_uncertain());
}

#[tokio::test]
async fn steady_output_without_work_does_not_delay_a_stop() {
    let stopped = stop("STEADY_NOISE").await;
    let waited = stopped.signal_after_session.expect("no interrupt was seen");
    assert!(waited >= SETTLED && waited < SETTLED * 2, "{waited:?}");
    assert!(!stopped.is_uncertain());
}

#[test]
fn hermes_can_be_interrupted_when_agent_lab_was_started_with_sigint_ignored() {
    let output = std::process::Command::new("/bin/sh")
        .args(["-c", r#"trap '' INT; exec "$0" --exact "$1""#])
        .arg(std::env::current_exe().unwrap())
        .arg("a_stop_during_work_is_sent_at_once_and_keeps_the_newest_session_id")
        .output()
        .unwrap();
    let report = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{report}");
    assert!(report.contains("1 passed"), "{report}");
}

#[tokio::test]
async fn a_stop_during_work_is_sent_at_once_and_keeps_the_newest_session_id() {
    for (prompt, sessions) in [
        ("HANG_IN_TOOL", vec!["local-0"]),
        ("TEXT_COMES_SOON", vec!["local-0"]),
        ("HANG_COMPACTED", vec!["local-0", "local-0-next"]),
    ] {
        let stopped = stop(prompt).await;
        let waited = stopped.signal_after_session.expect(prompt);
        assert!(waited < SETTLED, "{prompt}: {waited:?}");
        assert_eq!(bound_sessions(&stopped.events), sessions, "{prompt}");
        assert!(!stopped.is_uncertain(), "{prompt}");
    }
}

#[tokio::test]
async fn a_stop_long_after_the_session_does_not_wait_again() {
    let stopped = stop_after("HANG_AFTER_SESSION", SETTLED + SETTLED / 5).await;
    assert!(stopped.signal_after_session.unwrap() >= SETTLED);
    assert!(stopped.took < SETTLED * 4 / 5, "{:?}", stopped.took);
    assert!(!stopped.is_uncertain());
}

#[tokio::test]
async fn a_stop_gives_up_on_a_session_that_never_comes_and_says_so() {
    let stopped = stop("HANG_BEFORE_SESSION").await;
    assert!(stopped.took >= Duration::from_secs(9), "{:?}", stopped.took);
    assert!(stopped.took < Duration::from_secs(13), "{:?}", stopped.took);
    assert!(bound_sessions(&stopped.events).is_empty());
    assert!(stopped.is_uncertain());
}

#[tokio::test]
async fn a_hermes_that_ends_during_the_wait_is_not_waited_for() {
    for (prompt, is_uncertain) in [
        ("FAIL_BEFORE_SESSION", false),
        ("CRASH_AFTER_SESSION", true),
    ] {
        let stopped = stop(prompt).await;
        assert!(stopped.took < SETTLED, "{prompt}: {:?}", stopped.took);
        assert_eq!(stopped.is_uncertain(), is_uncertain, "{prompt}");
    }
}

#[tokio::test]
async fn a_hermes_that_ignores_the_interrupt_is_killed() {
    let stopped = stop("HANG_DEAF").await;
    assert_eq!(bound_sessions(&stopped.events), ["local-0"]);
    assert!(stopped.took >= SETTLED * 2, "{:?}", stopped.took);
}

#[tokio::test]
async fn the_next_turn_waits_until_a_stopping_hermes_has_exited() {
    let mut desk = Desk::new("home-server");
    let state = desk.lab.root_path.join(".fake-hermes");
    let first = desk.send("HANG_AFTER_SESSION", |_| {});
    wait_for_file(&state.join("pid")).await;
    desk.runtime.send(RuntimeCommand::CancelAgent {
        agent_id: desk.agent.id,
        through: first,
    });
    let second = desk.send("two", |_| {});
    let events = desk.finish(second).await;
    assert_eq!(input_tokens(&events), 1000);
    assert!(state.join("signal_at").exists());
    assert!(!state.join("overlap").exists());
}

fn warnings(events: &[RuntimeEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|ev| match ev {
            RuntimeEvent::TurnWarning { message, .. } => Some(message.clone()),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn an_untested_or_missing_hermes_is_reported() {
    let (_, events) = run("go").await;
    assert!(warnings(&events).is_empty());

    let (result, events) = run_with(&fakes().other_version, new_request("go")).await;
    result.unwrap();
    let seen = warnings(&events);
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert!(seen[0].contains("9.0.0") && seen[0].contains(HERMES_TESTED_VERSION));

    let (result, _) = run_with(Path::new("/nonexistent/hermes"), new_request("go")).await;
    let err = result.unwrap_err();
    assert!(err.contains("not found") && err.contains("PATH"), "{err}");
}

#[test]
fn folders_and_instructions_are_part_of_the_first_prompt() {
    let mut req = new_request("Fix it");
    let extra = scratch_dir("extra");
    req.linked_dirs = vec![extra.clone()];
    req.agent.system_prompt = "Be terse.".into();
    req.worker_reminder = Some("Report to Rhea.".into());

    let first = agent_lab::runtime::hermes::hermes_prompt(&req);
    assert!(first.starts_with("[System Persona & Instructions]\nBe terse."));
    assert!(first.contains(&extra.display().to_string()), "{first}");
    assert!(first.ends_with("[User Request]\nFix it"), "{first}");

    req.agent.session_id = Some("local-1".into());
    let later = agent_lab::runtime::hermes::hermes_prompt(&req);
    assert!(!later.contains("Be terse."), "{later}");
    assert!(later.contains("Report to Rhea."), "{later}");
    assert!(later.contains(&extra.display().to_string()), "{later}");
}

struct Desk {
    store: Store,
    runtime: RuntimeHandle,
    lab: Lab,
    agent: AgentConfig,
}

impl Desk {
    fn new(provider_name: &str) -> Self {
        fakes();
        let dir = scratch_dir("desk");
        let store = Store::open(&dir.join("lab.db")).unwrap();
        let lab = Lab::new("Lab", dir, [0.0, 0.0]);
        let agent = hermes_agent(&lab);
        store.upsert_lab(&lab).unwrap();
        store.upsert_agent(&agent).unwrap();
        let settings = AppSettings {
            hermes_provider: provider_name.to_string(),
            ..AppSettings::default()
        };
        let raw = serde_json::to_string(&settings).unwrap();
        store.set_setting(APP_SETTINGS_KEY, &raw).unwrap();
        Self {
            runtime: Self::start(&store),
            store,
            lab,
            agent,
        }
    }

    fn start(store: &Store) -> RuntimeHandle {
        spawn_runtime_with_profile_root(store.clone(), false, scratch_dir("agy-profiles"))
    }

    fn restart_app(&mut self) {
        let store = Store::open(&self.lab.root_path.join("lab.db")).unwrap();
        self.runtime = Self::start(&store);
        self.store = store;
    }

    fn session(&self) -> Option<String> {
        self.store.load_all_agents().unwrap()[0].session_id.clone()
    }

    fn send(&mut self, prompt: &str, change: impl FnOnce(&mut TurnRequest)) -> TurnId {
        let mut agent = self.agent.clone();
        agent.session_id = self.session();
        let mut req = request(agent, self.lab.clone(), prompt);
        req.hermes = None;
        change(&mut req);
        let turn_id = req.turn_id;
        self.runtime
            .send(RuntimeCommand::SendPrompt { req: Box::new(req) });
        turn_id
    }

    async fn finish(&mut self, turn: TurnId) -> Vec<RuntimeEvent> {
        let mut seen = Vec::new();
        let all = async {
            loop {
                let ev = self.runtime.event_rx.recv().await.unwrap();
                let done = matches!(
                    &ev,
                    RuntimeEvent::StatusChanged {
                        turn_id,
                        status: AgentStatus::Idle | AgentStatus::Error(_),
                        ..
                    } if *turn_id == turn
                );
                seen.push(ev);
                if done {
                    return;
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(10), all)
            .await
            .expect("the turn never ended");
        seen
    }

    async fn turn(&mut self, prompt: &str) -> Vec<RuntimeEvent> {
        self.turn_with(prompt, |_| {}).await
    }

    async fn turn_with(
        &mut self,
        prompt: &str,
        change: impl FnOnce(&mut TurnRequest),
    ) -> Vec<RuntimeEvent> {
        let turn = self.send(prompt, change);
        self.finish(turn).await
    }
}

fn input_tokens(events: &[RuntimeEvent]) -> u64 {
    events
        .iter()
        .find_map(|ev| match ev {
            RuntimeEvent::TurnCompleted { usage, .. } => Some(usage.input_tokens),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no completed turn in {events:?}"))
}

fn failure(events: &[RuntimeEvent]) -> &str {
    events
        .iter()
        .find_map(|ev| match ev {
            RuntimeEvent::TurnFailed { error, .. } => Some(error.as_str()),
            _ => None,
        })
        .expect("no failed turn")
}

fn reset_reasons(events: &[RuntimeEvent]) -> Vec<SessionResetReason> {
    events
        .iter()
        .filter_map(|ev| match ev {
            RuntimeEvent::SessionReset { reason, .. } => Some(*reason),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn each_turn_records_only_its_own_tokens_also_after_an_app_restart() {
    let mut desk = Desk::new("home-server");
    assert_eq!(input_tokens(&desk.turn("one").await), 1000);
    assert_eq!(input_tokens(&desk.turn("two THREE_CALLS").await), 3000);
    desk.restart_app();
    assert_eq!(input_tokens(&desk.turn("three").await), 1000);

    let stats = &desk.store.load_all_usage_stats().unwrap()[0];
    assert_eq!(stats.input_tokens, 5000);
    assert_eq!(stats.output_tokens, 50);
    assert_eq!(stats.cache_read_tokens, 35);
    assert_eq!(stats.total_turns, 3);
    assert_eq!(stats.last_context_tokens, 0);
    assert_eq!(desk.session().as_deref(), Some("local-0"));
}

#[tokio::test]
async fn tokens_of_a_failed_turn_are_counted_once_by_the_next_one() {
    let mut desk = Desk::new("home-server");
    desk.turn("one").await;
    desk.turn("TEXT_THEN_ERROR").await;
    assert_eq!(input_tokens(&desk.turn("three").await), 2000);
}

#[tokio::test]
async fn totals_that_start_over_with_the_gateway_are_not_subtracted() {
    let mut desk = Desk::new("home-server");
    desk.turn("one THREE_CALLS").await;
    assert_eq!(input_tokens(&desk.turn("GATEWAY_RESTARTED").await), 1000);
    assert_eq!(input_tokens(&desk.turn("three").await), 1000);
}

#[tokio::test]
async fn a_compacted_session_continues_under_its_new_id() {
    let mut desk = Desk::new("home-server");
    desk.turn("one").await;
    assert_eq!(input_tokens(&desk.turn("COMPACTED").await), 1000);
    assert_eq!(desk.session().as_deref(), Some("local-0-next"));
    assert_eq!(input_tokens(&desk.turn("three").await), 1000);
    let args = recorded_args(&desk.lab.root_path, 2);
    assert!(args.windows(2).any(|w| w == ["--resume", "local-0-next"]));
}

#[tokio::test]
async fn a_changed_launch_option_starts_a_fresh_session_and_says_so() {
    type Change = (&'static str, fn(&mut Desk));
    let changes: [Change; 5] = [
        ("model", |d| d.agent.model = Some("glimmer".into())),
        ("effort", |d| d.agent.effort = Some(EffortLevel::High)),
        ("mode", |d| d.agent.permission_mode = PermissionMode::Auto),
        ("folder", |d| d.lab.root_path = scratch_dir("moved")),
        ("provider", |d| {
            let settings = AppSettings {
                hermes_provider: "other".into(),
                ..AppSettings::default()
            };
            let raw = serde_json::to_string(&settings).unwrap();
            d.store.set_setting(APP_SETTINGS_KEY, &raw).unwrap();
        }),
    ];
    for (what, change) in changes {
        let mut desk = Desk::new("home-server");
        desk.turn("one").await;
        let before = desk.lab.root_path.clone();
        change(&mut desk);
        let events = desk
            .turn_with("two", |req| req.task_session = Some(TaskSession::Continue))
            .await;
        assert_eq!(
            reset_reasons(&events),
            [SessionResetReason::SettingsChanged],
            "{what}"
        );
        assert_eq!(input_tokens(&events), 1000, "{what}");
        let n = usize::from(desk.lab.root_path == before);
        let args = recorded_args(&desk.lab.root_path, n);
        assert!(!args.contains(&"--resume".to_string()), "{what}: {args:?}");
    }
}

#[tokio::test]
async fn accept_edits_and_auto_share_one_session() {
    let mut desk = Desk::new("home-server");
    desk.agent.permission_mode = PermissionMode::AcceptEdits;
    desk.turn("one").await;
    desk.agent.permission_mode = PermissionMode::Auto;
    let events = desk.turn("two").await;
    assert!(reset_reasons(&events).is_empty());
    assert_eq!(desk.session().as_deref(), Some("local-0"));
}

#[tokio::test]
async fn a_fresh_task_starts_a_new_session_with_its_own_totals() {
    let mut desk = Desk::new("home-server");
    desk.turn("one THREE_CALLS").await;
    let events = desk
        .turn_with("two THREE_CALLS", |req| {
            req.task_session = Some(TaskSession::Fresh)
        })
        .await;
    assert_eq!(reset_reasons(&events), [SessionResetReason::NewTask]);
    assert_eq!(input_tokens(&events), 3000);
    assert_eq!(desk.session().as_deref(), Some("local-1"));
}

#[tokio::test]
async fn a_one_turn_permission_change_leaves_the_stored_session_alone() {
    let mut desk = Desk::new("home-server");
    desk.turn("one").await;
    let events = desk
        .turn_with("step", |req| {
            req.permission_override = Some(PermissionMode::Auto);
            req.is_workflow = true;
        })
        .await;
    assert!(reset_reasons(&events).is_empty());
    assert!(bound_sessions(&events).is_empty());
    assert_eq!(input_tokens(&events), 1000);
    let args = recorded_args(&desk.lab.root_path, 1);
    assert!(!args.contains(&"--resume".to_string()) && !args.contains(&"--yolo".to_string()));
    assert_eq!(desk.session().as_deref(), Some("local-0"));

    assert_eq!(input_tokens(&desk.turn("two").await), 1000);
    let args = recorded_args(&desk.lab.root_path, 2);
    assert!(args.windows(2).any(|w| w == ["--resume", "local-0"]));
}

#[tokio::test]
async fn modes_that_hermes_cannot_enforce_are_refused_before_it_starts() {
    for mode in [PermissionMode::Plan, PermissionMode::Sandbox] {
        for as_override in [false, true] {
            let mut desk = Desk::new("home-server");
            desk.store
                .update_agent_session(desk.agent.id, Some("keep-me"))
                .unwrap();
            let events = desk
                .turn_with("go", |req| {
                    req.task_session = Some(TaskSession::Fresh);
                    if as_override {
                        req.permission_override = Some(mode);
                    } else {
                        req.agent.permission_mode = mode;
                    }
                })
                .await;
            assert!(failure(&events).contains("cannot enforce"));
            assert!(!was_started(&desk.lab.root_path));
            assert_eq!(desk.session().as_deref(), Some("keep-me"));
        }
    }
}

#[tokio::test]
async fn a_turn_without_a_provider_name_is_refused() {
    for name in ["", "   ", "--yolo"] {
        let mut desk = Desk::new(name);
        let events = desk.turn("go").await;
        assert_eq!(failure(&events), HERMES_PROVIDER_MISSING);
        assert!(!was_started(&desk.lab.root_path));
    }
}

#[tokio::test]
async fn instructions_are_sent_again_when_the_first_turn_was_stopped() {
    let mut desk = Desk::new("home-server");
    let root = desk.lab.root_path.clone();
    let with_instructions = |req: &mut TurnRequest| req.agent.system_prompt = "Be terse.".into();
    let turn = desk.send("HANG_AFTER_SESSION", with_instructions);
    wait_for_file(&root.join(".fake-hermes/pid")).await;
    desk.runtime.send(RuntimeCommand::CancelAgent {
        agent_id: desk.agent.id,
        through: turn,
    });
    let events = desk.finish(turn).await;
    assert_eq!(failure(&events), TURN_CANCELLED);
    assert_eq!(desk.session().as_deref(), Some("local-0"));

    desk.turn_with("two", with_instructions).await;
    let args = recorded_args(&root, 1);
    assert!(args.windows(2).any(|w| w == ["--resume", "local-0"]));
    assert!(recorded(&root, "prompt", 1).contains("Be terse."));

    desk.turn_with("three", with_instructions).await;
    assert!(!recorded(&root, "prompt", 2).contains("Be terse."));
}

#[tokio::test]
async fn browser_attach_and_the_key_never_reach_a_hermes_turn() {
    let mut desk = Desk::new("home-server");
    let events = desk
        .turn_with("go", |req| {
            req.agent.browser_access = BrowserAccess::Attach;
            req.browser_mcp = Some(AppSettings::default().browser_mcp_raw());
        })
        .await;
    assert_eq!(input_tokens(&events), 1000);
    assert!(!format!("{events:?}").contains(FAKE_KEY));
    let db = std::fs::read(desk.lab.root_path.join("lab.db")).unwrap();
    assert!(!String::from_utf8_lossy(&db).contains(FAKE_KEY));
}
