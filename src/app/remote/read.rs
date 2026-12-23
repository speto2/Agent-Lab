use std::cmp::Reverse;

use chrono::{DateTime, Duration, Utc};
use uuid::Uuid;

use crate::app::AgentLabApp;
use crate::model::{AgentConfig, AgentStatus, RunStatus, WorkflowRun};
use crate::overseer::log::{pending_count, ActionLogEntry, ActionStatus, REJECTED_BY_USER};
use crate::remote::auth::sha256_hex;
use crate::remote::view::{
    last_messages, messages_version, overview_version, AgentView, MessageView, Overview, Stall,
    StallReason,
};
use crate::remote::{Refusal, RemoteReply};

const STALL_HISTORY_HOURS: i64 = 24;

impl AgentLabApp {
    pub(super) fn permission_block_id(&self, agent_id: Uuid, reason: &str, prompt: &str) -> String {
        let since = self
            .status_changed_at(agent_id)
            .map(|at| at.to_rfc3339())
            .unwrap_or_default();
        sha256_hex(&[&since, reason, prompt])
    }

    fn status_changed_at(&self, agent_id: Uuid) -> Option<DateTime<Utc>> {
        self.activities
            .get(&agent_id)?
            .iter()
            .rev()
            .find(|e| e.kind == "STATUS" || e.kind == "APPROVAL")
            .map(|e| e.timestamp)
    }

    pub(super) fn remote_overview(&self, seen: Option<&str>) -> RemoteReply {
        let overview = Overview {
            agents: self.agents.iter().map(|a| self.agent_view(a)).collect(),
            stalls: self.stalls(Utc::now()),
        };
        let version = overview_version(&overview);
        if seen == Some(version.as_str()) {
            RemoteReply::Unchanged
        } else {
            RemoteReply::Overview { version, overview }
        }
    }

    pub(super) fn remote_messages(
        &self,
        agent_id: Uuid,
        seen: Option<&str>,
    ) -> Result<RemoteReply, Refusal> {
        if !self.agents.iter().any(|a| a.id == agent_id) {
            return Err(Refusal::UnknownAgent);
        }
        let messages = self.messages.get(&agent_id).map_or(&[][..], Vec::as_slice);
        let version = messages_version(messages);
        if seen == Some(version.as_str()) {
            return Ok(RemoteReply::Unchanged);
        }
        Ok(RemoteReply::Messages {
            version,
            messages: last_messages(messages)
                .iter()
                .map(MessageView::from)
                .collect(),
        })
    }

    fn agent_view(&self, agent: &AgentConfig) -> AgentView {
        let status = self.statuses.get(&agent.id).unwrap_or(&AgentStatus::Idle);
        let pending = pending_count(&self.action_log, Some(agent.id));
        AgentView {
            id: agent.id,
            name: agent.name.clone(),
            kind: agent.kind.label(),
            lab_id: agent.lab_id,
            lab: self
                .labs
                .iter()
                .find(|l| l.id == agent.lab_id)
                .map(|l| l.name.clone())
                .unwrap_or_default(),
            provider: agent.provider.label(),
            status: status.short_text(),
            busy: status.is_busy(),
            terminal_open: self.terminal_blocks_turns(agent.id),
            attention: status.attention(pending).map(|a| a.pill_label()),
        }
    }

    fn stalls(&self, now: DateTime<Utc>) -> Vec<Stall> {
        let since = now - Duration::hours(STALL_HISTORY_HOURS);
        let mut stalls: Vec<Stall> = self
            .agents
            .iter()
            .filter_map(|a| self.status_stall(a))
            .chain(
                self.action_log
                    .iter()
                    .filter_map(|e| self.action_stall(e, since)),
            )
            .chain(self.runs.iter().filter_map(|r| self.run_stall(r, since)))
            .collect();
        stalls.sort_by_key(|s| Reverse(s.at.unwrap_or(DateTime::<Utc>::MAX_UTC)));
        stalls
    }

    fn status_stall(&self, agent: &AgentConfig) -> Option<Stall> {
        let reason = match self.statuses.get(&agent.id)? {
            AgentStatus::NeedsApproval {
                reason,
                pending_prompt,
            } => StallReason::PermissionBlock {
                message: reason.clone(),
                prompt: pending_prompt.clone(),
                block: self.permission_block_id(agent.id, reason, pending_prompt),
            },
            AgentStatus::Error(message) => StallReason::AgentError {
                message: message.clone(),
            },
            AgentStatus::Idle | AgentStatus::Thinking | AgentStatus::RunningTool { .. } => {
                return None
            }
        };
        Some(Stall {
            at: self.status_changed_at(agent.id),
            agent_id: Some(agent.id),
            agent: agent.name.clone(),
            reason,
        })
    }

    fn action_stall(&self, entry: &ActionLogEntry, since: DateTime<Utc>) -> Option<Stall> {
        let action = entry.action.describe();
        let reason = match &entry.status {
            ActionStatus::Pending(message) => StallReason::PendingAction {
                action_id: entry.id,
                action,
                message: message.clone(),
            },
            ActionStatus::Rejected(message) if entry.at >= since && message != REJECTED_BY_USER => {
                StallReason::RejectedAction {
                    action,
                    message: message.clone(),
                }
            }
            ActionStatus::Rejected(_) | ActionStatus::Applied(_) => return None,
        };
        Some(Stall {
            at: Some(entry.at),
            agent_id: Some(entry.actor),
            agent: self.agent_name(entry.actor),
            reason,
        })
    }

    fn run_stall(&self, run: &WorkflowRun, since: DateTime<Utc>) -> Option<Stall> {
        let at = run.finished_at.unwrap_or(run.started_at);
        if run.status != RunStatus::Failed || at < since {
            return None;
        }
        let step = run.step_runs.iter().find(|s| s.status == RunStatus::Failed);
        let agent_id = step
            .map(|s| s.agent_id)
            .filter(|id| self.agents.iter().any(|a| a.id == *id));
        Some(Stall {
            at: Some(at),
            agent_id,
            agent: agent_id.map(|id| self.agent_name(id)).unwrap_or_default(),
            reason: StallReason::FailedRun {
                workflow: run.workflow_name.clone(),
                message: step
                    .and_then(|s| s.error.clone())
                    .unwrap_or_else(|| "No error was recorded".to_string()),
            },
        })
    }
}
