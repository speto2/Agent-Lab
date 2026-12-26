//! The `agentlab-actions` protocol: action types and the lenient block parser.

use crate::model::TaskSession;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Info string of the fenced code blocks overseers use for actions.
pub const ACTIONS_FENCE: &str = "agentlab-actions";

/// Workflow trigger as written in a `CreateWorkflow` action.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum TriggerSpec {
    Manual,
    Interval { minutes: u32 },
    Cron { expression: String },
}

/// One workflow step in a `CreateWorkflow` action.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StepSpec {
    pub agent: String,
    pub prompt: String,
}

/// An action an overseer asks Agent Lab to perform. Lab, agent and workflow
/// references are names or ids, resolved by the executor.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "action")]
pub enum OverseerAction {
    CreateLab {
        name: String,
        root_path: PathBuf,
        #[serde(default)]
        lo_provider: Option<String>,
    },
    EditLab {
        lab: String,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        notes: Option<String>,
        #[serde(default)]
        accent_color: Option<[u8; 3]>,
    },
    DeleteLab {
        lab: String,
    },
    CreateAgent {
        lab: String,
        name: String,
        #[serde(default)]
        role: Option<String>,
        #[serde(default)]
        personality: Option<String>,
        #[serde(default)]
        provider: Option<String>,
        #[serde(default)]
        model: Option<String>,
        #[serde(default)]
        permission_mode: Option<String>,
        #[serde(default)]
        effort: Option<String>,
        #[serde(default)]
        system_prompt: Option<String>,
        #[serde(default)]
        profile: Option<String>,
    },
    EditAgent {
        agent: String,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        role: Option<String>,
        #[serde(default)]
        personality: Option<String>,
        #[serde(default)]
        provider: Option<String>,
        #[serde(default)]
        model: Option<String>,
        #[serde(default)]
        permission_mode: Option<String>,
        #[serde(default)]
        effort: Option<String>,
        #[serde(default)]
        system_prompt: Option<String>,
        #[serde(default)]
        profile: Option<String>,
    },
    DeleteAgent {
        agent: String,
    },
    LinkLabs {
        from: String,
        to: String,
        #[serde(default)]
        label: Option<String>,
        #[serde(default)]
        share_workspace_dir: Option<bool>,
    },
    UnlinkLabs {
        from: String,
        to: String,
    },
    SendTask {
        target: String,
        prompt: String,
        #[serde(default)]
        session: Option<TaskSession>,
    },
    CreateWorkflow {
        name: String,
        #[serde(default)]
        lab: Option<String>,
        #[serde(default)]
        trigger: Option<TriggerSpec>,
        steps: Vec<StepSpec>,
        #[serde(default)]
        enabled: Option<bool>,
    },
    TriggerWorkflow {
        workflow: String,
        #[serde(default)]
        input: Option<String>,
    },
    SetScheduler {
        enabled: bool,
    },
    SetTheme {
        preset: String,
    },
    SetAutoWatch {
        #[serde(default)]
        lab: Option<String>,
        #[serde(default)]
        value: Option<bool>,
    },
    Remember {
        note: String,
    },
    ForgetMemory {
        ids: Vec<i64>,
    },
    ReplaceMemory {
        id: i64,
        note: String,
    },
    ReportToOverseer {
        summary: String,
    },
}

