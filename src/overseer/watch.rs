//! Lab Overseer auto-watch: worker events that wake a Lab's overseer.
//!
//! The app records a [`WatchEvent`] when a worker in a watching Lab fails,
//! starts waiting for approval, finishes a task its Lab Overseer sent, or
//! sends its Lab Overseer a report.
//! Events for one Lab collect for [`AUTO_WATCH_DEBOUNCE`] from the first one,
//! then go to the overseer as one turn. The window starts at the first event
//! and is not pushed back by later ones, so a steady stream of events cannot
//! keep the overseer from ever running. This module is pure: the app polls
//! [`AutoWatch::take_due`] each frame and starts the turns.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use uuid::Uuid;

use crate::model::{AgentConfig, Lab};

/// How long events for one Lab collect before its overseer runs.
pub const AUTO_WATCH_DEBOUNCE: Duration = Duration::from_secs(20);

pub const UNAPPROVED_REMINDER: Duration = Duration::from_secs(10 * 60);

/// Most events kept per batch; older ones are dropped first.
pub const MAX_EVENTS_PER_BATCH: usize = 8;

/// Longest text kept from an error, approval reason or reply.
const DETAIL_MAX_CHARS: usize = 300;

/// Text of the error a user cancel produces (`claude.rs` / `agy.rs`).
const USER_CANCEL_ERROR: &str = "Turn cancelled by user";

pub const STOPPED_BY_USER: &str = "was stopped by the user before it finished. \
     Do not send the work again unless the user asks for it.";

pub const WORKER_DELETED: &str = "was deleted before it finished. \
     Do not create it again or send the work again unless the user asks for it.";

#[derive(Debug, Clone, PartialEq)]
pub enum WatchKind {
    /// The worker's turn failed (error text).
    Failed(String),
    /// The worker waits for a permission approval (reason).
    NeedsApproval(String),
    /// The worker finished a task its Lab Overseer sent (start of the reply).
    TaskDone(String),
    /// The worker sent its Lab Overseer a report (`ReportToOverseer`).
    WorkerReport(String),
    BlockedTaskWaiting(String),
    BlockedTaskClosed(String),
    StoppedByUser,
    WorkerDeleted,
}

#[derive(Debug, Clone)]
pub struct BlockedTask {
    pub reply: String,
    pub depth: u8,
    pub remind_at: Option<Instant>,
}

impl WatchKind {
    /// A turn error worth the overseer's attention: not a user cancel.
    pub fn from_turn_error(error: &str) -> Option<Self> {
        if error.trim() == USER_CANCEL_ERROR {
            None
        } else {
            Some(WatchKind::Failed(error.to_string()))
        }
    }
}

#[derive(Debug, Clone)]
pub struct WatchEvent {
    pub agent_id: Uuid,
    pub agent_name: String,
    pub kind: WatchKind,
    /// Dispatch depth of the worker turn (0 for a user's own prompt). The
    /// overseer turn runs at the deepest event's depth, so watch-driven
    /// dispatch chains stay inside the loop guard's depth limit.
    pub depth: u8,
}

/// Events for one Lab, ready for its overseer.
#[derive(Debug, Clone)]
pub struct WatchBatch {
    pub lab_id: Uuid,
    pub events: Vec<WatchEvent>,
    /// Deepest event depth in the batch.
    pub depth: u8,
}

/// Whether a due batch can go to its Lab's overseer now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Readiness {
    /// Start the overseer turn.
    Ready,
    /// The overseer is busy, waits for approval or has a terminal open: keep
    /// the batch and try again next poll.
    Wait,
    /// Auto-watch is off now, or the Lab or its overseer is gone: drop it.
    Drop,
}

#[derive(Debug, Default)]
pub struct AutoWatch {
    pending: HashMap<Uuid, (Instant, Vec<WatchEvent>)>,
}

/// Whether events of `agent` in `lab` go to the Lab Overseer: only workers,
/// only in a Standard Lab with auto-watch on.
pub fn should_watch(lab: &Lab, agent: &AgentConfig, global_default: bool) -> bool {
    !agent.is_overseer() && agent.lab_id == lab.id && lab.effective_auto_watch(global_default)
}

