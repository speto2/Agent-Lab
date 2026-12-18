//! CLI adapter tests: argument building for `claude` / `agy`, and full turns
//! driven against fake `claude` / `agy` scripts placed first on `PATH`.

use agent_lab::model::{
    AgentConfig, AgentStatus, EffortLevel, Lab, PermissionMode, Provider, StationKind,
};
use agent_lab::runtime::agy::{build_agy_args, build_agy_interactive_args, run_agy_turn};
use agent_lab::runtime::claude::{
    build_claude_args, build_claude_interactive_args, run_claude_turn, CLAUDE_SANDBOX_SETTINGS,
};
use agent_lab::runtime::protocol::{RuntimeEvent, TurnRequest};
use agent_lab::runtime::terminal::env_wrapped_command;
use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};

fn request(provider: Provider, root: PathBuf) -> TurnRequest {
    let lab = Lab::new("Lab", root, [0.0, 0.0]);
    let agent = AgentConfig::new(lab.id, "Tester", "Worker", provider);
    TurnRequest {
        agent,
        lab,
        linked_dirs: Vec::new(),
        prompt: "do the thing".to_string(),
        permission_override: None,
        timeout_secs: None,
        is_workflow: false,
        behavior_reminder: None,
        worker_reminder: None,
        raw_prompt: false,
        force_system_prompt: false,
    }
}

fn strings(args: &[OsString]) -> Vec<String> {
    args.iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect()
}

/// True when `pair` appears as two adjacent arguments.
fn has_pair(args: &[String], flag: &str, value: &str) -> bool {
    args.windows(2).any(|w| w[0] == flag && w[1] == value)
}

// --- Argument building ---

#[test]
fn claude_permission_modes_map_to_real_flags() {
    let cases: &[(PermissionMode, &[&str])] = &[
        (PermissionMode::Plan, &["--permission-mode", "plan"]),
        (
            PermissionMode::AcceptEdits,
            &["--permission-mode", "acceptEdits"],
        ),
        (PermissionMode::Auto, &["--permission-mode", "auto"]),
        (
            PermissionMode::Sandbox,
            &[
                "--settings",
                CLAUDE_SANDBOX_SETTINGS,
                "--permission-mode",
                "auto",
            ],
        ),
        (PermissionMode::Bypass, &["--dangerously-skip-permissions"]),
    ];
    for (mode, expected) in cases {
        let mut req = request(Provider::Claude, PathBuf::from("/tmp"));
        req.agent.permission_mode = *mode;
        let args = strings(&build_claude_args(&req));
        let found = args
            .windows(expected.len())
            .any(|w| w.iter().zip(expected.iter()).all(|(a, b)| a == b));
        assert!(found, "{mode:?}: expected {expected:?} in {args:?}");
        assert!(
            !args.contains(&"--restricted".to_string()),
            "{mode:?} must not use --restricted"
        );
    }
}

#[test]
fn claude_sandbox_settings_is_valid_json_enabling_sandbox() {
    let v: serde_json::Value = serde_json::from_str(CLAUDE_SANDBOX_SETTINGS).unwrap();
    assert_eq!(v["sandbox"]["enabled"], serde_json::Value::Bool(true));
}

#[test]
fn agy_permission_modes_map_to_real_flags() {
    let cases: &[(PermissionMode, &[&str])] = &[
        (PermissionMode::Plan, &["--mode", "plan"]),
        (PermissionMode::AcceptEdits, &["--mode", "accept-edits"]),
        (PermissionMode::Auto, &["--mode", "auto"]),
        (PermissionMode::Sandbox, &["--sandbox", "--mode", "auto"]),
        (PermissionMode::Bypass, &["--dangerously-skip-permissions"]),
    ];
    for (mode, expected) in cases {
        let mut req = request(Provider::Agy, PathBuf::from("/tmp"));
        req.agent.permission_mode = *mode;
        let args = strings(&build_agy_args(&req));
        let found = args
            .windows(expected.len())
            .any(|w| w.iter().zip(expected.iter()).all(|(a, b)| a == b));
        assert!(found, "{mode:?}: expected {expected:?} in {args:?}");
    }
}

#[test]
fn workflow_permission_override_wins_over_agent_mode() {
    let mut req = request(Provider::Claude, PathBuf::from("/tmp"));
    req.agent.permission_mode = PermissionMode::Plan;
    req.permission_override = Some(PermissionMode::Auto);
    let args = strings(&build_claude_args(&req));
    assert!(has_pair(&args, "--permission-mode", "auto"));
    assert!(!has_pair(&args, "--permission-mode", "plan"));
}

