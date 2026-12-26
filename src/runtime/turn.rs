use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::process::{ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot};

use crate::model::{
    is_valid_agy_mcp_server_name, AgentStatus, BrowserAccess, Provider, StationKind, TurnUsage,
    BROWSER_MCP_NAME,
};
use crate::runtime::browser::preflight_browser;
use crate::runtime::protocol::{
    apply_cli_env_overrides, classify_tool_station, extract_subagent_spawns,
    is_expected_agy_mcp_deny, looks_like_permission_block, parse_stream_json_line, read_line_lossy,
    strip_host_hook_env, summarize_tool_call, ParsedStreamItem, RuntimeEvent, SubAgentSpawn,
    TurnOutcome, TurnRequest, TURN_CANCELLED,
};

struct TurnStream<'a> {
    req: &'a TurnRequest,
    provider: Provider,
    event_tx: &'a mpsc::UnboundedSender<RuntimeEvent>,
    lab_folders: Vec<PathBuf>,
    seen_tools: HashMap<String, (String, StationKind)>,
    seen_subagents: HashMap<String, SubAgentSpawn>,
    accumulated_text: String,
    final_text_override: Option<String>,
    bound_session: Option<String>,
    usage: TurnUsage,
    last_context_tokens: u64,
    tool_calls_count: u64,
    reported_duration: f64,
    permission_blocked: Option<String>,
    final_error: Option<String>,
}

impl<'a> TurnStream<'a> {
    fn new(
        req: &'a TurnRequest,
        provider: Provider,
        event_tx: &'a mpsc::UnboundedSender<RuntimeEvent>,
    ) -> Self {
        Self {
            req,
            provider,
            event_tx,
            lab_folders: req.all_lab_folders(),
            seen_tools: HashMap::new(),
            seen_subagents: HashMap::new(),
            accumulated_text: String::new(),
            final_text_override: None,
            bound_session: req.agent.session_id.clone(),
            usage: TurnUsage::default(),
            last_context_tokens: 0,
            tool_calls_count: 0,
            reported_duration: 0.0,
            permission_blocked: None,
            final_error: None,
        }
    }

    fn emit(&self, event: RuntimeEvent) {
        let _ = self.event_tx.send(event);
    }

    fn apply(&mut self, item: ParsedStreamItem) {
        let (agent_id, turn_id) = (self.req.agent.id, self.req.turn_id);
        match item {
            ParsedStreamItem::SessionId(sid) => {
                if self.bound_session.as_deref() != Some(sid.as_str()) {
                    self.bind_session(sid);
                }
            }
            ParsedStreamItem::TextDelta(delta) => {
                self.accumulated_text.push_str(&delta);
                self.emit(RuntimeEvent::TextDelta {
                    agent_id,
                    turn_id,
                    delta,
                });
            }
            ParsedStreamItem::FullAssistantText(full) => self.apply_full_text(full),
            ParsedStreamItem::ToolUse { id, name, args } => self.apply_tool_use(id, name, args),
            ParsedStreamItem::SubAgents { spawns, .. } => {
                for spawn in spawns {
                    self.announce_subagent(spawn);
                }
            }
            ParsedStreamItem::SubAgentBackgrounded(id) => {
                if let Some(prev) = self.seen_subagents.get(&id) {
                    let mut spawn = prev.clone();
                    spawn.background = true;
                    self.announce_subagent(spawn);
                }
            }
            ParsedStreamItem::ToolResult { id, ok, summary } => {
                self.emit(RuntimeEvent::ToolFinished {
                    agent_id,
                    turn_id,
                    call_id: id,
                    ok,
                    summary,
                });
                self.emit(RuntimeEvent::StatusChanged {
                    agent_id,
                    turn_id,
                    status: AgentStatus::Thinking,
                });
            }
            ParsedStreamItem::PermissionBlocked(reason) => {
                if !self.is_expected_mcp_deny(&reason) {
                    self.permission_blocked = Some(reason.clone());
                    self.emit_permission_blocked(reason);
                }
            }
            ParsedStreamItem::RateLimit(rl) => {
                self.emit(RuntimeEvent::ClaudeRateLimitUpdated(rl));
            }
            ParsedStreamItem::ContextTokens(ctx) => self.last_context_tokens = ctx,
            ParsedStreamItem::SlashCommands(commands) => {
                self.emit(RuntimeEvent::SlashCommandsDiscovered {
                    agent_id,
                    provider: self.provider,
                    commands,
                    from_cli: true,
                    scan_id: None,
                });
            }
            ParsedStreamItem::Capabilities(found) => {
                self.emit(RuntimeEvent::CapabilitiesDiscovered {
                    found,
                    agy_found: Default::default(),
                    rule_mentions: None,
                });
            }
            ParsedStreamItem::FinalResult {
                text,
                session_id,
                usage,
                duration_secs,
                is_error,
                error_msg,
            } => {
                if let Some(sid) = session_id {
                    self.bind_session(sid);
                }
                if usage.effective_total() > 0 || usage.cache_read_tokens > 0 {
                    self.usage = usage;
                }
                if duration_secs > 0.0 {
                    self.reported_duration = duration_secs;
                }
                if let Some(t) = text.filter(|t| !t.is_empty()) {
                    self.final_text_override = Some(t);
                }
                if is_error {
                    self.final_error = error_msg;
                }
            }
        }
    }

