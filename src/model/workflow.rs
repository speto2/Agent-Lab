use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::model::PermissionMode;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum WorkflowTrigger {
    Manual,
    Interval { minutes: u32 },
    Cron { expression: String },
}

impl WorkflowTrigger {
    pub fn label(&self) -> String {
        match self {
            WorkflowTrigger::Manual => "Manual".to_string(),
            WorkflowTrigger::Interval { minutes } => format!("Every {}m", minutes),
            WorkflowTrigger::Cron { expression } => format!("Cron ({})", expression),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WorkflowStep {
    pub id: Uuid,
    pub order: usize,
    pub agent_id: Uuid,
    pub prompt_template: String,
    pub permission_override: Option<PermissionMode>,
    pub timeout_secs: u64,
    pub continue_on_error: bool,
}

impl WorkflowStep {
    pub fn new(order: usize, agent_id: Uuid, prompt_template: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4(),
            order,
            agent_id,
            prompt_template: prompt_template.into(),
            permission_override: None,
            timeout_secs: 300,
            continue_on_error: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Workflow {
    pub id: Uuid,
    pub name: String,
    pub description: String,
    /// Lab this workflow belongs to. `None` means unassigned (shown in the
    /// global Workflows list instead of under a Lab in the sidebar).
    #[serde(default)]
    pub lab_id: Option<Uuid>,
    pub enabled: bool,
    pub trigger: WorkflowTrigger,
    pub steps: Vec<WorkflowStep>,
    pub last_run_at: Option<DateTime<Utc>>,
    pub next_run_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

impl Workflow {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4(),
            name: name.into(),
            description: String::new(),
            lab_id: None,
            enabled: false,
            trigger: WorkflowTrigger::Manual,
            steps: Vec::new(),
            last_run_at: None,
            next_run_at: None,
            created_at: Utc::now(),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum RunStatus {
    Queued,
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

impl RunStatus {
    pub fn label(&self) -> &'static str {
        match self {
            RunStatus::Queued => "Queued",
            RunStatus::Running => "Running",
            RunStatus::Succeeded => "Succeeded",
            RunStatus::Failed => "Failed",
            RunStatus::Cancelled => "Cancelled",
        }
    }

    pub fn is_terminal(&self) -> bool {
        matches!(
            self,
            RunStatus::Succeeded | RunStatus::Failed | RunStatus::Cancelled
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StepRun {
    pub step_id: Uuid,
    pub agent_id: Uuid,
    pub order: usize,
    pub status: RunStatus,
    pub rendered_prompt: String,
    pub output: String,
    pub error: Option<String>,
    pub tokens_used: u64,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WorkflowRun {
    pub id: Uuid,
    pub workflow_id: Uuid,
    pub workflow_name: String,
    pub trigger_source: String,
    pub initial_input: String,
    pub status: RunStatus,
    pub step_runs: Vec<StepRun>,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
}