#[test]
fn session_model_effort_and_persona_flags() {
    let mut req = request(Provider::Claude, PathBuf::from("/tmp"));
    req.agent.session_id = Some("sess-1".into());
    req.agent.model = Some("opus".into());
    req.agent.effort = Some(EffortLevel::XHigh);
    req.agent.system_prompt = "  Be terse.  ".into();
    let args = strings(&build_claude_args(&req));
    assert!(has_pair(&args, "--resume", "sess-1"));
    assert!(has_pair(&args, "--model", "opus"));
    assert!(has_pair(&args, "--effort", "xhigh"));
    assert!(has_pair(&args, "--append-system-prompt", "Be terse."));
    assert_eq!(args.last().unwrap(), "do the thing");

    let mut agy = request(Provider::Agy, PathBuf::from("/tmp"));
    agy.agent.session_id = Some("conv-1".into());
    agy.agent.system_prompt = "Be terse.".into();
    let args = strings(&build_agy_args(&agy));
    assert!(has_pair(&args, "--conversation", "conv-1"));
    assert_eq!(
        args.last().unwrap(),
        "do the thing",
        "persona is only injected on the first agy turn"
    );
}

#[test]
fn agy_passes_prompt_as_value_of_p_flag() {
    let req = request(Provider::Agy, PathBuf::from("/tmp"));
    let args = strings(&build_agy_args(&req));
    assert!(has_pair(&args, "--output-format", "stream-json"));
    assert!(
        !has_pair(&args, "-p", "--output-format"),
        "-p must not precede --output-format: {args:?}"
    );
    assert!(
        has_pair(&args, "-p", "do the thing"),
        "prompt must be passed as the value of -p: {args:?}"
    );
}

#[test]
fn agy_injects_persona_into_first_prompt() {
    let mut req = request(Provider::Agy, PathBuf::from("/tmp"));
    req.agent.system_prompt = "Be terse.".into();
    let args = strings(&build_agy_args(&req));
    let prompt = args.last().unwrap();
    assert!(prompt.starts_with("[System Persona & Instructions]\nBe terse."));
    assert!(prompt.ends_with("[User Request]\ndo the thing"));
}

#[test]
fn add_dir_skips_root_missing_and_duplicate_dirs() {
    let base = scratch_dir("add-dir");
    let root = base.join("root");
    let shared = base.join("shared");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&shared).unwrap();

    let mut req = request(Provider::Claude, root.clone());
    req.lab.extra_dirs = vec![root.clone(), shared.clone()];
    req.linked_dirs = vec![shared.clone(), base.join("does-not-exist")];
    req.agent.extra_dirs = vec![shared.clone()];

    let args = strings(&build_claude_args(&req));
    let add_dirs: Vec<&String> = args
        .windows(2)
        .filter(|w| w[0] == "--add-dir")
        .map(|w| &w[1])
        .collect();
    assert_eq!(add_dirs, vec![&shared.to_string_lossy().into_owned()]);
}

// --- Interactive (terminal tab) arguments ---

fn assert_no_print_flags(args: &[String]) {
    for flag in [
        "-p",
        "--print",
        "--output-format",
        "stream-json",
        "do the thing",
    ] {
        assert!(
            !args.iter().any(|a| a == flag),
            "interactive args must not contain {flag}: {args:?}"
        );
    }
}

#[test]
fn claude_interactive_resumes_stored_session_with_same_flags() {
    let mut req = request(Provider::Claude, PathBuf::from("/tmp"));
    req.agent.session_id = Some("sess-1".into());
    req.agent.model = Some("opus".into());
    req.agent.effort = Some(EffortLevel::High);
    req.agent.system_prompt = "Be terse.".into();
    req.agent.permission_mode = PermissionMode::AcceptEdits;
    let args = strings(&build_claude_interactive_args(&req, Some("ignored")));
    assert_eq!(&args[..2], ["--resume", "sess-1"]);
    assert!(!args.iter().any(|a| a == "--session-id"));
    assert!(has_pair(&args, "--model", "opus"));
    assert!(has_pair(&args, "--effort", "high"));
    assert!(has_pair(&args, "--append-system-prompt", "Be terse."));
    assert!(has_pair(&args, "--permission-mode", "acceptEdits"));
    assert_no_print_flags(&args);

    // Headless args carry the same session flags after the print header.
    let headless = strings(&build_claude_args(&req));
    let tail = &headless[headless.len() - 1 - args.len()..headless.len() - 1];
    assert_eq!(tail, args.as_slice());
}

