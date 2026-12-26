use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use tokio::process::Command;
use tokio::sync::mpsc;
use tokio::sync::oneshot;

use crate::model::{
    is_valid_agy_mcp_server_name, AgyPluginInfo, AgyQuotaSnapshot, BrowserAccess, CapabilityLimits,
    DiscoveredMcp, McpStatus, ModelOption, PermissionMode, Provider, BROWSER_MCP_NAME,
};
use crate::runtime::browser::BROWSER_ATTACH_PROMPT_HINT;
use crate::runtime::capabilities::{
    default_agy_profile_root, parse_agy_plugin_list_json, prepare_agy_profile_dir,
    remove_agy_profile_dir,
};
use crate::runtime::protocol::{
    parse_agy_mcp_list, parse_agy_models_output, parse_agy_usage_json, run_discovery_command,
    RuntimeEvent, TurnOutcome, TurnRequest, DISCOVERY_TIMEOUT,
};
use crate::runtime::turn::run_cli_turn;

pub fn agy_permission_denies(
    browser_access: BrowserAccess,
    limits: Option<&CapabilityLimits>,
) -> Vec<String> {
    let mut denies = Vec::new();
    if browser_access == BrowserAccess::Off {
        denies.push(format!("mcp({BROWSER_MCP_NAME}/*)"));
    }
    if let Some(limits) = limits {
        for server in &limits.mcp_servers {
            if server == BROWSER_MCP_NAME {
                continue;
            }
            if !is_valid_agy_mcp_server_name(server) {
                tracing::warn!(
                    server = %server,
                    "Skipping invalid agy MCP server name in deny list; server stays loaded"
                );
                continue;
            }
            let rule = format!("mcp({server}/*)");
            if !denies.contains(&rule) {
                denies.push(rule);
            }
        }
    }
    denies
}

pub fn agy_settings_json(denies: &[String]) -> Option<String> {
    if denies.is_empty() {
        return None;
    }
    Some(serde_json::json!({ "permissions": { "deny": denies } }).to_string())
}

/// Builds the `agy` argument list for one turn (everything after the program name).
pub fn build_agy_args(req: &TurnRequest) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec!["--output-format".into(), "stream-json".into()];

    let has_session = req
        .agent
        .session_id
        .as_deref()
        .is_some_and(|s| !s.is_empty());

    if let Some(sid) = req.agent.session_id.as_deref().filter(|s| !s.is_empty()) {
        args.push("--conversation".into());
        args.push(sid.into());
    }

    args.extend(agy_session_flags(req));

    // agy has no system-prompt flag, so the full system prompt (including any
    // overseer or worker pack) rides on the first prompt of a conversation,
    // while compact reminders ride on resumed turns when set. Slash commands
    // (`raw_prompt`) bypass these headers so `agy -p` expands a leading `/name`.
    let browser_hint = (req.agent.browser_access == BrowserAccess::Attach
        && req.browser_mcp.is_some())
    .then_some(BROWSER_ATTACH_PROMPT_HINT);
    let sys = req.agent.system_prompt.trim();
    let prompt_text = if req.raw_prompt {
        req.prompt.clone()
    } else if (!has_session || req.force_system_prompt)
        && (!sys.is_empty() || browser_hint.is_some())
    {
        let mut sections = Vec::new();
        if !sys.is_empty() {
            sections.push(format!("[System Persona & Instructions]\n{sys}"));
        }
        if let Some(hint) = browser_hint {
            sections.push(format!("[Browser Access]\n{hint}"));
        }
        format!(
            "{}\n\n[User Request]\n{}",
            sections.join("\n\n"),
            req.prompt
        )
    } else if has_session {
        let mut headers = Vec::new();
        if let Some(reminder) = req
            .behavior_reminder
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            headers.push(format!("[Active Role & Personality]\n{reminder}"));
        }
        if let Some(reminder) = req
            .worker_reminder
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            headers.push(format!("[Agent Lab]\n{reminder}"));
        }
        if let Some(hint) = browser_hint {
            headers.push(format!("[Browser Access]\n{hint}"));
        }
        if headers.is_empty() {
            req.prompt.clone()
        } else {
            format!("{}\n\n[User Request]\n{}", headers.join("\n\n"), req.prompt)
        }
    } else {
        req.prompt.clone()
    };
    // `-p` / `--print` takes the prompt as its value in `agy`, so place it
    // directly before the prompt instead of before other flags.
    args.push("-p".into());
    args.push(prompt_text.into());
    args
}

