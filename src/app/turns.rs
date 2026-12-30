use std::collections::HashMap;
use uuid::Uuid;

use super::{agy_persona_step, log_db, sends_prompt_unchanged, AgentLabApp};
use crate::model::{
    AgentStatus, BrowserAccess, ChatMessage, Lab, MessageRole, PermissionMode, TaskSession,
};
use crate::overseer::guard::TaskOrigin;
use crate::runtime::scheduler::resolve_linked_dirs;
use crate::runtime::{RuntimeCommand, RuntimeEvent, TurnId, TurnRequest};

#[derive(Debug, Default, Clone, Copy)]
pub(super) struct AgentTurn {
    pub(super) id: TurnId,
    pub(super) running: bool,
    pub(super) block_reported: bool,
    pub(super) stopped_through: TurnId,
    pub(super) session_reset_through: TurnId,
}

impl AgentTurn {
    pub(super) fn was_stopped(&self) -> bool {
        self.id <= self.stopped_through
    }
}

impl AgentLabApp {
    /// A user prompt from the chat: a fresh chain (depth 0, no sender).
    pub(super) fn send_prompt_to_agent(&mut self, agent_id: Uuid, prompt: String) {
        self.start_turn(agent_id, prompt, None, TaskOrigin::USER);
    }

    pub(super) fn approve_once(&mut self, agent_id: Uuid) {
        let Some(AgentStatus::NeedsApproval { pending_prompt, .. }) = self.statuses.get(&agent_id)
        else {
            return;
        };
        if pending_prompt.trim().is_empty() {
            return;
        }
        let prompt = pending_prompt.clone();
        if self.dispatch_guard.origin(agent_id).is_some() {
            self.push_system_message(
                agent_id,
                "Not sent: the blocked turn is still running. \
                 Approve again when it ends."
                    .to_string(),
            );
            return;
        }
        let origin = self
            .dispatch_guard
            .blocked_origin(agent_id)
            .unwrap_or(TaskOrigin::USER);
        let held = self.blocked_tasks.remove(&agent_id);
        self.start_turn(agent_id, prompt, Some(PermissionMode::Auto), origin);
        if self.dispatch_guard.origin(agent_id).is_some() {
            self.statuses.insert(agent_id, AgentStatus::Thinking);
        } else if let Some(task) = held {
            self.blocked_tasks.insert(agent_id, task);
        }
    }

    /// Records the user message and sends a headless turn. `origin` says who
    /// started it (user, overseer dispatch, auto-watch) for the loop guard.
    pub(super) fn start_turn(
        &mut self,
        agent_id: Uuid,
        prompt: String,
        permission_override: Option<PermissionMode>,
        origin: TaskOrigin,
    ) {
        self.start_turn_inner(agent_id, prompt, permission_override, origin, None);
    }

    pub(super) fn start_task_turn(
        &mut self,
        agent_id: Uuid,
        prompt: String,
        origin: TaskOrigin,
        task_session: Option<TaskSession>,
    ) {
        self.start_turn_inner(agent_id, prompt, None, origin, task_session);
    }