#[test]
fn claude_interactive_pins_fresh_session_id_when_none_stored() {
    let req = request(Provider::Claude, PathBuf::from("/tmp"));
    let args = strings(&build_claude_interactive_args(&req, Some("new-uuid")));
    assert!(has_pair(&args, "--session-id", "new-uuid"));
    assert!(!args.iter().any(|a| a == "--resume"));
    assert_no_print_flags(&args);
}

#[test]
fn agy_interactive_resumes_conversation_and_maps_mode() {
    let mut req = request(Provider::Agy, PathBuf::from("/tmp"));
    req.agent.session_id = Some("conv-1".into());
    req.agent.permission_mode = PermissionMode::Sandbox;
    let args = strings(&build_agy_interactive_args(&req));
    assert_eq!(&args[..2], ["--conversation", "conv-1"]);
    assert!(args.iter().any(|a| a == "--sandbox"));
    assert!(has_pair(&args, "--mode", "auto"));
    assert_no_print_flags(&args);

    req.agent.session_id = None;
    req.agent.system_prompt = "Be terse.".into();
    let args = strings(&build_agy_interactive_args(&req));
    assert!(!args.iter().any(|a| a == "--conversation"));
    assert!(
        !args.iter().any(|a| a.contains("Be terse.")),
        "persona is not injected into interactive sessions"
    );
}

#[test]
fn env_wrapper_removes_listed_keys() {
    let args = vec![OsString::from("--resume"), OsString::from("s 1")];
    let (prog, out) = env_wrapped_command("claude", &args, &[]);
    assert_eq!(prog, "claude");
    assert_eq!(out, ["--resume", "s 1"]);

    let keys = vec![OsString::from("ORCA_X"), OsString::from("ORCA_Y")];
    let (prog, out) = env_wrapped_command("claude", &args, &keys);
    assert_eq!(prog, "env");
    assert_eq!(
        out,
        ["-u", "ORCA_X", "-u", "ORCA_Y", "claude", "--resume", "s 1"]
    );
}

// --- Full turns against fake CLIs ---

fn scratch_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("agent-lab-{tag}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

const FAKE_CLAUDE: &str = r#"#!/bin/sh
# Discovery calls (`claude mcp list`) must not clobber the recorded turn args.
[ "$1" = "mcp" ] && exit 0
last=""; for a in "$@"; do last="$a"; done
case "$last" in
  FAIL) echo "simulated claude crash" >&2; exit 3 ;;
  SLOW) sleep 30; exit 0 ;;
  MID) sleep 1 ;;
  HANG) echo $$ > "$(dirname "$0")/claude.pid"; exec sleep 30 ;;
  BADUTF8)
    printf '\377\376 not utf-8\n'
    echo '{"type":"result","subtype":"success","is_error":false,"result":"survived","session_id":"s-bad"}'
    exit 0 ;;
  DUPTOOL)
    cat <<'EOF2'
{"type":"stream_event","event":{"type":"content_block_start","content_block":{"type":"tool_use","id":"t9","name":"Bash","input":{}}}}
{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t9","name":"Bash","input":{"command":"git status"}}]}}
{"type":"result","subtype":"success","is_error":false,"result":"done"}
EOF2
    exit 0 ;;
  SAMETOOL)
    cat <<'EOF3'
{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t8","name":"Bash","input":{"command":"ls"}}]}}
{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t8","name":"Bash","input":{"command":"ls"}}]}}
{"type":"result","subtype":"success","is_error":false,"result":"done"}
EOF3
    exit 0 ;;
esac
printf '%s\0' "$@" > "$(dirname "$0")/claude.args"
cat <<'EOF'
{"type":"system","subtype":"init","session_id":"sess-fake-1"}
{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"Checking "}}}
{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"git status"}}]}}
{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","is_error":false,"content":"clean"}]}}
{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"repo."}}}
{"type":"result","subtype":"success","is_error":false,"duration_ms":1500,"result":"Checking repo.","session_id":"sess-fake-1","usage":{"input_tokens":10,"output_tokens":5}}
EOF
"#;

