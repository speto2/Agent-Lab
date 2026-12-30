use rustix::process::{kill_process, Pid, Signal};
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::process::{ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdout, Command};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::{sleep_until, timeout, Instant as TokioInstant};

use crate::model::{
    is_valid_agy_mcp_server_name, AgentStatus, BrowserAccess, Provider, StationKind, TurnUsage,
    BROWSER_MCP_NAME,
};
use crate::runtime::browser::preflight_browser;
use crate::runtime::hermes::{
    announced_session, missing_text, parse_hermes_stream_line, turn_failure, HERMES_SETTLE_TIME,
    HERMES_STOP_UNCERTAIN,
};
use crate::runtime::protocol::{
    apply_cli_env_overrides, classify_tool_station, extract_subagent_spawns,
    is_expected_agy_mcp_deny, looks_like_permission_block, parse_stream_json_line, read_line_lossy,
    strip_host_hook_env, summarize_tool_call, ParsedStreamItem, RuntimeEvent, SubAgentSpawn,
    TurnOutcome, TurnRequest, TURN_CANCELLED,
};

const HERMES_SESSION_LIMIT: Duration = Duration::from_secs(10);
const HERMES_INTERRUPT_GRACE: Duration = Duration::from_secs(2);
const HERMES_STDERR_LIMIT: Duration = Duration::from_secs(1);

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
    has_result: bool,
    session_announced: Option<TokioInstant>,
    has_worked: bool,
    text_after_last_tool: usize,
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
            has_result: false,
            session_announced: None,
            has_worked: false,
            text_after_last_tool: 0,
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
                let is_first_work = !std::mem::replace(&mut self.has_worked, true);
                if is_first_work && self.provider == Provider::Hermes {
                    self.emit(RuntimeEvent::StatusChanged {
                        agent_id,
                        turn_id,
                        status: AgentStatus::Thinking,
                    });
                }
                let delta = self.without_leading_blank_lines(delta);
                if delta.is_empty() {
                    return;
                }
                self.accumulated_text.push_str(&delta);
                self.emit(RuntimeEvent::TextDelta {
                    agent_id,
                    turn_id,
                    delta,
                });
            }
            ParsedStreamItem::FullAssistantText(full) => self.apply_full_text(full),
            ParsedStreamItem::ToolUse { id, name, args } => self.apply_tool_use(id, name, args),
            ParsedStreamItem::ToolDenied { id, reason } => {
                self.emit(RuntimeEvent::ToolDenied {
                    agent_id,
                    turn_id,
                    call_id: id,
                    reason,
                });
                self.emit(RuntimeEvent::StatusChanged {
                    agent_id,
                    turn_id,
                    status: AgentStatus::Thinking,
                });
            }
            ParsedStreamItem::MissedText(full) => {
                let after_tool = self.text_after_last_tool;
                let missing = missing_text(&self.accumulated_text, after_tool, &full);
                if !missing.is_empty() {
                    self.apply(ParsedStreamItem::TextDelta(missing));
                }
            }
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
                self.has_result = true;
                if let Some(sid) = session_id {
                    self.bind_session(sid);
                }
                if usage.effective_total() > 0 || usage.cache_read_tokens > 0 {
                    self.usage = usage;
                }
                if duration_secs > 0.0 {
                    self.reported_duration = duration_secs;
                }
                let text = text.map(|t| self.without_leading_blank_lines(t));
                if let Some(t) = text.filter(|t| !t.is_empty()) {
                    self.final_text_override = Some(t);
                }
                if is_error {
                    self.final_error = error_msg;
                }
            }
        }
    }

    fn without_leading_blank_lines(&self, text: String) -> String {
        if self.provider != Provider::Hermes || !self.accumulated_text.is_empty() {
            return text;
        }
        text.trim_start_matches(['\r', '\n']).to_string()
    }

    fn bind_session(&mut self, sid: String) {
        self.bound_session = Some(sid.clone());
        self.emit(RuntimeEvent::SessionBound {
            agent_id: self.req.agent.id,
            turn_id: self.req.turn_id,
            session_id: sid,
        });
    }

    fn announce_session(&mut self, sid: String, at: TokioInstant) {
        self.session_announced.get_or_insert(at);
        if !self.has_result {
            self.apply(ParsedStreamItem::SessionId(sid));
        }
    }

    fn report_lost_turn(&self) {
        self.emit(RuntimeEvent::HermesTurnLost {
            agent_id: self.req.agent.id,
            turn_id: self.req.turn_id,
        });
    }

    fn settle_time(&self) -> Duration {
        let launch = self.req.hermes.as_ref();
        launch.map_or(HERMES_SETTLE_TIME, |launch| launch.settle_time)
    }

    fn may_be_running_after_exit(&self) -> bool {
        let could_start = |at: TokioInstant| at.elapsed() >= self.settle_time();
        !self.has_result
            && !self.has_worked
            && self.session_announced.is_some_and(|at| !could_start(at))
    }

    fn apply_while_stopping(&mut self, item: ParsedStreamItem) {
        match item {
            ParsedStreamItem::FinalResult { session_id, .. } => {
                if let Some(sid) = session_id {
                    self.apply(ParsedStreamItem::SessionId(sid));
                }
                self.has_result = true;
            }
            ParsedStreamItem::TextDelta(_) | ParsedStreamItem::ToolUse { .. } => {
                self.has_worked = true;
            }
            _ => {}
        }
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
        self.has_worked = true;
        self.text_after_last_tool = self.accumulated_text.len();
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
        if self.provider == Provider::Hermes {
            let reported = self.final_error.take();
            if let Some(error) = turn_failure(reported, self.has_result, exit_status, stderr_text) {
                return Err(error);
            }
        }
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

async fn wait_until_hermes_can_stop(
    stream: &mut TurnStream<'_>,
    reader: &mut BufReader<ChildStdout>,
    line_buf: &mut Vec<u8>,
    sessions: &mut mpsc::UnboundedReceiver<(String, TokioInstant)>,
) -> bool {
    let give_up_at = TokioInstant::now() + HERMES_SESSION_LIMIT;
    let settle_time = stream.settle_time();
    loop {
        if stream.has_worked || stream.has_result {
            return true;
        }
        let settled_at = stream.session_announced.map(|at| at + settle_time);
        tokio::select! {
            biased;
            _ = sleep_until(settled_at.unwrap_or(give_up_at)) => return settled_at.is_some(),
            Some((sid, at)) = sessions.recv() => stream.announce_session(sid, at),
            line = read_line_lossy(reader, line_buf) => match line {
                Ok(Some(line)) => {
                    for item in parse_hermes_stream_line(&line) {
                        stream.apply_while_stopping(item);
                    }
                }
                Ok(None) | Err(_) => {
                    let _ = timeout(HERMES_STDERR_LIMIT, async {
                        while let Some((sid, at)) = sessions.recv().await {
                            stream.announce_session(sid, at);
                        }
                    })
                    .await;
                    return stream
                        .session_announced
                        .is_none_or(|at| at.elapsed() >= settle_time);
                }
            },
        }
    }
}

async fn interrupt_hermes(
    child: &mut Child,
    stream: &mut TurnStream<'_>,
    reader: &mut BufReader<ChildStdout>,
    line_buf: &mut Vec<u8>,
) {
    let pid = child.id().and_then(|id| Pid::from_raw(id as i32));
    if !pid.is_some_and(|pid| kill_process(pid, Signal::INT).is_ok()) {
        return;
    }
    let _ = timeout(HERMES_INTERRUPT_GRACE, async {
        while let Ok(Some(line)) = read_line_lossy(reader, line_buf).await {
            for item in parse_hermes_stream_line(&line) {
                stream.apply_while_stopping(item);
            }
        }
        let _ = child.wait().await;
    })
    .await;
}

async fn stop_turn(
    child: &mut Child,
    stream: &mut TurnStream<'_>,
    reader: &mut BufReader<ChildStdout>,
    line_buf: &mut Vec<u8>,
    stderr_task: JoinHandle<String>,
    sessions: &mut mpsc::UnboundedReceiver<(String, TokioInstant)>,
) {
    if stream.provider != Provider::Hermes {
        let _ = child.kill().await;
        return;
    }
    let could_stop = wait_until_hermes_can_stop(stream, reader, line_buf, sessions).await;
    interrupt_hermes(child, stream, reader, line_buf).await;
    let _ = child.kill().await;
    let _ = timeout(HERMES_STDERR_LIMIT, stderr_task).await;
    while let Ok((sid, at)) = sessions.try_recv() {
        stream.announce_session(sid, at);
    }
    if !could_stop {
        stream.emit(RuntimeEvent::TurnWarning {
            agent_id: stream.req.agent.id,
            message: HERMES_STOP_UNCERTAIN.to_string(),
        });
        if stream.session_announced.is_some() {
            stream.report_lost_turn();
        }
    }
}

fn spawn_error(provider: Provider, req: &TurnRequest, error: std::io::Error) -> String {
    let program = provider.as_str();
    let is_missing = error.kind() == std::io::ErrorKind::NotFound && req.lab.root_path.is_dir();
    if provider == Provider::Hermes && is_missing {
        return format!(
            "`{program}` was not found. Install Hermes, or start Agent Lab with its folder on PATH."
        );
    }
    format!("Failed to spawn `{program}`: {error}")
}

pub(crate) async fn run_cli_turn(
    provider: Provider,
    mut cmd: Command,
    req: &TurnRequest,
    stdin_text: Option<String>,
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
    cmd.stdin(if stdin_text.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    });
    // A turn dropped by the manager timeout must not leave the CLI running.
    cmd.kill_on_drop(true);
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());

    let mut child = cmd.spawn().map_err(|e| spawn_error(provider, req, e))?;
    if let Some(flag) = cli_started {
        flag.store(true, Ordering::Release);
    }
    if let (Some(text), Some(mut stdin)) = (stdin_text, child.stdin.take()) {
        tokio::spawn(async move {
            if let Err(e) = stdin.write_all(text.as_bytes()).await {
                tracing::warn!("Failed to send the whole prompt to {program}: {e}");
            }
        });
    }
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| format!("Failed to capture {program} stdout"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| format!("Failed to capture {program} stderr"))?;

    let (session_tx, mut sessions) = mpsc::unbounded_channel();
    let mut stderr_task = tokio::spawn(async move {
        let mut reader = BufReader::new(stderr);
        let mut line_buf = Vec::new();
        let mut buf = String::new();
        while let Ok(Some(line)) = read_line_lossy(&mut reader, &mut line_buf).await {
            let line = line.trim_end_matches(['\r', '\n']);
            if provider == Provider::Hermes {
                if let Some(sid) = announced_session(line) {
                    let _ = session_tx.send((sid.to_string(), TokioInstant::now()));
                }
            }
            if !buf.is_empty() {
                buf.push('\n');
            }
            buf.push_str(line);
        }
        buf
    });

    let mut reader = BufReader::new(stdout);
    let mut line_buf: Vec<u8> = Vec::new();
    let mut stream = TurnStream::new(req, provider, event_tx);
    let parse_line = if provider == Provider::Hermes {
        parse_hermes_stream_line
    } else {
        parse_stream_json_line
    };

    loop {
        tokio::select! {
            _ = &mut cancel_rx => {
                stop_turn(&mut child, &mut stream, &mut reader, &mut line_buf, stderr_task, &mut sessions).await;
                return Err(TURN_CANCELLED.to_string());
            }
            Some((sid, at)) = sessions.recv() => stream.announce_session(sid, at),
            line_res = read_line_lossy(&mut reader, &mut line_buf) => match line_res {
                Ok(Some(line)) => {
                    for item in parse_line(&line) {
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
        Ok::<_, String>((status, (&mut stderr_task).await.unwrap_or_default()))
    };
    let (exit_status, stderr_text) = tokio::select! {
        res = exit => res?,
        _ = &mut cancel_rx => {
            stop_turn(&mut child, &mut stream, &mut reader, &mut line_buf, stderr_task, &mut sessions).await;
            return Err(TURN_CANCELLED.to_string());
        }
    };
    while let Ok((sid, at)) = sessions.try_recv() {
        stream.announce_session(sid, at);
    }
    if stream.may_be_running_after_exit() {
        stream.report_lost_turn();
    }
    stream.finish(exit_status, &stderr_text, started.elapsed().as_secs_f64())
}