    fn start_turn_inner(
        &mut self,
        agent_id: Uuid,
        prompt: String,
        permission_override: Option<PermissionMode>,
        origin: TaskOrigin,
        task_session: Option<TaskSession>,
    ) {
        let Some(agent) = self.agents.iter().find(|a| a.id == agent_id).cloned() else {
            return;
        };
        let Some(lab) = self.labs.iter().find(|l| l.id == agent.lab_id).cloned() else {
            return;
        };
        if self.terminal_live(agent_id) {
            self.push_system_message(
                agent_id,
                "Not sent: this agent has an interactive terminal session open. \
                 Stop the terminal first."
                    .to_string(),
            );
            return;
        }

        let user_msg = ChatMessage::new(agent_id, MessageRole::User, prompt.clone());
        let _ = self.store.upsert_message(&user_msg);
        self.messages.entry(agent_id).or_default().push(user_msg);
        let turn_id = TurnId::fresh();
        self.begin_turn(agent_id, turn_id);
        self.dispatch_guard.set_origin(agent_id, origin);

        let labs_map: HashMap<Uuid, Lab> = self.labs.iter().map(|l| (l.id, l.clone())).collect();
        let linked_dirs = resolve_linked_dirs(lab.id, &labs_map, &self.links);

        // Overseers see feedback on their last actions and a fresh snapshot
        // before the request; the stored chat message keeps the raw prompt.
        // The knowledge pack rides on a per-turn copy of the system prompt.
        let mut agent = agent;
        // A slash command must reach the CLI first in the prompt or it is not
        // expanded, so it goes out unchanged; pending feedback waits for the
        // next normal turn, and `agy` skips its persona/reminder prefix too.
        let catalog = self.slash_catalogs.get(&agent_id);
        let raw_prompt = sends_prompt_unchanged(&agent, &prompt, catalog);
        let user_prompt = prompt.clone();
        let prompt = if raw_prompt {
            prompt
        } else if agent.is_overseer() {
            let feedback = self
                .pending_feedback
                .remove(&agent_id)
                .unwrap_or_default()
                .join("\n");
            let snapshot = self.overseer_snapshot(&agent);
            crate::overseer::knowledge::compose_overseer_prompt(&feedback, &snapshot, &prompt)
        } else {
            // A worker sees the result of its last report (e.g. rejected
            // because its Lab has no overseer) before the request.
            let feedback = self
                .pending_feedback
                .remove(&agent_id)
                .unwrap_or_default()
                .join("\n");
            if feedback.trim().is_empty() {
                prompt
            } else {
                format!("[Agent Lab feedback]\n{}\n\n{prompt}", feedback.trim())
            }
        };
        let worker_ctx =
            crate::overseer::knowledge::WorkerContext::for_agent(&agent, &self.labs, &self.agents);
        let worker_reminder = worker_ctx
            .as_ref()
            .map(crate::overseer::knowledge::worker_reminder);
        let memories = self.memories_for(agent_id);
        agent.system_prompt = crate::overseer::knowledge::effective_system_prompt(
            &agent,
            &self.custom_presets,
            worker_ctx.as_ref(),
            memories,
        );
        let behavior_reminder =
            crate::overseer::knowledge::active_behavior_reminder(&agent, &self.custom_presets);
        let has_session = agent.session_id.as_deref().is_some_and(|s| !s.is_empty());
        let force_system_prompt = if agent.provider == crate::model::Provider::Agy {
            let was_pending = self.agy_persona_pending.contains(&agent_id);
            let (force, pending) = agy_persona_step(
                raw_prompt,
                has_session,
                !agent.system_prompt.trim().is_empty(),
                was_pending,
            );
            if pending != was_pending {
                self.set_agy_persona_pending(agent_id, pending);
            }
            force
        } else {
            false
        };

        let browser_mcp = (agent.browser_access == BrowserAccess::Attach)
            .then(|| self.app_settings.browser_mcp_raw());
        let capability_limits = self.capabilities.limits_for(&agent);

        self.runtime.send(RuntimeCommand::SendPrompt {
            req: Box::new(TurnRequest {
                turn_id,
                agent,
                lab,
                linked_dirs,
                prompt,
                user_prompt,
                permission_override,
                timeout_secs: None,
                is_workflow: false,
                behavior_reminder,
                worker_reminder,
                raw_prompt,
                force_system_prompt,
                auto_compact_window: None,
                browser_mcp,
                capability_limits,
                agy_profile_dir: None,
                task_session,
                hermes: None,
            }),
        });
    }

    pub(super) fn switch_permission_mode(&mut self, agent_id: Uuid, mode: PermissionMode) {
        if let Some(a) = self.agents.iter_mut().find(|a| a.id == agent_id) {
            a.permission_mode = mode;
            log_db("save agent", self.store.upsert_agent(a));
        }
        self.dismiss_approval(agent_id);
    }

    pub(super) fn dismiss_approval(&mut self, agent_id: Uuid) {
        self.statuses.insert(agent_id, AgentStatus::Idle);
        self.close_blocked_task(agent_id);
        if !self.turn_is_running(agent_id) {
            self.dispatch_guard.forget_blocked(agent_id);
        }
    }

