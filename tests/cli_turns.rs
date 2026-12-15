//! CLI adapter tests: argument building for `claude` / `agy`, and full turns
//! driven against fake `claude` / `agy` scripts placed first on `PATH`.

use agent_lab::model::{
    AgentConfig, AgentStatus, EffortLevel, Lab, PermissionMode, Provider, StationKind,
};
use agent_lab::runtime::agy::{build_agy_args, run_agy_turn};
use agent_lab::runtime::claude::{build_claude_args, run_claude_turn, CLAUDE_SANDBOX_SETTINGS};
use agent_lab::runtime::protocol::{RuntimeEvent, TurnRequest};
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

// --- Full turns against fake CLIs ---

fn scratch_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("agent-lab-{tag}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

const FAKE_CLAUDE: &str = r#"#!/bin/sh
last=""; for a in "$@"; do last="$a"; done
case "$last" in
  FAIL) echo "simulated claude crash" >&2; exit 3 ;;
  SLOW) sleep 30; exit 0 ;;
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
printf '%s\0' "$@" > "$(dirname "$0")/agy.args"
printf '{"type":"tool_call","call_id":"c1","tool_name":"read_file","args":{"path":"%s/src/main.rs"}}\n' "$PWD"
cat <<'EOF'
{"type":"tool_result","call_id":"c1","output":"fn main() {}"}
{"type":"text_delta","delta":"Read it."}
{"conversation_id":"conv-fake-9","status":"SUCCESS","response":"Read it.","duration_seconds":2.0,"usage":{"input_tokens":120,"output_tokens":45,"total_tokens":165}}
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
