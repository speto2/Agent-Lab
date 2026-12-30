//! CLI adapter tests: argument building for `claude` / `agy`, and full turns
//! driven against fake `claude` / `agy` scripts placed first on `PATH`.

use agent_lab::model::{
    AgentConfig, AgentStatus, CapabilityLimits, EffortLevel, Lab, PermissionMode, Provider,
    StationKind,
};
use agent_lab::runtime::agy::{build_agy_args, build_agy_interactive_args, run_agy_turn};
use agent_lab::runtime::claude::{
    build_claude_args, build_claude_interactive_args, run_claude_turn, CLAUDE_SANDBOX_SETTINGS,
};
use agent_lab::runtime::protocol::{RuntimeEvent, TurnRequest};
use agent_lab::runtime::terminal::env_wrapped_command;
use agent_lab::runtime::TurnId;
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
        turn_id: TurnId::fresh(),
        agent,
        lab,
        linked_dirs: Vec::new(),
        prompt: "do the thing".to_string(),
        user_prompt: "do the thing".to_string(),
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
    assert_eq!(headless[headless.len() - 2], "--");
    let tail = &headless[headless.len() - 2 - args.len()..headless.len() - 2];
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

fn some_limits() -> CapabilityLimits {
    let set = |names: &[&str]| names.iter().map(|s| s.to_string()).collect();
    CapabilityLimits {
        skills: set(&["vue-review", "anthropic-skills:learn"]),
        plugins: set(&["kotlin-lsp@claude-plugins-official"]),
        subagents: set(&["vue-reviewer"]),
        mcp_servers: set(&["claude.ai Gmail", "github"]),
        all_claude_ai_connectors: false,
    }
}

fn only_settings(args: &[String]) -> serde_json::Value {
    let flags = args.iter().filter(|a| *a == "--settings").count();
    assert_eq!(flags, 1, "exactly one --settings flag: {args:?}");
    let at = args.iter().position(|a| a == "--settings").unwrap();
    serde_json::from_str(&args[at + 1]).unwrap()
}

#[test]
fn claude_arguments_without_limits_are_unchanged() {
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
                r#"{"sandbox":{"enabled":true}}"#,
                "--permission-mode",
                "auto",
            ],
        ),
        (PermissionMode::Bypass, &["--dangerously-skip-permissions"]),
    ];
    for (mode, mode_args) in cases {
        for limits in [None, Some(CapabilityLimits::default())] {
            let mut req = request(Provider::Claude, PathBuf::from("/tmp"));
            req.agent.permission_mode = *mode;
            req.agent.model = Some("opus".into());
            req.capability_limits = limits;

            let session = [&["--model", "opus"], *mode_args].concat();
            let headless = [
                &[
                    "-p",
                    "--output-format",
                    "stream-json",
                    "--verbose",
                    "--include-partial-messages",
                ],
                session.as_slice(),
                &["--", "do the thing"],
            ]
            .concat();
            assert_eq!(strings(&build_claude_args(&req)), headless);
            assert_eq!(strings(&build_claude_interactive_args(&req, None)), session);
        }
    }
}

#[test]
fn sandbox_and_limits_share_one_settings_flag() {
    let mut req = request(Provider::Claude, PathBuf::from("/tmp"));
    req.agent.permission_mode = PermissionMode::Sandbox;
    req.capability_limits = Some(some_limits());
    for args in [
        strings(&build_claude_args(&req)),
        strings(&build_claude_interactive_args(&req, None)),
    ] {
        let settings = only_settings(&args);
        assert_eq!(settings["sandbox"], serde_json::json!({"enabled": true}));
        assert_eq!(
            settings["skillOverrides"]["vue-review"],
            "user-invocable-only"
        );
        assert!(has_pair(&args, "--permission-mode", "auto"));
    }
}

#[test]
fn limits_become_the_matching_claude_settings() {
    for mode in [
        PermissionMode::Plan,
        PermissionMode::AcceptEdits,
        PermissionMode::Auto,
        PermissionMode::Bypass,
    ] {
        let mut req = request(Provider::Claude, PathBuf::from("/tmp"));
        req.agent.permission_mode = mode;
        req.capability_limits = Some(some_limits());
        assert_eq!(
            only_settings(&strings(&build_claude_args(&req))),
            serde_json::json!({
                "skillOverrides": {
                    "vue-review": "user-invocable-only",
                    "anthropic-skills:learn": "user-invocable-only"
                },
                "permissions": {"deny": ["Agent(vue-reviewer)"]},
                "enabledPlugins": {"kotlin-lsp@claude-plugins-official": false},
                "deniedMcpServers": [
                    {"serverName": "claude.ai Gmail"},
                    {"serverName": "github"}
                ]
            }),
            "{mode:?}"
        );
    }
}

#[test]
fn a_kind_without_limits_adds_no_settings_key() {
    let mut req = request(Provider::Claude, PathBuf::from("/tmp"));
    req.capability_limits = Some(CapabilityLimits {
        subagents: some_limits().subagents,
        ..CapabilityLimits::default()
    });
    assert_eq!(
        only_settings(&strings(&build_claude_args(&req))),
        serde_json::json!({"permissions": {"deny": ["Agent(vue-reviewer)"]}})
    );
}

#[test]
fn denying_every_connector_uses_the_connector_switch() {
    let mut req = request(Provider::Claude, PathBuf::from("/tmp"));
    req.capability_limits = Some(CapabilityLimits {
        mcp_servers: some_limits().mcp_servers,
        all_claude_ai_connectors: true,
        ..CapabilityLimits::default()
    });
    assert_eq!(
        only_settings(&strings(&build_claude_args(&req))),
        serde_json::json!({
            "deniedMcpServers": [{"serverName": "github"}],
            "disableClaudeAiConnectors": true
        })
    );
}

#[test]
fn limits_keep_the_browser_config_and_prompt_order() {
    use agent_lab::model::BrowserAccess;
    use agent_lab::runtime::browser::BrowserMcp;

    let mut req = request(Provider::Claude, PathBuf::from("/tmp"));
    req.agent.browser_access = BrowserAccess::Attach;
    req.browser_mcp = Some(BrowserMcp::try_new("127.0.0.1", 4444, None).unwrap());
    let plain = strings(&build_claude_args(&req));
    req.capability_limits = Some(some_limits());
    let limited = strings(&build_claude_args(&req));

    only_settings(&limited);
    let at = limited.iter().position(|a| a == "--settings").unwrap();
    let mut without_settings = limited.clone();
    without_settings.drain(at..at + 2);
    assert_eq!(without_settings, plain);
    let position = |flag: &str| limited.iter().position(|a| a == flag).unwrap();
    assert!(position("--settings") < position("--mcp-config"));
    assert!(position("--mcp-config") < position("--"));
}

#[test]
fn agy_arguments_apply_mcp_limits_and_ignore_claude_only_fields() {
    let mut req = request(Provider::Agy, PathBuf::from("/tmp"));
    let mut claude_only = CapabilityLimits::default();
    claude_only.subagents.insert("vue-reviewer".to_string());
    claude_only.all_claude_ai_connectors = true;
    let headless = build_agy_args(&req);
    let interactive = build_agy_interactive_args(&req);
    req.capability_limits = Some(claude_only);
    assert_eq!(build_agy_args(&req), headless);
    assert_eq!(build_agy_interactive_args(&req), interactive);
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
  HOLDOUT:*)
    echo '{"type":"system","subtype":"init","session_id":"s-holdout"}'
    echo $$ > "$(dirname "$0")/claude.${last#*:}.pid"; exec sleep 30 >/dev/null 2>&1 ;;
  OVERLAP:*)
    alive=no; kill -0 "$(cat "$(dirname "$0")/claude.${last#*:}.pid")" 2>/dev/null && alive=yes
    echo '{"type":"result","subtype":"success","is_error":false,"result":"other CLI alive: '$alive'","session_id":"s-overlap"}'
    exit 0 ;;
  HANG) echo $$ > "$(dirname "$0")/claude.pid"; exec sleep 30 ;;
  CAPABILITIES)
    echo '{"type":"system","subtype":"init","session_id":"s-caps","skills":["caveman"],"agents":["Explore"]}'
    echo '{"type":"result","subtype":"success","is_error":false,"result":"ok","session_id":"s-caps"}'
    exit 0 ;;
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
  BLOCKED)
    cat <<'EOF6'
{"type":"assistant","message":{"content":[{"type":"tool_use","id":"tb1","name":"Bash","input":{"command":"make"}}]}}
{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"tb1","is_error":true,"content":"Permission denied: Bash requires approval"}]}}
{"type":"result","subtype":"success","is_error":false,"result":"I could not run it."}
EOF6
    exit 0 ;;
  SUBAGENT_DUP)
    cat <<'EOF4'
{"type":"stream_event","event":{"type":"content_block_start","content_block":{"type":"tool_use","id":"toolu_sub_1","name":"Agent","input":{}}}}
{"type":"assistant","message":{"content":[{"type":"tool_use","id":"toolu_sub_1","name":"Agent","input":{"description":"List Cargo.toml","subagent_type":"Explore","run_in_background":false}}]}}
{"type":"assistant","message":{"content":[{"type":"tool_use","id":"toolu_sub_1","name":"Agent","input":{"description":"List Cargo.toml","subagent_type":"Explore","run_in_background":false}}]}}
{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"toolu_sub_1","is_error":false,"content":"ok"}]}}
{"type":"result","subtype":"success","is_error":false,"result":"done"}
EOF4
    exit 0 ;;
  SUBAGENT_AUTOBG)
    cat <<'EOF5'
{"type":"assistant","message":{"content":[{"type":"tool_use","id":"toolu_sub_bg","name":"Agent","input":{"description":"Auto bg task","subagent_type":"Explore"}}]}}
{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"toolu_sub_bg","is_error":false,"content":"Async launched"}]},"tool_use_result":{"isAsync":true,"status":"async_launched","agentId":"a1"}}
{"type":"result","subtype":"success","is_error":false,"result":"done"}
EOF5
    exit 0 ;;
  ENVCHECK:*)
    tag="${last#ENVCHECK:}"
    printf '%s' "${CLAUDE_CODE_AUTO_COMPACT_WINDOW:-UNSET}" > "$(dirname "$0")/claude.${tag}.env"
    printf '%s\0' "$@" > "$(dirname "$0")/claude.${tag}.args"
    echo '{"type":"system","subtype":"init","session_id":"sess-env"}'
    echo '{"type":"assistant","message":{"usage":{"input_tokens":1000,"cache_read_input_tokens":40000,"cache_creation_input_tokens":2000},"content":[{"type":"text","text":"env ok"}]}}'
    echo '{"type":"result","subtype":"success","is_error":false,"result":"env ok","session_id":"sess-env","usage":{"input_tokens":1000,"output_tokens":10}}'
    exit 0 ;;
esac
case "$last" in
  *STREAM_SANDBOX*) printf '%s\0' "$@" > "$(dirname "$0")/claude.stream_sandbox.args" ;;
  *CLAUDE_GIT_LOCKS*) printf '%s' "${GIT_OPTIONAL_LOCKS:-UNSET}" > "$(dirname "$0")/claude.test_git_locks" ;;