impl OverseerAction {
    pub fn name(&self) -> &'static str {
        match self {
            OverseerAction::CreateLab { .. } => "CreateLab",
            OverseerAction::EditLab { .. } => "EditLab",
            OverseerAction::DeleteLab { .. } => "DeleteLab",
            OverseerAction::CreateAgent { .. } => "CreateAgent",
            OverseerAction::EditAgent { .. } => "EditAgent",
            OverseerAction::DeleteAgent { .. } => "DeleteAgent",
            OverseerAction::LinkLabs { .. } => "LinkLabs",
            OverseerAction::UnlinkLabs { .. } => "UnlinkLabs",
            OverseerAction::SendTask { .. } => "SendTask",
            OverseerAction::CreateWorkflow { .. } => "CreateWorkflow",
            OverseerAction::TriggerWorkflow { .. } => "TriggerWorkflow",
            OverseerAction::SetScheduler { .. } => "SetScheduler",
            OverseerAction::SetTheme { .. } => "SetTheme",
            OverseerAction::SetAutoWatch { .. } => "SetAutoWatch",
            OverseerAction::Remember { .. } => "Remember",
            OverseerAction::ForgetMemory { .. } => "ForgetMemory",
            OverseerAction::ReplaceMemory { .. } => "ReplaceMemory",
            OverseerAction::ReportToOverseer { .. } => "ReportToOverseer",
        }
    }

    /// Short human description, e.g. `SendTask -> Builder`.
    pub fn describe(&self) -> String {
        let subject = match self {
            OverseerAction::CreateLab { name, .. } => name.clone(),
            OverseerAction::EditLab { lab, .. } | OverseerAction::DeleteLab { lab } => lab.clone(),
            OverseerAction::CreateAgent { lab, name, .. } => format!("{name} in {lab}"),
            OverseerAction::EditAgent { agent, .. } | OverseerAction::DeleteAgent { agent } => {
                agent.clone()
            }
            OverseerAction::LinkLabs { from, to, .. } | OverseerAction::UnlinkLabs { from, to } => {
                format!("{from} -> {to}")
            }
            OverseerAction::SendTask { target, .. } => format!("-> {target}"),
            OverseerAction::CreateWorkflow { name, .. } => name.clone(),
            OverseerAction::TriggerWorkflow { workflow, .. } => workflow.clone(),
            OverseerAction::SetScheduler { enabled } => {
                if *enabled { "on" } else { "off" }.to_string()
            }
            OverseerAction::SetTheme { preset } => preset.clone(),
            OverseerAction::SetAutoWatch { lab, value } => format!(
                "{} = {}",
                lab.as_deref().unwrap_or("global"),
                match value {
                    Some(true) => "on",
                    Some(false) => "off",
                    None => "default",
                }
            ),
            OverseerAction::Remember { .. } => "note".to_string(),
            OverseerAction::ForgetMemory { ids } => {
                let list: Vec<String> = ids.iter().map(|id| format!("#{id}")).collect();
                list.join(", ")
            }
            OverseerAction::ReplaceMemory { id, .. } => format!("#{id}"),
            OverseerAction::ReportToOverseer { .. } => "report".to_string(),
        };
        format!("{} {}", self.name(), subject)
    }
}

/// The text of the final reply: everything after byte `offset` (where the last
/// tool call of the turn started), clamped to the text and a char boundary.
pub fn final_reply(text: &str, offset: usize) -> &str {
    let mut start = offset.min(text.len());
    while !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}

/// Parses every ```` ```agentlab-actions ```` block in `text`. A block holds one
/// JSON object or an array of them. Bad JSON, unknown actions, missing fields
/// and unclosed blocks become error strings; the parser never panics, and one
/// bad array item does not drop the others.
pub fn parse_actions(text: &str) -> (Vec<OverseerAction>, Vec<String>) {
    let mut actions = Vec::new();
    let mut errors = Vec::new();
    let mut lines = text.lines().peekable();
    let mut block_no = 0usize;
    while let Some(line) = lines.next() {
        let trimmed = line.trim_start();
        let Some(info) = trimmed.strip_prefix("```") else {
            continue;
        };
        if info.trim() != ACTIONS_FENCE {
            // Skip over another fenced block so its body is never read as ours.
            for inner in lines.by_ref() {
                if inner.trim() == "```" {
                    break;
                }
            }
            continue;
        }
        block_no += 1;
        let mut body = String::new();
        let mut closed = false;
        for inner in lines.by_ref() {
            if inner.trim() == "```" {
                closed = true;
                break;
            }
            body.push_str(inner);
            body.push('\n');
        }
        if !closed {
            errors.push(format!("action block {block_no}: not closed with ```"));
            continue;
        }
        let value: serde_json::Value = match serde_json::from_str(&body) {
            Ok(v) => v,
            Err(e) => {
                errors.push(format!("action block {block_no}: invalid JSON: {e}"));
                continue;
            }
        };
        let items = match value {
            serde_json::Value::Array(items) => items,
            obj @ serde_json::Value::Object(_) => vec![obj],
            _ => {
                errors.push(format!(
                    "action block {block_no}: expected a JSON object or array"
                ));
                continue;
            }
        };
        for (i, item) in items.into_iter().enumerate() {
            match serde_json::from_value::<OverseerAction>(item) {
                Ok(a) => actions.push(a),
                Err(e) => errors.push(format!("action block {block_no}, item {}: {e}", i + 1)),
            }
        }
    }
    (actions, errors)
}