    pub(super) fn turn(&self, agent_id: Uuid) -> AgentTurn {
        self.agent_turns.get(&agent_id).copied().unwrap_or_default()
    }

    pub(super) fn turn_is_running(&self, agent_id: Uuid) -> bool {
        let turn = self.turn(agent_id);
        turn.running || turn.block_reported
    }

    pub(super) fn begin_turn(&mut self, agent_id: Uuid, id: TurnId) {
        let last = self.turn(agent_id);
        if self.turn_is_running(agent_id) && last.was_stopped() {
            self.report_user_stop(agent_id, self.interrupted_origin(agent_id));
        }
        self.close_blocked_task(agent_id);
        self.dispatch_guard.take_origin(agent_id);
        self.dispatch_guard.forget_blocked(agent_id);
        self.close_streaming_message(agent_id);
        self.reply_offsets.remove(&agent_id);
        self.in_flight_browser_tools.remove(&agent_id);
        self.sim.record_status_changed(agent_id, &AgentStatus::Idle);
        let turn = AgentTurn {
            id,
            running: true,
            block_reported: false,
            ..last
        };
        self.agent_turns.insert(agent_id, turn);
    }

    pub(super) fn follow_turn(&mut self, agent_id: Uuid, id: TurnId) -> bool {
        let current = self.turn(agent_id).id;
        if id > current {
            self.begin_turn(agent_id, id);
        }
        id >= current
    }

    pub(super) fn count_replaced_turn(&mut self, ev: &RuntimeEvent) {
        match ev {
            RuntimeEvent::TurnCompleted {
                agent_id,
                usage,
                duration_secs,
                ..
            } => self.record_usage(*agent_id, usage, *duration_secs),
            RuntimeEvent::SessionCompacted {
                agent_id, after, ..
            } => self.record_compaction(*agent_id, *after),
            RuntimeEvent::TurnFailed {
                agent_id,
                cli_started: true,
                ..
            } => self.touch_usage(*agent_id),
            _ => {}
        }
    }

    pub(super) fn end_turn(&mut self, agent_id: Uuid) -> AgentTurn {
        let turn = self.agent_turns.entry(agent_id).or_default();
        turn.running = false;
        *turn
    }

    fn clear_session(&mut self, agent_id: Uuid) {
        if let Some(a) = self.agents.iter_mut().find(|a| a.id == agent_id) {
            a.session_id = None;
        }
        log_db(
            "clear agent session",
            self.store.update_agent_session(agent_id, None),
        );
    }

    pub(super) fn reset_session(&mut self, agent_id: Uuid) {
        let through = TurnId::fresh();
        self.runtime
            .send(RuntimeCommand::ResetSession { agent_id, through });
        self.clear_session(agent_id);
        let turn = self.agent_turns.entry(agent_id).or_default();
        turn.session_reset_through = through;
        turn.stopped_through = through;
        if !self.turn_is_running(agent_id) {
            self.dismiss_approval(agent_id);
        }
    }

    /// Starts one folder scan of an agent's skills and commands.
    pub(super) fn request_slash_scan(&mut self, agent_id: Uuid) {
        if self.slash_scans.contains_key(&agent_id) {
            return;
        }
        let Some(agent) = self.agents.iter().find(|a| a.id == agent_id) else {
            return;
        };
        let Some(lab) = self.labs.iter().find(|l| l.id == agent.lab_id) else {
            return;
        };
        self.last_slash_scan_id += 1;
        let scan_id = self.last_slash_scan_id;
        self.slash_scans.insert(agent_id, scan_id);
        self.runtime.send(RuntimeCommand::ScanSlashCommands {
            agent_id,
            provider: agent.provider,
            lab_root: lab.root_path.clone(),
            scan_id,
        });
    }

    /// Updates the persona-owed flag in memory and in the store.
    pub(super) fn set_agy_persona_pending(&mut self, agent_id: Uuid, pending: bool) {
        if pending {
            self.agy_persona_pending.insert(agent_id);
        } else {
            self.agy_persona_pending.remove(&agent_id);
        }
        log_db(
            "save agy persona flag",
            self.store.set_agy_persona_pending(agent_id, pending),
        );
    }
}