/// Builds the `agy` argument list for an interactive (TUI) session in the
/// agent's terminal tab: the stored conversation is resumed when there is one.
/// agy cannot be told a new conversation's ID up front, so a fresh session
/// stays unbound.
pub fn build_agy_interactive_args(req: &TurnRequest) -> Vec<OsString> {
    let mut args: Vec<OsString> = Vec::new();
    if let Some(sid) = req.agent.session_id.as_deref().filter(|s| !s.is_empty()) {
        args.push("--conversation".into());
        args.push(sid.into());
    }
    args.extend(agy_session_flags(req));
    args
}

/// Flags shared by headless turns and interactive sessions: model, effort,
/// permission mode and extra directories.
fn agy_session_flags(req: &TurnRequest) -> Vec<OsString> {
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

    let mode_args: &[&str] = match req.effective_permission_mode() {
        PermissionMode::Plan => &["--mode", "plan"],
        PermissionMode::AcceptEdits => &["--mode", "accept-edits"],
        PermissionMode::Auto => &["--mode", "auto"],
        PermissionMode::Sandbox => &["--sandbox", "--mode", "auto"],
        PermissionMode::Bypass => &["--dangerously-skip-permissions"],
    };
    args.extend(mode_args.iter().map(OsString::from));

    let extra_dirs = req.extra_dirs_dedup();
    for dir in &extra_dirs {
        args.push("--add-dir".into());
        args.push(dir.into());
    }
    if let Some(ref profile_dir) = req.agy_profile_dir {
        if !extra_dirs.contains(profile_dir) {
            args.push("--add-dir".into());
            args.push(profile_dir.into());
        }
    }

    let denies = agy_permission_denies(req.agent.browser_access, req.capability_limits.as_ref());
    if let Some(settings) = agy_settings_json(&denies) {
        args.push("--settings".into());
        args.push(settings.into());
    }

    args
}

pub async fn run_agy_turn(
    req: TurnRequest,
    event_tx: mpsc::UnboundedSender<RuntimeEvent>,
    cancel_rx: oneshot::Receiver<()>,
) -> Result<TurnOutcome, String> {
    run_agy_turn_with(req, event_tx, cancel_rx, None).await
}

pub fn prepare_agy_turn_profile(
    req: &mut TurnRequest,
    root: &Path,
    event_tx: &mpsc::UnboundedSender<RuntimeEvent>,
) {
    if req.agy_profile_dir.is_some() {
        return;
    }
    let Some(ref limits) = req.capability_limits else {
        remove_agy_profile_dir(root, req.agent.id);
        return;
    };
    match prepare_agy_profile_dir(root, req.agent.id, limits) {
        Ok(dir) => req.agy_profile_dir = dir,
        Err(err) => {
            tracing::warn!(
                agent_id = %req.agent.id,
                "Failed to prepare agy profile folder; starting with all plugins and skills: {err}"
            );
            let _ = event_tx.send(RuntimeEvent::TurnWarning {
                agent_id: req.agent.id,
                message: format!(
                    "Could not write agy profile folder ({err}); starting with all plugins \
                     and skills loaded. MCP denies still apply."
                ),
            });
        }
    }
}

