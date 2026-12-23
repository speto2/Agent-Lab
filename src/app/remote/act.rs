use chrono::Utc;
use uuid::Uuid;

use super::save_devices;
use crate::app::AgentLabApp;
use crate::model::{AgentStatus, PermissionMode};
use crate::overseer::log::ActionStatus;
use crate::remote::auth::{find_device, CodeCheck, PairedDevice, Secret};
use crate::remote::{PermissionChoice, Refusal, RemoteAction, RemoteCommand, RemoteReply};
use crate::runtime::RuntimeCommand;

fn outcome_text(status: &ActionStatus) -> String {
    match status {
        ActionStatus::Applied(m) => format!("Applied: {m}"),
        ActionStatus::Pending(m) => format!("Still pending: {m}"),
        ActionStatus::Rejected(m) => format!("Rejected: {m}"),
    }
}

impl AgentLabApp {
    pub(super) fn run_remote_command(&mut self, command: &RemoteCommand) -> RemoteReply {
        let result = match command {
            RemoteCommand::Ping => Ok(RemoteReply::Pong),
            RemoteCommand::Pair { code, device } => self.pair_remote_device(code, device),
            RemoteCommand::Authorized { token, action } => self.run_remote_action(token, action),
        };
        result.unwrap_or_else(RemoteReply::Refused)
    }

    fn pair_remote_device(&mut self, code: &Secret, name: &str) -> Result<RemoteReply, Refusal> {
        let now = Utc::now();
        let pairing = self.remote.pairing.as_mut().ok_or(Refusal::WrongCode)?;
        match pairing.check(code, now) {
            CodeCheck::Accepted => {}
            CodeCheck::Wrong => return Err(Refusal::WrongCode),
            CodeCheck::TooManyAttempts => return Err(Refusal::TooManyAttempts),
        }
        let (device, token) = PairedDevice::pair(name, now);
        let mut devices = self.remote.devices.borrow().clone();
        devices.push(device);
        if let Err(e) = save_devices(&self.store, &devices) {
            tracing::error!("Failed to save a paired device: {e}");
            return Err(Refusal::DeviceNotSaved);
        }
        self.remote.devices.send_replace(devices);
        self.remote.pairing = None;
        self.remote.device_error = None;
        tracing::info!("A remote device was paired");
        Ok(RemoteReply::Paired { token })
    }

    fn run_remote_action(
        &mut self,
        token: &Secret,
        action: &RemoteAction,
    ) -> Result<RemoteReply, Refusal> {
        let device = find_device(&self.remote.devices.borrow(), token)
            .map(|d| d.name.clone())
            .ok_or(Refusal::NotPaired)?;
        match action {
            RemoteAction::Overview { seen } => Ok(self.remote_overview(seen.as_deref())),
            RemoteAction::Messages { agent_id, seen } => {
                self.remote_messages(*agent_id, seen.as_deref())
            }
            RemoteAction::Send { agent_id, text } => {
                self.start_remote_turn(*agent_id, text.expose(), None)?;
                self.audit_remote(*agent_id, &device, "sent a message");
                Ok(RemoteReply::Done("Sent".to_string()))
            }
            RemoteAction::Stop { agent_id } => {
                self.require_agent(*agent_id)?;
                self.runtime.send(RuntimeCommand::CancelAgent {
                    agent_id: *agent_id,
                });
                self.audit_remote(*agent_id, &device, "stopped the turn");
                Ok(RemoteReply::Done("Stop requested".to_string()))
            }
            RemoteAction::ResolveAction { action_id, approve } => {
                self.resolve_remote_action(*action_id, *approve, &device)
            }
            RemoteAction::ResolvePermission {
                agent_id,
                choice,
                block,
            } => self.resolve_remote_permission(*agent_id, *choice, block, &device),
        }
    }

    fn require_agent(&self, agent_id: Uuid) -> Result<(), Refusal> {
        self.agents
            .iter()
            .find(|a| a.id == agent_id)
            .filter(|a| self.labs.iter().any(|l| l.id == a.lab_id))
            .map(|_| ())
            .ok_or(Refusal::UnknownAgent)
    }

    fn start_remote_turn(
        &mut self,
        agent_id: Uuid,
        text: &str,
        permission_override: Option<PermissionMode>,
    ) -> Result<(), Refusal> {
        self.require_agent(agent_id)?;
        if text.trim().is_empty() {
            return Err(Refusal::EmptyMessage);
        }
        if self.terminal_blocks_turns(agent_id) {
            return Err(Refusal::TerminalOpen);
        }
        let turn_requested = self.dispatch_guard.origin(agent_id).is_some();
        if turn_requested || self.statuses.get(&agent_id).is_some_and(|s| s.is_busy()) {
            return Err(Refusal::AgentBusy);
        }
        self.send_prompt_to_agent(agent_id, text.trim().to_string(), permission_override);
        self.statuses.insert(agent_id, AgentStatus::Thinking);
        Ok(())
    }

    fn resolve_remote_action(
        &mut self,
        action_id: Uuid,
        approve: bool,
        device: &str,
    ) -> Result<RemoteReply, Refusal> {
        let entry = self
            .action_log
            .iter()
            .find(|e| e.id == action_id)
            .ok_or(Refusal::UnknownAction)?;
        if !entry.is_pending() {
            return Err(Refusal::AlreadyResolved(outcome_text(&entry.status)));
        }
        let actor = entry.actor;
        let what = format!(
            "{} {}",
            if approve { "approved" } else { "rejected" },
            entry.action.describe()
        );
        self.resolve_pending_action(action_id, approve);
        self.audit_remote(actor, device, &what);
        let outcome = self
            .action_log
            .iter()
            .find(|e| e.id == action_id)
            .map_or_else(|| "Resolved".to_string(), |e| outcome_text(&e.status));
        Ok(RemoteReply::Done(outcome))
    }

    fn resolve_remote_permission(
        &mut self,
        agent_id: Uuid,
        choice: PermissionChoice,
        block: &str,
        device: &str,
    ) -> Result<RemoteReply, Refusal> {
        self.require_agent(agent_id)?;
        let Some(AgentStatus::NeedsApproval {
            reason,
            pending_prompt,
        }) = self.statuses.get(&agent_id)
        else {
            return Err(Refusal::StaleRequest);
        };
        if block != self.permission_block_id(agent_id, reason, pending_prompt) {
            return Err(Refusal::StaleRequest);
        }
        let (what, outcome) = match choice {
            PermissionChoice::Once => {
                let prompt = pending_prompt.clone();
                if prompt.trim().is_empty() {
                    return Err(Refusal::NothingToResend);
                }
                self.start_remote_turn(agent_id, &prompt, Some(PermissionMode::Auto))?;
                ("allowed a blocked request once", "Running once in Auto")
            }
            PermissionChoice::Switch => {
                self.switch_permission_mode(agent_id, PermissionMode::Auto);
                ("switched the agent to Auto", "Switched to Auto")
            }
            PermissionChoice::Dismiss => {
                self.dismiss_approval(agent_id);
                ("dismissed a blocked request", "Dismissed")
            }
        };
        self.audit_remote(agent_id, device, what);
        Ok(RemoteReply::Done(outcome.to_string()))
    }

    fn audit_remote(&mut self, agent_id: Uuid, device: &str, what: &str) {
        if self.require_agent(agent_id).is_ok() {
            self.push_activity(agent_id, "REMOTE", format!("{device} {what}"), None);
        }
    }
}
