use std::collections::HashSet;
use std::time::Instant;
use uuid::Uuid;

use super::AgentLabApp;
use crate::model::{AgentConfig, AgentKind, AgentStatus, MemoryEntry};
use crate::overseer::guard::TaskOrigin;
use crate::overseer::watch::{
    should_watch, BlockedTask, WatchEvent, WatchKind, STOPPED_BY_USER, UNAPPROVED_REMINDER,
    WORKER_DELETED,
};
use crate::runtime::{RuntimeCommand, TurnId};

impl AgentLabApp {
    /// Runs `f` on the executor's view of the app state.
    fn with_overseer_world<R>(
        &mut self,
        f: impl FnOnce(
            &mut crate::overseer::executor::OverseerWorld<'_>,
            &mut crate::overseer::guard::DispatchGuard,
        ) -> R,
    ) -> R {
        let live_terminals: HashSet<Uuid> = self
            .terminals
            .iter()
            .filter(|(_, t)| !t.has_exited())
            .map(|(id, _)| *id)
            .collect();
        let mut world = crate::overseer::executor::OverseerWorld {
            store: &self.store,
            labs: &mut self.labs,
            agents: &mut self.agents,
            links: &mut self.links,
            workflows: &mut self.workflows,
            statuses: &self.statuses,
            live_terminals: &live_terminals,
            scheduler_enabled: &mut self.scheduler_enabled,
            auto_watch_default: &mut self.auto_watch_default,
            theme: &mut self.theme_config,
            custom_presets: &self.custom_presets,
            profiles: &self.capabilities.profiles,
        };
        f(&mut world, &mut self.dispatch_guard)
    }

    /// Approves (re-validates and applies) or rejects a pending overseer action.
    pub(super) fn resolve_pending_action(&mut self, entry_id: Uuid, approve: bool) {
        use crate::overseer::executor::{execute_action, ActionOutcome};
        use crate::overseer::log::{target_of, ActionStatus, REJECTED_BY_USER};
        let Some(idx) = self
            .action_log
            .iter()
            .position(|e| e.id == entry_id && e.is_pending())
        else {
            return;
        };
        let entry = self.action_log[idx].clone();
        let (outcome, effects) = if approve {
            // The target may have changed or gone since the action was queued.
            self.with_overseer_world(|world, guard| {
                execute_action(
                    world,
                    guard,
                    entry.actor,
                    &entry.action,
                    true,
                    Instant::now(),
                )
            })
        } else {
            (
                ActionOutcome::Rejected(REJECTED_BY_USER.to_string()),
                Vec::new(),
            )
        };
        let line = match &outcome {
            ActionOutcome::Applied(m) => {
                format!("APPROVED AND APPLIED {}: {m}", entry.action.describe())
            }
            ActionOutcome::Rejected(m) => format!("REJECTED {}: {m}", entry.action.describe()),
            ActionOutcome::Pending(m) => format!("STILL PENDING {}: {m}", entry.action.describe()),
        };
        if let Some(e) = self.action_log.iter_mut().find(|e| e.id == entry_id) {
            e.status = ActionStatus::from(outcome);
            e.target = target_of(&effects);
        }
        if self.agents.iter().any(|a| a.id == entry.actor) {
            self.push_system_message(entry.actor, line.clone());
            self.pending_feedback
                .entry(entry.actor)
                .or_default()
                .push(line);
        }
        self.apply_overseer_effects(effects);
    }

    /// Parses and applies the actions in an agent's final reply (an overseer's
    /// actions or a worker's report), logs them, queues feedback for its next
    /// turn and carries out the effects.
    pub(super) fn handle_overseer_reply(&mut self, actor: Uuid, final_reply: &str) {
        use crate::overseer::executor::process_reply;
        use crate::overseer::log::{push_entries, ActionLogEntry};
        let report = self.with_overseer_world(|world, guard| {
            process_reply(world, guard, actor, final_reply, Instant::now())
        });
        if report.results.is_empty() && report.parse_errors.is_empty() {
            return;
        }
        let lines = report.feedback_lines();
        let heading = if self.agents.iter().any(|a| a.id == actor && a.is_overseer()) {
            "Overseer actions"
        } else {
            "Agent Lab actions"
        };
        self.push_system_message(actor, format!("{heading}:\n- {}", lines.join("\n- ")));
        self.pending_feedback
            .entry(actor)
            .or_default()
            .extend(lines);
        let entries: Vec<ActionLogEntry> = report
            .results
            .iter()
            .map(|(a, o)| ActionLogEntry::new(actor, a.clone(), o.clone().into(), &report.effects))
            .collect();
        push_entries(&mut self.action_log, entries);
        self.apply_overseer_effects(report.effects);
    }

