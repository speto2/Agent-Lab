use chrono::Local;
use std::ffi::OsString;
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot};

use crate::model::{BrowserAccess, ClaudeUsageSnapshot, DiscoveredMcp, PermissionMode, Provider};
use crate::runtime::browser::{
    claude_mcp_config_json, BROWSER_ATTACH_PROMPT_HINT, CLAUDE_ALLOWED_BROWSER_TOOL,
};
use crate::runtime::protocol::{
    parse_claude_history_jsonl_as_of, parse_claude_mcp_list, parse_claude_stats_json_as_of,
    run_discovery_command, RuntimeEvent, TurnOutcome, TurnRequest, DISCOVERY_TIMEOUT,
};
use crate::runtime::turn::run_cli_turn;

/// Inline `--settings` JSON that turns on Claude Code's OS-level Bash sandbox
/// (bubblewrap on Linux) for one session, without touching settings files.
pub const CLAUDE_SANDBOX_SETTINGS: &str = r#"{"sandbox":{"enabled":true}}"#;

/// Builds the `claude` argument list for one turn (everything after the program name).
pub fn build_claude_args(req: &TurnRequest) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec![
        "-p".into(),
        "--output-format".into(),
        "stream-json".into(),
        "--verbose".into(),
        "--include-partial-messages".into(),
    ];

    if let Some(ref sid) = req.agent.session_id {
        if !sid.is_empty() {
            args.push("--resume".into());
            args.push(sid.into());
        }
    }

    args.extend(claude_session_flags(req));
    args.push("--".into());
    args.push(req.prompt.clone().into());
    args
}

/// Builds the `claude` argument list for an interactive (TUI) session in the
/// agent's terminal tab. Same session flags as a headless turn, without `-p`,
/// stream-json output or a prompt. A stored session is resumed; otherwise the
/// caller's `fresh_session_id` pins the new session's ID so it can be bound to
/// the agent before the CLI reports it.
pub fn build_claude_interactive_args(
    req: &TurnRequest,
    fresh_session_id: Option<&str>,
) -> Vec<OsString> {
    let mut args: Vec<OsString> = Vec::new();
    match req.agent.session_id.as_deref().filter(|s| !s.is_empty()) {
        Some(sid) => {
            args.push("--resume".into());
            args.push(sid.into());
        }
        None => {
            if let Some(fresh) = fresh_session_id {
                args.push("--session-id".into());
                args.push(fresh.into());
            }
        }
    }
    args.extend(claude_session_flags(req));
    args
}

/// Flags shared by headless turns and interactive sessions: model, effort,
/// persona, permission mode and extra directories.
fn claude_session_flags(req: &TurnRequest) -> Vec<OsString> {
    let mut args: Vec<OsString> = Vec::new();

    if let Some(ref model) = req.agent.model {
        if !model.is_empty() {
            args.push("--model".into());
            args.push(model.into());
        }
    }

    if let Some(effort) = req.agent.effort {
        args.push("--effort".into());
        args.push(effort.as_cli_arg().into());
    }

    let active_browser = (req.agent.browser_access == BrowserAccess::Attach)
        .then_some(req.browser_mcp.as_ref())
        .flatten()
        .and_then(|b| claude_mcp_config_json(&b.host, b.port).ok());

    let base_sys = req.agent.system_prompt.trim();
    match (base_sys.is_empty(), active_browser.is_some()) {
        (false, false) => {
            args.push("--append-system-prompt".into());
            args.push(base_sys.into());
        }
        (false, true) => {
            args.push("--append-system-prompt".into());
            args.push(format!("{base_sys}\n\n{BROWSER_ATTACH_PROMPT_HINT}").into());
        }
        (true, true) => {
            args.push("--append-system-prompt".into());
            args.push(BROWSER_ATTACH_PROMPT_HINT.into());
        }
        (true, false) => {}
    }

    match req.effective_permission_mode() {
        PermissionMode::Plan => {
            args.push("--permission-mode".into());
            args.push("plan".into());
        }
        PermissionMode::AcceptEdits => {
            args.push("--permission-mode".into());
            args.push("acceptEdits".into());
        }
        PermissionMode::Auto => {
            args.push("--permission-mode".into());
            args.push("auto".into());
        }
        PermissionMode::Sandbox => {
            // Same meaning as agy's `--sandbox --mode auto`: autonomous, but shell
            // commands run inside the OS sandbox.
            args.push("--settings".into());
            args.push(CLAUDE_SANDBOX_SETTINGS.into());
            args.push("--permission-mode".into());
            args.push("auto".into());
        }
        PermissionMode::Bypass => {
            args.push("--dangerously-skip-permissions".into());
        }
    }

    for dir in req.extra_dirs_dedup() {
        args.push("--add-dir".into());
        args.push(dir.into());
    }

    if let Some(mcp_json) = active_browser {
        args.push("--mcp-config".into());
        args.push(mcp_json.into());
        args.push("--allowedTools".into());
        args.push(CLAUDE_ALLOWED_BROWSER_TOOL.into());
    }

    args
}

pub async fn run_claude_turn(
    req: TurnRequest,
    event_tx: mpsc::UnboundedSender<RuntimeEvent>,
    cancel_rx: oneshot::Receiver<()>,
) -> Result<TurnOutcome, String> {
    let mut cmd = Command::new("claude");
    if let Some(window) = req.auto_compact_window.filter(|&w| w >= 100_000) {
        cmd.env("CLAUDE_CODE_AUTO_COMPACT_WINDOW", window.to_string());
    }
    cmd.args(build_claude_args(&req));
    run_cli_turn(Provider::Claude, cmd, &req, &event_tx, cancel_rx).await
}

pub async fn fetch_claude_mcps() -> Vec<DiscoveredMcp> {
    let Some(out) = run_discovery_command("claude", &["mcp", "list"], DISCOVERY_TIMEOUT).await
    else {
        return Vec::new();
    };
    let stdout = String::from_utf8_lossy(&out.stdout);
    parse_claude_mcp_list(&stdout)
}

pub async fn read_claude_local_stats() -> Option<ClaudeUsageSnapshot> {
    let home = directories::UserDirs::new()?.home_dir().to_path_buf();
    let today = Local::now().date_naive();

    // Prefer real-time ~/.claude/history.jsonl (updated on every prompt) over
    // lazily-computed ~/.claude/stats-cache.json which can be days stale and
    // counts raw internal JSONL transcript events.
    let history_path = home.join(".claude/history.jsonl");
    let stats_path = home.join(".claude/stats-cache.json");

    let stats_snap = tokio::fs::read_to_string(&stats_path)
        .await
        .ok()
        .and_then(|raw| parse_claude_stats_json_as_of(&raw, today).ok());

    if let Ok(raw_history) = tokio::fs::read_to_string(&history_path).await {
        let mut snap = parse_claude_history_jsonl_as_of(&raw_history, today, false);
        // Optionally enrich daily tool-call counts from date-filtered stats-cache where dates overlap
        if let Some(cache) = stats_snap {
            let mut total_tools = 0u64;
            for day in &mut snap.recent_days {
                if let Some(cached_day) = cache.recent_days.iter().find(|d| d.date == day.date) {
                    day.tool_call_count = cached_day.tool_call_count;
                    total_tools = total_tools.saturating_add(cached_day.tool_call_count);
                }
            }
            snap.total_tool_calls_7d = total_tools;
            snap.latest_tool_calls = snap
                .recent_days
                .last()
                .map(|d| d.tool_call_count)
                .unwrap_or(0);
        }
        return Some(snap);
    }

    stats_snap
}