esac
printf '%s\0' "$@" > "$(dirname "$0")/claude.args"
printf '%s' "${GIT_OPTIONAL_LOCKS:-UNSET}" > "$(dirname "$0")/claude.git_locks"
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
last=""; for a in "$@"; do last="$a"; done
if [ "$last" = "/compact" ]; then
  case " $* " in
    *" conv-fail-1 "*)
      echo x >> "$(dirname "$0")/agy.compact_fail.count"
      echo "simulated compact failure" >&2
      exit 1 ;;
  esac
  for arg in "$@"; do
    case "$arg" in conv-slow-*) echo x > "$(dirname "$0")/agy.$arg.started"; exec sleep 30 ;; esac
  done
  case " $* " in
    *" conv-locks-1 "*)
      printf '%s' "${GIT_OPTIONAL_LOCKS:-UNSET}" > "$(dirname "$0")/agy.compact_locks.git_locks" ;;
  esac
  printf '%s\0' "$@" > "$(dirname "$0")/agy.compact.args"
  printf '%s' "${GIT_OPTIONAL_LOCKS:-UNSET}" > "$(dirname "$0")/agy.compact.git_locks"
  echo '{"event":"init","conversation_id":"conv-big-1","init":{"cwd":".","tools":[],"expanded_commands":[{"name":"compact","type":"system"}]}}'
  echo '{"event":"step_update","step_update":{"conversation_id":"conv-big-1","step_index":10,"state":"DONE","step_type":"agent_response","text_delta":"COMPACT_LEAK","usage":{"input_tokens":5000,"cache_read_tokens":200000}}}'
  echo '{"event":"result","result":{"conversation_id":"conv-big-1","status":"SUCCESS","response":"COMPACT_LEAK","duration_seconds":0.2,"usage":{"input_tokens":5000,"output_tokens":50,"total_tokens":5050}}}'
  exit 0
fi
case "$last" in
  *BIGFAIL*)
    echo '{"event":"init","conversation_id":"conv-fail-1","init":{"cwd":".","tools":[]}}'
    echo '{"event":"step_update","step_update":{"conversation_id":"conv-fail-1","step_index":2,"state":"DONE","step_type":"agent_response","text_delta":"Big reply.","usage":{"input_tokens":20000,"cache_read_tokens":400000,"total_tokens":20000}}}'
    echo '{"event":"result","result":{"conversation_id":"conv-fail-1","status":"SUCCESS","response":"Big reply.","duration_seconds":0.1,"usage":{"input_tokens":20000,"output_tokens":10,"total_tokens":20010}}}'
    exit 0 ;;
  *AGYMID*)
    sleep 1
    echo '{"event":"result","result":{"conversation_id":"conv-mid-1","status":"SUCCESS","response":"Mid reply.","duration_seconds":1.0,"usage":{"input_tokens":10,"output_tokens":10,"total_tokens":20}}}'
    exit 0 ;;
  *BIGSLOW:*)
    slow="${last#*BIGSLOW:}"; slow="${slow%%:*}"
    echo '{"event":"init","conversation_id":"'"$slow"'","init":{"cwd":".","tools":[]}}'
    echo '{"event":"step_update","step_update":{"conversation_id":"'"$slow"'","step_index":2,"state":"DONE","step_type":"agent_response","text_delta":"Big reply.","usage":{"input_tokens":20000,"cache_read_tokens":400000,"total_tokens":20000}}}'
    echo '{"event":"result","result":{"conversation_id":"'"$slow"'","status":"SUCCESS","response":"Big reply.","duration_seconds":0.1,"usage":{"input_tokens":20000,"output_tokens":10,"total_tokens":20010}}}'
    exit 0 ;;
  *BIGTURN_LOCKS*)
    echo '{"event":"init","conversation_id":"conv-locks-1","init":{"cwd":".","tools":[]}}'
    echo '{"event":"step_update","step_update":{"conversation_id":"conv-locks-1","step_index":2,"state":"ACTIVE","step_type":"agent_response","text_delta":"Big reply."}}'
    echo '{"event":"step_update","step_update":{"conversation_id":"conv-locks-1","step_index":2,"state":"DONE","step_type":"agent_response","usage":{"input_tokens":20000,"cache_read_tokens":400000,"total_tokens":20000}}}'
    echo '{"event":"result","result":{"conversation_id":"conv-locks-1","status":"SUCCESS","response":"Big reply.","duration_seconds":0.2,"usage":{"input_tokens":20000,"output_tokens":10,"total_tokens":20010}}}'
    exit 0 ;;
  *BIGTURN*)
    echo '{"event":"init","conversation_id":"conv-big-1","init":{"cwd":".","tools":[]}}'
    echo '{"event":"step_update","step_update":{"conversation_id":"conv-big-1","step_index":2,"state":"ACTIVE","step_type":"agent_response","text_delta":"Big reply."}}'
    echo '{"event":"step_update","step_update":{"conversation_id":"conv-big-1","step_index":2,"state":"DONE","step_type":"agent_response","usage":{"input_tokens":20000,"cache_read_tokens":400000,"total_tokens":20000}}}'
    echo '{"event":"result","result":{"conversation_id":"conv-big-1","status":"SUCCESS","response":"Big reply.","duration_seconds":0.2,"usage":{"input_tokens":20000,"output_tokens":10,"total_tokens":20010}}}'
    exit 0 ;;
  *SUBAGENT_AGY*)
    echo '{"event":"init","conversation_id":"conv-sub-1","init":{"cwd":".","tools":[]}}'
    echo '{"event":"step_update","step_update":{"conversation_id":"conv-sub-1","step_index":3,"state":"ACTIVE","step_type":"subagent","tool_name":"invoke_subagent","subagent_info":{"subagents":[{"type_name":"research","role":"Workspace Researcher"}]}}}'
    echo '{"event":"step_update","step_update":{"conversation_id":"conv-sub-1","step_index":3,"state":"DONE","step_type":"subagent","tool_name":"invoke_subagent","subagent_info":{"subagents":[{"type_name":"research","role":"Workspace Researcher","conversation_id":"conv-child-1"}]}}}'
    echo '{"event":"result","result":{"conversation_id":"conv-sub-1","status":"SUCCESS","response":"done","duration_seconds":0.2}}'
    exit 0 ;;
  *ENVCHECK:*)
    tag="${last##*ENVCHECK:}"
    tag="${tag%% *}"
    printf '%s\0' "$@" > "$(dirname "$0")/agy.${tag}.args"
    echo '{"event":"init","conversation_id":"conv-env","init":{"cwd":".","tools":[]}}'
    echo '{"event":"result","result":{"conversation_id":"conv-env","status":"SUCCESS","response":"env ok","duration_seconds":0.2,"usage":{"input_tokens":100,"output_tokens":10,"total_tokens":110}}}'
    exit 0 ;;
esac
case "$last" in
  *AGY_FOLDER_TEST*)
    printf '%s\0' "$@" > "$(dirname "$0")/agy.folder_test.args"
    printf '%s' "${ORCA_AGENT_HOOK_ENDPOINT:-}" > "$(dirname "$0")/agy.folder_test.orca_env"
    ;;
  *AGY_GIT_LOCKS*)
    printf '%s' "${GIT_OPTIONAL_LOCKS:-UNSET}" > "$(dirname "$0")/agy.test_git_locks"
    ;;
esac
printf '%s\0' "$@" > "$(dirname "$0")/agy.args"
printf '%s' "${ORCA_AGENT_HOOK_ENDPOINT:-}" > "$(dirname "$0")/agy.orca_env"
printf '%s' "${GIT_OPTIONAL_LOCKS:-UNSET}" > "$(dirname "$0")/agy.git_locks"
printf '{"event":"init","conversation_id":"conv-fake-9","init":{"cwd":"%s","tools":[]}}\n' "$PWD"
printf '{"event":"step_update","step_update":{"conversation_id":"conv-fake-9","step_index":2,"state":"ACTIVE","step_type":"tool","tool_name":"read_file","tool_info":{"name":"read_file","parameters":{"Path":"%s/src/main.rs"}}}}\n' "$PWD"
cat <<'EOF'
{"event":"step_update","step_update":{"conversation_id":"conv-fake-9","step_index":2,"state":"DONE","step_type":"tool","tool_name":"read_file","tool_info":{"name":"read_file","output":"fn main() {}"}}}
{"event":"step_update","step_update":{"conversation_id":"conv-fake-9","step_index":3,"state":"ACTIVE","step_type":"agent_response","text_delta":"Read "}}
{"event":"step_update","step_update":{"conversation_id":"conv-fake-9","step_index":3,"state":"DONE","step_type":"agent_response","text_delta":"it."}}
{"event":"result","result":{"conversation_id":"conv-fake-9","status":"SUCCESS","response":"Read it.","duration_seconds":2.0,"usage":{"input_tokens":120,"output_tokens":45,"total_tokens":165}}}
EOF
"#;

const FAKE_GIT: &str = r#"#!/bin/sh
if [ "$1" = "-C" ] && [ -d "$2" ]; then
  printf '%s' "${GIT_OPTIONAL_LOCKS:-UNSET}" > "$2/.fake_git_locks"
fi
echo '## main'
"#;

/// Writes the fake CLIs once and puts their folder first on `PATH` for this
/// test binary. Returns that folder.
fn fake_bin_dir() -> &'static Path {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = scratch_dir("fake-bin");
        for (name, body) in [
            ("claude", FAKE_CLAUDE),
            ("agy", FAKE_AGY),
            ("git", FAKE_GIT),
        ] {
            let path = dir.join(name);
            std::fs::write(&path, body).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let old = std::env::var_os("PATH").unwrap_or_default();
        let mut paths = vec![dir.clone()];
        paths.extend(std::env::split_paths(&old));
        std::env::set_var("PATH", std::env::join_paths(paths).unwrap());
        std::env::remove_var("CLAUDE_CODE_AUTO_COMPACT_WINDOW");
        std::env::remove_var("GIT_OPTIONAL_LOCKS");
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
    req.prompt = "STREAM_SANDBOX".into();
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

    let args = read_args(&bin.join("claude.stream_sandbox.args"));
    assert!(has_pair(&args, "--settings", CLAUDE_SANDBOX_SETTINGS));
    assert!(has_pair(&args, "--output-format", "stream-json"));
}

#[tokio::test]
async fn a_claude_turn_reports_the_capabilities_of_its_init_line() {
    fake_bin_dir();
    let mut req = request(Provider::Claude, scratch_dir("caps-lab"));
    req.prompt = "CAPABILITIES".into();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (_cancel_tx, cancel_rx) = oneshot::channel();
    run_claude_turn(req, tx, cancel_rx).await.expect("turn ok");
    assert!(drain(&mut rx).iter().any(|e| matches!(
        e,
        RuntimeEvent::CapabilitiesDiscovered {
            found,
            rule_mentions: None,
            ..
        }
            if found.skills.contains("caveman") && found.subagents.contains("Explore")
    )));
}