    /// Carries out executor effects that need the app (runtime, sim, memory).
    fn apply_overseer_effects(&mut self, effects: Vec<crate::overseer::executor::Effect>) {
        use crate::overseer::executor::Effect;
        for effect in effects {
            match effect {
                Effect::Dispatch {
                    from,
                    to,
                    prompt,
                    depth,
                    session,
                } => {
                    let from_name = self.agent_name(from);
                    self.start_task_turn(
                        to,
                        format!("[Task from {from_name}]\n{prompt}"),
                        crate::overseer::guard::TaskOrigin {
                            sender: Some(from),
                            depth,
                        },
                        session,
                    );
                }
                Effect::Packet {
                    from_lab,
                    to_lab,
                    from_agent,
                    to_agent,
                    label,
                } => self
                    .sim
                    .fire_packet(from_lab, to_lab, from_agent, to_agent, label),
                Effect::Report {
                    from,
                    to,
                    summary,
                    depth,
                } => {
                    let from_name = self.agent_name(from);
                    let lab_name = self.lab_name_of(from);
                    let text = format!("REPORT from {from_name} (Lab {lab_name}): {summary}");
                    self.push_system_message(to, text.clone());
                    self.pending_feedback.entry(to).or_default().push(text);
                    // A worker's report wakes its Lab Overseer when auto-watch
                    // is on; otherwise the LO reads it on its next turn.
                    let to_lo = self
                        .agents
                        .iter()
                        .any(|a| a.id == to && a.kind == crate::model::AgentKind::LabOverseer);
                    if to_lo {
                        self.note_watch_event(
                            from,
                            crate::overseer::watch::WatchKind::WorkerReport(summary),
                            depth,
                        );
                    }
                }
                Effect::TriggerWorkflow { workflow_id, input } => {
                    self.runtime.send(RuntimeCommand::TriggerWorkflow {
                        workflow_id,
                        initial_input: input,
                        trigger_source: "Overseer".to_string(),
                    });
                }
                Effect::SchedulerChanged(v) => {
                    self.runtime.send(RuntimeCommand::SetSchedulerEnabled(v));
                }
                Effect::ThemeChanged => {
                    self.theme_dirty = true;
                    self.theme_reapply = true;
                }
                Effect::LabCreated(_) => self.runtime.send(RuntimeCommand::RefreshGitStatuses),
                Effect::LabRemoved(id) => self.forget_lab(id),
                Effect::AgentCreated(id) => {
                    self.statuses.insert(id, AgentStatus::Idle);
                    self.messages.entry(id).or_default();
                }
                Effect::AgentEdited(id) => {
                    // An open Config draft is now stale; re-take it on next open.
                    if let Some(st) = self.agent_window_states.get_mut(&id) {
                        st.config_draft = None;
                        st.config_baseline = None;
                    }
                    let needs_cleanup = self.agents.iter().find(|a| a.id == id).is_some_and(|a| {
                        a.provider != crate::model::Provider::Agy
                            || a.capability_profile_id.is_none()
                    });
                    if needs_cleanup && !self.turn_is_running(id) && !self.terminal_live(id) {
                        crate::runtime::capabilities::remove_agy_profile_dir(
                            &self.agy_profile_root,
                            id,
                        );
                    }
                }
                Effect::AgentRemoved(id) => self.forget_agent(id),
                Effect::MemoryChanged(id) => self.reload_agent_memories(id),
            }
        }
    }

    pub(super) fn reload_agent_memories(&mut self, agent_id: Uuid) {
        match self.store.list_memories(agent_id) {
            Ok(list) => {
                if list.is_empty() {
                    self.agent_memories.remove(&agent_id);
                } else {
                    self.agent_memories.insert(agent_id, list);
                }
            }
            Err(e) => tracing::error!(%agent_id, "Failed to reload agent memories: {e}"),
        }
    }

    pub(super) fn memories_for(&self, agent_id: Uuid) -> &[MemoryEntry] {
        self.agent_memories
            .get(&agent_id)
            .map(|v| v.as_slice())
            .unwrap_or(&[])
    }

