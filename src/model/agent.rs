use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use uuid::Uuid;

use crate::model::{
    AvatarImage, BehaviorPreset, StationKind, DEFAULT_OVERSEER_PERSONALITY_ID,
    DEFAULT_OVERSEER_ROLE_ID,
};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum Provider {
    Agy,
    Claude,
    Hermes,
    Unsupported,
}

pub const HERMES_DEFAULT_MODEL: &str = "qwen4";
pub const HERMES_DEFAULT_EFFORT: EffortLevel = EffortLevel::Low;
pub const UNSUPPORTED_PROVIDER: &str = "This agent's provider is not supported by this version of Agent Lab, so the agent cannot run. Choose another backend in its Config tab or update Agent Lab.";
pub const HERMES_NO_TERMINAL: &str = "The Terminal tab is not available for Hermes agents.";

impl Provider {
    pub fn label(&self) -> &'static str {
        match self {
            Provider::Agy => "Antigravity (agy)",
            Provider::Claude => "Claude Code (claude)",
            Provider::Hermes => "Hermes Agent (hermes)",
            Provider::Unsupported => "Unsupported provider",
        }
    }

    pub fn short_badge(&self) -> &'static str {
        match self {
            Provider::Agy => "AGY",
            Provider::Claude => "CLAUDE",
            Provider::Hermes => "HERMES",
            Provider::Unsupported => "UNSUPPORTED",
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Provider::Agy => "agy",
            Provider::Claude => "claude",
            Provider::Hermes => "hermes",
            Provider::Unsupported => "unsupported",
        }
    }

    pub fn avatar_letter(&self) -> &'static str {
        match self {
            Provider::Agy => "A",
            Provider::Claude => "C",
            Provider::Hermes => "H",
            Provider::Unsupported => "?",
        }
    }

    pub fn run_blocker(&self) -> Option<&'static str> {
        match self {
            Provider::Agy | Provider::Claude | Provider::Hermes => None,
            Provider::Unsupported => Some(UNSUPPORTED_PROVIDER),
        }
    }

    pub fn terminal_blocker(&self) -> Option<&'static str> {
        match self {
            Provider::Agy | Provider::Claude => None,
            Provider::Hermes => Some(HERMES_NO_TERMINAL),
            Provider::Unsupported => Some(UNSUPPORTED_PROVIDER),
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s.to_lowercase().as_str() {
            "claude" | "claude-code" => Provider::Claude,
            "agy" | "antigravity" => Provider::Agy,
            "hermes" => Provider::Hermes,
            _ => Provider::Unsupported,
        }
    }

    pub fn default_avatar(&self) -> ([u8; 3], AvatarShape) {
        match self {
            Provider::Agy => ([96, 165, 250], AvatarShape::Hexagon),
            Provider::Claude => ([251, 146, 60], AvatarShape::RoundedSquare),
            Provider::Hermes => ([244, 114, 182], AvatarShape::Diamond),
            Provider::Unsupported => ([148, 163, 184], AvatarShape::Circle),
        }
    }
}

pub const AGY_READ_ONLY_WARNING: &str = "With agy 1.6.4 and toolPermission=always-proceed, Plan and Sandbox do not stop file writes. Use a claude agent for read-only work.";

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

    pub fn description_for(&self, provider: Provider) -> &'static str {
        match (provider, self) {
            (Provider::Hermes, PermissionMode::Plan | PermissionMode::Sandbox) => {
                "Hermes cannot enforce this mode, so its turns are refused. Choose another mode."
            }
            (Provider::Hermes, PermissionMode::AcceptEdits | PermissionMode::Auto) => {
                "Edits files and runs commands without asking. Hermes refuses commands it finds dangerous, unless your Hermes settings allow them."
            }
            (Provider::Hermes, PermissionMode::Bypass) => {
                "Runs every command without asking (--yolo). Use with care."
            }
            _ => self.description(),
        }
    }

    pub fn can_run_on(&self, provider: Provider) -> bool {
        provider != Provider::Hermes
            || !matches!(self, PermissionMode::Plan | PermissionMode::Sandbox)
    }

    pub fn is_elevated(&self) -> bool {
        matches!(self, PermissionMode::Bypass)
    }

    pub fn agy_write_warning(self, provider: Provider) -> Option<&'static str> {
        match (provider, self) {
            (Provider::Agy, PermissionMode::Plan | PermissionMode::Sandbox) => {
                Some(AGY_READ_ONLY_WARNING)
            }
            _ => None,
        }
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

