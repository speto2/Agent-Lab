use chrono::Utc;
use uuid::Uuid;

use super::{runtime_event_agent, runtime_event_turn, upsert_tool_call, AgentLabApp};
use crate::model::{
    ActivityEntry, AgentStatus, AgentUsageStats, AgyCapabilityCatalog, CapabilityCatalog,
    ChatMessage, MessageRole, Provider, StationKind, ToolCallRecord, ToolCallStatus, TurnUsage,
};
use crate::overseer::watch::WatchKind;
use crate::runtime::cdp;
use crate::runtime::hermes::HERMES_TURN_LOST;
use crate::runtime::{RuntimeCommand, RuntimeEvent};
use crate::ui::agent_window::AgentTab;

impl AgentLabApp {
    pub(super) fn drain_runtime_events(&mut self) {
        while let Some(ev) = self.runtime.try_recv_event() {
            // Late events from a turn of an agent deleted meanwhile (e.g. the
            // cancellation result) must not resurrect its in-memory state.
            if let Some(agent_id) = runtime_event_agent(&ev) {
                if !self.agents.iter().any(|a| a.id == agent_id) {
                    continue;
                }
            }
            if let (Some(agent_id), Some(turn_id)) =
                (runtime_event_agent(&ev), runtime_event_turn(&ev))
            {
                if !self.follow_turn(agent_id, turn_id) {
                    self.count_replaced_turn(&ev);
                    continue;
                }
            }
            match ev {
                RuntimeEvent::SessionBound {
                    agent_id,
                    turn_id,
                    session_id,
                } => {
                    if turn_id <= self.turn(agent_id).session_reset_through {
                        continue;
                    }
                    if let Some(a) = self.agents.iter_mut().find(|a| a.id == agent_id) {
                        a.session_id = Some(session_id);
                    }
                }
                RuntimeEvent::SessionReset {
                    agent_id, reason, ..
                } => {
                    if let Some(a) = self.agents.iter_mut().find(|a| a.id == agent_id) {
                        a.session_id = None;
                    }
                    self.set_agy_persona_pending(agent_id, false);
                    let note = match reason {
                        crate::runtime::SessionResetReason::Idle { secs } => {
                            let mins = (secs / 60).max(1);
                            format!("Session auto-reset after {mins} min idle")
                        }
                        crate::runtime::SessionResetReason::NewTask => {
                            "New task: started a fresh session".to_string()
                        }
                        crate::runtime::SessionResetReason::SettingsChanged => {
                            "Settings changed: started a fresh session".to_string()
                        }
                    };
                    self.push_system_message(agent_id, note.clone());
                    self.push_activity(agent_id, "RESET", note, None);
                }
                RuntimeEvent::SessionCompacted {
                    agent_id,
                    before,
                    after,
                    ..
                } => {
                    self.record_compaction(agent_id, after);
                    let fmt_k = |n: u64| {
                        if n >= 1_000 {
                            format!("{}K", n / 1_000)
                        } else {
                            n.to_string()
                        }
                    };
                    let note = match after {
                        Some(after) => format!(
                            "Session auto-compacted ({} → {} tokens)",
                            fmt_k(before),
                            fmt_k(after)
                        ),
                        None => format!("Session auto-compacted (was {} tokens)", fmt_k(before)),
                    };
                    self.push_system_message(agent_id, note.clone());
                    self.push_activity(agent_id, "COMPACT", note, None);
                }
                RuntimeEvent::StatusChanged {
                    agent_id, status, ..
                } => {
                    let status = self.settle_turn_status(agent_id, status);
                    self.sim.record_status_changed(agent_id, &status);
                    self.push_activity(
                        agent_id,
                        "STATUS",
                        status.short_text(),
                        Some(status.target_station()),
                    );
                    self.statuses.insert(agent_id, status);
                }
                RuntimeEvent::TextDelta {
                    agent_id, delta, ..
                } => {
                    let msg = self.ensure_streaming_assistant_message(agent_id);
                    msg.content.push_str(&delta);
                }
                RuntimeEvent::ToolStarted {
                    agent_id,
                    call_id,
                    tool_name,
                    summary,
                    station,
                    ..
                } => {
                    if let Some(lab_id) = self
                        .agents
                        .iter()
                        .find(|a| a.id == agent_id)
                        .map(|a| a.lab_id)
                    {
                        self.sim.record_tool_started(
                            lab_id, agent_id, &call_id, &tool_name, &summary, &station,
                        );
                    }
                    if station == StationKind::ToolBrowser {
                        self.in_flight_browser_tools
                            .entry(agent_id)
                            .or_default()
                            .insert(call_id.clone());
                    }
                    let detail = format!("{} -> {}", summary, station.short_label());
                    let reply_len = self
                        .ensure_streaming_assistant_message(agent_id)
                        .content
                        .len();
                    self.reply_offsets.insert(agent_id, reply_len);
                    let msg = self.ensure_streaming_assistant_message(agent_id);
                    // The runtime may re-report a call id with richer input; update
                    // the existing record instead of listing the tool twice.
                    let previous = upsert_tool_call(
                        &mut msg.tool_calls,
                        ToolCallRecord {
                            id: call_id,
                            name: tool_name,
                            summary: summary.clone(),
                            station: station.clone(),
                            status: ToolCallStatus::Running,
                            started_at: Utc::now(),
                            finished_at: None,
                        },
                    );
                    match previous {
                        Some(old) => {
                            let old_detail =
                                format!("{} -> {}", old.summary, old.station.short_label());
                            let log = self.activities.entry(agent_id).or_default();
                            if let Some(entry) = log
                                .iter_mut()
                                .rev()
                                .find(|e| e.kind == "TOOL" && e.detail == old_detail)
                            {
                                entry.detail = detail;
                                entry.station = Some(station);
                            } else {
                                self.push_activity(agent_id, "TOOL", detail, Some(station));
                            }
                        }
                        None => self.push_activity(agent_id, "TOOL", detail, Some(station)),
                    }
                }
                RuntimeEvent::ToolFinished {
                    agent_id,
                    call_id,
                    ok,
                    summary,
                    ..
                } => {
                    self.sim.record_tool_finished(agent_id, &call_id);
                    if let Some(calls) = self.in_flight_browser_tools.get_mut(&agent_id) {
                        calls.remove(&call_id);
                        if calls.is_empty() {
                            self.in_flight_browser_tools.remove(&agent_id);
                        }
                    }
                    if let Some(msgs) = self.messages.get_mut(&agent_id) {
                        if let Some(last) = msgs.iter_mut().rev().find(|m| m.streaming) {
                            if let Some(tc) =
                                last.tool_calls.iter_mut().rev().find(|t| t.id == call_id)
                            {
                                tc.status = if ok {
                                    ToolCallStatus::Completed
                                } else {
                                    ToolCallStatus::Failed
                                };
                                tc.finished_at = Some(Utc::now());
                            }
                        }
                    }
                    self.push_activity(
                        agent_id,
                        if ok { "TOOL OK" } else { "TOOL ERR" },
                        summary,
                        None,
                    );
                }
                RuntimeEvent::ToolDenied {
                    agent_id,
                    call_id,
                    reason,
                    ..
                } => {
                    self.sim.record_tool_finished(agent_id, &call_id);
                    let streaming = self
                        .messages
                        .get_mut(&agent_id)
                        .and_then(|msgs| msgs.iter_mut().rev().find(|m| m.streaming));
                    let call = streaming
                        .and_then(|m| m.tool_calls.iter_mut().rev().find(|t| t.id == call_id));
                    if let Some(call) = call {
                        call.status = ToolCallStatus::Blocked;
                        call.summary = format!("{}. {reason}", call.summary);
                        call.finished_at = Some(Utc::now());
                    }
                    self.push_activity(agent_id, "DENIED", reason, None);
                }
                RuntimeEvent::SubAgentSpawned {
                    agent_id,
                    key,
                    label,
                    kind,
                    background,
                    ..
                } => match self.sim.record_subagent_spawned(
                    agent_id,
                    key,
                    label.clone(),
                    kind,
                    background,
                ) {
                    None => self.push_activity(agent_id, "SUBAGENT", label, None),
                    Some(old_label) => {
                        if old_label != label {
                            let log = self.activities.entry(agent_id).or_default();
                            if let Some(entry) = log
                                .iter_mut()
                                .rev()
                                .find(|e| e.kind == "SUBAGENT" && e.detail == old_label)
                            {
                                entry.detail = label;
                            }
                        }
                    }
                },
                RuntimeEvent::PermissionBlocked {
                    agent_id,
                    reason,
                    pending_prompt,
                    ..
                } => {
                    self.dispatch_guard.note_blocked(agent_id);
                    self.sim.record_status_changed(agent_id, &AgentStatus::Idle);
                    if let Some(msgs) = self.messages.get_mut(&agent_id) {
                        if let Some(last) = msgs.iter_mut().rev().find(|m| m.streaming) {
                            if let Some(tc) = last.tool_calls.last_mut() {
                                tc.status = ToolCallStatus::Blocked;
                            }
                        }
                    }
                    self.push_activity(agent_id, "APPROVAL", reason.clone(), None);
                    let turn = self.agent_turns.entry(agent_id).or_default();
                    if !std::mem::replace(&mut turn.block_reported, true) {
                        self.note_entering_approval(agent_id, reason.clone());
                    }
                    let status = AgentStatus::NeedsApproval {
                        reason,
                        pending_prompt,
                    };
                    self.statuses.insert(agent_id, status);
                }
                RuntimeEvent::TurnCompleted {
                    agent_id,
                    final_text,
                    usage,
                    duration_secs,
                    is_workflow,
                    ..
                } => {
                    self.in_flight_browser_tools.remove(&agent_id);
                    self.sim.record_status_changed(agent_id, &AgentStatus::Idle);
                    let msg = self.ensure_streaming_assistant_message(agent_id);
                    if msg.content.trim().is_empty() {
                        msg.content = final_text;
                    }
                    msg.streaming = false;
                    for tc in &mut msg.tool_calls {
                        if tc.status == ToolCallStatus::Running {
                            tc.status = ToolCallStatus::Completed;
                            tc.finished_at = Some(Utc::now());
                        }
                    }
                    let msg_clone = msg.clone();
                    let _ = self.store.upsert_message(&msg_clone);

                    // Actions (overseers) and reports (workers): only from the
                    // text after the last tool call, and never from
                    // workflow-step turns. The executor enforces each kind's scope.
                    let offset = self.reply_offsets.remove(&agent_id).unwrap_or(0);
                    if !is_workflow {
                        let reply =
                            crate::overseer::actions::final_reply(&msg_clone.content, offset);
                        self.handle_overseer_reply(agent_id, reply);
                    }
                    let blocked = self.end_turn(agent_id).block_reported;
                    let origin = self.dispatch_guard.take_origin(agent_id);
                    // A worker finished a task its Lab Overseer sent: tell the LO.
                    if let Some(origin) = origin {
                        let sender_is_lab_lo = origin.sender.is_some_and(|s| {
                            self.agents.iter().any(|a| {
                                a.id == s
                                    && a.kind == crate::model::AgentKind::LabOverseer
                                    && self
                                        .agents
                                        .iter()
                                        .any(|w| w.id == agent_id && w.lab_id == a.lab_id)
                            })
                        });
                        if sender_is_lab_lo && blocked {
                            self.hold_blocked_task(agent_id, msg_clone.content.clone(), origin);
                        } else if sender_is_lab_lo {
                            self.note_watch_event(
                                agent_id,
                                WatchKind::TaskDone(msg_clone.content.clone()),
                                origin.depth,
                            );
                        }
                    }

                    self.record_usage(agent_id, &usage, duration_secs);

                    self.push_activity(
                        agent_id,
                        "DONE",
                        format!(
                            "Completed in {:.1}s ({} tok, {} tools)",
                            duration_secs,
                            usage.effective_total(),
                            usage.tool_calls
                        ),
                        None,
                    );
                }
                RuntimeEvent::TurnFailed {
                    agent_id,
                    error,
                    cli_started,
                    ..
                } => {
                    if cli_started {
                        self.touch_usage(agent_id);
                    }
                    self.in_flight_browser_tools.remove(&agent_id);
                    self.reply_offsets.remove(&agent_id);
                    let origin = self.dispatch_guard.take_origin(agent_id);
                    if self.end_turn(agent_id).was_stopped() {
                        self.report_user_stop(agent_id, origin);
                    } else if let Some(kind) = WatchKind::from_turn_error(&error) {
                        self.note_watch_event(agent_id, kind, origin.map_or(0, |o| o.depth));
                    }
                    self.sim.record_status_changed(agent_id, &AgentStatus::Idle);
                    self.close_streaming_message(agent_id);
                    let err_msg = ChatMessage::new(agent_id, MessageRole::System, error.clone());
                    let _ = self.store.upsert_message(&err_msg);
                    self.messages.entry(agent_id).or_default().push(err_msg);
                    self.push_activity(agent_id, "ERROR", error, None);
                }
                RuntimeEvent::DiscoveryUpdated {
                    agy_quota,
                    agy_models,
                    mcps,
                    claude_stats,
                } => {
                    if agy_quota.is_some() {
                        self.agy_quota = agy_quota;
                    }
                    if !agy_models.is_empty() {
                        self.agy_models = agy_models;
                    }
                    if !mcps.is_empty() {
                        let found = CapabilityCatalog {
                            mcp_servers: mcps
                                .iter()
                                .filter(|m| m.provider == Provider::Claude)
                                .map(|m| m.name.clone())
                                .collect(),
                            ..CapabilityCatalog::default()
                        };
                        let agy_found = AgyCapabilityCatalog {
                            mcp_servers: mcps
                                .iter()
                                .filter(|m| m.provider == Provider::Agy && m.transport != "plugin")
                                .map(|m| m.name.clone())
                                .collect(),
                            ..AgyCapabilityCatalog::default()
                        };
                        self.merge_capabilities(&found, &agy_found, None);
                        self.mcps = mcps;
                    }
                    if let Some(mut cs) = claude_stats {
                        let now = Utc::now();
                        self.claude_rate_limits.retain(|rl| !rl.is_expired(now));
                        cs.rate_limits = self.claude_rate_limits.clone();
                        self.claude_stats = Some(cs);
                    }
                }
                RuntimeEvent::ClaudeRateLimitUpdated(rl) => {
                    let now = Utc::now();
                    self.claude_rate_limits.retain(|existing| {
                        existing.window != rl.window && !existing.is_expired(now)
                    });
                    if !rl.is_expired(now) {
                        self.claude_rate_limits.push(rl);
                    }
                    if let Ok(json) = serde_json::to_string(&self.claude_rate_limits) {
                        let _ = self.store.set_setting("claude_rate_limits_json", &json);
                    }
                    if let Some(ref mut cs) = self.claude_stats {
                        cs.rate_limits = self.claude_rate_limits.clone();
                    }
                }
                RuntimeEvent::WorkflowRunUpdated(run) => {
                    let finished = run.status.is_terminal();
                    if let Some(existing) = self.runs.iter_mut().find(|r| r.id == run.id) {
                        *existing = run;
                    } else {
                        self.runs.insert(0, run);
                        self.runs.truncate(60);
                    }
                    if finished {
                        self.workflows = self.store.load_all_workflows().unwrap_or_default();
                    }
                }
                RuntimeEvent::HandoffPacketFired {
                    from_lab,
                    to_lab,
                    from_agent,
                    to_agent,
                    label,
                } => {
                    self.sim
                        .fire_packet(from_lab, to_lab, from_agent, to_agent, label);
                }
                RuntimeEvent::WorkflowTriggeredMessage {
                    agent_id,
                    prompt,
                    workflow_name,
                    origin_depth,
                    ..
                } => {
                    if origin_depth > 0 {
                        self.dispatch_guard.set_origin(
                            agent_id,
                            crate::overseer::guard::TaskOrigin {
                                sender: None,
                                depth: origin_depth,
                            },
                        );
                    }
                    let msg = ChatMessage::new(
                        agent_id,
                        MessageRole::WorkflowHandoff,
                        format!("[Workflow: {}]\n{}", workflow_name, prompt),
                    );
                    let _ = self.store.upsert_message(&msg);
                    self.messages.entry(agent_id).or_default().push(msg);
                }
                RuntimeEvent::LabGitStatusesUpdated(map) => {
                    self.git_statuses = map;
                }
                RuntimeEvent::FolderListed { lab_id, path, result } => {
                    if let Some((tree, _, _)) = &mut self.folder_panel {
                        tree.apply_listing(lab_id, &path, result);
                    }
                }
                RuntimeEvent::RevealFailed { path, message } => {
                    self.reveal_error = Some((path, message));
                }
                RuntimeEvent::SlashCommandsDiscovered {
                    agent_id,
                    provider,
                    commands,
                    from_cli,
                    scan_id,
                } => {
                    // Drop results for deleted agents, provider switches, and
                    // folder scans made stale by a lab/provider change meanwhile
                    // (even when a newer scan is already running).
                    let provider_matches = self
                        .agents
                        .iter()
                        .any(|a| a.id == agent_id && a.provider == provider);
                    let scan_current = match scan_id {
                        None => from_cli,
                        Some(id) => self.slash_scans.get(&agent_id) == Some(&id),
                    };
                    if !provider_matches || !scan_current {
                        continue;
                    }
                    let merged = self
                        .slash_catalogs
                        .get(&agent_id)
                        .cloned()
                        .unwrap_or_default()
                        .merged(&commands, from_cli);
                    self.slash_catalogs.insert(agent_id, merged);
                    // The CLI list has no descriptions; the folder scan has them.
                    if from_cli {
                        self.request_slash_scan(agent_id);
                    }
                }
                RuntimeEvent::CapabilitiesDiscovered {
                    found,
                    agy_found,
                    rule_mentions,
                } => self.merge_capabilities(&found, &agy_found, rule_mentions.as_ref()),
                RuntimeEvent::HermesTurnLost { agent_id, .. } => {
                    self.push_system_message(agent_id, HERMES_TURN_LOST.to_string());
                    self.push_activity(agent_id, "WARN", HERMES_TURN_LOST.to_string(), None);
                }
                RuntimeEvent::TurnWarning { agent_id, message } => {
                    self.push_system_message(agent_id, message.clone());
                    self.push_activity(agent_id, "WARN", message, None);
                }
                RuntimeEvent::AgyBrowserRegistered(res) => {
                    self.settings_panel_state.browser_register_in_flight = false;
                    let ok = res.is_ok();
                    self.settings_panel_state.browser_register_status = Some(res);
                    if ok {
                        self.runtime.send(RuntimeCommand::RefreshDiscovery);
                    }
                }
                RuntimeEvent::BrowserStatus(status) => {
                    self.browser_status = status;
                }
                RuntimeEvent::BrowserTargets(next_targets) => {
                    let newly_attributed = cdp::attribute_browser_targets(
                        &self.browser_targets,
                        &next_targets,
                        &self.in_flight_browser_tools,
                        &mut self.browser_target_owners,
                    );
                    self.browser_targets = next_targets;
                    for &agent_id in &self.open_agent_windows {
                        if let Some(win_state) = self.agent_window_states.get_mut(&agent_id) {
                            if !win_state.browser.follow_agent {
                                continue;
                            }
                            if let Some((owner_id, ref changed_tid)) = newly_attributed {
                                if owner_id == agent_id {
                                    win_state.browser.selected_target_id =
                                        Some(changed_tid.clone());
                                    win_state.browser.last_error = None;
                                    continue;
                                }
                            }
                            if win_state.browser.selected_target_id.is_none() {
                                if let Some(owned) = self.browser_targets.iter().rev().find(|t| {
                                    self.browser_target_owners.get(&t.target_id) == Some(&agent_id)
                                }) {
                                    win_state.browser.selected_target_id =
                                        Some(owned.target_id.clone());
                                    win_state.browser.last_error = None;
                                }
                            }
                        }
                    }
                    self.reconcile_browser_watcher();
                }
                RuntimeEvent::BrowserTargetClosed { target_id } => {
                    self.browser_target_owners.remove(&target_id);
                    for win_state in self.agent_window_states.values_mut() {
                        let matched_selected = win_state.browser.selected_target_id.as_deref()
                            == Some(target_id.as_str());
                        let matched_auto = win_state.active_tab == AgentTab::Browser
                            && win_state.browser.selected_target_id.is_none();
                        if matched_selected || matched_auto {
                            if matched_selected {
                                win_state.browser.selected_target_id = None;
                            }
                            win_state.browser.drop_texture();
                            win_state.browser.last_error = Some(
                                "Watched tab was closed. Pick another tab or wait for the agent to open one."
                                    .to_string(),
                            );
                        }
                    }
                    self.reconcile_browser_watcher();
                }
                RuntimeEvent::BrowserDecodeError { target_id, message } => {
                    if let Some(active_agent_id) = self.active_browser_watcher_agent {
                        if let Some(win_state) = self.agent_window_states.get_mut(&active_agent_id)
                        {
                            let matches_target = win_state.browser.selected_target_id.is_none()
                                || win_state.browser.selected_target_id.as_deref()
                                    == Some(target_id.as_str());
                            if matches_target {
                                win_state.browser.last_error = Some(message);
                            }
                        }
                    }
                }
            }
        }
        if let Some(frame) = self.runtime.take_latest_browser_frame() {
            if let Some(active_agent_id) = self.active_browser_watcher_agent {
                if self.open_agent_windows.contains(&active_agent_id) {
                    if let Some(win_state) = self.agent_window_states.get_mut(&active_agent_id) {
                        if win_state.active_tab == AgentTab::Browser {
                            let matches_target = win_state.browser.selected_target_id.is_none()
                                || win_state.browser.selected_target_id.as_deref()
                                    == Some(frame.target_id.as_str());
                            if matches_target {
                                win_state.browser.pending_image = Some(frame.image);
                                win_state.browser.last_url = frame.url;
                                win_state.browser.last_title = frame.title;
                                win_state.browser.last_error = None;
                            }
                        }
                    }
                }
            }
        }
    }

