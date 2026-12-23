use std::collections::HashSet;
use std::time::Instant;
use uuid::Uuid;

use super::AgentLabApp;
use crate::model::{AgentConfig, AgentStatus, MemoryEntry};
use crate::runtime::RuntimeCommand;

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
                } => {
                    let from_name = self.agent_name(from);
                    self.start_turn(
                        to,
                        format!("[Task from {from_name}]\n{prompt}"),
                        None,
                        crate::overseer::guard::TaskOrigin {
                            sender: Some(from),
                            depth,
                        },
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
                    let lab_name = self
                        .agents
                        .iter()
                        .find(|a| a.id == from)
                        .and_then(|a| self.labs.iter().find(|l| l.id == a.lab_id))
                        .map(|l| l.name.clone())
                        .unwrap_or_default();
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
            links: &self.links,
            workflows: &self.workflows,
            messages: &self.messages,
            scheduler_enabled: self.scheduler_enabled,
            theme_name: &self.theme_config.preset_name,
            auto_watch_default: self.auto_watch_default,
            custom_presets: &self.custom_presets,
            memory: self.memories_for(agent.id),
            memory_auto_prune: agent.memory_auto_prune,
        };
        if agent.kind == crate::model::AgentKind::EnvOverseer {
            build_env_snapshot(&input)
        } else {
            build_lab_snapshot(agent.lab_id, &input)
        }
    }

    /// Queues a worker event for its Lab's overseer when that Lab watches.
    pub(super) fn note_watch_event(
        &mut self,
        agent_id: Uuid,
        kind: crate::overseer::watch::WatchKind,
        depth: u8,
    ) {
        use crate::overseer::watch::{should_watch, WatchEvent};
        let Some(agent) = self.agents.iter().find(|a| a.id == agent_id) else {
            return;
        };
        let Some(lab) = self.labs.iter().find(|l| l.id == agent.lab_id) else {
            return;
        };
        if !should_watch(lab, agent, self.auto_watch_default) {
            return;
        }
        let has_lo = self
            .agents
            .iter()
            .any(|a| a.lab_id == lab.id && a.kind == crate::model::AgentKind::LabOverseer);
        if !has_lo {
            return;
        }
        let event = WatchEvent {
            agent_id,
            agent_name: agent.name.clone(),
            kind,
            depth,
        };
        self.auto_watch.record(lab.id, event, Instant::now());
    }

    /// Starts one overseer turn for each Lab whose auto-watch window closed.
    pub(super) fn poll_auto_watch(&mut self, now: Instant) {
        use crate::overseer::watch::{compose_watch_prompt, Readiness};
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