pub(crate) async fn run_agy_turn_with(
    req: TurnRequest,
    event_tx: mpsc::UnboundedSender<RuntimeEvent>,
    cancel_rx: oneshot::Receiver<()>,
    cli_started: Option<Arc<AtomicBool>>,
) -> Result<TurnOutcome, String> {
    let root = default_agy_profile_root();
    run_agy_turn_with_root(req, &root, event_tx, cancel_rx, cli_started).await
}

pub async fn run_agy_turn_with_root(
    req: TurnRequest,
    profile_root: &Path,
    event_tx: mpsc::UnboundedSender<RuntimeEvent>,
    cancel_rx: oneshot::Receiver<()>,
    cli_started: Option<Arc<AtomicBool>>,
) -> Result<TurnOutcome, String> {
    run_agy_turn_with_program(
        req,
        Path::new("agy"),
        profile_root,
        event_tx,
        cancel_rx,
        cli_started,
    )
    .await
}

pub async fn run_agy_turn_with_program(
    mut req: TurnRequest,
    program: &Path,
    profile_root: &Path,
    event_tx: mpsc::UnboundedSender<RuntimeEvent>,
    cancel_rx: oneshot::Receiver<()>,
    cli_started: Option<Arc<AtomicBool>>,
) -> Result<TurnOutcome, String> {
    prepare_agy_turn_profile(&mut req, profile_root, &event_tx);
    let mut cmd = Command::new(program);
    cmd.args(build_agy_args(&req));
    run_cli_turn(
        Provider::Agy,
        cmd,
        &req,
        &event_tx,
        cancel_rx,
        cli_started.as_deref(),
    )
    .await
}

pub async fn fetch_agy_plugins() -> BTreeMap<String, AgyPluginInfo> {
    let Some(out) =
        run_discovery_command("agy", &["plugin", "list", "--json"], DISCOVERY_TIMEOUT).await
    else {
        tracing::warn!("Failed to run `agy plugin list --json`; agy plugins may be incomplete");
        return BTreeMap::new();
    };
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        tracing::warn!(
            status = %out.status,
            stderr = %stderr.trim(),
            "`agy plugin list --json` failed; agy plugins may be incomplete"
        );
        return BTreeMap::new();
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    parse_agy_plugin_list_json(&stdout)
}

pub async fn fetch_agy_usage() -> Option<AgyQuotaSnapshot> {
    let out = run_discovery_command("agy", &["usage", "--json"], DISCOVERY_TIMEOUT).await?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    parse_agy_usage_json(&stdout).ok()
}

pub async fn fetch_agy_models() -> Vec<ModelOption> {
    let Some(out) = run_discovery_command("agy", &["models"], DISCOVERY_TIMEOUT).await else {
        return Vec::new();
    };
    let stdout = String::from_utf8_lossy(&out.stdout);
    parse_agy_models_output(&stdout)
}

pub async fn fetch_agy_mcps() -> Vec<DiscoveredMcp> {
    let mut mcps = Vec::new();
    if let Some(out) = run_discovery_command("agy", &["mcp", "list"], DISCOVERY_TIMEOUT).await {
        let stdout = String::from_utf8_lossy(&out.stdout);
        mcps.extend(parse_agy_mcp_list(&stdout));
    }

    // Also include plugin-provided MCP directories in ~/.gemini/antigravity-cli/mcp/
    if let Some(home) = directories::UserDirs::new().map(|u| u.home_dir().to_path_buf()) {
        let mcp_dir = home.join(".gemini/antigravity-cli/mcp");
        if let Ok(entries) = std::fs::read_dir(mcp_dir) {
            for entry in entries.flatten() {
                if entry.path().is_dir() {
                    let name = entry.file_name().to_string_lossy().to_string();
                    if !mcps.iter().any(|m| m.name.eq_ignore_ascii_case(&name)) {
                        mcps.push(DiscoveredMcp {
                            name,
                            provider: Provider::Agy,
                            transport: "plugin".to_string(),
                            status: McpStatus::Connected,
                            endpoint: "antigravity plugin MCP".to_string(),
                        });
                    }
                }
            }
        }
    }

    mcps
}