    fn ensure_streaming_assistant_message(&mut self, agent_id: Uuid) -> &mut ChatMessage {
        let list = self.messages.entry(agent_id).or_default();
        let needs_new = list
            .last()
            .map(|m| !(m.role == MessageRole::Assistant && m.streaming))
            .unwrap_or(true);
        if needs_new {
            let mut msg = ChatMessage::new(agent_id, MessageRole::Assistant, "");
            msg.streaming = true;
            list.push(msg);
        }
        list.last_mut().expect("message pushed")
    }

    pub(super) fn push_activity(
        &mut self,
        agent_id: Uuid,
        kind: &str,
        detail: String,
        station: Option<crate::model::StationKind>,
    ) {
        let now = Utc::now();
        if matches!(kind, "STATUS" | "APPROVAL") {
            self.status_times.insert(agent_id, now);
        }
        let log = self.activities.entry(agent_id).or_default();
        log.push(ActivityEntry {
            timestamp: now,
            kind: kind.to_string(),
            detail,
            station,
        });
        if log.len() > 150 {
            log.drain(0..(log.len() - 150));
        }
    }

    /// Queues one auto-watch event per blocked turn: a block is reported when
    /// it happens, not again when the turn ends.
    fn note_entering_approval(&mut self, agent_id: Uuid, reason: String) {
        let depth = self
            .interrupted_origin(agent_id)
            .map_or(0, |origin| origin.depth);
        self.note_watch_event(agent_id, WatchKind::NeedsApproval(reason), depth);
    }