pub const BROWSER_MCP_NAME: &str = "labbrowser";

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash, Default)]
pub enum BrowserAccess {
    #[default]
    Off,
    Attach,
}

impl BrowserAccess {
    pub const ALL: [BrowserAccess; 2] = [BrowserAccess::Off, BrowserAccess::Attach];

    pub fn label(&self) -> &'static str {
        match self {
            BrowserAccess::Off => "Off",
            BrowserAccess::Attach => "Attach (Chrome CDP)",
        }
    }

    pub fn description(&self) -> &'static str {
        match self {
            BrowserAccess::Off => "No browser access. Blocked per agent for both Claude and agy.",
            BrowserAccess::Attach => {
                "Attaches to your running Chrome over CDP via the labbrowser MCP server."
            }
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            BrowserAccess::Off => "off",
            BrowserAccess::Attach => "attach",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s {
            "attach" => BrowserAccess::Attach,
            _ => BrowserAccess::Off,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TaskSession {
    Fresh,
    Continue,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash, Default)]
pub enum AgentKind {
    #[default]
    Worker,
    LabOverseer,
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
    #[serde(skip)]
    pub avatar_image: Option<AvatarImage>,
    pub session_id: Option<String>,
    pub created_at: DateTime<Utc>,
    #[serde(default)]
    pub kind: AgentKind,
    #[serde(default = "default_true")]
    pub memory_auto_prune: bool,
    #[serde(default)]
    pub browser_access: BrowserAccess,
    #[serde(default)]
    pub capability_profile_id: Option<String>,
}

fn default_true() -> bool {
    true
}

impl AgentConfig {
    pub fn adopt_provider_defaults(&mut self) {
        let defaults = Self::new(self.lab_id, "", "", self.provider);
        self.model = defaults.model;
        self.effort = defaults.effort;
        self.permission_mode = defaults.permission_mode;
        if self.provider == Provider::Hermes {
            self.capability_profile_id = None;
            self.browser_access = defaults.browser_access;
        }
    }

    pub fn new(
        lab_id: Uuid,
        name: impl Into<String>,
        role: impl Into<String>,
        provider: Provider,
    ) -> Self {
        let (color, shape) = provider.default_avatar();
        let is_hermes = provider == Provider::Hermes;
        Self {
            id: Uuid::new_v4(),
            lab_id,
            name: name.into(),
            role: role.into(),
            role_id: None,
            personality_id: None,
            provider,
            model: is_hermes.then(|| HERMES_DEFAULT_MODEL.to_string()),
            permission_mode: if is_hermes {
                PermissionMode::Bypass
            } else {
                PermissionMode::AcceptEdits
            },
            effort: is_hermes.then_some(HERMES_DEFAULT_EFFORT),
            system_prompt: String::new(),
            extra_dirs: Vec::new(),
            avatar_color: color,
            avatar_shape: shape,
            avatar_image: None,
            session_id: None,
            created_at: Utc::now(),
            kind: AgentKind::Worker,
            memory_auto_prune: true,
            browser_access: BrowserAccess::Off,
            capability_profile_id: None,
        }
    }

    pub fn new_lab_overseer(lab_id: Uuid, provider: Provider) -> Self {
        let mut a = Self::new(lab_id, "Overseer", "Coordinator", provider);
        a.kind = AgentKind::LabOverseer;
        a.permission_mode = PermissionMode::Plan;
        a.role_id = Some(DEFAULT_OVERSEER_ROLE_ID.to_string());
        a.personality_id = Some(DEFAULT_OVERSEER_PERSONALITY_ID.to_string());
        a
    }

    pub fn new_env_overseer(lab_id: Uuid, provider: Provider) -> Self {
        let mut a = Self::new(lab_id, "Environment Overseer", "Coordinator", provider);
        a.kind = AgentKind::EnvOverseer;
        a.permission_mode = PermissionMode::Plan;
        a.role_id = Some(DEFAULT_OVERSEER_ROLE_ID.to_string());
        a.personality_id = Some(DEFAULT_OVERSEER_PERSONALITY_ID.to_string());
        a
    }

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

    pub fn apply_personality_preset(&mut self, preset: Option<&BehaviorPreset>) {
        self.personality_id = preset.map(|p| p.id.clone());
    }

    pub fn is_overseer(&self) -> bool {
        self.kind.is_overseer()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentAttention {
    NeedsApproval,
    Error,
    PendingActions(usize),
}

impl AgentAttention {
    pub fn pill_label(&self) -> String {
        match self {
            AgentAttention::NeedsApproval => "Needs Approval".to_string(),
            AgentAttention::Error => "Error".to_string(),
            AgentAttention::PendingActions(n) => format!("{n} to approve"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum AgentStatus {
    Idle,
    Thinking,
    Waiting {
        model: String,
        place: usize,
        held_until: Option<DateTime<Utc>>,
    },
    Loading {
        model: String,
    },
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
            AgentStatus::Thinking
                | AgentStatus::Waiting { .. }
                | AgentStatus::Loading { .. }
                | AgentStatus::RunningTool { .. }
        )
    }

    pub fn attention(&self, pending_actions: usize) -> Option<AgentAttention> {
        match self {
            AgentStatus::NeedsApproval { .. } => Some(AgentAttention::NeedsApproval),
            AgentStatus::Error(_) => Some(AgentAttention::Error),
            AgentStatus::Idle if pending_actions > 0 => {
                Some(AgentAttention::PendingActions(pending_actions))
            }
            AgentStatus::Idle
            | AgentStatus::Thinking
            | AgentStatus::Waiting { .. }
            | AgentStatus::Loading { .. }
            | AgentStatus::RunningTool { .. } => None,
        }
    }

    pub fn wait_note(&self, now: DateTime<Utc>) -> Option<String> {
        match self {
            AgentStatus::Waiting {
                model,
                place,
                held_until,
            } => {
                let place = format!("Waiting for {model}, number {place} in the queue.");
                let Some(until) = held_until else {
                    return Some(place);
                };
                let secs = until.signed_duration_since(now).num_seconds().max(1) as u64;
                let minutes = secs.div_ceil(60);
                let unit = if minutes == 1 { "minute" } else { "minutes" };
                Some(format!(
                    "{place} An earlier Hermes turn may still be running. The next one starts in at most {minutes} {unit}."
                ))
            }
            AgentStatus::Loading { model } => {
                Some(format!("Loading {model}, can take up to 3 minutes."))
            }
            _ => None,
        }
    }

    pub fn short_text(&self) -> String {
        match self {
            AgentStatus::Idle => "Idle".to_string(),
            AgentStatus::Thinking => "Thinking...".to_string(),
            AgentStatus::Waiting { model, place, .. } => format!("Waiting for {model} #{place}"),
            AgentStatus::Loading { model } => format!("Loading {model}"),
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
            AgentStatus::Idle | AgentStatus::Waiting { .. } => StationKind::IdleLounge,
            AgentStatus::Thinking | AgentStatus::Loading { .. } => StationKind::ThinkingDesk,
            AgentStatus::RunningTool { target_station, .. } => target_station.clone(),
            AgentStatus::NeedsApproval { .. } => StationKind::ThinkingDesk,
            AgentStatus::Error(_) => StationKind::ThinkingDesk,
        }
    }
}

#[derive(Debug, Clone)]
pub struct AgentSimState {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waiting_and_loading_are_busy_need_no_attention_and_say_what_goes_on() {
        let now = Utc::now();
        let waiting = |held_until| AgentStatus::Waiting {
            model: "qwen4".to_string(),
            place: 2,
            held_until,
        };
        let held = |secs| waiting(Some(now + chrono::Duration::seconds(secs)));
        let loading = AgentStatus::Loading {
            model: "qwen4".to_string(),
        };
        for status in [waiting(None), held(60), loading.clone()] {
            assert!(status.is_busy());
            assert_eq!(status.attention(0), None);
        }
        assert_eq!(waiting(None).short_text(), "Waiting for qwen4 #2");
        assert_eq!(
            waiting(None).wait_note(now).unwrap(),
            "Waiting for qwen4, number 2 in the queue."
        );
        for (secs, left) in [
            (1741, "30 minutes"),
            (61, "2 minutes"),
            (60, "1 minute"),
            (-5, "1 minute"),
        ] {
            let note = held(secs).wait_note(now).unwrap();
            assert!(note.starts_with("Waiting for qwen4, number 2 in the queue. An earlier Hermes turn may still be running"), "{note}");
            assert!(note.ends_with(&format!("at most {left}.")), "{note}");
        }
        assert_eq!(loading.short_text(), "Loading qwen4");
        assert_eq!(
            loading.wait_note(now).unwrap(),
            "Loading qwen4, can take up to 3 minutes."
        );
        assert_eq!(AgentStatus::Thinking.wait_note(now), None);
    }

    #[test]
    fn attention_covers_all_statuses_and_pending_counts() {
        let needs_approval = AgentStatus::NeedsApproval {
            reason: "needs shell".to_string(),
            pending_prompt: "run it".to_string(),
        };
        assert_eq!(
            needs_approval.attention(0),
            Some(AgentAttention::NeedsApproval)
        );
        assert_eq!(
            needs_approval.attention(3),
            Some(AgentAttention::NeedsApproval)
        );
        assert_eq!(AgentAttention::NeedsApproval.pill_label(), "Needs Approval");

        let err = AgentStatus::Error("cli failed".to_string());
        assert_eq!(err.attention(0), Some(AgentAttention::Error));
        assert_eq!(err.attention(2), Some(AgentAttention::Error));
        assert_eq!(AgentAttention::Error.pill_label(), "Error");

        assert_eq!(AgentStatus::Idle.attention(0), None);
        assert_eq!(
            AgentStatus::Idle.attention(1),
            Some(AgentAttention::PendingActions(1))
        );
        assert_eq!(
            AgentAttention::PendingActions(1).pill_label(),
            "1 to approve"
        );
        assert_eq!(
            AgentStatus::Idle.attention(4),
            Some(AgentAttention::PendingActions(4))
        );
        assert_eq!(
            AgentAttention::PendingActions(4).pill_label(),
            "4 to approve"
        );

        assert_eq!(AgentStatus::Thinking.attention(0), None);
        assert_eq!(AgentStatus::Thinking.attention(2), None);

        let running = AgentStatus::RunningTool {
            tool_name: "bash".to_string(),
            summary: "cargo test".to_string(),
            target_station: StationKind::ThinkingDesk,
        };
        assert_eq!(running.attention(0), None);
        assert_eq!(running.attention(5), None);
    }

    #[test]
    fn agy_write_warning_only_triggers_for_agy_plan_and_sandbox() {
        for mode in PermissionMode::ALL {
            assert_eq!(mode.agy_write_warning(Provider::Claude), None);
            let expected = matches!(mode, PermissionMode::Plan | PermissionMode::Sandbox)
                .then_some(AGY_READ_ONLY_WARNING);
            assert_eq!(mode.agy_write_warning(Provider::Agy), expected);
        }
    }

    #[test]
    fn provider_names_round_trip_and_an_unknown_one_is_unsupported() {
        for provider in [
            Provider::Agy,
            Provider::Claude,
            Provider::Hermes,
            Provider::Unsupported,
        ] {
            assert_eq!(Provider::from_str_lossy(provider.as_str()), provider);
        }
        assert_eq!(Provider::from_str_lossy("claude-code"), Provider::Claude);
        assert_eq!(Provider::from_str_lossy("Antigravity"), Provider::Agy);
        for unknown in ["", "gemini", "agy2", "hermes-next"] {
            assert_eq!(Provider::from_str_lossy(unknown), Provider::Unsupported);
        }
    }

    #[test]
    fn unsupported_agents_say_why_they_cannot_run_and_hermes_has_no_terminal() {
        for provider in [Provider::Agy, Provider::Claude] {
            assert_eq!(provider.run_blocker(), None);
            assert_eq!(provider.terminal_blocker(), None);
        }
        assert_eq!(Provider::Hermes.run_blocker(), None);
        let unsupported = Provider::Unsupported.run_blocker().unwrap();
        assert!(unsupported.contains("not supported"));
        assert!(Provider::Hermes.terminal_blocker().is_some());
        assert!(Provider::Unsupported.terminal_blocker().is_some());
    }

    #[test]
    fn every_provider_has_its_own_identity() {
        let all = [
            Provider::Agy,
            Provider::Claude,
            Provider::Hermes,
            Provider::Unsupported,
        ];
        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] {
                assert_ne!(a.label(), b.label());
                assert_ne!(a.short_badge(), b.short_badge());
                assert_ne!(a.avatar_letter(), b.avatar_letter());
                assert_ne!(a.default_avatar().0, b.default_avatar().0);
                assert_ne!(a.default_avatar().1, b.default_avatar().1);
            }
        }
    }
}