    fn bind_session(&mut self, sid: String) {
        self.bound_session = Some(sid.clone());
        self.emit(RuntimeEvent::SessionBound {
            agent_id: self.req.agent.id,
            turn_id: self.req.turn_id,
            session_id: sid,
        });
    }

    fn is_expected_mcp_deny(&self, text: &str) -> bool {
        if self.provider != Provider::Agy {
            return false;
        }
        let mut denied = BTreeSet::new();
        if self.req.agent.browser_access == BrowserAccess::Off {
            denied.insert(BROWSER_MCP_NAME.to_string());
        }
        if let Some(ref limits) = self.req.capability_limits {
            for server in &limits.mcp_servers {
                if server != BROWSER_MCP_NAME && is_valid_agy_mcp_server_name(server) {
                    denied.insert(server.clone());
                }
            }
        }
        is_expected_agy_mcp_deny(text, &denied)
    }

    fn emit_permission_blocked(&self, reason: String) {
        self.emit(RuntimeEvent::PermissionBlocked {
            agent_id: self.req.agent.id,
            turn_id: self.req.turn_id,
            reason,
            pending_prompt: self.req.user_prompt.clone(),
        });
    }

    fn apply_full_text(&mut self, full: String) {
        let Some(rest) = full.strip_prefix(self.accumulated_text.as_str()) else {
            return;
        };
        let had_text = !self.accumulated_text.is_empty();
        if had_text && rest.is_empty() {
            return;
        }
        let delta = rest.to_string();
        self.accumulated_text = full;
        self.emit(RuntimeEvent::TextDelta {
            agent_id: self.req.agent.id,
            turn_id: self.req.turn_id,
            delta,
        });
    }

    fn apply_tool_use(&mut self, id: String, name: String, args: Option<serde_json::Value>) {
        // The same call can be reported more than once (claude: stream
        // start event with empty input, then the full message). Count it
        // once, and re-announce it only when the later report refines the
        // summary or station so the UI can update its record in place.
        let (agent_id, turn_id) = (self.req.agent.id, self.req.turn_id);
        let station = classify_tool_station(&name, args.as_ref(), &self.lab_folders);
        let summary = summarize_tool_call(&name, args.as_ref());
        let is_new = id == "call" || !self.seen_tools.contains_key(&id);
        let refined =
            !is_new && self.seen_tools.get(&id) != Some(&(summary.clone(), station.clone()));
        if is_new {
            self.tool_calls_count += 1;
        }
        if id != "call" {
            self.seen_tools
                .insert(id.clone(), (summary.clone(), station.clone()));
        }
        self.emit(RuntimeEvent::StatusChanged {
            agent_id,
            turn_id,
            status: AgentStatus::RunningTool {
                tool_name: name.clone(),
                summary: summary.clone(),
                target_station: station.clone(),
            },
        });
        for mut spawn in extract_subagent_spawns(&id, &name, args.as_ref()) {
            spawn.background |= self
                .seen_subagents
                .get(&spawn.key)
                .is_some_and(|prev| prev.background);
            self.announce_subagent(spawn);
        }
        if is_new || refined {
            self.emit(RuntimeEvent::ToolStarted {
                agent_id,
                turn_id,
                call_id: id,
                tool_name: name,
                summary,
                station,
            });
        }
    }