    pub(super) fn close_streaming_message(&mut self, agent_id: Uuid) {
        let open = self
            .messages
            .get_mut(&agent_id)
            .and_then(|msgs| msgs.iter_mut().rev().find(|m| m.streaming));
        if let Some(msg) = open {
            msg.streaming = false;
            let _ = self.store.upsert_message(msg);
        }
    }

    pub(super) fn record_usage(&mut self, agent_id: Uuid, usage: &TurnUsage, duration_secs: f64) {
        self.usage_stats
            .entry(agent_id)
            .or_insert_with(|| AgentUsageStats::empty(agent_id))
            .record_turn(usage, duration_secs);
    }

    pub(super) fn touch_usage(&mut self, agent_id: Uuid) {
        self.usage_stats
            .entry(agent_id)
            .or_insert_with(|| AgentUsageStats::empty(agent_id))
            .touch();
    }

    pub(super) fn record_compaction(&mut self, agent_id: Uuid, after: Option<u64>) {
        if let Some(stats) = self.usage_stats.get_mut(&agent_id) {
            stats.last_context_tokens = after.unwrap_or(0);
        }
    }

    fn settle_turn_status(&mut self, agent_id: Uuid, status: AgentStatus) -> AgentStatus {
        if status.is_busy() {
            return status;
        }
        let turn = self.agent_turns.entry(agent_id).or_default();
        let stopped = turn.was_stopped();
        let block_reported = std::mem::take(&mut turn.block_reported);
        let AgentStatus::NeedsApproval { reason, .. } = &status else {
            self.close_blocked_task(agent_id);
            self.dispatch_guard.forget_blocked(agent_id);
            return status;
        };
        if stopped {
            self.report_user_stop(agent_id, self.interrupted_origin(agent_id));
            return AgentStatus::Idle;
        }
        let already_dismissed =
            block_reported && self.statuses.get(&agent_id) == Some(&AgentStatus::Idle);
        if already_dismissed {
            self.dismiss_approval(agent_id);
            return AgentStatus::Idle;
        }
        if !block_reported {
            self.note_entering_approval(agent_id, reason.clone());
        }
        status
    }