    /// Snapshot an overseer sees at the start of a turn.
    pub(super) fn overseer_snapshot(&self, agent: &AgentConfig) -> String {
        use crate::overseer::snapshot::{build_env_snapshot, build_lab_snapshot, SnapshotInput};
        let input = SnapshotInput {
            labs: &self.labs,
            agents: &self.agents,
            statuses: &self.statuses,
            usage_stats: &self.usage_stats,
            links: &self.links,
            workflows: &self.workflows,
            messages: &self.messages,
            scheduler_enabled: self.scheduler_enabled,
            theme_name: &self.theme_config.preset_name,
            auto_watch_default: self.auto_watch_default,
            custom_presets: &self.custom_presets,
            profiles: &self.capabilities.profiles,
            memory: self.memories_for(agent.id),
            memory_auto_prune: agent.memory_auto_prune,
        };
        if agent.kind == crate::model::AgentKind::EnvOverseer {
            build_env_snapshot(&input)
        } else {
            build_lab_snapshot(agent.lab_id, &input)
        }
    }

    fn watched_worker(&self, agent_id: Uuid) -> Option<&AgentConfig> {
        let agent = self.agents.iter().find(|a| a.id == agent_id)?;
        let lab = self.labs.iter().find(|l| l.id == agent.lab_id)?;
        let has_overseer = self
            .agents
            .iter()
            .any(|a| a.lab_id == lab.id && a.kind == AgentKind::LabOverseer);
        (has_overseer && should_watch(lab, agent, self.auto_watch_default)).then_some(agent)
    }

    /// Queues a worker event for its Lab's overseer when that Lab watches.
    pub(super) fn note_watch_event(&mut self, agent_id: Uuid, kind: WatchKind, depth: u8) {
        let Some(agent) = self.watched_worker(agent_id) else {
            return;
        };
        let lab_id = agent.lab_id;
        let event = WatchEvent {
            agent_id,
            agent_name: agent.name.clone(),
            kind,
            depth,
        };
        self.auto_watch.record(lab_id, event, Instant::now());
    }

    pub(super) fn hold_blocked_task(&mut self, agent_id: Uuid, reply: String, origin: TaskOrigin) {
        if self.watched_worker(agent_id).is_none() {
            return;
        }
        let task = BlockedTask {
            reply,
            depth: origin.depth,
            remind_at: Some(Instant::now() + UNAPPROVED_REMINDER),
        };
        self.blocked_tasks.insert(agent_id, task);
    }

    pub(super) fn close_blocked_task(&mut self, agent_id: Uuid) {
        if let Some(task) = self.blocked_tasks.remove(&agent_id) {
            self.note_watch_event(
                agent_id,
                WatchKind::BlockedTaskClosed(task.reply),
                task.depth,
            );
        }
    }

    pub(super) fn interrupted_origin(&self, agent_id: Uuid) -> Option<TaskOrigin> {
        self.dispatch_guard
            .origin(agent_id)
            .or_else(|| self.dispatch_guard.blocked_origin(agent_id))
    }

    pub(super) fn waits_for_approval(&self, agent_id: Uuid) -> bool {
        matches!(
            self.statuses.get(&agent_id),
            Some(AgentStatus::NeedsApproval { .. })
        )
    }

    pub(super) fn stop_agent(&mut self, agent_id: Uuid) {
        let through = TurnId::fresh();
        self.runtime
            .send(RuntimeCommand::CancelAgent { agent_id, through });
        self.agent_turns
            .entry(agent_id)
            .or_default()
            .stopped_through = through;
        if !self.turn_is_running(agent_id) && self.waits_for_approval(agent_id) {
            self.report_user_stop(agent_id, self.interrupted_origin(agent_id));
            self.statuses.insert(agent_id, AgentStatus::Idle);
        }
    }

    pub(super) fn report_user_stop(&mut self, agent_id: Uuid, origin: Option<TaskOrigin>) {
        let origin = origin.unwrap_or(TaskOrigin::USER);
        self.blocked_tasks.remove(&agent_id);
        self.dispatch_guard.forget_blocked(agent_id);
        self.note_watch_event(agent_id, WatchKind::StoppedByUser, origin.depth);
        self.tell_env_overseer(agent_id, origin, "STOPPED", STOPPED_BY_USER);
    }

