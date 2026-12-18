use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::model::StationKind;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum MessageRole {
    User,
    Assistant,
    System,
    WorkflowHandoff,
}

impl MessageRole {
    pub fn label(&self) -> &'static str {
        match self {
            MessageRole::User => "You",
            MessageRole::Assistant => "Agent",
            MessageRole::System => "System",
            MessageRole::WorkflowHandoff => "Workflow Handoff",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum ToolCallStatus {
    Running,
    Completed,
    Failed,
    Blocked,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ToolCallRecord {
    pub id: String,
    pub name: String,
    pub summary: String,
    pub station: StationKind,
    pub status: ToolCallStatus,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ChatMessage {
    pub id: Uuid,
    pub agent_id: Uuid,
    pub role: MessageRole,
    pub content: String,
    pub tool_calls: Vec<ToolCallRecord>,
    pub timestamp: DateTime<Utc>,
    #[serde(default)]
    pub streaming: bool,
}

impl ChatMessage {
    pub fn new(agent_id: Uuid, role: MessageRole, content: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4(),
            agent_id,
            role,
            content: content.into(),
            tool_calls: Vec::new(),
            timestamp: Utc::now(),
            streaming: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActivityEntry {
    pub timestamp: DateTime<Utc>,
    pub kind: String,
    pub detail: String,
    pub station: Option<StationKind>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivityChipKind {
    Tool,
    Skill,
    Mcp,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ActivityChip {
    pub call_id: String,
    pub label: String,
    pub kind: ActivityChipKind,
    /// Station the tool call resolved to; drives the live usage edge on the canvas.
    pub station: StationKind,
    pub active: bool,
    /// `WorldSim::elapsed` timestamp of last start/finish for smooth fade-out.
    pub last_touched: f32,
}