#[tokio::test]
async fn agy_turn_routes_file_tool_to_folder_station() {
    let bin = fake_bin_dir();
    let root = scratch_dir("agy-lab");
    let mut req = request(Provider::Agy, root.clone());
    req.prompt = "AGY_FOLDER_TEST".into();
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

    let args = read_args(&bin.join("agy.folder_test.args"));
    assert!(args
        .last()
        .unwrap()
        .starts_with("[System Persona & Instructions]"));
    let orca_env = std::fs::read_to_string(bin.join("agy.folder_test.orca_env")).unwrap();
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

fn prompts_offered_after_a_block(user_prompt: &str) -> Vec<String> {
    use agent_lab::db::Store;
    use agent_lab::model::AgentStatus;
    use agent_lab::runtime::{spawn_runtime, RuntimeCommand};

    fake_bin_dir();
    let mut handle = spawn_runtime(Store::open_in_memory().unwrap(), false);
    let mut req = request(Provider::Claude, scratch_dir("blocked-lab"));
    req.prompt = "BLOCKED".into();
    req.user_prompt = user_prompt.into();
    handle.send(RuntimeCommand::SendPrompt { req: Box::new(req) });

    let mut offered = Vec::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        while let Some(ev) = handle.try_recv_event() {
            match ev {
                RuntimeEvent::PermissionBlocked { pending_prompt, .. } => {
                    offered.push(pending_prompt)
                }
                RuntimeEvent::StatusChanged {
                    status: AgentStatus::NeedsApproval { pending_prompt, .. },
                    ..
                } => {
                    offered.push(pending_prompt);
                    return offered;
                }
                _ => {}
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("the blocked turn never asked for approval: {offered:?}");
}

#[test]
fn blocked_turn_keeps_the_typed_prompt_for_approve_once() {
    assert_eq!(
        prompts_offered_after_a_block("please build it"),
        ["please build it", "please build it"]
    );
}

#[test]
fn blocked_workflow_step_offers_no_prompt_to_resend() {
    assert_eq!(prompts_offered_after_a_block(""), ["", ""]);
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
    req.turn_id = TurnId::fresh();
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
            origin_depth: 0,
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

#[test]
fn session_is_stale_table() {
    use agent_lab::runtime::{session_is_stale, SessionPolicy};
    use chrono::{Duration as ChronoDuration, Utc};

    let now = Utc::now();
    let policy = SessionPolicy {
        idle_reset_secs: 300,
        min_context_tokens: 30_000,
        auto_compact_tokens: 400_000,
    };

    // Exactly at threshold with sufficient context -> stale.
    assert!(session_is_stale(
        Some(now - ChronoDuration::seconds(300)),
        now,
        policy,
        30_000
    ));
    // 1s below threshold -> fresh.
    assert!(!session_is_stale(
        Some(now - ChronoDuration::seconds(299)),
        now,
        policy,
        50_000
    ));
    // Below min-context guard -> fresh.
    assert!(!session_is_stale(
        Some(now - ChronoDuration::seconds(3600)),
        now,
        policy,
        29_999
    ));
    // Disabled (0) -> fresh.
    let disabled = SessionPolicy {
        idle_reset_secs: 0,
        ..policy
    };
    assert!(!session_is_stale(
        Some(now - ChronoDuration::seconds(3600)),
        now,
        disabled,
        100_000
    ));
    // Missing last_active -> fresh.
    assert!(!session_is_stale(None, now, policy, 100_000));
}

#[tokio::test]
async fn claude_turn_passes_auto_compact_window_env_when_valid() {
    let bin = fake_bin_dir();

    // Valid window (>= 100_000) is passed as env var and context_tokens captured.
    let mut req = request(Provider::Claude, scratch_dir("env-set"));
    req.prompt = "ENVCHECK:set".into();
    req.auto_compact_window = Some(400_000);
    let (tx, _rx) = mpsc::unbounded_channel();
    let (_cancel_tx, cancel_rx) = oneshot::channel();
    let outcome = run_claude_turn(req, tx, cancel_rx).await.expect("turn ok");
    assert_eq!(outcome.usage.context_tokens, 43_000);
    assert_eq!(
        std::fs::read_to_string(bin.join("claude.set.env")).unwrap(),
        "400000"
    );

    // Window below 100_000 is omitted.
    let mut req = request(Provider::Claude, scratch_dir("env-low"));
    req.prompt = "ENVCHECK:low".into();
    req.auto_compact_window = Some(50_000);
    let (tx, _rx) = mpsc::unbounded_channel();
    let (_cancel_tx, cancel_rx) = oneshot::channel();
    run_claude_turn(req, tx, cancel_rx).await.expect("turn ok");
    assert_eq!(
        std::fs::read_to_string(bin.join("claude.low.env")).unwrap(),
        "UNSET"
    );
}

#[test]
fn runtime_resets_stale_session_skips_raw_prompt_and_resets_workflows() {
    use agent_lab::db::Store;
    use agent_lab::model::{AgentUsageStats, Workflow, WorkflowStep};
    use agent_lab::runtime::{spawn_runtime, RuntimeCommand, SessionPolicy};
    use chrono::{Duration as ChronoDuration, Utc};

    let bin = fake_bin_dir();
    let store = Store::open_in_memory().unwrap();
    let mut req = request(Provider::Claude, scratch_dir("stale-rt"));
    req.agent.session_id = Some("old-sess".into());
    store.upsert_lab(&req.lab).unwrap();
    store.upsert_agent(&req.agent).unwrap();

    let mut stats = AgentUsageStats::empty(req.agent.id);
    stats.last_active = Some(Utc::now() - ChronoDuration::seconds(600));
    stats.last_context_tokens = 50_000;
    store.upsert_usage_stats(&stats).unwrap();

    let mut handle = spawn_runtime(store.clone(), false);
    handle.send(RuntimeCommand::SetSessionPolicy(SessionPolicy {
        idle_reset_secs: 300,
        min_context_tokens: 30_000,
        auto_compact_tokens: 0,
    }));

    // 1. raw_prompt must NOT reset the stale session.
    let mut raw_req = req.clone();
    raw_req.prompt = "ENVCHECK:raw".into();
    raw_req.raw_prompt = true;
    handle.send(RuntimeCommand::SendPrompt {
        req: Box::new(raw_req),
    });
    let mut saw_reset = false;
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        if let Some(ev) = handle.try_recv_event() {
            if matches!(ev, RuntimeEvent::SessionReset { agent_id, .. } if agent_id == req.agent.id)
            {
                saw_reset = true;
            }
            if matches!(ev, RuntimeEvent::StatusChanged { agent_id, status: AgentStatus::Idle, .. } if agent_id == req.agent.id)
            {
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!saw_reset, "raw_prompt must not auto-reset");
    let raw_args = read_args(&bin.join("claude.raw.args"));
    assert!(has_pair(&raw_args, "--resume", "old-sess"));

    // 2. Restore stale timestamp and trigger a normal turn -> must reset (no --resume).
    stats.last_active = Some(Utc::now() - ChronoDuration::seconds(600));
    stats.last_context_tokens = 50_000;
    store.upsert_usage_stats(&stats).unwrap();
    let mut stale_req = req.clone();
    stale_req.turn_id = TurnId::fresh();
    stale_req.prompt = "ENVCHECK:stale".into();
    handle.send(RuntimeCommand::SendPrompt {
        req: Box::new(stale_req),
    });
    let mut saw_reset = false;
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        if let Some(ev) = handle.try_recv_event() {
            if matches!(ev, RuntimeEvent::SessionReset { agent_id, .. } if agent_id == req.agent.id)
            {
                saw_reset = true;
            }
            if matches!(ev, RuntimeEvent::StatusChanged { agent_id, status: AgentStatus::Idle, .. } if agent_id == req.agent.id)
            {
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(saw_reset, "stale normal turn must emit SessionReset");
    let stale_args = read_args(&bin.join("claude.stale.args"));
    assert!(
        !stale_args.iter().any(|a| a == "--resume"),
        "stale turn must not pass --resume: {stale_args:?}"
    );

    // 3. Workflow turn on a stale agent must also reset.
    let mut wf_agent = request(Provider::Claude, scratch_dir("stale-wf"));
    wf_agent.agent.session_id = Some("old-wf-sess".into());
    store.upsert_lab(&wf_agent.lab).unwrap();
    store.upsert_agent(&wf_agent.agent).unwrap();
    let mut wf_stats = AgentUsageStats::empty(wf_agent.agent.id);
    wf_stats.last_active = Some(Utc::now() - ChronoDuration::seconds(600));
    wf_stats.last_context_tokens = 50_000;
    store.upsert_usage_stats(&wf_stats).unwrap();
    let mut wf = Workflow::new("StaleWF");
    wf.steps
        .push(WorkflowStep::new(0, wf_agent.agent.id, "ENVCHECK:wf"));
    store.upsert_workflow(&wf).unwrap();
    handle.send(RuntimeCommand::TriggerWorkflow {
        workflow_id: wf.id,
        initial_input: String::new(),
        trigger_source: "test".into(),
        origin_depth: 0,
    });
    let mut saw_wf_reset = false;
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        if let Some(ev) = handle.try_recv_event() {
            if matches!(ev, RuntimeEvent::SessionReset { agent_id, .. } if agent_id == wf_agent.agent.id)
            {
                saw_wf_reset = true;
            }
            if matches!(ev, RuntimeEvent::WorkflowRunUpdated(run) if run.workflow_id == wf.id && run.status.is_terminal())
            {
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(saw_wf_reset, "stale workflow turn must emit SessionReset");
    let wf_args = read_args(&bin.join("claude.wf.args"));
    assert!(
        !wf_args.iter().any(|a| a == "--resume"),
        "stale workflow turn must not pass --resume: {wf_args:?}"
    );
}

#[test]
fn fresh_task_session_drops_claude_resume() {
    use agent_lab::db::Store;
    use agent_lab::model::TaskSession;
    use agent_lab::runtime::{spawn_runtime, RuntimeCommand, SessionResetReason};

    let bin = fake_bin_dir();
    let store = Store::open_in_memory().unwrap();
    let mut req = request(Provider::Claude, scratch_dir("fresh-claude"));
    req.agent.session_id = Some("old-claude-sess".into());
    req.prompt = "ENVCHECK:freshclaude".into();
    req.task_session = Some(TaskSession::Fresh);
    store.upsert_lab(&req.lab).unwrap();
    store.upsert_agent(&req.agent).unwrap();

    let mut handle = spawn_runtime(store.clone(), false);
    handle.send(RuntimeCommand::SendPrompt {
        req: Box::new(req.clone()),
    });
    let mut reset_reason = None;
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        if let Some(ev) = handle.try_recv_event() {
            if let RuntimeEvent::SessionReset {
                agent_id, reason, ..
            } = ev
            {
                if agent_id == req.agent.id {
                    reset_reason = Some(reason);
                }
            }
            if matches!(ev, RuntimeEvent::StatusChanged { agent_id, status: AgentStatus::Idle, .. } if agent_id == req.agent.id)
            {
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(reset_reason, Some(SessionResetReason::NewTask));
    let args = read_args(&bin.join("claude.freshclaude.args"));
    assert!(
        !args.iter().any(|a| a == "--resume"),
        "fresh claude task must not pass --resume: {args:?}"
    );
    let stored = store
        .load_all_agents()
        .unwrap()
        .into_iter()
        .find(|a| a.id == req.agent.id)
        .unwrap();
    assert_eq!(stored.session_id.as_deref(), Some("sess-env"));
}

#[test]
fn fresh_task_session_drops_agy_conversation_and_keeps_persona() {
    use agent_lab::db::Store;
    use agent_lab::model::TaskSession;
    use agent_lab::runtime::{spawn_runtime, RuntimeCommand, SessionResetReason};

    let bin = fake_bin_dir();
    let store = Store::open_in_memory().unwrap();
    let mut req = request(Provider::Agy, scratch_dir("fresh-agy"));
    req.agent.session_id = Some("old-agy-sess".into());
    req.agent.system_prompt = "You are a focused worker.".into();
    req.prompt = "ENVCHECK:freshagy".into();
    req.task_session = Some(TaskSession::Fresh);
    store.upsert_lab(&req.lab).unwrap();
    store.upsert_agent(&req.agent).unwrap();

    let mut handle = spawn_runtime(store.clone(), false);
    handle.send(RuntimeCommand::SendPrompt {
        req: Box::new(req.clone()),
    });
    let mut reset_reason = None;
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        if let Some(ev) = handle.try_recv_event() {
            if let RuntimeEvent::SessionReset {
                agent_id, reason, ..
            } = ev
            {
                if agent_id == req.agent.id {
                    reset_reason = Some(reason);
                }
            }
            if matches!(ev, RuntimeEvent::StatusChanged { agent_id, status: AgentStatus::Idle, .. } if agent_id == req.agent.id)
            {
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(reset_reason, Some(SessionResetReason::NewTask));
    let args = read_args(&bin.join("agy.freshagy.args"));
    assert!(
        !args.iter().any(|a| a == "--conversation"),
        "fresh agy task must not pass --conversation: {args:?}"
    );
    let prompt_arg = args
        .windows(2)
        .find(|w| w[0] == "-p")
        .map(|w| w[1].as_str())
        .unwrap_or("");
    assert!(
        prompt_arg.contains("[System Persona & Instructions]"),
        "fresh agy task must include persona header: {prompt_arg}"
    );
    let stored = store
        .load_all_agents()
        .unwrap()
        .into_iter()
        .find(|a| a.id == req.agent.id)
        .unwrap();
    assert_eq!(stored.session_id.as_deref(), Some("conv-env"));
}

#[test]
fn browser_preflight_failure_does_not_touch_last_active() {
    use agent_lab::db::Store;
    use agent_lab::model::{AgentUsageStats, BrowserAccess};
    use agent_lab::runtime::browser::BrowserMcp;
    use agent_lab::runtime::{spawn_runtime, RuntimeCommand};
    use chrono::{Duration as ChronoDuration, Utc};

    let _bin = fake_bin_dir();
    let store = Store::open_in_memory().unwrap();
    let mut req = request(Provider::Claude, scratch_dir("preflight-no-touch"));
    req.agent.browser_access = BrowserAccess::Attach;
    req.browser_mcp = Some(BrowserMcp {
        host: "127.0.0.1".into(),
        port: 1,
        profile_dir: PathBuf::from("/tmp"),
    });
    store.upsert_lab(&req.lab).unwrap();
    store.upsert_agent(&req.agent).unwrap();

    let old_time = Utc::now() - ChronoDuration::seconds(600);
    let mut stats = AgentUsageStats::empty(req.agent.id);
    stats.total_turns = 1;
    stats.last_context_tokens = 50_000;
    stats.last_active = Some(old_time);
    store.upsert_usage_stats(&stats).unwrap();

    let mut handle = spawn_runtime(store.clone(), false);
    handle.send(RuntimeCommand::SendPrompt {
        req: Box::new(req.clone()),
    });

    let mut failed_cli_started = None;
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        if let Some(RuntimeEvent::TurnFailed {
            agent_id,
            cli_started,
            ..
        }) = handle.try_recv_event()
        {
            if agent_id == req.agent.id {
                failed_cli_started = Some(cli_started);
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(failed_cli_started, Some(false));

    let after = store
        .load_all_usage_stats()
        .unwrap()
        .into_iter()
        .find(|s| s.agent_id == req.agent.id)
        .unwrap();
    assert_eq!(after.last_active, Some(old_time));
}

#[test]
fn real_runner_tracks_cli_started_on_crash_timeout_and_spawn_failure() {
    use agent_lab::db::Store;
    use agent_lab::model::AgentUsageStats;
    use agent_lab::runtime::{spawn_runtime, RuntimeCommand};
    use chrono::{Duration as ChronoDuration, Utc};

    let _bin = fake_bin_dir();
    let store = Store::open_in_memory().unwrap();
    let base_req = request(Provider::Claude, scratch_dir("cli-started-real"));
    store.upsert_lab(&base_req.lab).unwrap();
    store.upsert_agent(&base_req.agent).unwrap();
    let mut handle = spawn_runtime(store.clone(), false);

    let run_and_wait_failed = |handle: &mut agent_lab::runtime::RuntimeHandle, req: TurnRequest| {
        let agent_id = req.agent.id;
        handle.send(RuntimeCommand::SendPrompt { req: Box::new(req) });
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while std::time::Instant::now() < deadline {
            if let Some(RuntimeEvent::TurnFailed {
                agent_id: id,
                cli_started,
                ..
            }) = handle.try_recv_event()
            {
                if id == agent_id {
                    return cli_started;
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("timed out waiting for TurnFailed");
    };

    let seed_old = |store: &Store, agent_id| {
        let old = Utc::now() - ChronoDuration::seconds(600);
        let mut stats = AgentUsageStats::empty(agent_id);
        stats.total_turns = 1;
        stats.last_context_tokens = 50_000;
        stats.last_active = Some(old);
        store.upsert_usage_stats(&stats).unwrap();
        old
    };

    let old_crash = seed_old(&store, base_req.agent.id);
    let mut crash_req = base_req.clone();
    crash_req.turn_id = TurnId::fresh();
    crash_req.prompt = "FAIL".into();
    assert!(run_and_wait_failed(&mut handle, crash_req));
    let after_crash = store
        .load_all_usage_stats()
        .unwrap()
        .into_iter()
        .find(|s| s.agent_id == base_req.agent.id)
        .unwrap();
    assert!(after_crash.last_active.is_some_and(|t| t > old_crash));
    assert_eq!(after_crash.total_turns, 1);

    let old_timeout = seed_old(&store, base_req.agent.id);
    let mut timeout_req = base_req.clone();
    timeout_req.turn_id = TurnId::fresh();
    timeout_req.prompt = "SLOW".into();
    timeout_req.timeout_secs = Some(1);
    assert!(run_and_wait_failed(&mut handle, timeout_req));
    let after_timeout = store
        .load_all_usage_stats()
        .unwrap()
        .into_iter()
        .find(|s| s.agent_id == base_req.agent.id)
        .unwrap();
    assert!(after_timeout.last_active.is_some_and(|t| t > old_timeout));
    assert_eq!(after_timeout.total_turns, 1);

    let old_spawn = seed_old(&store, base_req.agent.id);
    let mut spawn_req = base_req.clone();
    spawn_req.turn_id = TurnId::fresh();
    spawn_req.lab.root_path = scratch_dir("spawn-fail-dir").join("does-not-exist");
    spawn_req.prompt = "hi".into();
    assert!(!run_and_wait_failed(&mut handle, spawn_req));
    let after_spawn = store
        .load_all_usage_stats()
        .unwrap()
        .into_iter()
        .find(|s| s.agent_id == base_req.agent.id)
        .unwrap();
    assert_eq!(after_spawn.last_active, Some(old_spawn));
    assert_eq!(after_spawn.total_turns, 1);
}

fn agent_that_compacts_forever(
    name: &str,
    session: &str,
) -> (agent_lab::runtime::RuntimeHandle, TurnRequest) {
    use agent_lab::db::Store;
    use agent_lab::runtime::{spawn_runtime, RuntimeCommand, SessionPolicy};

    let started = fake_bin_dir().join(format!("agy.{session}.started"));
    let _ = std::fs::remove_file(&started);
    let mut req = request(Provider::Agy, scratch_dir(name));
    req.prompt = format!("BIGSLOW:{session}:");
    let handle = spawn_runtime(Store::open_in_memory().unwrap(), false);
    handle.send(RuntimeCommand::SetSessionPolicy(SessionPolicy {
        idle_reset_secs: 0,
        min_context_tokens: 30_000,
        auto_compact_tokens: 400_000,
    }));
    handle.send(RuntimeCommand::SendPrompt {
        req: Box::new(req.clone()),
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !started.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(started.exists(), "compaction never started");
    (handle, req)
}

#[test]
fn stopping_an_agent_while_it_compacts_leaves_it_idle() {
    use agent_lab::runtime::RuntimeCommand;

    let (mut handle, req) = agent_that_compacts_forever("compact-stop", "conv-slow-stop");
    handle.send(RuntimeCommand::CancelAgent {
        agent_id: req.agent.id,
        through: TurnId::fresh(),
    });

    let mut last_status = None;
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while last_status != Some(AgentStatus::Idle) && std::time::Instant::now() < deadline {
        while let Some(ev) = handle.try_recv_event() {
            if let RuntimeEvent::StatusChanged { status, .. } = ev {
                last_status = Some(status);
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(last_status, Some(AgentStatus::Idle));
}

#[test]
fn a_turn_that_replaces_a_compacting_one_keeps_its_status_and_finishes() {
    use agent_lab::runtime::RuntimeCommand;

    let (mut handle, mut req) =
        agent_that_compacts_forever("compact-replaced", "conv-slow-replaced");
    let compacting = req.turn_id;
    let replacement = TurnId::fresh();
    while handle.try_recv_event().is_some() {}
    req.prompt = "AGYMID".into();
    req.turn_id = replacement;
    handle.send(RuntimeCommand::SendPrompt { req: Box::new(req) });

    let mut seen = Vec::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while seen.last() != Some(&(replacement, "Idle")) && std::time::Instant::now() < deadline {
        while let Some(ev) = handle.try_recv_event() {
            match ev {
                RuntimeEvent::StatusChanged {
                    turn_id, status, ..
                } => seen.push((
                    turn_id,
                    match status {
                        AgentStatus::Thinking => "Thinking",
                        AgentStatus::Idle => "Idle",
                        _ => "other",
                    },
                )),
                RuntimeEvent::TurnCompleted {
                    turn_id,
                    final_text,
                    ..
                } => {
                    assert_eq!(final_text, "Mid reply.");
                    seen.push((turn_id, "completed"));
                }
                RuntimeEvent::TurnFailed { error, .. } => panic!("turn failed: {error}"),
                _ => {}
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        seen,
        [
            (replacement, "Thinking"),
            (compacting, "Idle"),
            (replacement, "completed"),
            (replacement, "Idle")
        ]
    );
}

#[test]
fn runtime_auto_compacts_agy_silently_and_stays_busy_until_done() {
    use agent_lab::db::Store;
    use agent_lab::runtime::{spawn_runtime, RuntimeCommand, SessionPolicy};

    let bin = fake_bin_dir();
    let compact_args_file = bin.join("agy.compact.args");
    let _ = std::fs::remove_file(&compact_args_file);

    let store = Store::open_in_memory().unwrap();
    let mut req = request(Provider::Agy, scratch_dir("compact-agy"));
    req.prompt = "BIGTURN".into();
    let agent_id = req.agent.id;
    store.upsert_lab(&req.lab).unwrap();
    store.upsert_agent(&req.agent).unwrap();

    let mut handle = spawn_runtime(store.clone(), false);
    handle.send(RuntimeCommand::SetSessionPolicy(SessionPolicy {
        idle_reset_secs: 0,
        min_context_tokens: 30_000,
        auto_compact_tokens: 400_000,
    }));
    handle.send(RuntimeCommand::SendPrompt {
        req: Box::new(req.clone()),
    });

    let mut events = Vec::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        if let Some(ev) = handle.try_recv_event() {
            let done = matches!(
                &ev,
                RuntimeEvent::StatusChanged {
                    agent_id: id,
                    status: AgentStatus::Idle,
                    ..
                } if *id == agent_id
            );
            events.push(ev);
            if done {
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }

    let compact_idx = events
        .iter()
        .position(|e| matches!(e, RuntimeEvent::SessionCompacted { agent_id: id, before: 420_000, after: None, .. } if *id == agent_id))
        .expect("SessionCompacted must be emitted");
    let idle_idx = events
        .iter()
        .position(|e| matches!(e, RuntimeEvent::StatusChanged { agent_id: id, status: AgentStatus::Idle, .. } if *id == agent_id))
        .expect("Idle must follow compaction");
    assert!(
        compact_idx < idle_idx,
        "agent must stay Thinking until compaction finishes"
    );
    assert!(
        !events.iter().any(
            |e| matches!(e, RuntimeEvent::TextDelta { delta, .. } if delta.contains("COMPACT_LEAK"))
        ),
        "compaction output must not leak into chat"
    );
    let compact_args = read_args(&compact_args_file);
    assert!(has_pair(&compact_args, "--conversation", "conv-big-1"));
    assert!(has_pair(&compact_args, "-p", "/compact"));

    // Successful compaction resets last_context_tokens so a later idle turn
    // does not wipe the freshly compacted session.
    let mut stats = store
        .load_all_usage_stats()
        .unwrap()
        .into_iter()
        .find(|s| s.agent_id == agent_id)
        .expect("stats persisted");
    assert_eq!(stats.last_context_tokens, 0);
    stats.last_active = Some(chrono::Utc::now() - chrono::Duration::seconds(600));
    store.upsert_usage_stats(&stats).unwrap();

    handle.send(RuntimeCommand::SetSessionPolicy(SessionPolicy {
        idle_reset_secs: 300,
        min_context_tokens: 30_000,
        auto_compact_tokens: 0,
    }));
    let mut follow_req = req;
    follow_req.turn_id = TurnId::fresh();
    follow_req.agent.session_id = Some("conv-big-1".into());
    follow_req.prompt = "normal follow-up".into();
    handle.send(RuntimeCommand::SendPrompt {
        req: Box::new(follow_req),
    });
    let mut saw_reset = false;
    let mut ended = false;
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        if let Some(ev) = handle.try_recv_event() {
            if matches!(ev, RuntimeEvent::SessionReset { agent_id: id, .. } if id == agent_id) {
                saw_reset = true;
            }
            if matches!(
                ev,
                RuntimeEvent::StatusChanged {
                    agent_id: id,
                    status: AgentStatus::Idle,
                    ..
                } if id == agent_id
            ) {
                ended = true;
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(ended, "the follow-up turn never ended");
    assert!(
        !saw_reset,
        "freshly compacted session must not be idle-reset on stale pre-compact count"
    );
}

#[test]
fn runtime_backs_off_after_failed_agy_compaction() {
    use agent_lab::db::Store;
    use agent_lab::runtime::{spawn_runtime, RuntimeCommand, SessionPolicy};

    let bin = fake_bin_dir();
    let count_file = bin.join("agy.compact_fail.count");
    let _ = std::fs::remove_file(&count_file);

    let store = Store::open_in_memory().unwrap();
    let mut req = request(Provider::Agy, scratch_dir("compact-fail-agy"));
    req.prompt = "BIGFAIL".into();
    let agent_id = req.agent.id;
    store.upsert_lab(&req.lab).unwrap();
    store.upsert_agent(&req.agent).unwrap();

    let mut handle = spawn_runtime(store, false);
    handle.send(RuntimeCommand::SetSessionPolicy(SessionPolicy {
        idle_reset_secs: 0,
        min_context_tokens: 30_000,
        auto_compact_tokens: 400_000,
    }));

    for _ in 0..2 {
        req.turn_id = TurnId::fresh();
        handle.send(RuntimeCommand::SendPrompt {
            req: Box::new(req.clone()),
        });
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let mut saw_compacted = false;
        let mut ended = false;
        while std::time::Instant::now() < deadline {
            if let Some(ev) = handle.try_recv_event() {
                if matches!(ev, RuntimeEvent::SessionCompacted { agent_id: id, .. } if id == agent_id)
                {
                    saw_compacted = true;
                }
                if matches!(
                    ev,
                    RuntimeEvent::StatusChanged {
                        agent_id: id,
                        status: AgentStatus::Idle,
                        ..
                    } if id == agent_id
                ) {
                    ended = true;
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(ended, "the turn never ended");
        assert!(
            !saw_compacted,
            "failed compaction must not emit SessionCompacted"
        );
    }

    let attempts = std::fs::read_to_string(&count_file)
        .unwrap_or_default()
        .lines()
        .count();
    assert_eq!(
        attempts, 1,
        "second turn during cooldown must skip retrying /compact"
    );
}

#[tokio::test]
async fn claude_subagent_spawns_refine_and_deduplicate_and_upgrade_auto_background() {
    fake_bin_dir();
    let mut req = request(Provider::Claude, scratch_dir("claude-subagent-dup"));
    req.prompt = "SUBAGENT_DUP".into();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (_cancel_tx, cancel_rx) = oneshot::channel();
    run_claude_turn(req, tx, cancel_rx).await.expect("turn ok");

    let spawns: Vec<(String, String, String, bool)> = drain(&mut rx)
        .into_iter()
        .filter_map(|e| match e {
            RuntimeEvent::SubAgentSpawned {
                key,
                label,
                kind,
                background,
                ..
            } => Some((key, label, kind, background)),
            _ => None,
        })
        .collect();
    assert_eq!(spawns.len(), 2, "{spawns:?}");
    assert_eq!(spawns[0].0, "toolu_sub_1");
    assert_eq!(spawns[0].1, "sub-agent");
    assert_eq!(spawns[1].0, "toolu_sub_1");
    assert_eq!(spawns[1].1, "List Cargo.toml");
    assert_eq!(spawns[1].2, "Explore");
    assert!(!spawns[1].3);

    let mut req = request(Provider::Claude, scratch_dir("claude-subagent-autobg"));
    req.prompt = "SUBAGENT_AUTOBG".into();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (_cancel_tx, cancel_rx) = oneshot::channel();
    run_claude_turn(req, tx, cancel_rx).await.expect("turn ok");

    let events = drain(&mut rx);
    let bg_pos = events.iter().position(|e| {
        matches!(
            e,
            RuntimeEvent::SubAgentSpawned {
                key,
                background: true,
                ..
            } if key == "toolu_sub_bg"
        )
    });
    let fin_pos = events.iter().position(|e| {
        matches!(
            e,
            RuntimeEvent::ToolFinished { call_id, .. } if call_id == "toolu_sub_bg"
        )
    });
    assert!(
        bg_pos.is_some() && fin_pos.is_some() && bg_pos.unwrap() < fin_pos.unwrap(),
        "auto-background upgrade must precede ToolFinished: {events:?}"
    );
}

#[tokio::test]
async fn agy_active_and_done_subagent_step_emits_one_spawn() {
    fake_bin_dir();
    let mut req = request(Provider::Agy, scratch_dir("agy-subagent-dedup"));
    req.prompt = "SUBAGENT_AGY".into();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (_cancel_tx, cancel_rx) = oneshot::channel();
    run_agy_turn(req, tx, cancel_rx).await.expect("turn ok");

    let spawns: Vec<(String, String, String, bool)> = drain(&mut rx)
        .into_iter()
        .filter_map(|e| match e {
            RuntimeEvent::SubAgentSpawned {
                key,
                label,
                kind,
                background,
                ..
            } => Some((key, label, kind, background)),
            _ => None,
        })
        .collect();
    assert_eq!(
        spawns,
        vec![(
            "step-3:0".to_string(),
            "Workspace Researcher".to_string(),
            "research".to_string(),
            true,
        )]
    );
}

#[test]
fn claude_browser_attach_passes_mcp_config_allowed_tools_and_separator_in_order() {
    use agent_lab::model::BrowserAccess;
    use agent_lab::runtime::browser::{
        claude_mcp_config_json, BrowserMcp, CHROME_DEVTOOLS_MCP_VERSION,
        CLAUDE_ALLOWED_BROWSER_TOOL,
    };

    let mut off_req = request(Provider::Claude, PathBuf::from("/tmp"));
    off_req.agent.browser_access = BrowserAccess::Off;
    off_req.browser_mcp = None;
    let off_args = strings(&build_claude_args(&off_req));
    assert!(!off_args.iter().any(|a| a == "--mcp-config"));
    assert!(!off_args.iter().any(|a| a == "--allowedTools"));
    assert!(!off_args.iter().any(|a| a == "--strict-mcp-config"));
    assert!(!off_args.iter().any(|a| a.contains("new_page")));
    assert_eq!(&off_args[off_args.len() - 2..], ["--", "do the thing"]);

    let mut attach_req = request(Provider::Claude, PathBuf::from("/tmp"));
    attach_req.agent.browser_access = BrowserAccess::Attach;
    attach_req.agent.system_prompt = "Be concise.".into();
    attach_req.browser_mcp = Some(
        BrowserMcp::try_new(
            "127.0.0.1",
            4444,
            Some(PathBuf::from("/tmp/agent-lab-chrome")),
        )
        .unwrap(),
    );
    let attach_args = strings(&build_claude_args(&attach_req));
    let expected_json = claude_mcp_config_json("127.0.0.1", 4444).unwrap();
    assert!(!attach_args.iter().any(|a| a == "--strict-mcp-config"));

    let mcp_idx = attach_args
        .iter()
        .position(|a| a == "--mcp-config")
        .expect("--mcp-config present");
    assert_eq!(attach_args[mcp_idx + 1], expected_json);
    assert_eq!(attach_args[mcp_idx + 2], "--allowedTools");
    assert_eq!(attach_args[mcp_idx + 3], CLAUDE_ALLOWED_BROWSER_TOOL);
    assert_eq!(attach_args[mcp_idx + 4], "--");
    assert_eq!(attach_args[mcp_idx + 5], "do the thing");
    assert_eq!(attach_args.len(), mcp_idx + 6);

    let parsed: serde_json::Value = serde_json::from_str(&expected_json).unwrap();
    let mcp_args: Vec<&str> = parsed["mcpServers"]["labbrowser"]["args"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(parsed["mcpServers"]["labbrowser"]["command"], "npx");
    assert_eq!(
        mcp_args,
        vec![
            "-y",
            &format!("chrome-devtools-mcp@{CHROME_DEVTOOLS_MCP_VERSION}"),
            "--browser-url=http://127.0.0.1:4444",
            "--no-usage-statistics",
            "--no-performance-crux",
        ]
    );
    assert_eq!(CHROME_DEVTOOLS_MCP_VERSION, "1.17.0");

    let sys_idx = attach_args
        .iter()
        .position(|a| a == "--append-system-prompt")
        .expect("--append-system-prompt present");
    assert!(attach_args[sys_idx + 1].contains("Be concise."));
    assert!(attach_args[sys_idx + 1].contains("new_page"));
    assert!(attach_args[sys_idx + 1].contains("isolatedContext"));

    let interactive = strings(&build_claude_interactive_args(&attach_req, Some("s-1")));
    assert!(has_pair(&interactive, "--mcp-config", &expected_json));
    assert!(has_pair(
        &interactive,
        "--allowedTools",
        CLAUDE_ALLOWED_BROWSER_TOOL
    ));
    assert!(!interactive.iter().any(|a| a == "--strict-mcp-config"));
}

#[test]
fn agy_browser_off_passes_deny_rule_and_attach_omits_it() {
    use agent_lab::model::BrowserAccess;
    use agent_lab::runtime::browser::{BrowserMcp, AGY_DENY_BROWSER_SETTINGS};

    let mut off_req = request(Provider::Agy, PathBuf::from("/tmp"));
    off_req.agent.browser_access = BrowserAccess::Off;
    off_req.browser_mcp = None;
    let off_args = strings(&build_agy_args(&off_req));
    assert!(has_pair(&off_args, "--settings", AGY_DENY_BROWSER_SETTINGS));
    let off_interactive = strings(&build_agy_interactive_args(&off_req));
    assert!(has_pair(
        &off_interactive,
        "--settings",
        AGY_DENY_BROWSER_SETTINGS
    ));
    let parsed: serde_json::Value = serde_json::from_str(AGY_DENY_BROWSER_SETTINGS).unwrap();
    assert_eq!(
        parsed["permissions"]["deny"],
        serde_json::json!(["mcp(labbrowser/*)"])
    );

    let mut attach_req = request(Provider::Agy, PathBuf::from("/tmp"));
    attach_req.agent.browser_access = BrowserAccess::Attach;
    attach_req.browser_mcp = Some(
        BrowserMcp::try_new(
            "127.0.0.1",
            4444,
            Some(PathBuf::from("/tmp/agent-lab-chrome")),
        )
        .unwrap(),
    );
    let attach_args = strings(&build_agy_args(&attach_req));
    assert!(!attach_args.iter().any(|a| a == "--settings"));
    assert!(!attach_args.iter().any(|a| a == AGY_DENY_BROWSER_SETTINGS));
    let prompt_val = attach_args.last().unwrap();
    assert!(prompt_val.contains("new_page"));
    assert!(prompt_val.contains("isolatedContext"));

    let attach_interactive = strings(&build_agy_interactive_args(&attach_req));
    assert!(!attach_interactive.iter().any(|a| a == "--settings"));
}

fn closed_non_ephemeral_port() -> u16 {
    use agent_lab::runtime::browser::endpoint_reachable_sync;
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicU16, Ordering};

    static NEXT_CLOSED_PORT: AtomicU16 = AtomicU16::new(29100);

    let ephemeral_lo = std::fs::read_to_string("/proc/sys/net/ipv4/ip_local_port_range")
        .ok()
        .and_then(|s| s.split_whitespace().next()?.parse::<u16>().ok())
        .filter(|&lo| lo > 2048)
        .unwrap_or(32768);
    let range_end = ephemeral_lo.saturating_sub(1);
    let range_start = 29100u16.min(range_end.saturating_sub(500)).max(1025);
    let span = (range_end - range_start).max(1);

    for _ in 0..500 {
        let offset = NEXT_CLOSED_PORT.fetch_add(1, Ordering::Relaxed) % span;
        let port = range_start + offset;
        if let Ok(listener) = TcpListener::bind(("127.0.0.1", port)) {
            drop(listener);
            if !endpoint_reachable_sync("127.0.0.1", port) {
                return port;
            }
        }
    }
    panic!("could not find an unbound non-ephemeral loopback port");
}

#[tokio::test]
async fn browser_preflight_checks_endpoint_and_uses_dedicated_profile_in_error() {
    use agent_lab::runtime::browser::{
        chrome_launch_command, endpoint_reachable, preflight_browser, BrowserMcp,
    };
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let live_port = listener.local_addr().unwrap().port();
    assert!(endpoint_reachable("127.0.0.1", live_port).await);
    drop(listener);

    let profile = PathBuf::from("/tmp/Agent Lab/chrome-profile");
    let cmd = chrome_launch_command("127.0.0.1", 4444, &profile).unwrap();
    assert!(cmd.contains("--remote-debugging-port=4444"), "{cmd}");
    assert!(
        cmd.contains("--user-data-dir='/tmp/Agent Lab/chrome-profile'"),
        "{cmd}"
    );

    let closed_port = closed_non_ephemeral_port();
    let closed_mcp = BrowserMcp::try_new("127.0.0.1", closed_port, Some(profile)).unwrap();
    let err = preflight_browser(&closed_mcp)
        .await
        .expect_err("unreachable port must fail preflight");
    assert!(
        err.contains("not reachable") || err.contains("npx"),
        "unexpected preflight error: {err}"
    );
    if err.contains("not reachable") {
        assert!(err.contains("--user-data-dir="), "{err}");
    }
}

fn run_agy_register_retry(
    bin: &str,
    host: &str,
    port: u16,
    home: Option<&Path>,
) -> Result<String, String> {
    for attempt in 0..10 {
        match agent_lab::runtime::browser::run_agy_register_with(bin, host, port, home) {
            Err(e) if e.contains("Text file busy") && attempt + 1 < 10 => {
                std::thread::sleep(Duration::from_millis(10));
            }
            other => return other,
        }
    }
    unreachable!()
}

#[test]
fn agy_register_runs_against_mock_and_temp_home_without_touching_real_config() {
    use agent_lab::runtime::browser::agy_register_command_display;

    let tmp = scratch_dir("agy-reg");
    let fake_home = tmp.join("home");
    std::fs::create_dir_all(&fake_home).unwrap();
    let recorded = tmp.join("args.txt");
    let script = tmp.join("mock-agy");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$HOME\" > \"{}\"\nfor a in \"$@\"; do printf '%s\\n' \"$a\" >> \"{}\"; done\necho 'Added MCP server \"labbrowser\" (stdio)'\n",
            recorded.display(),
            recorded.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

    let display = agy_register_command_display("127.0.0.1", 4444).unwrap();
    assert_eq!(
        display,
        "agy mcp add labbrowser -- npx -y chrome-devtools-mcp@1.17.0 --browser-url=http://127.0.0.1:4444 --no-usage-statistics --no-performance-crux"
    );

    let msg = run_agy_register_retry(
        script.to_str().unwrap(),
        "127.0.0.1",
        4444,
        Some(&fake_home),
    )
    .expect("mock registration succeeds");
    assert!(msg.contains("labbrowser"), "{msg}");

    let lines: Vec<String> = std::fs::read_to_string(&recorded)
        .unwrap()
        .lines()
        .map(String::from)
        .collect();
    assert_eq!(lines[0], fake_home.to_string_lossy());
    assert_eq!(
        &lines[1..],
        &[
            "mcp",
            "add",
            "labbrowser",
            "--",
            "npx",
            "-y",
            "chrome-devtools-mcp@1.17.0",
            "--browser-url=http://127.0.0.1:4444",
            "--no-usage-statistics",
            "--no-performance-crux",
        ]
    );
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn browser_cdp_host_restricts_to_loopback_and_fails_closed() {
    use agent_lab::runtime::browser::{
        agy_register_args, agy_register_command_display, browser_mcp_args, chrome_launch_command,
        claude_mcp_config_json, endpoint_reachable_sync, preflight_browser_sync,
        validate_loopback_host, BrowserMcp,
    };

    for (raw, expected) in [
        ("", "127.0.0.1"),
        ("  127.0.0.1 ", "127.0.0.1"),
        ("::1", "::1"),
        ("[::1]", "::1"),
        ("localhost", "localhost"),
        ("LOCALHOST", "localhost"),
    ] {
        assert_eq!(validate_loopback_host(raw).unwrap(), expected, "host={raw}");
        assert!(BrowserMcp::try_new(raw, 4444, None).is_ok(), "host={raw}");
        assert!(
            chrome_launch_command(raw, 4444, Path::new("/tmp/p")).is_ok(),
            "host={raw}"
        );
        assert!(claude_mcp_config_json(raw, 4444).is_ok(), "host={raw}");
        assert!(agy_register_args(raw, 4444).is_ok(), "host={raw}");
        assert!(
            agy_register_command_display(raw, 4444).is_ok(),
            "host={raw}"
        );
    }

    let ipv6_args = browser_mcp_args("::1", 4444).unwrap();
    assert!(
        ipv6_args.contains(&"--browser-url=http://[::1]:4444".to_string()),
        "{ipv6_args:?}"
    );
    let ipv6_cmd = chrome_launch_command("::1", 4444, Path::new("/tmp/p")).unwrap();
    assert!(
        ipv6_cmd.contains("--remote-debugging-address=::1"),
        "{ipv6_cmd}"
    );

    for rejected in [
        "0.0.0.0",
        "::",
        "[::]",
        "192.168.1.10",
        "10.0.0.5",
        "127.0.0.2",
        "example.com",
        "127.0.0.1; id",
    ] {
        let err = validate_loopback_host(rejected).expect_err(rejected);
        assert!(err.contains("loopback"), "{rejected}: {err}");
        assert!(BrowserMcp::try_new(rejected, 4444, None).is_err());
        assert!(chrome_launch_command(rejected, 4444, Path::new("/tmp/p")).is_err());
        assert!(claude_mcp_config_json(rejected, 4444).is_err());
        assert!(agy_register_args(rejected, 4444).is_err());
        assert!(agy_register_command_display(rejected, 4444).is_err());
        assert!(!endpoint_reachable_sync(rejected, 4444));
        let raw_mcp = BrowserMcp::from_raw(rejected, 4444, Some(PathBuf::from("/tmp/p")));
        let pre_err = preflight_browser_sync(&raw_mcp).expect_err(rejected);
        assert!(pre_err.contains("loopback"), "{rejected}: {pre_err}");
    }
}

#[test]
fn chrome_launch_command_posix_single_quotes_special_characters() {
    use agent_lab::runtime::browser::chrome_launch_command;
    use std::process::Command;

    let tricky = PathBuf::from(r#"/tmp/Agent Lab/$HOME/`id`/"dq"/it's"#);
    let cmd = chrome_launch_command("127.0.0.1", 4444, &tricky).unwrap();
    assert_eq!(
        cmd,
        r#"google-chrome --remote-debugging-port=4444 --user-data-dir='/tmp/Agent Lab/$HOME/`id`/"dq"/it'\''s'"#
    );

    let probe = cmd.replacen("google-chrome", "printf '%s\\n'", 1);
    let out = Command::new("sh").args(["-c", &probe]).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let parsed: Vec<String> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(String::from)
        .collect();
    assert_eq!(
        parsed,
        vec![
            "--remote-debugging-port=4444".to_string(),
            format!("--user-data-dir={}", tricky.display()),
        ]
    );
}

#[test]
fn claude_session_flags_refuses_mcp_when_browser_access_is_off_or_host_invalid() {
    use agent_lab::model::BrowserAccess;
    use agent_lab::runtime::browser::BrowserMcp;

    let mut off_with_mcp = request(Provider::Claude, PathBuf::from("/tmp"));
    off_with_mcp.agent.browser_access = BrowserAccess::Off;
    off_with_mcp.browser_mcp = Some(BrowserMcp::try_new("127.0.0.1", 4444, None).unwrap());
    let headless = strings(&build_claude_args(&off_with_mcp));
    assert!(
        !headless.iter().any(|a| a == "--mcp-config"),
        "{headless:?}"
    );
    assert!(
        !headless.iter().any(|a| a == "--allowedTools"),
        "{headless:?}"
    );
    assert!(
        !headless.iter().any(|a| a.contains("new_page")),
        "{headless:?}"
    );
    let interactive = strings(&build_claude_interactive_args(&off_with_mcp, Some("s-1")));
    assert!(
        !interactive.iter().any(|a| a == "--mcp-config"),
        "{interactive:?}"
    );
    assert!(
        !interactive.iter().any(|a| a == "--allowedTools"),
        "{interactive:?}"
    );

    let mut bad_host = request(Provider::Claude, PathBuf::from("/tmp"));
    bad_host.agent.browser_access = BrowserAccess::Attach;
    bad_host.browser_mcp = Some(BrowserMcp::from_raw("0.0.0.0", 4444, None));
    let bad_args = strings(&build_claude_args(&bad_host));
    assert!(
        !bad_args.iter().any(|a| a == "--mcp-config"),
        "{bad_args:?}"
    );
    assert!(
        !bad_args.iter().any(|a| a == "--allowedTools"),
        "{bad_args:?}"
    );
}

#[tokio::test]
async fn terminal_and_agy_raw_prompt_enforce_browser_preflight() {
    use agent_lab::model::BrowserAccess;
    use agent_lab::runtime::browser::{preflight_terminal_browser, BrowserMcp};

    let lab = Lab::new("Lab", PathBuf::from("/tmp"), [0.0, 0.0]);
    let mut agent = AgentConfig::new(lab.id, "Surf", "Worker", Provider::Agy);
    agent.browser_access = BrowserAccess::Off;
    assert_eq!(
        preflight_terminal_browser(&agent, "0.0.0.0", 4444, None).unwrap(),
        None
    );

    agent.browser_access = BrowserAccess::Attach;
    let err = preflight_terminal_browser(&agent, "0.0.0.0", 4444, None)
        .expect_err("non-loopback terminal launch must fail");
    assert!(err.contains("loopback"), "{err}");

    let closed_port = closed_non_ephemeral_port();
    let err = preflight_terminal_browser(
        &agent,
        "127.0.0.1",
        closed_port,
        Some(PathBuf::from("/tmp/agent-lab-term-profile")),
    )
    .expect_err("unreachable endpoint must block terminal launch");
    assert!(
        err.contains("not reachable") || err.contains("npx"),
        "{err}"
    );

    let mut raw_req = request(Provider::Agy, scratch_dir("agy-raw-preflight"));
    raw_req.agent.browser_access = BrowserAccess::Attach;
    raw_req.raw_prompt = true;
    raw_req.prompt = "/some-skill".to_string();
    raw_req.browser_mcp = Some(BrowserMcp::from_raw("0.0.0.0", 4444, None));
    let (tx, _rx) = mpsc::unbounded_channel();
    let (_cancel_tx, cancel_rx) = oneshot::channel();
    let raw_err = run_agy_turn(raw_req, tx, cancel_rx)
        .await
        .expect_err("raw_prompt with Attach must still run preflight");
    assert!(raw_err.contains("loopback"), "{raw_err}");

    let mut raw_unreachable = request(Provider::Agy, scratch_dir("agy-raw-unreach"));
    raw_unreachable.agent.browser_access = BrowserAccess::Attach;
    raw_unreachable.raw_prompt = true;
    raw_unreachable.prompt = "/some-skill".to_string();
    raw_unreachable.browser_mcp =
        Some(BrowserMcp::try_new("127.0.0.1", closed_port, None).unwrap());
    let (tx2, _rx2) = mpsc::unbounded_channel();
    let (_cancel_tx2, cancel_rx2) = oneshot::channel();
    let raw_err2 = run_agy_turn(raw_unreachable, tx2, cancel_rx2)
        .await
        .expect_err("raw_prompt with unreachable CDP must fail preflight");
    assert!(
        raw_err2.contains("not reachable") || raw_err2.contains("npx"),
        "{raw_err2}"
    );
}

#[test]
fn cancelling_a_turn_does_not_wait_for_the_browser_check() {
    use agent_lab::model::BrowserAccess;
    use agent_lab::runtime::browser::BrowserMcp;

    fake_bin_dir();
    let mut req = request(Provider::Claude, scratch_dir("preflight-cancel"));
    req.agent.browser_access = BrowserAccess::Attach;
    req.browser_mcp = Some(BrowserMcp::try_new("127.0.0.1", 9222, None).unwrap());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(1)
        .build()
        .unwrap();
    let (let_check_run, check_waits) = std::sync::mpsc::channel::<()>();
    runtime.spawn_blocking(move || check_waits.recv());

    let (tx, _rx) = mpsc::unbounded_channel();
    let (cancel_tx, cancel_rx) = oneshot::channel();
    let ended = runtime.block_on(async {
        let turn = tokio::spawn(run_claude_turn(req, tx, cancel_rx));
        tokio::task::yield_now().await;
        assert!(!turn.is_finished(), "the browser check did not wait");
        cancel_tx.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(2), turn).await
    });
    drop(let_check_run);

    let result = ended.expect("the cancel waited for the browser check");
    assert_eq!(result.unwrap().unwrap_err(), "Turn cancelled by user");
}

fn wait_for_end(
    handle: &mut agent_lab::runtime::RuntimeHandle,
    limit: Duration,
) -> Option<Result<String, String>> {
    let deadline = std::time::Instant::now() + limit;
    while std::time::Instant::now() < deadline {
        while let Some(ev) = handle.try_recv_event() {
            match ev {
                RuntimeEvent::TurnCompleted { final_text, .. } => return Some(Ok(final_text)),
                RuntimeEvent::TurnFailed { error, .. } => return Some(Err(error)),
                _ => {}
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    None
}

fn claude_that_ignores_its_closed_output(
    name: &str,
    timeout_secs: Option<u64>,
) -> (
    agent_lab::runtime::RuntimeHandle,
    agent_lab::db::Store,
    TurnRequest,
    String,
) {
    use agent_lab::db::Store;
    use agent_lab::runtime::{spawn_runtime, RuntimeCommand};

    let pid_file = fake_bin_dir().join(format!("claude.{name}.pid"));
    let _ = std::fs::remove_file(&pid_file);
    let store = Store::open_in_memory().unwrap();
    let handle = spawn_runtime(store.clone(), false);
    let mut req = request(Provider::Claude, scratch_dir(name));
    store.upsert_lab(&req.lab).unwrap();
    store.upsert_agent(&req.agent).unwrap();
    req.prompt = format!("HOLDOUT:{name}");
    req.timeout_secs = timeout_secs;
    handle.send(RuntimeCommand::SendPrompt {
        req: Box::new(req.clone()),
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut pid = String::new();
    while pid.is_empty() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
        pid = std::fs::read_to_string(&pid_file).unwrap_or_default();
    }
    assert!(!pid.is_empty(), "the fake CLI never started");
    std::thread::sleep(Duration::from_millis(200));
    (handle, store, req, pid.trim().to_string())
}

fn saved_session(store: &agent_lab::db::Store, req: &TurnRequest) -> Option<String> {
    let agents = store.load_all_agents().unwrap();
    let agent = agents.into_iter().find(|a| a.id == req.agent.id);
    agent.unwrap().session_id
}

#[test]
fn a_new_turn_ends_a_cli_that_has_closed_its_output() {
    use agent_lab::runtime::RuntimeCommand;

    let (mut handle, _store, mut req, _pid) =
        claude_that_ignores_its_closed_output("overlap", None);
    req.prompt = "OVERLAP:overlap".into();
    req.turn_id = TurnId::fresh();
    handle.send(RuntimeCommand::SendPrompt { req: Box::new(req) });

    let ends = [
        wait_for_end(&mut handle, Duration::from_secs(5)),
        wait_for_end(&mut handle, Duration::from_secs(5)),
    ];
    assert_eq!(
        ends,
        [
            Some(Err("Turn cancelled by user".to_string())),
            Some(Ok("other CLI alive: no".to_string()))
        ]
    );
}

#[test]
fn a_timed_out_turn_kills_a_cli_that_has_closed_its_output() {
    let (mut handle, _store, _req, pid) =
        claude_that_ignores_its_closed_output("timed-out", Some(1));

    assert_eq!(
        wait_for_end(&mut handle, Duration::from_secs(5)),
        Some(Err("Agent turn timed out after 1s".to_string()))
    );
    assert!(!Path::new("/proc").join(&pid).exists(), "{pid} still runs");
}

#[test]
fn a_reset_forgets_the_running_session_and_a_stop_keeps_it() {
    use agent_lab::runtime::RuntimeCommand;

    for reset in [false, true] {
        let (mut handle, store, req, _pid) =
            claude_that_ignores_its_closed_output(&format!("reset-{reset}"), None);
        assert_eq!(saved_session(&store, &req).as_deref(), Some("s-holdout"));
        let (agent_id, through) = (req.agent.id, TurnId::fresh());
        handle.send(if reset {
            RuntimeCommand::ResetSession { agent_id, through }
        } else {
            RuntimeCommand::CancelAgent { agent_id, through }
        });

        assert_eq!(
            wait_for_end(&mut handle, Duration::from_secs(5)),
            Some(Err("Turn cancelled by user".to_string()))
        );
        let expected = (!reset).then(|| "s-holdout".to_string());
        assert_eq!(saved_session(&store, &req), expected, "reset: {reset}");
    }
}

#[test]
fn a_turn_refused_by_an_open_terminal_does_not_leave_the_agent_busy() {
    use agent_lab::db::Store;
    use agent_lab::runtime::{spawn_runtime, RuntimeCommand};

    fake_bin_dir();
    let mut handle = spawn_runtime(Store::open_in_memory().unwrap(), false);
    let req = request(Provider::Claude, scratch_dir("terminal-lab"));
    let (agent_id, turn) = (req.agent.id, req.turn_id);
    handle.send(RuntimeCommand::SetTerminalActive {
        agent_id,
        active: true,
    });
    handle.send(RuntimeCommand::SendPrompt { req: Box::new(req) });

    let end = wait_for_end(&mut handle, Duration::from_secs(5));
    assert!(matches!(end, Some(Err(ref e)) if e.contains("terminal session open")));
    std::thread::sleep(Duration::from_millis(100));
    assert!(matches!(
        handle.try_recv_event(),
        Some(RuntimeEvent::StatusChanged { turn_id, status: AgentStatus::Error(_), .. })
            if turn_id == turn
    ));
}

#[test]
fn a_cancel_sent_right_after_a_prompt_still_stops_it() {
    use agent_lab::db::Store;
    use agent_lab::runtime::{spawn_runtime, RuntimeCommand};

    fake_bin_dir();
    let mut handle = spawn_runtime(Store::open_in_memory().unwrap(), false);
    let mut req = request(Provider::Claude, scratch_dir("early-cancel-lab"));
    req.prompt = "MID".into();
    let agent_id = req.agent.id;
    handle.send(RuntimeCommand::SendPrompt { req: Box::new(req) });
    handle.send(RuntimeCommand::CancelAgent {
        agent_id,
        through: TurnId::fresh(),
    });

    assert_eq!(
        wait_for_end(&mut handle, Duration::from_secs(5)),
        Some(Err("Turn cancelled by user".to_string()))
    );
}

#[tokio::test]
async fn claude_and_agy_turns_set_git_optional_locks_zero() {
    let bin = fake_bin_dir();

    let mut claude_req = request(Provider::Claude, scratch_dir("claude-git-locks"));
    claude_req.prompt = "CLAUDE_GIT_LOCKS".into();
    let (tx, _rx) = mpsc::unbounded_channel();
    let (_cancel_tx, cancel_rx) = oneshot::channel();
    run_claude_turn(claude_req, tx, cancel_rx)
        .await
        .expect("claude turn ok");
    let claude_val = std::fs::read_to_string(bin.join("claude.test_git_locks")).unwrap();
    assert_eq!(claude_val, "0");

    let mut agy_req = request(Provider::Agy, scratch_dir("agy-git-locks"));
    agy_req.prompt = "AGY_GIT_LOCKS".into();
    let (tx, _rx) = mpsc::unbounded_channel();
    let (_cancel_tx, cancel_rx) = oneshot::channel();
    run_agy_turn(agy_req, tx, cancel_rx)
        .await
        .expect("agy turn ok");
    let agy_val = std::fs::read_to_string(bin.join("agy.test_git_locks")).unwrap();
    assert_eq!(agy_val, "0");
}

#[test]
fn agy_auto_compact_sets_git_optional_locks_zero() {
    use agent_lab::db::Store;
    use agent_lab::runtime::{spawn_runtime, RuntimeCommand, SessionPolicy};

    let bin = fake_bin_dir();
    let lock_file = bin.join("agy.compact_locks.git_locks");
    let _ = std::fs::remove_file(&lock_file);

    let store = Store::open_in_memory().unwrap();
    let mut req = request(Provider::Agy, scratch_dir("compact-git-locks"));
    req.prompt = "BIGTURN_LOCKS".into();
    store.upsert_lab(&req.lab).unwrap();
    store.upsert_agent(&req.agent).unwrap();

    let mut handle = spawn_runtime(store, false);
    handle.send(RuntimeCommand::SetSessionPolicy(SessionPolicy {
        idle_reset_secs: 0,
        min_context_tokens: 0,
        auto_compact_tokens: 100_000,
    }));
    handle.send(RuntimeCommand::SendPrompt { req: Box::new(req) });

    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut compacted = false;
    while std::time::Instant::now() < deadline {
        if let Some(RuntimeEvent::SessionCompacted { .. }) = handle.try_recv_event() {
            compacted = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(compacted, "expected SessionCompacted event");
    let compact_val = std::fs::read_to_string(&lock_file).unwrap();
    assert_eq!(compact_val, "0");
}

#[tokio::test]
async fn discovery_and_agy_register_set_git_optional_locks_zero() {
    use agent_lab::runtime::protocol::run_discovery_command;

    let out = run_discovery_command(
        "sh",
        &["-c", "printf '%s' \"${GIT_OPTIONAL_LOCKS:-UNSET}\""],
        Duration::from_secs(5),
    )
    .await
    .expect("discovery command ok");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "0");

    let dir = scratch_dir("agy-register-env");
    let script = dir.join("fake-agy");
    std::fs::write(
        &script,
        "#!/bin/sh\nprintf '%s' \"${GIT_OPTIONAL_LOCKS:-UNSET}\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let stdout = run_agy_register_retry(script.to_str().unwrap(), "127.0.0.1", 9222, None)
        .expect("register ok");
    assert_eq!(stdout, "0");
}

#[test]
fn git_status_poll_sets_git_optional_locks_zero() {
    use agent_lab::db::Store;
    use agent_lab::runtime::spawn_runtime;

    fake_bin_dir();
    let root = scratch_dir("git-poll-locks");
    let lab = Lab::new("Poll Lab", root.clone(), [0.0, 0.0]);
    let store = Store::open_in_memory().unwrap();
    store.upsert_lab(&lab).unwrap();

    let mut handle = spawn_runtime(store, false);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut polled = false;
    while std::time::Instant::now() < deadline {
        if let Some(RuntimeEvent::LabGitStatusesUpdated(statuses)) = handle.try_recv_event() {
            if statuses.get(&lab.id).map(|s| s.branch.as_str()) == Some("main") {
                polled = true;
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(polled, "expected LabGitStatusesUpdated for poll lab");
    let logged = std::fs::read_to_string(root.join(".fake_git_locks")).unwrap();
    assert_eq!(logged, "0");
}

#[test]
fn agy_without_profile_produces_exact_same_args_as_before() {
    use agent_lab::model::BrowserAccess;
    let root = scratch_dir("agy-full-args");
    let mut req = request(Provider::Agy, root.clone());
    req.agent.browser_access = BrowserAccess::Off;
    let baseline = strings(&build_agy_args(&req));
    assert_eq!(
        baseline,
        vec![
            "--output-format",
            "stream-json",
            "--mode",
            "accept-edits",
            "--settings",
            r#"{"permissions":{"deny":["mcp(labbrowser/*)"]}}"#,
            "-p",
            "do the thing",
        ]
    );

    req.capability_limits = Some(agent_lab::model::CapabilityLimits::default());
    assert_eq!(strings(&build_agy_args(&req)), baseline);

    req.agent.browser_access = BrowserAccess::Attach;
    req.capability_limits = None;
    let attach_args = strings(&build_agy_args(&req));
    assert!(!attach_args.iter().any(|a| a == "--settings"));
}

#[test]
fn agy_merges_profile_mcp_denies_with_labbrowser_and_adds_profile_dir() {
    use agent_lab::model::{BrowserAccess, CapabilityLimits};
    use agent_lab::runtime::agy::{agy_permission_denies, agy_settings_json};
    use std::collections::BTreeSet;

    let root = scratch_dir("agy-profile-args");
    let profile_dir = scratch_dir("agy-profile-dir");
    let mut req = request(Provider::Agy, root);
    req.agent.browser_access = BrowserAccess::Off;
    req.agy_profile_dir = Some(profile_dir.clone());
    req.capability_limits = Some(CapabilityLimits {
        mcp_servers: ["agy-fast_fast", "context7", "labbrowser"]
            .into_iter()
            .map(String::from)
            .collect::<BTreeSet<_>>(),
        ..CapabilityLimits::default()
    });

    for args in [
        strings(&build_agy_args(&req)),
        strings(&build_agy_interactive_args(&req)),
    ] {
        let settings_flags: Vec<&str> = args
            .windows(2)
            .filter(|w| w[0] == "--settings")
            .map(|w| w[1].as_str())
            .collect();
        assert_eq!(settings_flags.len(), 1, "{args:?}");
        let parsed: serde_json::Value = serde_json::from_str(settings_flags[0]).unwrap();
        assert_eq!(
            parsed,
            serde_json::json!({
                "permissions": {
                    "deny": [
                        "mcp(labbrowser/*)",
                        "mcp(agy-fast_fast/*)",
                        "mcp(context7/*)"
                    ]
                }
            })
        );
        assert!(
            args.windows(2)
                .any(|w| w[0] == "--add-dir" && w[1] == profile_dir.to_string_lossy()),
            "{args:?}"
        );
    }

    req.agent.browser_access = BrowserAccess::Attach;
    let args = strings(&build_agy_args(&req));
    let settings_val = args
        .windows(2)
        .find(|w| w[0] == "--settings")
        .map(|w| w[1].as_str())
        .unwrap();
    let parsed: serde_json::Value = serde_json::from_str(settings_val).unwrap();
    assert_eq!(
        parsed,
        serde_json::json!({
            "permissions": {
                "deny": ["mcp(agy-fast_fast/*)", "mcp(context7/*)"]
            }
        })
    );

    let mut denies = agy_permission_denies(BrowserAccess::Off, req.capability_limits.as_ref());
    denies.push("edit_file".to_string());
    let composed: serde_json::Value =
        serde_json::from_str(&agy_settings_json(&denies).unwrap()).unwrap();
    assert_eq!(
        composed["permissions"]["deny"]
            .as_array()
            .unwrap()
            .last()
            .unwrap(),
        "edit_file"
    );

    let bad_limits = CapabilityLimits {
        mcp_servers: [
            "valid_srv",
            "bad*",
            "paren(1)",
            "has space",
            "slash/srv",
            "\"quoted\"",
        ]
        .into_iter()
        .map(String::from)
        .collect(),
        ..CapabilityLimits::default()
    };
    let filtered = agy_permission_denies(BrowserAccess::Attach, Some(&bad_limits));
    assert_eq!(filtered, vec!["mcp(valid_srv/*)"]);
}

#[test]
fn prepare_agy_turn_profile_writes_folder_and_emits_turn_warning_on_failure() {
    use agent_lab::model::CapabilityLimits;
    use agent_lab::runtime::agy::prepare_agy_turn_profile;
    use std::collections::BTreeSet;

    let root = scratch_dir("agy-turn-prof-root");
    let mut req = request(Provider::Agy, scratch_dir("agy-turn-prof-lab"));
    req.capability_limits = Some(CapabilityLimits {
        plugins: ["ponytail"]
            .into_iter()
            .map(String::from)
            .collect::<BTreeSet<_>>(),
        ..CapabilityLimits::default()
    });
    let (tx, mut rx) = mpsc::unbounded_channel();
    prepare_agy_turn_profile(&mut req, &root, &tx);
    let expected_dir = root.join(req.agent.id.to_string());
    assert_eq!(req.agy_profile_dir.as_ref(), Some(&expected_dir));
    assert!(expected_dir.join(".agents/plugins.json").is_file());
    assert!(rx.try_recv().is_err());

    let bad_root = root.join("not-a-dir");
    std::fs::write(&bad_root, "file").unwrap();
    req.agy_profile_dir = None;
    prepare_agy_turn_profile(&mut req, &bad_root, &tx);
    assert_eq!(req.agy_profile_dir, None);
    let ev = rx.try_recv().expect("TurnWarning");
    match ev {
        RuntimeEvent::TurnWarning { agent_id, message } => {
            assert_eq!(agent_id, req.agent.id);
            assert!(
                message.contains("Could not write agy profile folder"),
                "{message}"
            );
        }
        other => panic!("unexpected event: {other:?}"),
    }
}

#[tokio::test]
async fn run_agy_turn_with_program_passes_profile_dir_and_warns_on_prepare_failure() {
    use agent_lab::model::CapabilityLimits;
    use agent_lab::runtime::agy::run_agy_turn_with_program;
    use std::collections::BTreeSet;

    let work = scratch_dir("agy-turn-wiring");
    let args_file = work.join("captured.args");
    let fake_agy = work.join("fake-agy");
    let script = format!(
        "#!/bin/sh\nprintf '%s\\0' \"$@\" > \"{}\"\ncat <<'EOF'\n{{\"event\":\"result\",\"result\":{{\"conversation_id\":\"conv-wiring-1\",\"status\":\"SUCCESS\",\"response\":\"Done.\",\"duration_seconds\":0.5,\"usage\":{{\"input_tokens\":10,\"output_tokens\":5,\"total_tokens\":15}}}}}}\nEOF\n",
        args_file.display()
    );
    std::fs::write(&fake_agy, script).unwrap();
    std::fs::set_permissions(&fake_agy, std::fs::Permissions::from_mode(0o755)).unwrap();

    let profile_root = work.join("agy-profiles");
    let lab_root = scratch_dir("agy-turn-wiring-lab");
    let mut req = request(Provider::Agy, lab_root.clone());
    req.capability_limits = Some(CapabilityLimits {
        plugins: ["ponytail"]
            .into_iter()
            .map(String::from)
            .collect::<BTreeSet<_>>(),
        ..CapabilityLimits::default()
    });
    let agent_id = req.agent.id;
    let expected_dir = profile_root.join(agent_id.to_string());

    let (tx, mut rx) = mpsc::unbounded_channel();
    let (_cancel_tx, cancel_rx) = oneshot::channel();
    let outcome = run_agy_turn_with_program(req, &fake_agy, &profile_root, tx, cancel_rx, None)
        .await
        .expect("turn ok");
    assert_eq!(outcome.final_text, "Done.");
    assert!(expected_dir.join(".agents/plugins.json").is_file());
    let captured = read_args(&args_file);
    assert!(
        has_pair(&captured, "--add-dir", &expected_dir.to_string_lossy()),
        "{captured:?}"
    );
    assert!(
        !drain(&mut rx)
            .iter()
            .any(|e| matches!(e, RuntimeEvent::TurnWarning { .. })),
        "unexpected TurnWarning on happy path"
    );

    let bad_root = work.join("not-a-dir");
    std::fs::write(&bad_root, "file").unwrap();
    let mut warn_req = request(Provider::Agy, lab_root.clone());
    warn_req.agent.id = agent_id;
    warn_req.capability_limits = Some(CapabilityLimits {
        plugins: ["ponytail"]
            .into_iter()
            .map(String::from)
            .collect::<BTreeSet<_>>(),
        ..CapabilityLimits::default()
    });
    let (tx2, mut rx2) = mpsc::unbounded_channel();
    let (_cancel_tx2, cancel_rx2) = oneshot::channel();
    let outcome2 = run_agy_turn_with_program(warn_req, &fake_agy, &bad_root, tx2, cancel_rx2, None)
        .await
        .expect("turn still runs on prepare failure");
    assert_eq!(outcome2.final_text, "Done.");
    let captured2 = read_args(&args_file);
    assert!(!captured2.iter().any(|a| a == "--add-dir"), "{captured2:?}");
    let events2 = drain(&mut rx2);
    assert!(
        events2.iter().any(|e| matches!(
            e,
            RuntimeEvent::TurnWarning {
                agent_id: id,
                message
            } if *id == agent_id && message.contains("Could not write agy profile folder")
        )),
        "{events2:?}"
    );

    let mut full_req = request(Provider::Agy, lab_root);
    full_req.agent.id = agent_id;
    full_req.capability_limits = None;
    let (tx3, _rx3) = mpsc::unbounded_channel();
    let (_cancel_tx3, cancel_rx3) = oneshot::channel();
    run_agy_turn_with_program(full_req, &fake_agy, &profile_root, tx3, cancel_rx3, None)
        .await
        .expect("full turn ok");
    assert!(!expected_dir.exists());
}
