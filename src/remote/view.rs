use std::hash::{DefaultHasher, Hash, Hasher};

use chrono::{DateTime, Utc};
use serde::Serialize;
use uuid::Uuid;

use crate::model::{ChatMessage, MessageRole, ToolCallStatus};

pub const MESSAGE_LIMIT: usize = 50;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct Overview {
    pub agents: Vec<AgentView>,
    pub stalls: Vec<Stall>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct AgentView {
    pub id: Uuid,
    pub name: String,
    pub kind: &'static str,
    pub lab_id: Uuid,
    pub lab: String,
    pub provider: &'static str,
    pub status: String,
    pub busy: bool,
    pub terminal_open: bool,
    pub attention: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct Stall {
    pub at: Option<DateTime<Utc>>,
    pub agent_id: Option<Uuid>,
    pub agent: String,
    #[serde(flatten)]
    pub reason: StallReason,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StallReason {
    PermissionBlock {
        message: String,
        prompt: String,
        block: String,
    },
    AgentError {
        message: String,
    },
    PendingAction {
        action_id: Uuid,
        action: String,
        message: String,
    },
    RejectedAction {
        action: String,
        message: String,
    },
    FailedRun {
        workflow: String,
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MessageView {
    pub id: Uuid,
    pub role: MessageRole,
    pub text: String,
    pub at: DateTime<Utc>,
    pub streaming: bool,
    pub tools: Vec<ToolView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ToolView {
    pub summary: String,
    pub status: ToolCallStatus,
}

impl From<&ChatMessage> for MessageView {
    fn from(message: &ChatMessage) -> Self {
        Self {
            id: message.id,
            role: message.role,
            text: message.content.clone(),
            at: message.timestamp,
            streaming: message.streaming,
            tools: message
                .tool_calls
                .iter()
                .map(|call| ToolView {
                    summary: if call.summary.is_empty() {
                        call.name.clone()
                    } else {
                        call.summary.clone()
                    },
                    status: call.status,
                })
                .collect(),
        }
    }
}

pub fn overview_version(overview: &Overview) -> String {
    let mut hasher = DefaultHasher::new();
    overview.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

pub fn last_messages(messages: &[ChatMessage]) -> &[ChatMessage] {
    &messages[messages.len().saturating_sub(MESSAGE_LIMIT)..]
}

pub fn messages_version(messages: &[ChatMessage]) -> String {
    let mut hasher = DefaultHasher::new();
    messages.len().hash(&mut hasher);
    for message in last_messages(messages) {
        message.id.hash(&mut hasher);
        message.content.hash(&mut hasher);
        message.streaming.hash(&mut hasher);
        for call in &message.tool_calls {
            call.id.hash(&mut hasher);
            call.name.hash(&mut hasher);
            call.summary.hash(&mut hasher);
            std::mem::discriminant(&call.status).hash(&mut hasher);
        }
    }
    format!("{:016x}", hasher.finish())
}
