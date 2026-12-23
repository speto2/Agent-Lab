pub mod auth;
pub mod server;
pub mod view;

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde::Deserialize;
use tokio::sync::{mpsc, oneshot};
use tokio::time::timeout;
use uuid::Uuid;

use auth::Secret;
use view::{MessageView, Overview};

pub const DEFAULT_REMOTE_PORT: u16 = 47_600;
pub const REQUEST_QUEUE: usize = 64;
pub const REPLY_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, thiserror::Error)]
pub enum RemoteError {
    #[error(
        "Port {0} is already in use. If you share it through Tailscale, stop sharing it first"
    )]
    PortInUse(u16),
    #[error("Could not listen on port {port}: {source}")]
    Listen { port: u16, source: std::io::Error },
    #[error("Could not start the remote server: {0}")]
    Start(#[source] std::io::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("Agent Lab did not answer")]
pub struct NoAnswer;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum RemoteStatus {
    #[default]
    Off,
    Running(u16),
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteCommand {
    Ping,
    Pair { code: Secret, device: String },
    Authorized { token: Secret, action: RemoteAction },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteAction {
    Overview {
        seen: Option<String>,
    },
    Messages {
        agent_id: Uuid,
        seen: Option<String>,
    },
    Send {
        agent_id: Uuid,
        text: Secret,
    },
    Stop {
        agent_id: Uuid,
    },
    ResolveAction {
        action_id: Uuid,
        approve: bool,
    },
    ResolvePermission {
        agent_id: Uuid,
        choice: PermissionChoice,
        block: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PermissionChoice {
    Once,
    Switch,
    Dismiss,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    #[error("This device is not paired")]
    NotPaired,
    #[error("Wrong or expired pairing code")]
    WrongCode,
    #[error("Too many wrong codes. Create a new code on the PC")]
    TooManyAttempts,
    #[error("Could not save the paired device")]
    DeviceNotSaved,
    #[error("This agent no longer exists")]
    UnknownAgent,
    #[error("This approval no longer exists")]
    UnknownAction,
    #[error("The message is empty")]
    EmptyMessage,
    #[error("The agent is busy. Stop it or wait for it to finish")]
    AgentBusy,
    #[error("The agent has a terminal open on the PC")]
    TerminalOpen,
    #[error("Already resolved. {0}")]
    AlreadyResolved(String),
    #[error("This request changed. Check it again")]
    StaleRequest,
    #[error("The blocked prompt was not kept, so it cannot run again")]
    NothingToResend,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteReply {
    Pong,
    Paired {
        token: Secret,
    },
    Unchanged,
    Overview {
        version: String,
        overview: Overview,
    },
    Messages {
        version: String,
        messages: Vec<MessageView>,
    },
    Done(String),
    Refused(Refusal),
}

#[derive(Debug)]
pub struct RemoteRequest {
    pub command: RemoteCommand,
    queued_at: SystemTime,
    reply: oneshot::Sender<RemoteReply>,
}

impl RemoteRequest {
    fn is_waiting(&self, reply_timeout: Duration) -> bool {
        !self.reply.is_closed()
            && self
                .queued_at
                .elapsed()
                .is_ok_and(|waited| waited < reply_timeout)
    }

    pub fn answer(self, reply: RemoteReply) {
        if self.reply.send(reply).is_err() {
            tracing::warn!("Remote caller left before its answer was ready");
        }
    }
}

#[derive(Clone)]
pub struct RemoteBridge {
    requests: mpsc::Sender<RemoteRequest>,
    reply_timeout: Duration,
    wake_app: Arc<dyn Fn() + Send + Sync>,
}

impl RemoteBridge {
    pub fn new(
        reply_timeout: Duration,
        wake_app: impl Fn() + Send + Sync + 'static,
    ) -> (Self, RemoteInbox) {
        let (requests, receiver) = mpsc::channel(REQUEST_QUEUE);
        let bridge = Self {
            requests,
            reply_timeout,
            wake_app: Arc::new(wake_app),
        };
        let inbox = RemoteInbox {
            receiver,
            reply_timeout,
        };
        (bridge, inbox)
    }

    pub async fn call(&self, command: RemoteCommand) -> Result<RemoteReply, NoAnswer> {
        let queued_at = SystemTime::now();
        let round_trip = async {
            let (reply, answer) = oneshot::channel();
            self.requests
                .send(RemoteRequest {
                    command,
                    queued_at,
                    reply,
                })
                .await
                .map_err(|_| NoAnswer)?;
            (self.wake_app)();
            answer.await.map_err(|_| NoAnswer)
        };
        timeout(self.reply_timeout, round_trip)
            .await
            .unwrap_or(Err(NoAnswer))
    }
}

pub struct RemoteInbox {
    receiver: mpsc::Receiver<RemoteRequest>,
    reply_timeout: Duration,
}

impl RemoteInbox {
    pub fn next_waiting(&mut self) -> Option<RemoteRequest> {
        while let Ok(request) = self.receiver.try_recv() {
            if request.is_waiting(self.reply_timeout) {
                return Some(request);
            }
        }
        None
    }

    pub fn queued(&self) -> usize {
        self.receiver.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queue_at(bridge: &RemoteBridge, queued_at: SystemTime) -> oneshot::Receiver<RemoteReply> {
        let (reply, answer) = oneshot::channel();
        bridge
            .requests
            .try_send(RemoteRequest {
                command: RemoteCommand::Ping,
                queued_at,
                reply,
            })
            .unwrap();
        answer
    }

    #[test]
    fn request_queued_before_a_suspend_is_dropped_after_resume() {
        let (bridge, mut inbox) = RemoteBridge::new(REPLY_TIMEOUT, || {});
        let before_suspend = SystemTime::now() - Duration::from_secs(3600);
        let _still_open = queue_at(&bridge, before_suspend);
        assert!(inbox.next_waiting().is_none());

        let _live = queue_at(&bridge, SystemTime::now());
        assert!(inbox.next_waiting().is_some());
    }
}
