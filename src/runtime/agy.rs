use std::collections::HashMap;
use std::ffi::OsString;
use std::process::Stdio;
use std::time::Instant;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;
use tokio::sync::oneshot;

use crate::model::{
    AgentStatus, AgyQuotaSnapshot, BrowserAccess, DiscoveredMcp, McpStatus, ModelOption,
    PermissionMode, Provider, StationKind, TurnUsage,
};
use crate::runtime::browser::{
    preflight_browser, AGY_DENY_BROWSER_SETTINGS, BROWSER_ATTACH_PROMPT_HINT,
};
use crate::runtime::protocol::{
    classify_tool_station, extract_subagent_spawns, looks_like_permission_block,
    parse_agy_mcp_list, parse_agy_models_output, parse_agy_usage_json, parse_stream_json_line,
    read_line_lossy, run_discovery_command, strip_host_hook_env, summarize_tool_call,
    ParsedStreamItem, RuntimeEvent, SubAgentSpawn, TurnOutcome, TurnRequest, DISCOVERY_TIMEOUT,
};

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

    for dir in req.extra_dirs_dedup() {
        args.push("--add-dir".into());
        args.push(dir.into());
    }

    if req.agent.browser_access == BrowserAccess::Off {
        args.push("--settings".into());
        args.push(AGY_DENY_BROWSER_SETTINGS.into());
    }

    args
}

pub async fn run_agy_turn(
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

    let mut cmd = Command::new("agy");
    strip_host_hook_env(&mut cmd);
    cmd.current_dir(&req.lab.root_path);
    cmd.args(build_agy_args(&req));
    cmd.stdin(Stdio::null());
    // A turn dropped by the manager timeout must not leave the CLI running.
    cmd.kill_on_drop(true);
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to spawn `agy`: {}", e))?;

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "Failed to capture agy stdout".to_string())?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| "Failed to capture agy stderr".to_string())?;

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
                        if parsed.is_empty() {
                            // Ignore noisy non-JSON startup banners, keep plain text if needed
                            continue;
                        }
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
                                        provider: Provider::Agy,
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
                        final_error = Some(format!("Error reading agy stdout: {}", e));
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
        .map_err(|e| format!("Failed awaiting agy exit: {}", e))?;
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
            format!("agy exited with status {}", exit_status)
        } else {
            stderr_text.trim().to_string()
        };
        return Err(msg);
    } else {
        "(Completed with no text output)".to_string()
    };

    if !exit_status.success() && final_text.is_empty() {
        return Err(format!("agy exited with {}: {}", exit_status, stderr_text));
    }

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
