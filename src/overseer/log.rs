//! In-memory log of overseer actions shown in the agent window's Actions tab.
//!
//! Not persisted: each processed batch is also summarized as one `System`
//! chat message. Pending approvals do not survive a restart.

use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::overseer::actions::OverseerAction;
use crate::overseer::executor::{ActionOutcome, Effect};

/// Most entries kept; the oldest non-pending ones are dropped first.
pub const ACTION_LOG_CAP: usize = 300;

pub const REJECTED_BY_USER: &str = "rejected by the user";

#[derive(Debug, Clone, PartialEq)]
pub enum ActionStatus {
    Applied(String),
    Pending(String),
    Rejected(String),
}

impl From<ActionOutcome> for ActionStatus {
    fn from(o: ActionOutcome) -> Self {
        match o {
            ActionOutcome::Applied(m) => ActionStatus::Applied(m),
            ActionOutcome::Pending(m) => ActionStatus::Pending(m),
            ActionOutcome::Rejected(m) => ActionStatus::Rejected(m),
        }
    }
}

/// What an applied entry jumps to when clicked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogTarget {
    Lab(Uuid),
    Agent(Uuid),
}

#[derive(Debug, Clone)]
pub struct ActionLogEntry {
    pub id: Uuid,
    /// The overseer that issued the action.
    pub actor: Uuid,
    pub at: DateTime<Utc>,
    pub action: OverseerAction,
    pub status: ActionStatus,
    pub target: Option<LogTarget>,
}

impl ActionLogEntry {
    pub fn new(actor: Uuid, action: OverseerAction, status: ActionStatus, effects: &[Effect]) -> Self {
        Self {
            id: Uuid::new_v4(),
            actor,
            at: Utc::now(),
            action,
            status,
            target: target_of(effects),
        }
    }

    pub fn is_pending(&self) -> bool {
        matches!(self.status, ActionStatus::Pending(_))
    }
}

/// The first thing an action's effects point at, for "jump to target".
pub fn target_of(effects: &[Effect]) -> Option<LogTarget> {
    effects.iter().find_map(|e| match e {
        Effect::LabCreated(id) => Some(LogTarget::Lab(*id)),
        Effect::AgentCreated(id) | Effect::AgentEdited(id) => Some(LogTarget::Agent(*id)),
        Effect::Dispatch { to, .. } => Some(LogTarget::Agent(*to)),
        Effect::Report { to, .. } => Some(LogTarget::Agent(*to)),
        _ => None,
    })
}

/// Appends entries and trims the log to [`ACTION_LOG_CAP`], never dropping
/// pending entries.
pub fn push_entries(log: &mut Vec<ActionLogEntry>, entries: impl IntoIterator<Item = ActionLogEntry>) {
    log.extend(entries);
    while log.len() > ACTION_LOG_CAP {
        match log.iter().position(|e| !e.is_pending()) {
            Some(i) => {
                log.remove(i);
            }
            None => break,
        }
    }
}

/// Number of pending entries, optionally only those of one overseer.
pub fn pending_count(log: &[ActionLogEntry], actor: Option<Uuid>) -> usize {
    log.iter()
        .filter(|e| e.is_pending() && actor.is_none_or(|a| e.actor == a))
        .count()
}