    fn tell_env_overseer(&mut self, agent_id: Uuid, origin: TaskOrigin, label: &str, what: &str) {
        let env_overseer = origin.sender.filter(|sender| {
            self.agents
                .iter()
                .any(|a| a.id == *sender && a.kind == AgentKind::EnvOverseer)
        });
        if let Some(env_overseer) = env_overseer {
            let name = self.agent_name(agent_id);
            let lab = self.lab_name_of(agent_id);
            let text = format!("{label}: {name} (Lab {lab}) {what}");
            self.push_system_message(env_overseer, text.clone());
            self.pending_feedback
                .entry(env_overseer)
                .or_default()
                .push(text);
        }
    }

    pub(super) fn report_worker_deleted(&mut self, agent_id: Uuid) {
        self.auto_watch.forget_agent(agent_id);
        if self.turn_is_running(agent_id) || self.waits_for_approval(agent_id) {
            let origin = self
                .interrupted_origin(agent_id)
                .unwrap_or(TaskOrigin::USER);
            self.note_watch_event(agent_id, WatchKind::WorkerDeleted, origin.depth);
            self.tell_env_overseer(agent_id, origin, "DELETED", WORKER_DELETED);
        }
    }

    fn lab_name_of(&self, agent_id: Uuid) -> String {
        self.agents
            .iter()
            .find(|a| a.id == agent_id)
            .and_then(|a| self.labs.iter().find(|l| l.id == a.lab_id))
            .map(|l| l.name.clone())
            .unwrap_or_default()
    }

    fn remind_blocked_tasks(&mut self, now: Instant) {
        let due: Vec<(Uuid, String, u8)> = self
            .blocked_tasks
            .iter_mut()
            .filter(|(_, task)| task.remind_at.is_some_and(|at| at <= now))
            .map(|(id, task)| {
                task.remind_at = None;
                (*id, task.reply.clone(), task.depth)
            })
            .collect();
        for (agent_id, reply, depth) in due {
            self.note_watch_event(agent_id, WatchKind::BlockedTaskWaiting(reply), depth);
        }
    }

    /// Starts one overseer turn for each Lab whose auto-watch window closed.
    pub(super) fn poll_auto_watch(&mut self, now: Instant) {
        use crate::overseer::watch::{compose_watch_prompt, Readiness};
        self.remind_blocked_tasks(now);
        if self.auto_watch.is_empty() {
            return;
        }
        let mut watch = std::mem::take(&mut self.auto_watch);
        let batches = watch.take_due(now, |lab_id| {
            let Some(lab) = self.labs.iter().find(|l| l.id == lab_id) else {
                return Readiness::Drop;
            };
            if !lab.effective_auto_watch(self.auto_watch_default) {
                return Readiness::Drop;
            }
            let Some(lo) = self
                .agents
                .iter()
                .find(|a| a.lab_id == lab_id && a.kind == crate::model::AgentKind::LabOverseer)
            else {
                return Readiness::Drop;
            };
            let busy = self
                .statuses
                .get(&lo.id)
                .is_some_and(|s| s.is_busy() || matches!(s, AgentStatus::NeedsApproval { .. }));
            let terminal_open = self.terminals.get(&lo.id).is_some_and(|t| !t.has_exited());
            if busy || terminal_open {
                Readiness::Wait
            } else {
                Readiness::Ready
            }
        });
        self.auto_watch = watch;
        for batch in batches {
            let Some(lo_id) = self
                .agents
                .iter()
                .find(|a| {
                    a.lab_id == batch.lab_id && a.kind == crate::model::AgentKind::LabOverseer
                })
                .map(|a| a.id)
            else {
                continue;
            };
            let origin = crate::overseer::guard::TaskOrigin {
                sender: None,
                depth: batch.depth.max(1),
            };
            self.start_turn(lo_id, compose_watch_prompt(&batch), None, origin);
        }
    }

    /// Creates the default Lab Overseer of a newly created Lab.
    pub(super) fn create_lab_overseer(
        &mut self,
        lab_id: Uuid,
        provider: crate::model::Provider,
        role_id: Option<String>,
        role_label: String,
        personality_id: Option<String>,
    ) {
        let mut lo = AgentConfig::new_lab_overseer(lab_id, provider);
        lo.role_id = role_id;
        lo.role = role_label;
        lo.personality_id = personality_id;
        match self.store.upsert_agent(&lo) {
            Ok(()) => {
                self.statuses.insert(lo.id, AgentStatus::Idle);
                self.messages.insert(lo.id, Vec::new());
                self.agents.push(lo);
            }
            Err(e) => tracing::error!(%lab_id, "Failed to create Lab Overseer: {e}"),
        }
    }
}