impl AutoWatch {
    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    /// Adds an event to its Lab's batch; the first one opens the window.
    pub fn record(&mut self, lab_id: Uuid, event: WatchEvent, now: Instant) {
        let (_, events) = self.pending.entry(lab_id).or_insert_with(|| (now, Vec::new()));
        events.push(event);
        if events.len() > MAX_EVENTS_PER_BATCH {
            let extra = events.len() - MAX_EVENTS_PER_BATCH;
            events.drain(..extra);
        }
    }

    /// Takes the batches whose window has closed and whose overseer is ready.
    /// Batches that must wait stay queued; dropped ones are removed.
    pub fn take_due(
        &mut self,
        now: Instant,
        readiness: impl Fn(Uuid) -> Readiness,
    ) -> Vec<WatchBatch> {
        let due: Vec<Uuid> = self
            .pending
            .iter()
            .filter(|(_, (opened, _))| now.saturating_duration_since(*opened) >= AUTO_WATCH_DEBOUNCE)
            .map(|(lab, _)| *lab)
            .collect();
        let mut batches = Vec::new();
        for lab_id in due {
            match readiness(lab_id) {
                Readiness::Wait => {}
                Readiness::Drop => {
                    self.pending.remove(&lab_id);
                }
                Readiness::Ready => {
                    if let Some((_, events)) = self.pending.remove(&lab_id) {
                        if events.is_empty() {
                            continue;
                        }
                        let depth = events.iter().map(|e| e.depth).max().unwrap_or(0);
                        batches.push(WatchBatch {
                            lab_id,
                            events,
                            depth,
                        });
                    }
                }
            }
        }
        batches
    }

    /// Drops the queue of a deleted Lab.
    pub fn forget_lab(&mut self, lab_id: Uuid) {
        self.pending.remove(&lab_id);
    }

    /// Drops the events of a deleted agent, except how its last task was ended.
    pub fn forget_agent(&mut self, agent_id: Uuid) {
        for (_, events) in self.pending.values_mut() {
            events.retain(|e| {
                e.agent_id != agent_id
                    || matches!(
                        e.kind,
                        WatchKind::StoppedByUser | WatchKind::BlockedTaskClosed(_)
                    )
            });
        }
        self.pending.retain(|_, (_, events)| !events.is_empty());
    }
}

fn clip(s: &str) -> String {
    let s = s.trim();
    if s.chars().count() <= DETAIL_MAX_CHARS {
        s.to_string()
    } else {
        let cut: String = s.chars().take(DETAIL_MAX_CHARS).collect();
        format!("{cut}...")
    }
}

/// The request text of an auto-watch overseer turn.
pub fn compose_watch_prompt(batch: &WatchBatch) -> String {
    let mut out = String::from(
        "[Auto-watch] Workers in your Lab need attention. Decide what to do: send a task, \
         edit an agent, report to the Environment Overseer, or do nothing.\n",
    );
    for e in &batch.events {
        let line = match &e.kind {
            WatchKind::Failed(err) => format!("- {} failed: {}", e.agent_name, clip(err)),
            WatchKind::NeedsApproval(reason) => {
                format!("- {} waits for approval: {}", e.agent_name, clip(reason))
            }
            WatchKind::TaskDone(reply) => {
                format!("- {} finished your task: {}", e.agent_name, clip(reply))
            }
            WatchKind::BlockedTaskWaiting(reply) => format!(
                "- {} has not finished your task: it still waits for the user's approval. \
                 Its last reply: {}",
                e.agent_name,
                clip(reply)
            ),
            WatchKind::BlockedTaskClosed(reply) => format!(
                "- {} did not finish your task: its approval request was closed and the task \
                 was not run again. Its last reply: {}",
                e.agent_name,
                clip(reply)
            ),
            WatchKind::StoppedByUser => format!("- {} {STOPPED_BY_USER}", e.agent_name),
            WatchKind::WorkerDeleted => format!("- {} {WORKER_DELETED}", e.agent_name),
            WatchKind::WorkerReport(summary) => {
                format!("- {} reports: {}", e.agent_name, clip(summary))
            }
        };
        out.push_str(&line);
        out.push('\n');
    }
    out
}