const FAKE_AGY: &str = r#"#!/bin/sh
# Discovery calls (`agy usage|models|mcp`) must not clobber the recorded turn args.
case "$1" in usage|models|mcp) exit 0 ;; esac
printf '%s\0' "$@" > "$(dirname "$0")/agy.args"
printf '%s' "${ORCA_AGENT_HOOK_ENDPOINT:-}" > "$(dirname "$0")/agy.orca_env"
printf '{"event":"init","conversation_id":"conv-fake-9","init":{"cwd":"%s","tools":[]}}\n' "$PWD"
printf '{"event":"step_update","step_update":{"conversation_id":"conv-fake-9","step_index":2,"state":"ACTIVE","step_type":"tool","tool_name":"read_file","tool_info":{"name":"read_file","parameters":{"Path":"%s/src/main.rs"}}}}\n' "$PWD"
cat <<'EOF'
{"event":"step_update","step_update":{"conversation_id":"conv-fake-9","step_index":2,"state":"DONE","step_type":"tool","tool_name":"read_file","tool_info":{"name":"read_file","output":"fn main() {}"}}}
{"event":"step_update","step_update":{"conversation_id":"conv-fake-9","step_index":3,"state":"ACTIVE","step_type":"agent_response","text_delta":"Read "}}
{"event":"step_update","step_update":{"conversation_id":"conv-fake-9","step_index":3,"state":"DONE","step_type":"agent_response","text_delta":"it."}}
{"event":"result","result":{"conversation_id":"conv-fake-9","status":"SUCCESS","response":"Read it.","duration_seconds":2.0,"usage":{"input_tokens":120,"output_tokens":45,"total_tokens":165}}}
EOF
"#;

/// Writes the fake CLIs once and puts their folder first on `PATH` for this
/// test binary. Returns that folder.
fn fake_bin_dir() -> &'static Path {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = scratch_dir("fake-bin");
        for (name, body) in [("claude", FAKE_CLAUDE), ("agy", FAKE_AGY)] {
            let path = dir.join(name);
            std::fs::write(&path, body).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let old = std::env::var_os("PATH").unwrap_or_default();
        let mut paths = vec![dir.clone()];
        paths.extend(std::env::split_paths(&old));
        std::env::set_var("PATH", std::env::join_paths(paths).unwrap());
        dir
    })
}

fn read_args(file: &Path) -> Vec<String> {
    std::fs::read_to_string(file)
        .unwrap()
        .split('\0')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

fn drain(rx: &mut mpsc::UnboundedReceiver<RuntimeEvent>) -> Vec<RuntimeEvent> {
    let mut out = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        out.push(ev);
    }
    out
}

#[tokio::test]
async fn claude_turn_streams_events_and_returns_outcome() {
    let bin = fake_bin_dir();
    let root = scratch_dir("claude-lab");
    let mut req = request(Provider::Claude, root);
    req.agent.permission_mode = PermissionMode::Sandbox;

    let (tx, mut rx) = mpsc::unbounded_channel();
    let (_cancel_tx, cancel_rx) = oneshot::channel();
    let outcome = run_claude_turn(req, tx, cancel_rx).await.expect("turn ok");

    assert_eq!(outcome.final_text, "Checking repo.");
    assert_eq!(outcome.session_id.as_deref(), Some("sess-fake-1"));
    assert_eq!(outcome.usage.input_tokens, 10);
    assert_eq!(outcome.usage.output_tokens, 5);
    assert_eq!(outcome.usage.tool_calls, 1);
    assert!((outcome.duration_secs - 1.5).abs() < 1e-9);

    let events = drain(&mut rx);
    assert!(events.iter().any(|e| matches!(
        e,
        RuntimeEvent::SessionBound { session_id, .. } if session_id == "sess-fake-1"
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        RuntimeEvent::ToolStarted { tool_name, station: StationKind::ToolGit, .. } if tool_name == "Bash"
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        RuntimeEvent::StatusChanged {
            status: AgentStatus::RunningTool {
                target_station: StationKind::ToolGit,
                ..
            },
            ..
        }
    )));
    assert!(events
        .iter()
        .any(|e| matches!(e, RuntimeEvent::ToolFinished { ok: true, .. })));

    let args = read_args(&bin.join("claude.args"));
    assert!(has_pair(&args, "--settings", CLAUDE_SANDBOX_SETTINGS));
    assert!(has_pair(&args, "--output-format", "stream-json"));
}

