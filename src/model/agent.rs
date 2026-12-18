use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use uuid::Uuid;

use crate::model::{
    BehaviorPreset, StationKind, DEFAULT_OVERSEER_PERSONALITY_ID, DEFAULT_OVERSEER_ROLE_ID,
};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum Provider {
    Agy,
    Claude,
}

impl Provider {
    pub fn label(&self) -> &'static str {
        match self {
            Provider::Agy => "Antigravity (agy)",
            Provider::Claude => "Claude Code (claude)",
        }
    }

    pub fn short_badge(&self) -> &'static str {
        match self {
            Provider::Agy => "AGY",
            Provider::Claude => "CLAUDE",
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Provider::Agy => "agy",
            Provider::Claude => "claude",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s.to_lowercase().as_str() {
            "claude" | "claude-code" => Provider::Claude,
            _ => Provider::Agy,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum PermissionMode {
    Plan,
    AcceptEdits,
    Auto,
    Sandbox,
    Bypass,
}

impl PermissionMode {
    pub const ALL: [PermissionMode; 5] = [
        PermissionMode::Plan,
        PermissionMode::AcceptEdits,
        PermissionMode::Auto,
        PermissionMode::Sandbox,
        PermissionMode::Bypass,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            PermissionMode::Plan => "Plan (Read-Only)",
            PermissionMode::AcceptEdits => "Accept Edits",
            PermissionMode::Auto => "Auto (Workflow)",
            PermissionMode::Sandbox => "Sandbox",
            PermissionMode::Bypass => "Bypass All",
        }
    }

    pub fn short_label(&self) -> &'static str {
        match self {
            PermissionMode::Plan => "PLAN",
            PermissionMode::AcceptEdits => "EDITS",
            PermissionMode::Auto => "AUTO",
            PermissionMode::Sandbox => "SANDBOX",
            PermissionMode::Bypass => "BYPASS",
        }
    }

    pub fn description(&self) -> &'static str {
        match self {
            PermissionMode::Plan => "Read-only planning & inspection; no file edits or commands.",
            PermissionMode::AcceptEdits => "Default for interactive chat: auto-accepts workspace edits, prompts/blocks risky actions.",
            PermissionMode::Auto => "Autonomous execution suitable for trusted unattended workflows.",
            PermissionMode::Sandbox => "Autonomous, but shell commands run inside the CLI's OS sandbox (agy --sandbox; claude sandbox.enabled).",
            PermissionMode::Bypass => "Skips all CLI permission checks (--dangerously-skip-permissions). Use with care.",
        }
    }

    pub fn is_elevated(&self) -> bool {
        matches!(self, PermissionMode::Bypass)
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            PermissionMode::Plan => "plan",
            PermissionMode::AcceptEdits => "accept_edits",
            PermissionMode::Auto => "auto",
            PermissionMode::Sandbox => "sandbox",
            PermissionMode::Bypass => "bypass",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s {
            "plan" => PermissionMode::Plan,
            "auto" => PermissionMode::Auto,
            "sandbox" => PermissionMode::Sandbox,
            "bypass" => PermissionMode::Bypass,
            _ => PermissionMode::AcceptEdits,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum EffortLevel {
    Low,
    Medium,
    High,
    XHigh,
    Max,
}

impl EffortLevel {
    pub const ALL: [EffortLevel; 5] = [
        EffortLevel::Low,
        EffortLevel::Medium,
        EffortLevel::High,
        EffortLevel::XHigh,
        EffortLevel::Max,
    ];

    pub fn as_cli_arg(&self) -> &'static str {
        match self {
            EffortLevel::Low => "low",
            EffortLevel::Medium => "medium",
            EffortLevel::High => "high",
            EffortLevel::XHigh => "xhigh",
            EffortLevel::Max => "max",
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            EffortLevel::Low => "Low",
            EffortLevel::Medium => "Medium",
            EffortLevel::High => "High",
            EffortLevel::XHigh => "XHigh",
            EffortLevel::Max => "Max",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum AvatarShape {
    Circle,
    Hexagon,
    Diamond,
    RoundedSquare,
}

impl AvatarShape {
    pub const ALL: [AvatarShape; 4] = [
        AvatarShape::Circle,
        AvatarShape::Hexagon,
        AvatarShape::Diamond,
        AvatarShape::RoundedSquare,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            AvatarShape::Circle => "Orb",
            AvatarShape::Hexagon => "Hex",
            AvatarShape::Diamond => "Diamond",
            AvatarShape::RoundedSquare => "Bot",
        }
    }
}

/// An agent's role in the overseer hierarchy. Stored as plain text
/// (`worker` / `lab_overseer` / `env_overseer`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash, Default)]
pub enum AgentKind {
    #[default]
    Worker,
    /// Default per-Lab agent that watches and steers only its own Lab.
    LabOverseer,
    /// The single agent in the Command Lab that controls the whole environment.
    EnvOverseer,
}

impl AgentKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            AgentKind::Worker => "worker",
            AgentKind::LabOverseer => "lab_overseer",
            AgentKind::EnvOverseer => "env_overseer",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s {
            "lab_overseer" => AgentKind::LabOverseer,
            "env_overseer" => AgentKind::EnvOverseer,
            _ => AgentKind::Worker,
        }
    }

    pub fn is_overseer(&self) -> bool {
        !matches!(self, AgentKind::Worker)
    }

    pub fn label(&self) -> &'static str {
        match self {
            AgentKind::Worker => "Worker",
            AgentKind::LabOverseer => "Lab Overseer",
            AgentKind::EnvOverseer => "Environment Overseer",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AgentConfig {
    pub id: Uuid,
    pub lab_id: Uuid,
    pub name: String,
    pub role: String,
    #[serde(default)]
    pub role_id: Option<String>,
    #[serde(default)]
    pub personality_id: Option<String>,
    pub provider: Provider,
    pub model: Option<String>,
    pub permission_mode: PermissionMode,
    pub effort: Option<EffortLevel>,
    pub system_prompt: String,
    pub extra_dirs: Vec<PathBuf>,
    pub avatar_color: [u8; 3],
    pub avatar_shape: AvatarShape,
    pub session_id: Option<String>,
    pub created_at: DateTime<Utc>,
    #[serde(default)]
    pub kind: AgentKind,
    /// When `true` (default), unlocked memories older than the TTL auto-expire.
    #[serde(default = "default_true")]
    pub memory_auto_prune: bool,
}

fn default_true() -> bool {
    true
}

impl AgentConfig {
    pub fn new(
        lab_id: Uuid,
        name: impl Into<String>,
        role: impl Into<String>,
        provider: Provider,
    ) -> Self {
        let (color, shape) = match provider {
            Provider::Agy => ([96, 165, 250], AvatarShape::Hexagon),
            Provider::Claude => ([251, 146, 60], AvatarShape::RoundedSquare),
        };
        Self {
            id: Uuid::new_v4(),
            lab_id,
            name: name.into(),
            role: role.into(),
            role_id: None,
            personality_id: None,
            provider,
            model: None,
            permission_mode: PermissionMode::AcceptEdits,
            effort: None,
            system_prompt: String::new(),
            extra_dirs: Vec::new(),
            avatar_color: color,
            avatar_shape: shape,
            session_id: None,
            created_at: Utc::now(),
            kind: AgentKind::Worker,
            memory_auto_prune: true,
        }
    }

    /// The default Lab Overseer for a Lab. Overseer turns default to `Plan`.
    pub fn new_lab_overseer(lab_id: Uuid, provider: Provider) -> Self {
        let mut a = Self::new(lab_id, "Overseer", "Coordinator", provider);
        a.kind = AgentKind::LabOverseer;
        a.permission_mode = PermissionMode::Plan;
        a.role_id = Some(DEFAULT_OVERSEER_ROLE_ID.to_string());
        a.personality_id = Some(DEFAULT_OVERSEER_PERSONALITY_ID.to_string());
        a
    }

    /// The Environment Overseer that lives in the Command Lab.
    pub fn new_env_overseer(lab_id: Uuid, provider: Provider) -> Self {
        let mut a = Self::new(lab_id, "Environment Overseer", "Coordinator", provider);
        a.kind = AgentKind::EnvOverseer;
        a.permission_mode = PermissionMode::Plan;
        a.role_id = Some(DEFAULT_OVERSEER_ROLE_ID.to_string());
        a.personality_id = Some(DEFAULT_OVERSEER_PERSONALITY_ID.to_string());
        a
    }

    /// Assigns (or clears) a Role preset and keeps the display `role` field in sync.
    pub fn apply_role_preset(&mut self, preset: Option<&BehaviorPreset>) {
        match preset {
            Some(p) => {
                self.role_id = Some(p.id.clone());
                self.role = p.name.clone();
            }
            None => {
                self.role_id = None;
                self.role.clear();
            }
        }
    }

    /// Assigns (or clears) a Personality preset.
    pub fn apply_personality_preset(&mut self, preset: Option<&BehaviorPreset>) {
        self.personality_id = preset.map(|p| p.id.clone());
    }

    pub fn is_overseer(&self) -> bool {
        self.kind.is_overseer()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum AgentStatus {
    Idle,
    Thinking,
    RunningTool {
        tool_name: String,
        summary: String,
        target_station: StationKind,
    },
    NeedsApproval {
        reason: String,
        pending_prompt: String,
    },
    Error(String),
}

impl AgentStatus {
    pub fn is_busy(&self) -> bool {
        matches!(
            self,
            AgentStatus::Thinking | AgentStatus::RunningTool { .. }
        )
    }

    pub fn short_text(&self) -> String {
        match self {
            AgentStatus::Idle => "Idle".to_string(),
            AgentStatus::Thinking => "Thinking...".to_string(),
            AgentStatus::RunningTool {
                tool_name, summary, ..
            } => {
                if summary.is_empty() {
                    tool_name.clone()
                } else {
                    summary.clone()
                }
            }
            AgentStatus::NeedsApproval { .. } => "Needs Approval".to_string(),
            AgentStatus::Error(_) => "Error".to_string(),
        }
    }

    pub fn target_station(&self) -> StationKind {
        match self {
            AgentStatus::Idle => StationKind::IdleLounge,
            AgentStatus::Thinking => StationKind::ThinkingDesk,
            AgentStatus::RunningTool { target_station, .. } => target_station.clone(),
            AgentStatus::NeedsApproval { .. } => StationKind::ThinkingDesk,
            AgentStatus::Error(_) => StationKind::ThinkingDesk,
        }
    }
}

#[derive(Debug, Clone)]
pub struct AgentSimState {
    /// Fixed slot inside the Lab: center for the overseer, a ring slot for workers.
    pub local_pos: [f32; 2],
    pub bob_phase: f32,
    pub pulse_phase: f32,
    pub active_station: StationKind,
    pub activity_label: String,
}

impl Default for AgentSimState {
    fn default() -> Self {
        Self {
            local_pos: [240.0, 180.0],
            bob_phase: 0.0,
            pulse_phase: 0.0,
            active_station: StationKind::IdleLounge,
            activity_label: "Idle".to_string(),
        }
    }
}
