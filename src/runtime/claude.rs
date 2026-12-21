use chrono::Local;
use std::collections::HashMap;
use std::ffi::OsString;
use std::process::Stdio;
use std::time::Instant;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot};

use crate::model::{
    AgentStatus, BrowserAccess, ClaudeUsageSnapshot, DiscoveredMcp, PermissionMode, StationKind,
    TurnUsage,
};
use crate::runtime::browser::{
    claude_mcp_config_json, preflight_browser, BROWSER_ATTACH_PROMPT_HINT,
    CLAUDE_ALLOWED_BROWSER_TOOL,
};
use crate::runtime::protocol::{
    classify_tool_station, extract_subagent_spawns, looks_like_permission_block,
    parse_claude_history_jsonl_as_of, parse_claude_mcp_list, parse_claude_stats_json_as_of,
    parse_stream_json_line, read_line_lossy, run_discovery_command, strip_host_hook_env,
    summarize_tool_call, ParsedStreamItem, RuntimeEvent, SubAgentSpawn, TurnOutcome, TurnRequest,
    DISCOVERY_TIMEOUT,
};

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
    mut cancel_rx: oneshot::Receiver<()>,
) -> Result<TurnOutcome, String> {
    if req.agent.browser_access == BrowserAccess::Attach {
        if let Some(ref browser) = req.browser_mcp {
            preflight_browser(browser).await?;
        }
    }

    let started = Instant::now();
    let agent_id = req.agent.id;
    let lab_folders = req.all_lab_folders();

    let mut cmd = Command::new("claude");
    strip_host_hook_env(&mut cmd);
    if let Some(window) = req.auto_compact_window.filter(|&w| w >= 100_000) {
        cmd.env("CLAUDE_CODE_AUTO_COMPACT_WINDOW", window.to_string());
    }
    cmd.current_dir(&req.lab.root_path);
    cmd.args(build_claude_args(&req));
    cmd.stdin(Stdio::null());
    // A turn dropped by the manager timeout must not leave the CLI running.
    cmd.kill_on_drop(true);
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to spawn `claude`: {}", e))?;

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "Failed to capture claude stdout".to_string())?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| "Failed to capture claude stderr".to_string())?;

    let stderr_task = tokio::spawn(async move {
        let mut reader = BufReader::new(stderr).lines();
        let mut buf = String::new();
        while let Ok(Some(line)) = reader.next_line().await {
            if !buf.is_empty() {
                buf.push('\n');
            }
            buf.push_str(&line);
        }
        buf
    });

    let mut reader = BufReader::new(stdout);
    let mut line_buf: Vec<u8> = Vec::new();
    let mut seen_tools: HashMap<String, (String, StationKind)> = HashMap::new();
    let mut seen_subagents: HashMap<String, SubAgentSpawn> = HashMap::new();
    let mut accumulated_text = String::new();
    let mut final_text_override: Option<String> = None;
    let mut bound_session: Option<String> = req.agent.session_id.clone();
    let mut usage = TurnUsage::default();
    let mut last_context_tokens = 0u64;
    let mut tool_calls_count = 0u64;
    let mut reported_duration = 0.0f64;
    let mut permission_blocked: Option<String> = None;
    let mut final_error: Option<String> = None;

    loop {
        tokio::select! {
            _ = &mut cancel_rx => {
                let _ = child.kill().await;
                return Err("Turn cancelled by user".to_string());
            }
            line_res = read_line_lossy(&mut reader, &mut line_buf) => {
                match line_res {
                    Ok(Some(line)) => {
                        let parsed = parse_stream_json_line(&line);
                        for item in parsed {
                            match item {
                                ParsedStreamItem::SessionId(sid) => {
                                    if bound_session.as_deref() != Some(sid.as_str()) {
                                        bound_session = Some(sid.clone());
                                        let _ = event_tx.send(RuntimeEvent::SessionBound {
                                            agent_id,
                                            session_id: sid,
                                        });
                                    }
                                }
                                ParsedStreamItem::TextDelta(delta) => {
                                    accumulated_text.push_str(&delta);
                                    let _ = event_tx.send(RuntimeEvent::TextDelta { agent_id, delta });
                                }
                                ParsedStreamItem::FullAssistantText(full) => {
                                    if accumulated_text.is_empty() {
                                        accumulated_text = full.clone();
                                        let _ = event_tx.send(RuntimeEvent::TextDelta {
                                            agent_id,
                                            delta: full,
                                        });
                                    } else if full.len() > accumulated_text.len() && full.starts_with(&accumulated_text) {
                                        let diff = full[accumulated_text.len()..].to_string();
                                        accumulated_text = full;
                                        let _ = event_tx.send(RuntimeEvent::TextDelta {
                                            agent_id,
                                            delta: diff,
                                        });
                                    }
                                }
                                ParsedStreamItem::ToolUse { id, name, args } => {
                                    // The same call can be reported more than once (claude: stream
                                    // start event with empty input, then the full message). Count it
                                    // once, and re-announce it only when the later report refines the
                                    // summary or station so the UI can update its record in place.
                                    let station = classify_tool_station(&name, args.as_ref(), &lab_folders);
                                    let summary = summarize_tool_call(&name, args.as_ref());
                                    let is_new = id == "call" || !seen_tools.contains_key(&id);
                                    let refined = !is_new
                                        && seen_tools.get(&id) != Some(&(summary.clone(), station.clone()));
                                    if is_new {
                                        tool_calls_count += 1;
                                    }
                                    if id != "call" {
                                        seen_tools.insert(id.clone(), (summary.clone(), station.clone()));
                                    }
                                    let _ = event_tx.send(RuntimeEvent::StatusChanged {
                                        agent_id,
                                        status: AgentStatus::RunningTool {
                                            tool_name: name.clone(),
                                            summary: summary.clone(),
                                            target_station: station.clone(),
                                        },
                                    });
                                    let spawns = extract_subagent_spawns(&id, &name, args.as_ref());
                                    for mut spawn in spawns {
                                        if seen_subagents
                                            .get(&spawn.key)
                                            .is_some_and(|prev| prev.background)
                                        {
                                            spawn.background = true;
                                        }
                                        if seen_subagents.get(&spawn.key) != Some(&spawn) {
                                            seen_subagents
                                                .insert(spawn.key.clone(), spawn.clone());
                                            let _ = event_tx.send(RuntimeEvent::SubAgentSpawned {
                                                agent_id,
                                                key: spawn.key,
                                                label: spawn.label,
                                                kind: spawn.kind,
                                                background: spawn.background,
                                            });
                                        }
                                    }
                                    if is_new || refined {
                                        let _ = event_tx.send(RuntimeEvent::ToolStarted {
                                            agent_id,
                                            call_id: id,
                                            tool_name: name,
                                            summary,
                                            station,
                                        });
                                    }
                                }
                                ParsedStreamItem::SubAgents { spawns, .. } => {
                                    for spawn in spawns {
                                        if seen_subagents.get(&spawn.key) != Some(&spawn) {
                                            seen_subagents
                                                .insert(spawn.key.clone(), spawn.clone());
                                            let _ = event_tx.send(RuntimeEvent::SubAgentSpawned {
                                                agent_id,
                                                key: spawn.key,
                                                label: spawn.label,
                                                kind: spawn.kind,
                                                background: spawn.background,
                                            });
                                        }
                                    }
                                }
                                ParsedStreamItem::SubAgentBackgrounded(id) => {
                                    if let Some(spawn) = seen_subagents.get_mut(&id) {
                                        if !spawn.background {
                                            spawn.background = true;
                                            let _ = event_tx.send(RuntimeEvent::SubAgentSpawned {
                                                agent_id,
                                                key: spawn.key.clone(),
                                                label: spawn.label.clone(),
                                                kind: spawn.kind.clone(),
                                                background: true,
                                            });
                                        }
                                    }
                                }
                                ParsedStreamItem::ToolResult { id, ok, summary } => {
                                    let _ = event_tx.send(RuntimeEvent::ToolFinished {
                                        agent_id,
                                        call_id: id,
                                        ok,
                                        summary,
                                    });
                                    let _ = event_tx.send(RuntimeEvent::StatusChanged {
                                        agent_id,
                                        status: AgentStatus::Thinking,
                                    });
                                }
                                ParsedStreamItem::PermissionBlocked(reason) => {
                                    permission_blocked = Some(reason.clone());
                                    let _ = event_tx.send(RuntimeEvent::PermissionBlocked {
                                        agent_id,
                                        reason,
                                        pending_prompt: req.prompt.clone(),
                                    });
                                }
                                ParsedStreamItem::RateLimit(rl) => {
                                    let _ = event_tx.send(RuntimeEvent::ClaudeRateLimitUpdated(rl));
                                }
                                ParsedStreamItem::ContextTokens(ctx) => {
                                    last_context_tokens = ctx;
                                }
                                ParsedStreamItem::SlashCommands(commands) => {
                                    let _ = event_tx.send(RuntimeEvent::SlashCommandsDiscovered {
                                        agent_id,
                                        provider: crate::model::Provider::Claude,
                                        commands,
                                        from_cli: true,
                                        scan_id: None,
                                    });
                                }
                                ParsedStreamItem::FinalResult {
                                    text,
                                    session_id,
                                    usage: u,
                                    duration_secs,
                                    is_error,
                                    error_msg,
                                } => {
                                    if let Some(sid) = session_id {
                                        bound_session = Some(sid.clone());
                                        let _ = event_tx.send(RuntimeEvent::SessionBound {
                                            agent_id,
                                            session_id: sid,
                                        });
                                    }
                                    if u.effective_total() > 0 || u.cache_read_tokens > 0 {
                                        usage = u;
                                    }
                                    if duration_secs > 0.0 {
                                        reported_duration = duration_secs;
                                    }
                                    if let Some(t) = text {
                                        if !t.is_empty() {
                                            final_text_override = Some(t);
                                        }
                                    }
                                    if is_error {
                                        final_error = error_msg;
                                    }
                                }
                            }
                        }
                    }
                    Ok(None) => break,
                    Err(e) => {
                        final_error = Some(format!("Error reading claude stdout: {}", e));
                        // Nothing reads the pipe any more; stop the CLI so the wait below cannot hang.
                        let _ = child.start_kill();
                        break;
                    }
                }
            }
        }
    }

    let exit_status = child
        .wait()
        .await
        .map_err(|e| format!("Failed awaiting claude exit: {}", e))?;
    let stderr_text = stderr_task.await.unwrap_or_default();

    if let Some(err) = final_error {
        if looks_like_permission_block(&err) && permission_blocked.is_none() {
            let _ = event_tx.send(RuntimeEvent::PermissionBlocked {
                agent_id,
                reason: err.clone(),
                pending_prompt: req.prompt.clone(),
            });
        }
        return Err(err);
    }

    let final_text = if !accumulated_text.is_empty() {
        accumulated_text
    } else if let Some(ov) = final_text_override {
        ov
    } else if !exit_status.success() {
        let msg = if stderr_text.trim().is_empty() {
            format!("claude exited with status {}", exit_status)
        } else {
            stderr_text.trim().to_string()
        };
        return Err(msg);
    } else {
        "(Completed with no text output)".to_string()
    };

    usage.tool_calls = tool_calls_count;
    if last_context_tokens > 0 {
        usage.context_tokens = last_context_tokens;
    }
    let elapsed = if reported_duration > 0.0 {
        reported_duration
    } else {
        started.elapsed().as_secs_f64()
    };

    Ok(TurnOutcome {
        final_text,
        session_id: bound_session,
        usage,
        duration_secs: elapsed,
        permission_blocked,
    })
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