    fn announce_subagent(&mut self, spawn: SubAgentSpawn) {
        if self.seen_subagents.get(&spawn.key) == Some(&spawn) {
            return;
        }
        self.seen_subagents.insert(spawn.key.clone(), spawn.clone());
        self.emit(RuntimeEvent::SubAgentSpawned {
            agent_id: self.req.agent.id,
            turn_id: self.req.turn_id,
            key: spawn.key,
            label: spawn.label,
            kind: spawn.kind,
            background: spawn.background,
        });
    }

    fn finish(
        mut self,
        exit_status: ExitStatus,
        stderr_text: &str,
        elapsed_secs: f64,
    ) -> Result<TurnOutcome, String> {
        if let Some(err) = self.final_error.take() {
            if looks_like_permission_block(&err)
                && !self.is_expected_mcp_deny(&err)
                && self.permission_blocked.is_none()
            {
                self.emit_permission_blocked(err.clone());
            }
            return Err(err);
        }

        let final_text = if !self.accumulated_text.is_empty() {
            self.accumulated_text
        } else if let Some(text) = self.final_text_override {
            text
        } else if !exit_status.success() {
            let stderr_text = stderr_text.trim();
            return Err(if stderr_text.is_empty() {
                format!(
                    "{} exited with status {exit_status}",
                    self.provider.as_str()
                )
            } else {
                stderr_text.to_string()
            });
        } else {
            "(Completed with no text output)".to_string()
        };

        let mut usage = self.usage;
        usage.tool_calls = self.tool_calls_count;
        if self.last_context_tokens > 0 {
            usage.context_tokens = self.last_context_tokens;
        }

        Ok(TurnOutcome {
            final_text,
            session_id: self.bound_session,
            usage,
            duration_secs: if self.reported_duration > 0.0 {
                self.reported_duration
            } else {
                elapsed_secs
            },
            permission_blocked: self.permission_blocked,
        })
    }
}

pub(crate) async fn run_cli_turn(
    provider: Provider,
    mut cmd: Command,
    req: &TurnRequest,
    event_tx: &mpsc::UnboundedSender<RuntimeEvent>,
    mut cancel_rx: oneshot::Receiver<()>,
    cli_started: Option<&AtomicBool>,
) -> Result<TurnOutcome, String> {
    let program = provider.as_str();
    if req.agent.browser_access == BrowserAccess::Attach {
        if let Some(ref browser) = req.browser_mcp {
            tokio::select! {
                res = preflight_browser(browser) => res?,
                _ = &mut cancel_rx => return Err(TURN_CANCELLED.to_string()),
            };
        }
    }

    let started = Instant::now();
    strip_host_hook_env(&mut cmd);
    apply_cli_env_overrides(cmd.as_std_mut());
    cmd.current_dir(&req.lab.root_path);
    cmd.stdin(Stdio::null());
    // A turn dropped by the manager timeout must not leave the CLI running.
    cmd.kill_on_drop(true);
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to spawn `{program}`: {e}"))?;
    if let Some(flag) = cli_started {
        flag.store(true, Ordering::Release);
    }
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| format!("Failed to capture {program} stdout"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| format!("Failed to capture {program} stderr"))?;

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
    let mut stream = TurnStream::new(req, provider, event_tx);

    loop {
        tokio::select! {
            _ = &mut cancel_rx => {
                let _ = child.kill().await;
                return Err(TURN_CANCELLED.to_string());
            }
            line_res = read_line_lossy(&mut reader, &mut line_buf) => match line_res {
                Ok(Some(line)) => {
                    for item in parse_stream_json_line(&line) {
                        stream.apply(item);
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    stream.final_error = Some(format!("Error reading {program} stdout: {e}"));
                    // Nothing reads the pipe any more; stop the CLI so the wait below cannot hang.
                    let _ = child.start_kill();
                    break;
                }
            }
        }
    }

    let exit = async {
        let status = child
            .wait()
            .await
            .map_err(|e| format!("Failed awaiting {program} exit: {e}"))?;
        Ok::<_, String>((status, stderr_task.await.unwrap_or_default()))
    };
    let (exit_status, stderr_text) = tokio::select! {
        res = exit => res?,
        _ = &mut cancel_rx => {
            let _ = child.kill().await;
            return Err(TURN_CANCELLED.to_string());
        }
    };
    stream.finish(exit_status, &stderr_text, started.elapsed().as_secs_f64())
}