#[tokio::test]
async fn agy_turn_routes_file_tool_to_folder_station() {
    let bin = fake_bin_dir();
    let root = scratch_dir("agy-lab");
    let mut req = request(Provider::Agy, root.clone());
    req.agent.system_prompt = "Be terse.".into();

    let (tx, mut rx) = mpsc::unbounded_channel();
    let (_cancel_tx, cancel_rx) = oneshot::channel();
    let outcome = run_agy_turn(req, tx, cancel_rx).await.expect("turn ok");

    assert_eq!(outcome.final_text, "Read it.");
    assert_eq!(outcome.session_id.as_deref(), Some("conv-fake-9"));
    assert_eq!(outcome.usage.input_tokens, 120);

    let events = drain(&mut rx);
    assert!(events.iter().any(|e| matches!(
        e,
        RuntimeEvent::ToolStarted { station: StationKind::Folder(p), .. } if *p == root
    )));

    let args = read_args(&bin.join("agy.args"));
    assert!(args
        .last()
        .unwrap()
        .starts_with("[System Persona & Instructions]"));
    let orca_env = std::fs::read_to_string(bin.join("agy.orca_env")).unwrap();
    assert!(
        orca_env.is_empty(),
        "ORCA_AGENT_HOOK_ENDPOINT must be stripped from child agy process"
    );
}

#[tokio::test]
async fn failing_cli_reports_its_stderr() {
    fake_bin_dir();
    let mut req = request(Provider::Claude, scratch_dir("fail-lab"));
    req.prompt = "FAIL".into();
    let (tx, _rx) = mpsc::unbounded_channel();
    let (_cancel_tx, cancel_rx) = oneshot::channel();
    let err = run_claude_turn(req, tx, cancel_rx).await.unwrap_err();
    assert!(err.contains("simulated claude crash"), "got: {err}");
}

#[tokio::test]
async fn cancel_kills_a_running_turn() {
    fake_bin_dir();
    let mut req = request(Provider::Claude, scratch_dir("slow-lab"));
    req.prompt = "SLOW".into();
    let (tx, _rx) = mpsc::unbounded_channel();
    let (cancel_tx, cancel_rx) = oneshot::channel();

    let turn = tokio::spawn(run_claude_turn(req, tx, cancel_rx));
    tokio::time::sleep(Duration::from_millis(200)).await;
    cancel_tx.send(()).unwrap();

    let result = tokio::time::timeout(Duration::from_secs(5), turn)
        .await
        .expect("cancel must end the turn well before the fake CLI's 30s sleep")
        .unwrap();
    assert_eq!(result.unwrap_err(), "Turn cancelled by user");
}

// --- Process lifecycle and stream robustness ---

/// True when `pid` is gone or only a zombie awaiting reaping.
fn process_is_dead(pid: u32) -> bool {
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Err(_) => true,
        Ok(stat) => stat
            .rsplit_once(')')
            .map(|(_, rest)| rest.trim_start().starts_with('Z'))
            .unwrap_or(true),
    }
}

