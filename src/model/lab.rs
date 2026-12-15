use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use uuid::Uuid;

use crate::model::Provider;

/// What a Lab is for. Stored as plain text (`standard` / `command`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash, Default)]
pub enum LabKind {
    /// A user project workspace.
    #[default]
    Standard,
    /// The single, undeletable Lab that holds the Environment Overseer.
    Command,
}

impl LabKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            LabKind::Standard => "standard",
            LabKind::Command => "command",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s {
            "command" => LabKind::Command,
            _ => LabKind::Standard,
        }
    }
}

/// Display name of the Command Lab.
pub const COMMAND_LAB_NAME: &str = "Command Lab";
/// Accent color of the Command Lab (amber), distinct from the Lab palette default.
pub const COMMAND_LAB_ACCENT: [u8; 3] = [251, 191, 36];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Lab {
    pub id: Uuid,
    pub name: String,
    pub root_path: PathBuf,
    pub extra_dirs: Vec<PathBuf>,
    pub canvas_pos: [f32; 2],
    pub canvas_size: [f32; 2],
    pub accent_color: [u8; 3],
    /// Empty means show all enabled/discovered MCPs relevant to agents in this lab.
    pub pinned_mcps: Vec<String>,
    pub notes: String,
    pub created_at: DateTime<Utc>,
    #[serde(default)]
    pub collapsed: bool,
    #[serde(default)]
    pub kind: LabKind,
    /// Per-Lab override of the Lab Overseer auto-watch setting.
    /// `None` follows the global default.
    #[serde(default)]
    pub auto_watch: Option<bool>,
}

impl Lab {
    pub fn new(name: impl Into<String>, root_path: PathBuf, canvas_pos: [f32; 2]) -> Self {
        Self {
            id: Uuid::new_v4(),
            name: name.into(),
            root_path,
            extra_dirs: Vec::new(),
            canvas_pos,
            canvas_size: [520.0, 360.0],
            accent_color: [56, 189, 248],
            pinned_mcps: Vec::new(),
            notes: String::new(),
            created_at: Utc::now(),
            collapsed: false,
            kind: LabKind::Standard,
            auto_watch: None,
        }
    }

    /// A new Command Lab rooted at the overseer data folder.
    pub fn new_command_lab(root_path: PathBuf, canvas_pos: [f32; 2]) -> Self {
        let mut lab = Self::new(COMMAND_LAB_NAME, root_path, canvas_pos);
        lab.kind = LabKind::Command;
        lab.accent_color = COMMAND_LAB_ACCENT;
        lab.notes = "Environment Overseer console".to_string();
        lab
    }

    pub fn is_command(&self) -> bool {
        self.kind == LabKind::Command
    }

    /// Whether this Lab's overseer watches its workers on its own: the Lab's
    /// override, else the global default. Never for the Command Lab.
    pub fn effective_auto_watch(&self, global_default: bool) -> bool {
        !self.is_command() && self.auto_watch.unwrap_or(global_default)
    }

    pub fn all_folders(&self) -> Vec<PathBuf> {
        let mut folders = vec![self.root_path.clone()];
        for dir in &self.extra_dirs {
            if !folders.contains(dir) {
                folders.push(dir.clone());
            }
        }
        folders
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum LinkKind {
    Manual,
    SharedFolder,
    WorkflowHandoff,
    /// Command Lab to a Standard Lab. Derived on the canvas only, never stored.
    Overseer,
}

impl LinkKind {
    pub fn label(&self) -> &'static str {
        match self {
            LinkKind::Manual => "Manual Link",
            LinkKind::SharedFolder => "Shared Folder",
            LinkKind::WorkflowHandoff => "Workflow Handoff",
            LinkKind::Overseer => "Overseer",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LabLink {
    pub id: Uuid,
    pub from_lab_id: Uuid,
    pub to_lab_id: Uuid,
    pub kind: LinkKind,
    pub label: String,
    /// When true, agents in `from_lab_id` automatically get `to_lab_id`'s root folder via `--add-dir`.
    pub share_workspace_dir: bool,
}

impl LabLink {
    pub fn new(
        from_lab_id: Uuid,
        to_lab_id: Uuid,
        kind: LinkKind,
        label: impl Into<String>,
        share_workspace_dir: bool,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            from_lab_id,
            to_lab_id,
            kind,
            label: label.into(),
            share_workspace_dir,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum McpStatus {
    Connected,
    NeedsAuth,
    Disabled,
    Unknown,
}

impl McpStatus {
    pub fn label(&self) -> &'static str {
        match self {
            McpStatus::Connected => "Connected",
            McpStatus::NeedsAuth => "Needs Auth",
            McpStatus::Disabled => "Disabled",
            McpStatus::Unknown => "Configured",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiscoveredMcp {
    pub name: String,
    pub provider: Provider,
    pub transport: String,
    pub status: McpStatus,
    pub endpoint: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LabGitStatus {
    pub branch: String,
    pub dirty_count: usize,
    pub is_git_repo: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum StationKind {
    IdleLounge,
    ThinkingDesk,
    Folder(PathBuf),
    Mcp(String),
    Skill(String),
    ToolCode,
    ToolTerminal,
    ToolWeb,
    ToolGit,
    /// Overseer station: the console in the Command Lab, the overseer desk in
    /// a Standard Lab. Overseers idle here.
    Command,
}

impl StationKind {
    pub fn short_label(&self) -> String {
        match self {
            StationKind::IdleLounge => "Lounge".to_string(),
            StationKind::ThinkingDesk => "Think Desk".to_string(),
            StationKind::Folder(p) => p
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| p.display().to_string()),
            StationKind::Mcp(name) => format!("MCP: {}", name),
            StationKind::Skill(name) => format!("Skill: {}", name),
            StationKind::ToolCode => "Code Bench".to_string(),
            StationKind::ToolTerminal => "Terminal".to_string(),
            StationKind::ToolWeb => "Web/Net".to_string(),
            StationKind::ToolGit => "Git Bay".to_string(),
            StationKind::Command => "Console".to_string(),
        }
    }
}
