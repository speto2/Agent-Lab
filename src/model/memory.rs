use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Origin of a memory note.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum MemorySource {
    Overseer,
    User,
    Import,
}

impl MemorySource {
    pub fn as_str(&self) -> &'static str {
        match self {
            MemorySource::Overseer => "overseer",
            MemorySource::User => "user",
            MemorySource::Import => "import",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s {
            "user" => MemorySource::User,
            "import" => MemorySource::Import,
            _ => MemorySource::Overseer,
        }
    }

    /// Label shown in the Memory tab UI.
    pub fn ui_label(&self) -> &'static str {
        match self {
            MemorySource::Overseer => "overseer",
            MemorySource::User => "you",
            MemorySource::Import => "imported",
        }
    }
}

/// One persisted memory note belonging to an agent.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MemoryEntry {
    pub id: i64,
    pub agent_id: Uuid,
    pub note: String,
    pub locked: bool,
    pub source: MemorySource,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}
