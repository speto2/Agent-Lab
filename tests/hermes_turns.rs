use agent_lab::db::Store;
use agent_lab::model::{
    AgentConfig, AgentStatus, BrowserAccess, EffortLevel, Lab, PermissionMode, Provider,
    StationKind, TaskSession,
};
use agent_lab::runtime::hermes::{
    build_hermes_args, run_hermes_turn, HermesLaunch, HERMES_PROVIDER_MISSING, HERMES_SETTLE_TIME,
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

#[derive(Default)]
struct ScratchDirs(std::cell::RefCell<Vec<PathBuf>>);

impl Drop for ScratchDirs {
    fn drop(&mut self) {
        for dir in self.0.take() {
            for _ in 0..50 {
                if std::fs::remove_dir_all(&dir).is_ok() || !dir.exists() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
}

thread_local! {
    static SCRATCH_DIRS: ScratchDirs = ScratchDirs::default();
}

fn scratch_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("agent-lab-hermes-{tag}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    SCRATCH_DIRS.with(|dirs| dirs.0.borrow_mut().push(dir.clone()));
    dir
}

fn shared_dir(tag: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("hermes-{tag}"));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn scratch_folders_are_gone_when_their_test_ends() {
    let dir = std::thread::spawn(|| {
        let dir = scratch_dir("gone");
        std::fs::write(dir.join("file"), "x").unwrap();
        assert!(dir.exists());
        dir
    })
    .join()
    .unwrap();
    assert!(!dir.exists());
}

struct Fakes {
    hermes: PathBuf,
    other_version: PathBuf,
}

fn fakes() -> &'static Fakes {
    static FAKES: OnceLock<Fakes> = OnceLock::new();
    FAKES.get_or_init(|| {
        let install = |name: &str, version: &str| {
            let dir = shared_dir(name);
            let write = |file: &str, body: &str| {
                let path = dir.join(file);
                let draft = dir.join(format!("{file}.{}", uuid::Uuid::new_v4()));
                std::fs::write(&draft, body).unwrap();
                std::fs::set_permissions(&draft, std::fs::Permissions::from_mode(0o755)).unwrap();
                std::fs::rename(&draft, &path).unwrap();
                path
            };
            for other in ["claude", "agy", "git"] {
                write(other, "#!/bin/sh\nexit 0\n");
            }
            let banner =
                format!("Hermes Agent v{version} (2026.9.24) · stable · local d877\nUp to date\n");
            write("hermes.version", &banner);
            write("hermes", FAKE_HERMES)
        };
        let hermes = install("bin", HERMES_TESTED_VERSION);
        let other_version = install("other-bin", "9.0.0");
        let path = format!("{}:/usr/bin:/bin", hermes.parent().unwrap().display());
        std::env::set_var("PATH", path);
        std::env::set_var("HERMES_YOLO_MODE", "1");
        std::env::set_var("HOME_SERVER_API_KEY", FAKE_KEY);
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
    assert_eq!(outcome.final_text, "Looking. \n\nDone.");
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

fn streamed_text(events: &[RuntimeEvent]) -> String {
    events
        .iter()
        .filter_map(|ev| match ev {
            RuntimeEvent::TextDelta { delta, .. } => Some(delta.as_str()),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_written_file_is_summed_up_and_the_reply_has_no_blank_lines_on_top() {
    let (result, events) = run("WRITE_FILE").await;
    let expected = "DONE\n\nAll set.";
    assert_eq!(result.unwrap().final_text, expected);
    assert_eq!(streamed_text(&events), expected);
    let summary = events.iter().find_map(|ev| match ev {
        RuntimeEvent::ToolFinished {
            ok: true, summary, ..
        } => Some(summary.as_str()),
        _ => None,
    });
    assert_eq!(summary, Some("Wrote 13 bytes to /work/lab/note.txt"));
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
    assert_eq!(streamed_text(&events), expected);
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

struct Running {
    state: PathBuf,
    events: Vec<RuntimeEvent>,
    rx: mpsc::UnboundedReceiver<RuntimeEvent>,
    cancel: oneshot::Sender<()>,
    turn: tokio::task::JoinHandle<Result<TurnOutcome, String>>,
}

impl Running {
    async fn start(prompt: &str, settle_time: Duration) -> Self {
        let mut req = new_request(prompt);
        req.hermes.as_mut().unwrap().settle_time = settle_time;
        let state = req.lab.root_path.join(".fake-hermes");
        let (tx, rx) = mpsc::unbounded_channel();
        let (cancel, cancel_rx) = oneshot::channel();
        let turn = tokio::spawn(async move {
            let checked = AtomicBool::new(true);
            run_hermes_turn(req, &fakes().hermes, tx, cancel_rx, None, &checked).await
        });
        wait_for_file(&state.join("pid")).await;
        Self {
            state,
            events: Vec::new(),
            rx,
            cancel,
            turn,
        }
    }

    async fn wait_for_session(&mut self) {
        while bound_sessions(&self.events).is_empty() {
            let event = tokio::time::timeout(Duration::from_secs(20), self.rx.recv()).await;
            self.events.push(event.unwrap().unwrap());
        }
    }

    async fn stop(mut self) -> Stopped {
        let asked = Instant::now();
        self.cancel.send(()).unwrap();
        tokio::task::yield_now().await;
        std::fs::write(self.state.join("stopping"), "").unwrap();
        let result = tokio::time::timeout(Duration::from_secs(20), self.turn).await;
        let took = asked.elapsed();
        assert_eq!(result.unwrap().unwrap().unwrap_err(), TURN_CANCELLED);
        assert!(is_dead(
            &std::fs::read_to_string(self.state.join("pid")).unwrap()
        ));
        let time = |file: &str| -> Option<u64> {
            let raw = std::fs::read_to_string(self.state.join(file)).ok()?;
            Some(raw.trim().parse().unwrap())
        };
        let signal_after_session = time("signal_at")
            .zip(time("session_at"))
            .map(|(signal, session)| Duration::from_nanos(signal - session));
        self.events
            .extend(std::iter::from_fn(|| self.rx.try_recv().ok()));
        Stopped {
            events: self.events,
            took,
            signal_after_session,
        }
    }
}

async fn stop(prompt: &str) -> Stopped {
    Running::start(prompt, SETTLED).await.stop().await
}

async fn stop_before_it_settles(prompt: &str) -> Stopped {
    Running::start(prompt, NEVER_SETTLED).await.stop().await
}

const SETTLED: Duration = HERMES_SETTLE_TIME;
const NEVER_SETTLED: Duration = Duration::from_secs(3600);

#[tokio::test]
async fn a_stop_right_after_the_session_waits_until_hermes_can_be_interrupted() {
    for prompt in ["HANG_AFTER_SESSION", "SESSION_COMES_LATE"] {
        let stopped = stop(prompt).await;
        let waited = stopped.signal_after_session.expect(prompt);
        assert!(waited >= SETTLED, "{prompt}: {waited:?}");
        assert!(waited < SETTLED * 5, "{prompt}: {waited:?}");
        assert_eq!(bound_sessions(&stopped.events), ["local-0"], "{prompt}");
        assert!(!stopped.is_uncertain(), "{prompt}");
    }
}

#[tokio::test]
async fn unreadable_stderr_does_not_hide_the_session() {
    let stopped = stop("BAD_BYTES_ON_STDERR").await;
    assert_eq!(bound_sessions(&stopped.events), ["local-0"]);
    assert!(!stopped.is_uncertain());
}

#[tokio::test]
async fn steady_output_without_work_does_not_delay_a_stop() {
    let stopped = stop("STEADY_NOISE").await;
    let waited = stopped.signal_after_session.expect("no interrupt was seen");
    assert!(waited >= SETTLED && waited < SETTLED * 5, "{waited:?}");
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
        ("TEXT_ONCE_STOPPED", vec!["local-0"]),
        ("HANG_COMPACTED", vec!["local-0", "local-0-next"]),
    ] {
        let stopped = stop_before_it_settles(prompt).await;
        assert!(stopped.signal_after_session.is_some(), "{prompt}");
        assert_eq!(bound_sessions(&stopped.events), sessions, "{prompt}");
        assert!(!stopped.is_uncertain(), "{prompt}");
    }
}

#[tokio::test]
async fn a_stop_long_after_the_session_does_not_wait_again() {
    let mut hermes = Running::start("HANG_AFTER_SESSION", NEVER_SETTLED).await;
    hermes.wait_for_session().await;
    tokio::time::pause();
    tokio::time::advance(NEVER_SETTLED).await;
    tokio::time::resume();
    let stopped = hermes.stop().await;
    assert!(stopped.signal_after_session.is_some());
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
        ("FAIL_BEFORE_SESSION ONCE_STOPPED", false),
        ("CRASH_AFTER_SESSION ONCE_STOPPED", true),
    ] {
        let stopped = stop_before_it_settles(prompt).await;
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

    fn save_settings(&self, change: impl FnOnce(&mut AppSettings)) {
        let mut settings = AppSettings::stored_in(&self.store);
        change(&mut settings);
        let raw = serde_json::to_string(&settings).unwrap();
        self.store.set_setting(APP_SETTINGS_KEY, &raw).unwrap();
    }

    fn worker_in_new_lab(&self, provider: Provider, model: &str) -> (Lab, AgentConfig) {
        let lab = Lab::new("Other Lab", scratch_dir("other"), [900.0, 0.0]);
        let mut agent = AgentConfig::new(lab.id, "Other", "Worker", provider);
        agent.model = Some(model.to_string());
        self.store.upsert_lab(&lab).unwrap();
        self.store.upsert_agent(&agent).unwrap();
        (lab, agent)
    }

    fn send(&mut self, prompt: &str, change: impl FnOnce(&mut TurnRequest)) -> TurnId {
        let mut agent = self.agent.clone();
        agent.session_id = self.session();
        self.send_to(&(self.lab.clone(), agent), prompt, change)
    }

    fn send_to(
        &mut self,
        (lab, agent): &(Lab, AgentConfig),
        prompt: &str,
        change: impl FnOnce(&mut TurnRequest),
    ) -> TurnId {
        let mut req = request(agent.clone(), lab.clone(), prompt);
        req.hermes = None;
        change(&mut req);
        let turn_id = req.turn_id;
        self.runtime
            .send(RuntimeCommand::SendPrompt { req: Box::new(req) });
        turn_id
    }

    fn stop(&self, agent: &AgentConfig, through: TurnId) {
        self.runtime.send(RuntimeCommand::CancelAgent {
            agent_id: agent.id,
            through,
        });
    }

    async fn finish(&mut self, turn: TurnId) -> Vec<RuntimeEvent> {
        self.finish_all(&[turn]).await
    }

    async fn finish_all(&mut self, turns: &[TurnId]) -> Vec<RuntimeEvent> {
        let mut open = turns.to_vec();
        self.collect_until(|ev| {
            if let RuntimeEvent::StatusChanged {
                turn_id,
                status: AgentStatus::Idle | AgentStatus::Error(_),
                ..
            } = ev
            {
                open.retain(|t| t != turn_id);
            }
            open.is_empty()
        })
        .await
    }

    async fn status_of(&mut self, turn: TurnId, is_it: fn(&AgentStatus) -> bool) -> AgentStatus {
        let events = self
            .collect_until(|ev| {
                matches!(ev, RuntimeEvent::StatusChanged { turn_id, status, .. }
                    if *turn_id == turn && is_it(status))
            })
            .await;
        statuses_of(&events, turn).pop().unwrap()
    }

    async fn collect_until(
        &mut self,
        mut is_last: impl FnMut(&RuntimeEvent) -> bool,
    ) -> Vec<RuntimeEvent> {
        let mut seen = Vec::new();
        let all = async {
            loop {
                let ev = self.runtime.event_rx.recv().await.unwrap();
                seen.push(ev);
                if is_last(&seen[seen.len() - 1]) {
                    return;
                }
            }
        };
        let in_time = tokio::time::timeout(Duration::from_secs(12), all).await;
        assert!(in_time.is_ok(), "the awaited event never came");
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

fn statuses_of(events: &[RuntimeEvent], turn: TurnId) -> Vec<AgentStatus> {
    events
        .iter()
        .filter_map(|ev| match ev {
            RuntimeEvent::StatusChanged {
                turn_id, status, ..
            } if *turn_id == turn => Some(status.clone()),
            _ => None,
        })
        .collect()
}

fn waiting(model: &str, place: usize) -> AgentStatus {
    AgentStatus::Waiting {
        model: model.to_string(),
        place,
        held_until: None,
    }
}

fn is_waiting(status: &AgentStatus) -> bool {
    matches!(status, AgentStatus::Waiting { .. })
}

fn is_loading(status: &AgentStatus) -> bool {
    matches!(status, AgentStatus::Loading { .. })
}

fn completed(events: &[RuntimeEvent]) -> Vec<TurnId> {
    events
        .iter()
        .filter_map(|ev| match ev {
            RuntimeEvent::TurnCompleted { turn_id, .. } => Some(*turn_id),
            _ => None,
        })
        .collect()
}

fn run_times(labs: &[&Lab]) -> Vec<(u64, u64)> {
    let time = |lab: &Lab, file: &str| recorded(&lab.root_path, file, 0).trim().parse().unwrap();
    labs.iter()
        .map(|lab| (time(lab, "started"), time(lab, "ended")))
        .collect()
}

struct ModelServer {
    address: String,
    state: std::sync::Arc<std::sync::Mutex<&'static str>>,
}

impl ModelServer {
    fn start(state: &'static str) -> Self {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/v1", listener.local_addr().unwrap());
        let state = std::sync::Arc::new(std::sync::Mutex::new(state));
        let shown = state.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let _ = stream.read(&mut [0; 1024]);
                let state = *shown.lock().unwrap();
                let body = format!(r#"{{"status": "ok", "models": {{"qwen4": "{state}"}}}}"#);
                let _ = write!(stream, "HTTP/1.1 200 OK\r\nServer: x\r\n\r\n{body}");
            }
        });
        Self { address, state }
    }

    fn finish_loading(&self, lab: &Lab) {
        *self.state.lock().unwrap() = "ready";
        std::fs::write(lab.root_path.join(".fake-hermes/loaded"), "").unwrap();
    }
}

#[tokio::test]
async fn hermes_turns_of_all_labs_run_one_at_a_time_grouped_by_model() {
    let mut desk = Desk::new("home-server");
    let first = (desk.lab.clone(), desk.agent.clone());
    let glimmer = desk.worker_in_new_lab(Provider::Hermes, "glimmer");
    let qwen = desk.worker_in_new_lab(Provider::Hermes, "qwen4");
    let running = desk.send("TAKES_A_MOMENT", |_| {});
    wait_for_file(&desk.lab.root_path.join(".fake-hermes/started.0")).await;
    let other = desk.send_to(&glimmer, "TAKES_A_MOMENT", |_| {});
    let step = desk.send_to(&qwen, "TAKES_A_MOMENT", |req| req.is_workflow = true);

    let events = desk.finish_all(&[running, other, step]).await;
    assert_eq!(completed(&events), [running, step, other]);
    let times = run_times(&[&first.0, &qwen.0, &glimmer.0]);
    assert!(times.windows(2).all(|w| w[0].1 <= w[1].0), "{times:?}");

    assert!(!statuses_of(&events, running).iter().any(is_waiting));
    let seen: Vec<_> = statuses_of(&events, other)
        .into_iter()
        .filter(is_waiting)
        .collect();
    assert_eq!(seen.last(), Some(&waiting("glimmer", 1)));
    assert!(statuses_of(&events, step).contains(&waiting("qwen4", 1)));
}

#[tokio::test]
async fn claude_and_agy_do_not_wait_for_hermes() {
    let mut desk = Desk::new("home-server");
    let claude = desk.worker_in_new_lab(Provider::Claude, "sonnet");
    let agy = desk.worker_in_new_lab(Provider::Agy, "any");
    let running = desk.send("HANG_IN_TOOL", |_| {});
    wait_for_file(&desk.lab.root_path.join(".fake-hermes/pid")).await;
    let others = [
        desk.send_to(&claude, "go", |_| {}),
        desk.send_to(&agy, "go", |_| {}),
    ];
    let events = desk.finish_all(&others).await;
    for turn in others {
        assert!(!statuses_of(&events, turn).iter().any(is_waiting));
        assert!(completed(&events).contains(&turn));
    }
    desk.stop(&desk.agent, running);
    desk.finish(running).await;
}

#[tokio::test]
async fn a_queued_turn_that_is_stopped_never_starts_hermes_and_keeps_its_session() {
    let mut desk = Desk::new("home-server");
    let queued = desk.worker_in_new_lab(Provider::Hermes, "qwen4");
    let last = desk.worker_in_new_lab(Provider::Hermes, "qwen4");
    desk.store
        .update_agent_session(queued.1.id, Some("keep-me"))
        .unwrap();
    let running = desk.send("HANG_IN_TOOL", |_| {});
    wait_for_file(&desk.lab.root_path.join(".fake-hermes/pid")).await;
    let stopped = desk.send_to(&queued, "go", |req| {
        req.task_session = Some(TaskSession::Fresh)
    });
    desk.status_of(stopped, is_waiting).await;
    let next = desk.send_to(&last, "go", |_| {});
    assert_eq!(desk.status_of(next, is_waiting).await, waiting("qwen4", 2));

    desk.stop(&queued.1, stopped);
    let events = desk.finish(stopped).await;
    assert!(events.iter().any(|ev| matches!(
        ev,
        RuntimeEvent::TurnFailed { error, cli_started: false, .. } if error == TURN_CANCELLED
    )));
    desk.stop(&desk.agent, running);
    let events = desk.finish_all(&[running, next]).await;
    assert_eq!(completed(&events), [next]);
    let times = run_times(&[&desk.lab, &last.0]);
    assert!(times[0].1 <= times[1].0, "{times:?}");
    assert!(!was_started(&queued.0.root_path));
    let agents = desk.store.load_all_agents().unwrap();
    let session = |id| {
        let agent = agents.iter().find(|a: &&AgentConfig| a.id == id).unwrap();
        agent.session_id.clone()
    };
    assert_eq!(session(queued.1.id).as_deref(), Some("keep-me"));
}

#[tokio::test]
async fn time_in_the_queue_does_not_count_toward_the_limit_of_a_step() {
    let mut desk = Desk::new("home-server");
    let queued = desk.worker_in_new_lab(Provider::Hermes, "qwen4");
    let running = desk.send("COLD_LOAD", |_| {});
    wait_for_file(&desk.lab.root_path.join(".fake-hermes/session_at")).await;
    let step = desk.send_to(&queued, "go", |req| {
        req.is_workflow = true;
        req.timeout_secs = Some(1);
    });
    tokio::time::sleep(Duration::from_millis(1300)).await;
    std::fs::write(desk.lab.root_path.join(".fake-hermes/loaded"), "").unwrap();
    let events = desk.finish_all(&[running, step]).await;
    assert_eq!(completed(&events), [running, step]);
}

#[tokio::test]
async fn time_to_load_a_model_does_not_count_toward_the_limit_of_a_step() {
    for is_server_known in [true, false] {
        let server = ModelServer::start("unloaded");
        let mut desk = Desk::new("home-server");
        if is_server_known {
            desk.save_settings(|s| s.hermes_server = server.address.clone());
        }
        let step = desk.send("COLD_LOAD", |req| {
            req.is_workflow = true;
            req.timeout_secs = Some(1);
        });
        wait_for_file(&desk.lab.root_path.join(".fake-hermes/session_at")).await;
        tokio::time::sleep(Duration::from_millis(1300)).await;
        server.finish_loading(&desk.lab);
        let events = desk.finish(step).await;
        assert_eq!(completed(&events), [step]);
        let statuses = statuses_of(&events, step);
        let loading = statuses.iter().position(is_loading);
        assert_eq!(loading.is_some(), is_server_known, "{statuses:?}");
        if let Some(loading) = loading {
            assert_eq!(statuses[loading + 1], AgentStatus::Thinking);
        }
    }
}

#[tokio::test]
async fn a_step_that_hangs_after_the_model_is_ready_still_runs_into_its_limit() {
    let server = ModelServer::start("ready");
    let mut desk = Desk::new("home-server");
    desk.save_settings(|s| s.hermes_server = server.address.clone());
    let step = desk.send("HANG_AFTER_SESSION", |req| req.timeout_secs = Some(1));
    let events = desk.finish(step).await;
    assert_eq!(failure(&events), "Agent turn timed out after 1s");
    assert!(!statuses_of(&events, step).iter().any(is_loading));
}

#[tokio::test]
async fn a_model_the_server_does_not_list_runs_without_a_loading_status() {
    let server = ModelServer::start("loading");
    let mut desk = Desk::new("home-server");
    desk.save_settings(|s| s.hermes_server = server.address.clone());
    let (lab, worker) = desk.worker_in_new_lab(Provider::Hermes, "qwen4-uncensored");
    let turn = desk.send_to(&(lab.clone(), worker), "go", |_| {});
    let events = desk.finish(turn).await;
    assert_eq!(completed(&events), [turn]);
    assert!(!statuses_of(&events, turn).iter().any(is_loading));
    let args = recorded_args(&lab.root_path, 0);
    assert!(args.windows(2).any(|w| w == ["-m", "qwen4-uncensored"]));
}

#[tokio::test]
async fn a_turn_can_be_stopped_while_the_model_loads() {
    let server = ModelServer::start("loading");
    let mut desk = Desk::new("home-server");
    desk.save_settings(|s| s.hermes_server = server.address.clone());
    let turn = desk.send("HANG_AFTER_SESSION", |_| {});
    let shown = desk.status_of(turn, is_loading).await;
    assert_eq!(shown.short_text(), "Loading qwen4");
    wait_for_file(&desk.lab.root_path.join(".fake-hermes/session_at")).await;
    desk.stop(&desk.agent, turn);
    let events = desk.finish(turn).await;
    assert_eq!(failure(&events), TURN_CANCELLED);
    assert_eq!(desk.session().as_deref(), Some("local-0"));
    assert!(warnings(&events).is_empty());
}

#[tokio::test]
async fn a_server_that_is_off_fails_the_turn_at_once_and_keeps_the_session() {
    let unused = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = unused.local_addr().unwrap().to_string();
    drop(unused);
    let mut desk = Desk::new("home-server");
    desk.save_settings(|s| s.hermes_server = address.clone());
    desk.store
        .update_agent_session(desk.agent.id, Some("keep-me"))
        .unwrap();
    let asked = Instant::now();
    let events = desk
        .turn_with("go", |req| req.task_session = Some(TaskSession::Fresh))
        .await;
    assert!(asked.elapsed() < Duration::from_secs(5));
    assert!(failure(&events).contains(&address), "{events:?}");
    assert!(!was_started(&desk.lab.root_path));
    assert_eq!(desk.session().as_deref(), Some("keep-me"));
}

#[tokio::test]
async fn a_stored_address_that_is_not_valid_fails_the_turn_without_repeating_it() {
    let mut desk = Desk::new("home-server");
    let mut settings = serde_json::to_value(AppSettings::stored_in(&desk.store)).unwrap();
    settings["hermes_server"] = format!("http://models.home/?api_key={FAKE_KEY}").into();
    desk.store
        .set_setting(APP_SETTINGS_KEY, &settings.to_string())
        .unwrap();
    let events = desk.turn("go").await;
    let error = failure(&events);
    assert!(error.contains("Server Address"), "{error}");
    assert!(!format!("{events:?}").contains(FAKE_KEY));
    assert!(!was_started(&desk.lab.root_path));
}

#[tokio::test]
async fn a_turn_that_may_still_run_keeps_the_others_waiting_and_says_why() {
    let mut desk = Desk::new("home-server");
    let queued = desk.worker_in_new_lab(Provider::Hermes, "qwen4");
    let lost = desk.send("CRASH_AFTER_SESSION", |_| {});
    let events = desk.finish(lost).await;
    assert!(events
        .iter()
        .any(|ev| matches!(ev, RuntimeEvent::HermesTurnLost { turn_id, .. } if *turn_id == lost)));

    let next = desk.send_to(&queued, "go", |_| {});
    let shown = desk.status_of(next, is_waiting).await;
    let note = shown.wait_note(chrono::Utc::now()).unwrap();
    assert!(note.contains("may still be running"), "{note}");
    assert!(note.contains("at most 30 minutes"), "{note}");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!was_started(&queued.0.root_path));
    desk.stop(&queued.1, next);
    assert_eq!(failure(&desk.finish(next).await), TURN_CANCELLED);

    let next = desk.send_to(&queued, "go", |_| {});
    desk.status_of(next, is_waiting).await;
    desk.runtime.send(RuntimeCommand::ReleaseHermesQueue);
    assert_eq!(completed(&desk.finish(next).await), [next]);
}

#[tokio::test]
async fn a_hermes_that_never_announced_a_session_does_not_block_the_queue() {
    let mut desk = Desk::new("home-server");
    desk.turn("FAIL_BEFORE_SESSION").await;
    assert_eq!(input_tokens(&desk.turn("go").await), 1000);
}

impl Desk {
    async fn run_workflow(
        &mut self,
        steps: Vec<agent_lab::model::WorkflowStep>,
    ) -> (agent_lab::model::WorkflowRun, Vec<RuntimeEvent>) {
        let mut workflow = agent_lab::model::Workflow::new("Nightly");
        workflow.steps = steps;
        self.store.upsert_workflow(&workflow).unwrap();
        self.runtime.send(RuntimeCommand::TriggerWorkflow {
            workflow_id: workflow.id,
            initial_input: "start".to_string(),
            trigger_source: "test".to_string(),
            origin_depth: 0,
        });
        let is_last = |ev: &RuntimeEvent| matches!(ev, RuntimeEvent::WorkflowRunUpdated(run) if run.status.is_terminal());
        let mut events = self.collect_until(is_last).await;
        let Some(RuntimeEvent::WorkflowRunUpdated(run)) = events.pop() else {
            unreachable!()
        };
        (run, events)
    }
}

#[tokio::test]
async fn a_workflow_step_waits_for_a_chat_turn_in_another_lab() {
    use agent_lab::model::{RunStatus, WorkflowStep};

    let mut desk = Desk::new("home-server");
    let (lab, worker) = desk.worker_in_new_lab(Provider::Hermes, "qwen4");
    let chat = desk.send("TAKES_A_MOMENT", |_| {});
    wait_for_file(&desk.lab.root_path.join(".fake-hermes/started.0")).await;
    let steps = vec![WorkflowStep::new(0, worker.id, "go")];
    let (run, events) = desk.run_workflow(steps).await;
    assert!(completed(&events).contains(&chat));
    assert_eq!(run.status, RunStatus::Succeeded);
    let times = run_times(&[&desk.lab, &lab]);
    assert!(times[0].1 <= times[1].0, "{times:?}");
}

#[tokio::test]
async fn workflow_steps_hand_the_output_of_one_hermes_agent_to_the_next() {
    use agent_lab::model::{RunStatus, WorkflowStep};

    let mut desk = Desk::new("home-server");
    let (lab, second) = desk.worker_in_new_lab(Provider::Hermes, "glimmer");
    let steps = vec![
        WorkflowStep::new(0, desk.agent.id, "TWO_TOOLS {{input}}"),
        WorkflowStep::new(1, second.id, "check: {{prev.output}}"),
    ];
    let (run, _) = desk.run_workflow(steps).await;
    assert_eq!(run.status, RunStatus::Succeeded, "{run:?}");
    let first_output = run.step_runs[0].output.trim();
    assert!(first_output.ends_with("Done."), "{first_output}");
    assert!(recorded(&desk.lab.root_path, "prompt", 0).contains("TWO_TOOLS start"));
    let prompt = recorded(&lab.root_path, "prompt", 0);
    assert!(
        prompt.contains(&format!("check: {first_output}")),
        "{prompt}"
    );
}

#[tokio::test]
async fn a_workflow_step_with_its_own_mode_keeps_the_session_and_plan_is_refused() {
    use agent_lab::model::{RunStatus, WorkflowStep};

    let mut desk = Desk::new("home-server");
    desk.turn("go").await;
    let session = desk.session();
    assert!(session.is_some());
    let step_in = |mode| {
        let mut step = WorkflowStep::new(0, desk.agent.id, "go");
        step.permission_override = Some(mode);
        vec![step]
    };
    let (auto, plan) = (step_in(PermissionMode::Auto), step_in(PermissionMode::Plan));

    let (run, _) = desk.run_workflow(auto).await;
    assert_eq!(run.status, RunStatus::Succeeded, "{run:?}");
    let args = recorded_args(&desk.lab.root_path, 1);
    assert!(
        !args.iter().any(|a| a == "--yolo" || a == "--resume"),
        "{args:?}"
    );
    assert_eq!(desk.session(), session);

    let (run, _) = desk.run_workflow(plan).await;
    assert_eq!(run.status, RunStatus::Failed);
    let error = run.step_runs[0].error.as_deref().unwrap();
    assert!(error.contains("cannot enforce Plan"), "{error}");
    assert!(!desk.lab.root_path.join(".fake-hermes/args.2").exists());
    assert_eq!(desk.session(), session);
}
