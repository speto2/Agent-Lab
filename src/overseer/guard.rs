//! Loop guard for overseer dispatches: chain depth, task origin and rate limit.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};
use uuid::Uuid;

/// Default deepest allowed dispatch chain. A user turn is depth 0; each
/// dispatch is its sender's depth + 1; an auto-watch Lab Overseer turn is depth 1.
pub const DEFAULT_MAX_CHAIN_DEPTH: u8 = 10;
pub const MAX_CHAIN_DEPTH_LIMIT: u8 = 50;
/// Most `SendTask`s one overseer may issue per rolling minute.
pub const MAX_TASKS_PER_MINUTE: usize = 10;
const RATE_WINDOW: Duration = Duration::from_secs(60);

/// Why an agent's current turn runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaskOrigin {
    /// The overseer that dispatched the task; `None` for user or auto-watch turns.
    pub sender: Option<Uuid>,
    pub depth: u8,
}

impl TaskOrigin {
    pub const USER: Self = Self {
        sender: None,
        depth: 0,
    };
}

/// App-side bookkeeping of dispatched turns. Lives in `AgentLabApp`; no
/// runtime change is needed because events are handled on the UI thread.
#[derive(Debug)]
pub struct DispatchGuard {
    origins: HashMap<Uuid, TaskOrigin>,
    blocked_origins: HashMap<Uuid, TaskOrigin>,
    sends: HashMap<Uuid, VecDeque<Instant>>,
    max_depth: u8,
}

impl Default for DispatchGuard {
    fn default() -> Self {
        Self {
            origins: HashMap::new(),
            blocked_origins: HashMap::new(),
            sends: HashMap::new(),
            max_depth: DEFAULT_MAX_CHAIN_DEPTH,
        }
    }
}

impl DispatchGuard {
    pub fn max_depth(&self) -> u8 {
        self.max_depth
    }

    pub fn set_max_depth(&mut self, max_depth: u8) {
        self.max_depth = max_depth.clamp(1, MAX_CHAIN_DEPTH_LIMIT);
    }

    pub fn set_origin(&mut self, agent: Uuid, origin: TaskOrigin) {
        self.blocked_origins.remove(&agent);
        self.origins.insert(agent, origin);
    }

    pub fn note_blocked(&mut self, agent: Uuid) {
        match self.origin(agent) {
            Some(origin) => self.blocked_origins.insert(agent, origin),
            None => self.blocked_origins.remove(&agent),
        };
    }

    pub fn blocked_origin(&self, agent: Uuid) -> Option<TaskOrigin> {
        self.blocked_origins.get(&agent).copied()
    }

    pub fn forget_blocked(&mut self, agent: Uuid) {
        self.blocked_origins.remove(&agent);
    }

    pub fn origin(&self, agent: Uuid) -> Option<TaskOrigin> {
        self.origins.get(&agent).copied()
    }

    /// Depth of the agent's current turn (0 when unknown).
    pub fn depth(&self, agent: Uuid) -> u8 {
        self.origins.get(&agent).map_or(0, |o| o.depth)
    }

    /// Called when the agent's turn ends; returns how it was started.
    pub fn take_origin(&mut self, agent: Uuid) -> Option<TaskOrigin> {
        self.origins.remove(&agent)
    }

    /// Whether `sender` may dispatch another task at `now`.
    pub fn can_send(&mut self, sender: Uuid, now: Instant) -> bool {
        let q = self.sends.entry(sender).or_default();
        while q
            .front()
            .is_some_and(|t| now.saturating_duration_since(*t) >= RATE_WINDOW)
        {
            q.pop_front();
        }
        q.len() < MAX_TASKS_PER_MINUTE
    }

    pub fn record_send(&mut self, sender: Uuid, now: Instant) {
        self.sends.entry(sender).or_default().push_back(now);
    }

    /// Drops everything kept about a deleted agent.
    pub fn forget(&mut self, agent: Uuid) {
        self.origins.remove(&agent);
        self.blocked_origins.remove(&agent);
        self.sends.remove(&agent);
    }
}