    pub(super) fn push_system_message(&mut self, agent_id: Uuid, text: String) {
        let msg = ChatMessage::new(agent_id, MessageRole::System, text);
        let _ = self.store.upsert_message(&msg);
        self.messages.entry(agent_id).or_default().push(msg);
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::Instant;

    use crate::app::AgentLabApp;
    use crate::db::Store;
    use crate::model::{AgentConfig, AgentKind, Lab, Provider, ToolCallStatus};
    use crate::overseer::watch::{Readiness, AUTO_WATCH_DEBOUNCE};
    use crate::runtime::{RuntimeEvent, RuntimeHandle, TurnId};

    #[test]
    fn workflow_triggered_message_sets_dispatch_guard_depth_and_propagates_on_failure() {
        let store = Store::open_in_memory().unwrap();
        let lab = Lab::new("Backend", PathBuf::from("/tmp/backend"), [0.0, 0.0]);
        let mut lo = AgentConfig::new(lab.id, "Backend LO", "Coordinator", Provider::Claude);
        lo.kind = AgentKind::LabOverseer;
        let worker = AgentConfig::new(lab.id, "Builder", "Engineer", Provider::Claude);
        store.upsert_lab(&lab).unwrap();
        store.upsert_agent(&lo).unwrap();
        store.upsert_agent(&worker).unwrap();
        store.set_auto_watch_default(true).unwrap();

        let (runtime, event_tx) = RuntimeHandle::for_test();
        let mut app = AgentLabApp::new(store, runtime, false, PathBuf::from("/tmp/overseer-ev"));
        let turn_id = TurnId::fresh();

        event_tx
            .send(RuntimeEvent::WorkflowTriggeredMessage {
                agent_id: worker.id,
                turn_id,
                prompt: "run checks".to_string(),
                workflow_name: "CheckFlow".to_string(),
                origin_depth: 5,
            })
            .unwrap();
        app.drain_runtime_events();
        assert_eq!(app.dispatch_guard.depth(worker.id), 5);

        event_tx
            .send(RuntimeEvent::TurnFailed {
                agent_id: worker.id,
                turn_id,
                error: "process crashed".to_string(),
                cli_started: true,
            })
            .unwrap();
        app.drain_runtime_events();
        let due = app.auto_watch.take_due(
            Instant::now() + AUTO_WATCH_DEBOUNCE + std::time::Duration::from_secs(1),
            |_| Readiness::Ready,
        );
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].depth, 5);
    }

    #[test]
    fn a_denied_command_is_marked_on_its_call_and_waits_for_nobody() {
        let store = Store::open_in_memory().unwrap();
        let lab = Lab::new("Local", PathBuf::from("/tmp/denied"), [0.0, 0.0]);
        let agent = AgentConfig::new(lab.id, "Hera", "Engineer", Provider::Hermes);
        store.upsert_lab(&lab).unwrap();
        store.upsert_agent(&agent).unwrap();
        let (runtime, event_tx) = RuntimeHandle::for_test();
        let mut app = AgentLabApp::new(store, runtime, false, PathBuf::from("/tmp/overseer-dn"));
        app.send_prompt_to_agent(agent.id, "clean up".to_string());
        let turn_id = app.turn(agent.id).id;
        let tool = |call_id: &str| RuntimeEvent::ToolStarted {
            agent_id: agent.id,
            turn_id,
            call_id: call_id.to_string(),
            tool_name: "terminal".to_string(),
            summary: format!("terminal: {call_id}"),
            station: crate::model::StationKind::ToolTerminal,
        };
        event_tx.send(tool("first")).unwrap();
        event_tx.send(tool("second")).unwrap();
        event_tx
            .send(RuntimeEvent::ToolDenied {
                agent_id: agent.id,
                turn_id,
                call_id: "first".to_string(),
                reason: "BLOCKED: dangerous".to_string(),
            })
            .unwrap();
        app.drain_runtime_events();

        let calls = &app.messages[&agent.id].last().unwrap().tool_calls;
        assert_eq!(calls[0].status, ToolCallStatus::Blocked);
        assert!(calls[0].summary.contains("BLOCKED: dangerous"));
        assert_eq!(calls[1].status, ToolCallStatus::Running);
        assert!(!app.waits_for_approval(agent.id));
    }

    #[test]
    fn reveal_failed_event_sets_reveal_error() {
        let store = Store::open_in_memory().unwrap();
        let lab = Lab::new("Local", PathBuf::from("/tmp/reveal"), [0.0, 0.0]);
        store.upsert_lab(&lab).unwrap();
        let (runtime, event_tx) = RuntimeHandle::for_test();
        let mut app = AgentLabApp::new(store, runtime, false, PathBuf::from("/tmp/overseer-rv"));
        let path = PathBuf::from("/tmp/missing folder");
        event_tx
            .send(RuntimeEvent::RevealFailed {
                path: path.clone(),
                message: "folder vanished".to_string(),
            })
            .unwrap();
        app.drain_runtime_events();
        assert_eq!(
            app.reveal_error,
            Some((path, "folder vanished".to_string()))
        );
    }
}