#[tokio::test]
async fn dropping_a_turn_future_kills_the_cli() {
    let bin = fake_bin_dir();
    let pid_file = bin.join("claude.pid");
    let _ = std::fs::remove_file(&pid_file);
    let mut req = request(Provider::Claude, scratch_dir("hang-lab"));
    req.prompt = "HANG".into();
    let (tx, _rx) = mpsc::unbounded_channel();
    let (_cancel_tx, cancel_rx) = oneshot::channel();

    // The manager's per-turn timeout drops the future like this.
    let turn = tokio::spawn(run_claude_turn(req, tx, cancel_rx));
    let mut pid = None;
    for _ in 0..100 {
        if let Some(p) = std::fs::read_to_string(&pid_file)
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok())
        {
            pid = Some(p);
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let pid = pid.expect("fake claude never reported its pid");
    assert!(
        !process_is_dead(pid),
        "CLI should be running before the drop"
    );
    turn.abort();
    let _ = turn.await;

    for _ in 0..100 {
        if process_is_dead(pid) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("claude process {pid} outlived its dropped turn");
}

#[tokio::test]
async fn non_utf8_output_does_not_abort_the_turn() {
    fake_bin_dir();
    let mut req = request(Provider::Claude, scratch_dir("badutf8-lab"));
    req.prompt = "BADUTF8".into();
    let (tx, _rx) = mpsc::unbounded_channel();
    let (_cancel_tx, cancel_rx) = oneshot::channel();
    let outcome = run_claude_turn(req, tx, cancel_rx).await.expect("turn ok");
    assert_eq!(outcome.final_text, "survived");
}

#[tokio::test]
async fn tool_call_reported_twice_is_counted_once_and_refined_in_place() {
    fake_bin_dir();
    let mut req = request(Provider::Claude, scratch_dir("dup-lab"));
    req.prompt = "DUPTOOL".into();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (_cancel_tx, cancel_rx) = oneshot::channel();
    let outcome = run_claude_turn(req, tx, cancel_rx).await.expect("turn ok");
    assert_eq!(outcome.usage.tool_calls, 1, "counted once per call id");

    let events = drain(&mut rx);
    // First report (empty input) and the richer second report (real command):
    // both announced under the same call id so the UI updates the record.
    let started: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            RuntimeEvent::ToolStarted {
                call_id,
                summary,
                station,
                ..
            } => Some((call_id.clone(), summary.clone(), station.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(started.len(), 2, "{started:?}");
    assert!(started.iter().all(|(id, _, _)| id == "t9"));
    assert_eq!(started[0].2, StationKind::ToolTerminal);
    assert_eq!(started[1].2, StationKind::ToolGit);
    assert!(started[1].1.contains("git status"), "{}", started[1].1);

    // An identical repeat adds no further announcement.
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (_cancel_tx, cancel_rx) = oneshot::channel();
    let mut req = request(Provider::Claude, scratch_dir("dup-lab-2"));
    req.prompt = "SAMETOOL".into();
    let outcome = run_claude_turn(req, tx, cancel_rx).await.expect("turn ok");
    assert_eq!(outcome.usage.tool_calls, 1);
    let started = drain(&mut rx)
        .iter()
        .filter(|e| matches!(e, RuntimeEvent::ToolStarted { .. }))
        .count();
    assert_eq!(started, 1, "identical repeat is not re-announced");
}

#[test]
fn replacing_a_running_turn_does_not_cancel_the_replacement() {
    use agent_lab::db::Store;
    use agent_lab::runtime::{spawn_runtime, RuntimeCommand};

    fake_bin_dir();
    let mut handle = spawn_runtime(Store::open_in_memory().unwrap(), false);
    let mut req = request(Provider::Claude, scratch_dir("replace-lab"));
    let agent_id = req.agent.id;

    // First turn hangs; the second one for the same agent cancels it.
    req.prompt = "SLOW".into();
    handle.send(RuntimeCommand::SendPrompt {
        req: Box::new(req.clone()),
    });
    std::thread::sleep(Duration::from_millis(500));
    req.prompt = "MID".into();
    handle.send(RuntimeCommand::SendPrompt { req: Box::new(req) });

    let (mut completed, mut failed) = (0, 0);
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while completed == 0 && std::time::Instant::now() < deadline {
        while let Some(ev) = handle.try_recv_event() {
            match ev {
                RuntimeEvent::TurnCompleted { agent_id: id, .. } if id == agent_id => {
                    completed += 1
                }
                RuntimeEvent::TurnFailed { agent_id: id, .. } if id == agent_id => failed += 1,
                _ => {}
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(completed, 1, "the replacement turn must finish");
    assert_eq!(failed, 1, "only the replaced turn is cancelled");
}

#[test]
fn overlapping_triggers_of_one_workflow_do_not_run_twice() {
    use agent_lab::db::Store;
    use agent_lab::model::{Workflow, WorkflowStep};
    use agent_lab::runtime::{spawn_runtime, RuntimeCommand};
    use std::collections::HashSet;

    fake_bin_dir();
    let store = Store::open_in_memory().unwrap();
    let req = request(Provider::Claude, scratch_dir("overlap-lab"));
    store.upsert_lab(&req.lab).unwrap();
    store.upsert_agent(&req.agent).unwrap();
    let mut wf = Workflow::new("Overlap");
    // "MID" makes the fake claude take about a second.
    wf.steps.push(WorkflowStep::new(0, req.agent.id, "MID"));
    store.upsert_workflow(&wf).unwrap();

    let mut handle = spawn_runtime(store, false);
    let trigger = |h: &agent_lab::runtime::RuntimeHandle| {
        h.send(RuntimeCommand::TriggerWorkflow {
            workflow_id: wf.id,
            initial_input: String::new(),
            trigger_source: "test".into(),
        })
    };
    // Waits for the next finished run and returns every run id seen so far.
    let mut seen: HashSet<uuid::Uuid> = HashSet::new();
    let wait_finished = |h: &mut agent_lab::runtime::RuntimeHandle,
                         seen: &mut HashSet<uuid::Uuid>| {
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        while std::time::Instant::now() < deadline {
            while let Some(ev) = h.try_recv_event() {
                if let RuntimeEvent::WorkflowRunUpdated(run) = ev {
                    seen.insert(run.id);
                    if run.status.is_terminal() {
                        return;
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("workflow run did not finish");
    };

    trigger(&handle);
    std::thread::sleep(Duration::from_millis(300));
    trigger(&handle); // while the first run is in flight: skipped
    wait_finished(&mut handle, &mut seen);
    std::thread::sleep(Duration::from_millis(1500));
    while let Some(ev) = handle.try_recv_event() {
        if let RuntimeEvent::WorkflowRunUpdated(run) = ev {
            seen.insert(run.id);
        }
    }
    assert_eq!(seen.len(), 1, "the overlapping trigger must be skipped");

    // Once the first run is over, the workflow can run again.
    trigger(&handle);
    wait_finished(&mut handle, &mut seen);
    assert_eq!(seen.len(), 2);
}

#[test]
fn role_and_personality_persist_across_resumed_agy_and_claude_turns() {
    use agent_lab::overseer::knowledge::{active_behavior_reminder, effective_system_prompt};

    // Resumed Claude turn keeps Role & Personality in --append-system-prompt.
    let mut claude = request(Provider::Claude, PathBuf::from("/tmp"));
    claude.agent.session_id = Some("sess-42".into());
    claude.agent.role_id = Some("role:reviewer".into());
    claude.agent.personality_id = Some("personality:strict".into());
    claude.agent.system_prompt = effective_system_prompt(&claude.agent, &[], None, &[]);
    claude.behavior_reminder = active_behavior_reminder(&claude.agent, &[]);
    let args = strings(&build_claude_args(&claude));
    assert!(has_pair(&args, "--resume", "sess-42"));
    let sys_idx = args
        .iter()
        .position(|a| a == "--append-system-prompt")
        .expect("claude must pass --append-system-prompt on resumed turns");
    assert!(args[sys_idx + 1].contains("## Role: Reviewer"));
    assert!(args[sys_idx + 1].contains("## Personality: Strict"));

    // Resumed agy turn injects [Active Role & Personality] reminder.
    let mut agy = request(Provider::Agy, PathBuf::from("/tmp"));
    agy.agent.session_id = Some("conv-99".into());
    agy.agent.role_id = Some("role:researcher".into());
    agy.agent.personality_id = Some("personality:creative".into());
    agy.agent.system_prompt = effective_system_prompt(&agy.agent, &[], None, &[]);
    agy.behavior_reminder = active_behavior_reminder(&agy.agent, &[]);
    let args = strings(&build_agy_args(&agy));
    assert!(has_pair(&args, "--conversation", "conv-99"));
    let prompt_arg = args.last().unwrap();
    assert!(prompt_arg.contains("[Active Role & Personality]"));
    assert!(prompt_arg.contains("## Role: Researcher"));
    assert!(prompt_arg.contains("## Personality: Creative"));
    assert!(prompt_arg.ends_with("do the thing"));
}

#[test]
fn agy_worker_gets_pack_on_first_turn_and_reminder_on_resumed_turns() {
    use agent_lab::overseer::knowledge::{
        active_behavior_reminder, effective_system_prompt, worker_reminder, WorkerContext,
    };

    let lab = Lab::new("Backend", PathBuf::from("/tmp"), [0.0, 0.0]);
    let lo = AgentConfig::new_lab_overseer(lab.id, Provider::Agy);
    let mut worker = AgentConfig::new(lab.id, "Nova", "Researcher", Provider::Agy);
    worker.role_id = Some("role:researcher".into());
    worker.personality_id = Some("personality:strict".into());
    let ctx = WorkerContext::for_agent(&worker, &[lab.clone()], &[worker.clone(), lo.clone()])
        .expect("worker context");

    let sys = effective_system_prompt(&worker, &[], Some(&ctx), &[]);
    let behavior = active_behavior_reminder(&worker, &[]);
    let reminder = Some(worker_reminder(&ctx));

    // 1. Fresh agy worker turn: full worker pack rides in [System Persona & Instructions].
    let mut first = request(Provider::Agy, PathBuf::from("/tmp"));
    first.agent = worker.clone();
    first.agent.system_prompt = sys.clone();
    first.behavior_reminder = behavior.clone();
    first.worker_reminder = reminder.clone();
    let args = strings(&build_agy_args(&first));
    assert!(!args.iter().any(|a| a == "--conversation"));
    let prompt = args.last().unwrap();
    assert!(prompt.starts_with("[System Persona & Instructions]\n"));
    assert!(prompt.contains("```agentlab-actions"));
    assert!(prompt.contains("ReportToOverseer"));
    assert!(prompt.contains(&format!("Your Lab Overseer is **{}**", lo.name)));
    assert!(!prompt.contains("[Agent Lab]\n"));
    assert!(prompt.ends_with("[User Request]\ndo the thing"));

    // 2. Empty session_id ("") behaves identically to None (no pack+reminder drop).
    let mut empty_sid = first.clone();
    empty_sid.agent.session_id = Some(String::new());
    let empty_args = strings(&build_agy_args(&empty_sid));
    assert!(!empty_args.iter().any(|a| a == "--conversation"));
    assert_eq!(empty_args.last(), args.last());

    // 3. Resumed agy worker turn with Role/Personality preset: both reminders are
    // sibling top-level sections before [User Request], not nested inside it.
    let mut resumed = first.clone();
    resumed.agent.session_id = Some("conv-worker-1".into());
    let r_args = strings(&build_agy_args(&resumed));
    assert!(has_pair(&r_args, "--conversation", "conv-worker-1"));
    let r_prompt = r_args.last().unwrap();
    let role_pos = r_prompt
        .find("[Active Role & Personality]")
        .expect("role reminder");
    let lab_pos = r_prompt.find("[Agent Lab]").expect("worker reminder");
    let req_pos = r_prompt.find("[User Request]").expect("user request");
    assert!(role_pos < lab_pos && lab_pos < req_pos, "{r_prompt}");
    assert!(r_prompt.contains(&lo.name));
    assert!(r_prompt.contains("ReportToOverseer"));
    assert!(r_prompt.contains("only channel"));
    assert!(r_prompt.contains("after your last tool call"));
    assert!(r_prompt.ends_with("[User Request]\ndo the thing"));

    // 4. Resumed agy worker without a Role/Personality preset still gets [Agent Lab].
    let mut plain_resumed = resumed;
    plain_resumed.behavior_reminder = None;
    let p_prompt = strings(&build_agy_args(&plain_resumed)).pop().unwrap();
    assert!(p_prompt.starts_with("[Agent Lab]\n"), "{p_prompt}");
    assert!(p_prompt.ends_with("[User Request]\ndo the thing"));
}

#[test]
fn agy_raw_prompt_skips_persona_and_reminder_headers() {
    // Fresh session: skips [System Persona & Instructions] so `/skill` stays first.
    let mut first = request(Provider::Agy, PathBuf::from("/tmp"));
    first.agent.system_prompt = "Be terse.".into();
    first.prompt = "/impeccable polish the header".into();
    first.raw_prompt = true;
    let args = strings(&build_agy_args(&first));
    assert_eq!(args.last().unwrap(), "/impeccable polish the header");

    // Resumed session: skips [Active Role & Personality] and [Agent Lab] reminders.
    let mut resumed = first;
    resumed.agent.session_id = Some("conv-42".into());
    resumed.behavior_reminder = Some("Stay sharp.".into());
    resumed.worker_reminder = Some("Report to LO.".into());
    let args = strings(&build_agy_args(&resumed));
    assert!(has_pair(&args, "--conversation", "conv-42"));
    assert_eq!(args.last().unwrap(), "/impeccable polish the header");

    // Next normal turn with force_system_prompt injects [System Persona & Instructions]
    // even though the conversation is now resumed.
    let mut next_normal = resumed;
    next_normal.prompt = "now review the changes".into();
    next_normal.raw_prompt = false;
    next_normal.force_system_prompt = true;
    let args = strings(&build_agy_args(&next_normal));
    let prompt = args.last().unwrap();
    assert!(prompt.starts_with("[System Persona & Instructions]\nBe terse."));
    assert!(prompt.ends_with("[User Request]\nnow review the changes"));
}
