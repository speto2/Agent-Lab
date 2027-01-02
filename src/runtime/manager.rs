use chrono::{DateTime, Utc};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::{mpsc, oneshot, OwnedMutexGuard};
use tokio::time::{interval, timeout, Duration};
use uuid::Uuid;

use crate::db::Store;
use crate::model::{
    AgentStatus, AgentUsageStats, LabGitStatus, Provider, TaskSession, UNSUPPORTED_PROVIDER,
};
use crate::runtime::agy::{
    fetch_agy_mcps, fetch_agy_models, fetch_agy_usage, run_agy_turn_with_root,
};
use crate::runtime::capabilities::{default_agy_profile_root, remove_agy_profile_dir};
use crate::runtime::claude::{fetch_claude_mcps, read_claude_local_stats, run_claude_turn_with};
use crate::runtime::hermes::run_hermes_turn;
use crate::runtime::hermes_queue::HermesQueue;
use crate::runtime::protocol::{
    parse_git_status_porcelain, run_discovery_command, RuntimeEvent, SessionPolicy,
    SessionResetReason, TurnId, TurnOutcome, TurnRequest, TURN_CANCELLED,
};
#[cfg(test)]
use crate::runtime::scheduler::execute_workflow;
use crate::runtime::scheduler::{claim_due_workflows, execute_workflow_with_depth, StepExecutor};
use crate::runtime::turn_slots::TurnSlots;

mod hermes_run;
mod hermes_sessions;
use hermes_run::{HermesLimits, HermesPass};
use hermes_sessions::{hermes_launch, save_hermes_session};

/// Returns `true` when an existing session has been idle at least
/// `policy.idle_reset_secs` and its last context reached `policy.min_context_tokens`.
pub fn session_is_stale(
    last_active: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
    policy: SessionPolicy,
    last_context_tokens: u64,
) -> bool {
    if policy.idle_reset_secs == 0 {
        return false;
    }
    if last_context_tokens < policy.min_context_tokens {
        return false;
    }
    let Some(last) = last_active else {
        return false;
    };
    now.signed_duration_since(last).num_seconds() >= policy.idle_reset_secs as i64
}

#[derive(Debug, Clone)]
pub enum RuntimeCommand {
    SendPrompt {
        req: Box<TurnRequest>,
    },
    CancelAgent {
        agent_id: Uuid,
        through: TurnId,
    },
    ResetSession {
        agent_id: Uuid,
        through: TurnId,
    },
    ReleaseHermesQueue,
    RefreshDiscovery,
    RefreshGitStatuses,
    ListFolder {
        lab_id: Uuid,
        path: std::path::PathBuf,
    },
    RevealPath {
        lab_id: Uuid,
        path: std::path::PathBuf,
    },
    TriggerWorkflow {
        workflow_id: Uuid,
        initial_input: String,
        trigger_source: String,
        origin_depth: u8,
    },
    SetSchedulerEnabled(bool),
    SetSessionPolicy(SessionPolicy),
    /// Marks an agent as having an interactive terminal session open (or closed).
    /// While open, headless turns for that agent (chat and workflow steps) are
    /// refused so two processes never write the same CLI session.
    SetTerminalActive {
        agent_id: Uuid,
        active: bool,
    },
    CleanupAgyProfile {
        agent_id: Uuid,
        wait_pid: Option<u32>,
    },
    /// Scan skill and command folders for an agent (`~/.claude` + Lab `.claude`
    /// for Claude, or `~/.gemini/config` + Lab workspace roots for `agy`);
    /// answers with `RuntimeEvent::SlashCommandsDiscovered`.
    ScanSlashCommands {
        agent_id: Uuid,
        provider: Provider,
        lab_root: std::path::PathBuf,
        /// Echoed back so the app can drop a scan made stale meanwhile.
        scan_id: u64,
    },
    ScanCapabilities {
        lab_roots: Vec<std::path::PathBuf>,
    },
    RegisterAgyBrowser {
        host: String,
        port: u16,
    },
    SetBrowserEndpoint {
        host: String,
        port: u16,
    },
    BrowserSubscribe {
        target_id: Option<String>,
    },
    BrowserUnsubscribe,
    BrowserPause(bool),
}

/// Workflows with a run in flight. A second run of the same workflow would
/// cancel the first run's turns (one turn per agent at a time), so overlapping
/// triggers are skipped.
type RunningWorkflows = Arc<Mutex<HashSet<Uuid>>>;

/// Holds a workflow's "running" mark until dropped.
struct RunningWorkflowGuard {
    running: RunningWorkflows,
    workflow_id: Uuid,
}

impl RunningWorkflowGuard {
    /// `None` when the workflow already has a run in flight.
    fn acquire(running: &RunningWorkflows, workflow_id: Uuid) -> Option<Self> {
        let mut set = running.lock().ok()?;
        set.insert(workflow_id).then(|| Self {
            running: running.clone(),
            workflow_id,
        })
    }
}

impl Drop for RunningWorkflowGuard {
    fn drop(&mut self) {
        if let Ok(mut set) = self.running.lock() {
            set.remove(&self.workflow_id);
        }
    }
}

pub struct RuntimeHandle {
    pub cmd_tx: mpsc::UnboundedSender<RuntimeCommand>,
    pub event_rx: mpsc::UnboundedReceiver<RuntimeEvent>,
    repaint_ctx: Arc<Mutex<Option<eframe::egui::Context>>>,
    browser_frame_slot: crate::runtime::cdp::LatestBrowserFrameSlot,
}

impl RuntimeHandle {
    #[cfg(test)]
    pub fn for_test() -> (Self, mpsc::UnboundedSender<RuntimeEvent>) {
        let (handle, event_tx, _commands) = Self::for_test_with_commands();
        (handle, event_tx)
    }

    #[cfg(test)]
    pub fn for_test_with_commands() -> (
        Self,
        mpsc::UnboundedSender<RuntimeEvent>,
        mpsc::UnboundedReceiver<RuntimeCommand>,
    ) {
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (event_tx, event_rx) = mpsc::unbounded_channel();
        (
            Self {
                cmd_tx,
                event_rx,
                repaint_ctx: Arc::new(Mutex::new(None)),
                browser_frame_slot: crate::runtime::cdp::LatestBrowserFrameSlot::new(),
            },
            event_tx,
            cmd_rx,
        )
    }

    pub fn set_repaint_ctx(&self, ctx: eframe::egui::Context) {
        if let Ok(mut guard) = self.repaint_ctx.lock() {
            *guard = Some(ctx);
        }
    }

    pub fn send(&self, cmd: RuntimeCommand) {
        let _ = self.cmd_tx.send(cmd);
    }

    pub fn try_recv_event(&mut self) -> Option<RuntimeEvent> {
        self.event_rx.try_recv().ok()
    }

    pub fn take_latest_browser_frame(&self) -> Option<crate::runtime::cdp::BrowserFramePacket> {
        self.browser_frame_slot.take()
    }
}

/// Cooldown after a failed or timed-out `agy` auto-compact before retrying.
const COMPACT_RETRY_COOLDOWN: Duration = Duration::from_secs(300);

const COMPACT_TIMEOUT: Duration = Duration::from_secs(120);

type CliTurn = Pin<Box<dyn Future<Output = Result<TurnOutcome, String>> + Send>>;
type CliLauncher = Box<
    dyn Fn(
            TurnRequest,
            mpsc::UnboundedSender<RuntimeEvent>,
            oneshot::Receiver<()>,
            Arc<AtomicBool>,
        ) -> CliTurn
        + Send
        + Sync,
>;

fn launch_cli_with_profile_root(agy_profile_root: std::path::PathBuf) -> CliLauncher {
    let hermes_checked = Arc::new(AtomicBool::new(false));
    Box::new(move |req, events, cancel_rx, cli_started| {
        let root = agy_profile_root.clone();
        match req.agent.provider {
            Provider::Agy => Box::pin(async move {
                run_agy_turn_with_root(req, &root, events, cancel_rx, Some(cli_started)).await
            }),
            Provider::Claude => Box::pin(run_claude_turn_with(
                req,
                events,
                cancel_rx,
                Some(cli_started),
            )),
            Provider::Hermes => {
                let checked = hermes_checked.clone();
                Box::pin(async move {
                    let program = std::path::Path::new("hermes");
                    run_hermes_turn(
                        req,
                        program,
                        events,
                        cancel_rx,
                        Some(&cli_started),
                        &checked,
                    )
                    .await
                })
            }
            Provider::Unsupported => Box::pin(async { Err(UNSUPPORTED_PROVIDER.to_string()) }),
        }
    })
}

struct TurnRunner {
    launch_cli: CliLauncher,
    store: Store,
    event_tx: mpsc::UnboundedSender<RuntimeEvent>,
    repaint_ctx: Arc<Mutex<Option<eframe::egui::Context>>>,
    slots: Arc<TurnSlots>,
    hermes_queue: Arc<HermesQueue>,
    hermes_limits: HermesLimits,
    terminal_agents: Mutex<HashSet<Uuid>>,
    session_policy: Mutex<SessionPolicy>,
    /// Earliest time another auto-compact attempt may run after a failure/timeout.
    compact_cooldowns: Mutex<HashMap<Uuid, std::time::Instant>>,
    agy_profile_root: std::path::PathBuf,
}

impl TurnRunner {
    fn session_policy(&self) -> SessionPolicy {
        self.session_policy.lock().map(|g| *g).unwrap_or_default()
    }

    fn compact_in_cooldown(&self, agent_id: Uuid) -> bool {
        self.compact_cooldowns
            .lock()
            .ok()
            .and_then(|g| g.get(&agent_id).copied())
            .is_some_and(|until| std::time::Instant::now() < until)
    }

    fn note_compact_failure(&self, agent_id: Uuid) {
        if let Ok(mut g) = self.compact_cooldowns.lock() {
            g.insert(agent_id, std::time::Instant::now() + COMPACT_RETRY_COOLDOWN);
        }
    }

    fn emit(&self, ev: RuntimeEvent) {
        let _ = self.event_tx.send(ev);
        if let Ok(guard) = self.repaint_ctx.lock() {
            if let Some(ref ctx) = *guard {
                ctx.request_repaint();
            }
        }
    }

    fn fail_turn(&self, agent_id: Uuid, turn_id: TurnId, error: String, cli_started: bool) {
        self.emit(RuntimeEvent::TurnFailed {
            agent_id,
            turn_id,
            error: error.clone(),
            cli_started,
        });
        self.emit(RuntimeEvent::StatusChanged {
            agent_id,
            turn_id,
            status: AgentStatus::Error(error),
        });
    }

    fn update_usage_stats(
        &self,
        agent_id: Uuid,
        context: &str,
        update: impl FnOnce(&mut AgentUsageStats),
    ) {
        let list = match self.store.load_all_usage_stats() {
            Ok(list) => list,
            Err(e) => {
                tracing::warn!(%agent_id, "Failed to load usage stats {context}: {e}");
                return;
            }
        };
        let mut stats = list
            .into_iter()
            .find(|s| s.agent_id == agent_id)
            .unwrap_or_else(|| AgentUsageStats::empty(agent_id));
        update(&mut stats);
        if let Err(e) = self.store.upsert_usage_stats(&stats) {
            tracing::warn!(%agent_id, "Failed to save usage stats {context}: {e}");
        }
    }

    fn touch_usage_stats(&self, agent_id: Uuid) {
        self.update_usage_stats(agent_id, "before touch", |stats| stats.touch());
    }

    fn apply_session_policy(
        &self,
        req: &mut TurnRequest,
        policy: SessionPolicy,
        replaces_running: bool,
    ) {
        let (agent_id, turn_id) = (req.agent.id, req.turn_id);
        let has_session = req
            .agent
            .session_id
            .as_deref()
            .is_some_and(|s| !s.is_empty());
        match req.task_session {
            Some(TaskSession::Fresh) => {
                req.agent.session_id = None;
                if let Err(e) = self.store.update_agent_session(agent_id, None) {
                    tracing::warn!(%agent_id, "Failed to clear agent session for fresh task: {e}");
                }
                if has_session {
                    self.emit(RuntimeEvent::SessionReset {
                        agent_id,
                        turn_id,
                        reason: SessionResetReason::NewTask,
                    });
                }
            }
            Some(TaskSession::Continue) => {}
            None => {
                if !req.raw_prompt && !replaces_running && has_session {
                    let stats = match self.store.load_all_usage_stats() {
                        Ok(list) => list.into_iter().find(|s| s.agent_id == agent_id),
                        Err(e) => {
                            tracing::warn!(
                                %agent_id,
                                "Failed to load usage stats for idle check: {e}"
                            );
                            None
                        }
                    };
                    let (last_active, last_ctx) = stats
                        .map(|s| (s.last_active, s.last_context_tokens))
                        .unwrap_or((None, 0));
                    let now = Utc::now();
                    if session_is_stale(last_active, now, policy, last_ctx) {
                        let idle_secs = last_active
                            .map(|t| now.signed_duration_since(t).num_seconds().max(0) as u64)
                            .unwrap_or(policy.idle_reset_secs);
                        req.agent.session_id = None;
                        if let Err(e) = self.store.update_agent_session(agent_id, None) {
                            tracing::warn!(
                                %agent_id,
                                "Failed to clear stale agent session: {e}"
                            );
                        }
                        self.emit(RuntimeEvent::SessionReset {
                            agent_id,
                            turn_id,
                            reason: SessionResetReason::Idle { secs: idle_secs },
                        });
                    }
                }
            }
        }
    }

    async fn run_cli(
        &self,
        req: TurnRequest,
        events: mpsc::UnboundedSender<RuntimeEvent>,
        cancel_rx: oneshot::Receiver<()>,
        limit: Option<Duration>,
        cli_started: Arc<AtomicBool>,
        hermes: Option<&HermesPass>,
    ) -> Result<TurnOutcome, String> {
        let (agent_id, turn_id) = (req.agent.id, req.turn_id);
        let mut turn = (self.launch_cli)(req, events, cancel_rx, cli_started);
        if let Some(pass) = hermes {
            let ended = self.wait_for_model(&mut turn, pass, (agent_id, turn_id));
            if let Some(result) = ended.await {
                return result;
            }
        }
        let Some(limit) = limit else {
            return turn.await;
        };
        match timeout(limit, &mut turn).await {
            Ok(result) => result,
            Err(_) => {
                self.slots.cancel(agent_id, turn_id);
                let _ = turn.await;
                Err(format!("Agent turn timed out after {}s", limit.as_secs()))
            }
        }
    }

    async fn run_turn(&self, req: TurnRequest) -> Result<TurnOutcome, String> {
        let (agent_id, turn_id) = (req.agent.id, req.turn_id);
        let mut cli = None;
        let cli_started = Arc::new(AtomicBool::new(false));
        let result = self.run_when_free(req, &mut cli, cli_started.clone()).await;
        if let Err(ref error) = result {
            self.fail_turn(
                agent_id,
                turn_id,
                error.clone(),
                cli_started.load(Ordering::Acquire),
            );
        }
        if cli.is_some() {
            self.remove_agy_profile_if_unused_holding_cli(agent_id);
        }
        result
    }

    fn remove_agy_profile_if_unused_holding_cli(&self, agent_id: Uuid) {
        let terminal_open = self
            .terminal_agents
            .lock()
            .map(|g| g.contains(&agent_id))
            .unwrap_or(false);
        if terminal_open {
            return;
        }
        let agents = match self.store.load_all_agents() {
            Ok(agents) => agents,
            Err(e) => {
                tracing::warn!(%agent_id, "Failed to load agents before agy profile cleanup: {e}");
                return;
            }
        };
        let needs_cleanup = agents
            .iter()
            .find(|a| a.id == agent_id)
            .is_none_or(|a| a.provider != Provider::Agy || a.capability_profile_id.is_none());
        if needs_cleanup {
            remove_agy_profile_dir(&self.agy_profile_root, agent_id);
        }
    }

    fn try_cleanup_agy_profile(&self, agent_id: Uuid) {
        let Some(_cli) = self.slots.try_lock_cli(agent_id) else {
            return;
        };
        self.remove_agy_profile_if_unused_holding_cli(agent_id);
    }

    async fn run_when_free(
        &self,
        req: TurnRequest,
        cli: &mut Option<OwnedMutexGuard<()>>,
        cli_started: Arc<AtomicBool>,
    ) -> Result<TurnOutcome, String> {
        let (agent_id, turn_id) = (req.agent.id, req.turn_id);
        let ticket = self
            .slots
            .register(agent_id, turn_id)
            .ok_or(TURN_CANCELLED)?;
        self.emit(RuntimeEvent::StatusChanged {
            agent_id,
            turn_id,
            status: AgentStatus::Thinking,
        });
        let replaces_running = ticket.replaces_running;
        let (cancel_rx, free_cli) = ticket.wait_for_cli().await.ok_or(TURN_CANCELLED)?;
        *cli = Some(free_cli);
        self.run_alone(req, cancel_rx, replaces_running, cli_started)
            .await
    }

    async fn run_alone(
        &self,
        mut req: TurnRequest,
        mut cancel_rx: oneshot::Receiver<()>,
        replaces_running: bool,
        cli_started: Arc<AtomicBool>,
    ) -> Result<TurnOutcome, String> {
        let (agent_id, turn_id) = (req.agent.id, req.turn_id);
        let is_workflow = req.is_workflow;

        let terminal_open = self
            .terminal_agents
            .lock()
            .map(|g| g.contains(&agent_id))
            .unwrap_or(false);
        if terminal_open {
            return Err("This agent has an interactive terminal session open. \
                        Stop the terminal before sending headless turns."
                .to_string());
        }
        if let Some(reason) = req.agent.provider.run_blocker() {
            return Err(reason.to_string());
        }

        let policy = self.session_policy();
        let mut hermes_pass = None;
        let hermes = if req.agent.provider == Provider::Hermes {
            let launch = hermes_launch(&self.store, &req)?;
            let pass = self.wait_for_hermes(&req, &launch.model, &mut cancel_rx);
            hermes_pass = Some(pass.await?);
            Some(self.start_hermes_turn(&mut req, launch, policy, replaces_running)?)
        } else {
            self.apply_session_policy(&mut req, policy, replaces_running);
            None
        };
        let keeps_session = hermes.as_ref().is_none_or(|h| h.keeps_session());

        // Bridge child events so each one triggers UI repaint
        let (inner_tx, mut inner_rx) = mpsc::unbounded_channel::<RuntimeEvent>();
        let ui_tx = self.event_tx.clone();
        let repaint_clone = self.repaint_ctx.clone();
        let store_clone = self.store.clone();
        let slots = self.slots.clone();
        let hermes_turn = hermes.clone();
        let first_work = hermes_pass.as_ref().map(|p| p.first_work.clone());
        let forwarder = tokio::spawn(async move {
            let mut is_turn_lost = false;
            while let Some(ev) = inner_rx.recv().await {
                is_turn_lost |= matches!(ev, RuntimeEvent::HermesTurnLost { .. });
                if let (Some(work), RuntimeEvent::StatusChanged { .. }) = (&first_work, &ev) {
                    work.notify_one();
                }
                if let RuntimeEvent::SessionBound { ref session_id, .. } = ev {
                    if !keeps_session {
                        continue;
                    }
                    let is_saved = slots.save_session(&store_clone, agent_id, turn_id, session_id);
                    if let Some(hermes) = hermes_turn.as_ref().filter(|_| is_saved) {
                        save_hermes_session(&store_clone, agent_id, &hermes.bound(session_id));
                    }
                }
                let _ = ui_tx.send(ev);
                if let Ok(guard) = repaint_clone.lock() {
                    if let Some(ref ctx) = *guard {
                        ctx.request_repaint();
                    }
                }
            }
            is_turn_lost
        });

        let timeout_limit = req.timeout_secs.map(Duration::from_secs);
        let provider = req.agent.provider;
        let is_raw_prompt = req.raw_prompt;
        let user_prompt = req.user_prompt.clone();
        req.auto_compact_window = (provider == Provider::Claude
            && policy.auto_compact_tokens >= 100_000)
            .then_some(policy.auto_compact_tokens);
        let compact_base_req =
            (provider == Provider::Agy && !is_raw_prompt && policy.auto_compact_tokens > 0)
                .then(|| req.clone());

        let result = self
            .run_cli(
                req,
                inner_tx,
                cancel_rx,
                timeout_limit,
                cli_started.clone(),
                hermes_pass.as_ref(),
            )
            .await;

        let is_turn_lost = forwarder.await.unwrap_or(false);
        if let Some(pass) = hermes_pass {
            pass.end(is_turn_lost, &self.hermes_limits);
        }

        let mut outcome = match result {
            Ok(outcome) => outcome,
            Err(err) => {
                if cli_started.load(Ordering::Acquire) {
                    self.touch_usage_stats(agent_id);
                }
                return Err(err);
            }
        };

        if !keeps_session {
            outcome.session_id = None;
        }
        let is_saved = outcome
            .session_id
            .as_deref()
            .is_some_and(|sid| self.slots.save_session(&self.store, agent_id, turn_id, sid));
        if let Some(hermes) = hermes {
            let (usage, session) = hermes.completed(&outcome);
            outcome.usage = usage;
            if is_saved {
                save_hermes_session(&self.store, agent_id, &session);
            }
        }

        // Update persistent usage stats
        self.update_usage_stats(agent_id, "after completed turn", |stats| {
            stats.record_turn(&outcome.usage, outcome.duration_secs);
        });

        self.emit(RuntimeEvent::TurnCompleted {
            agent_id,
            turn_id,
            final_text: outcome.final_text.clone(),
            usage: outcome.usage.clone(),
            duration_secs: outcome.duration_secs,
            is_workflow,
        });

        // Refresh subscription quota and local usage right after a completed turn
        spawn_usage_refresh(self.event_tx.clone(), self.repaint_ctx.clone());

        let needs_compact = outcome.permission_blocked.is_none()
            && outcome.usage.context_tokens >= policy.auto_compact_tokens
            && !self.compact_in_cooldown(agent_id);
        if let Some(compact_req) = compact_base_req.filter(|_| needs_compact) {
            self.compact_session(compact_req, &outcome).await;
        }

        let status = match outcome.permission_blocked {
            Some(ref reason) => AgentStatus::NeedsApproval {
                reason: reason.clone(),
                pending_prompt: user_prompt,
            },
            None => AgentStatus::Idle,
        };
        self.emit(RuntimeEvent::StatusChanged {
            agent_id,
            turn_id,
            status,
        });
        Ok(outcome)
    }

    /// Runtime-driven agy auto-compact: the status stays Thinking and the turn
    /// can still be cancelled while `/compact` runs on a throwaway event
    /// channel, so its output never reaches chat or overseers.
    async fn compact_session(&self, mut req: TurnRequest, outcome: &TurnOutcome) {
        let (agent_id, turn_id) = (req.agent.id, req.turn_id);
        let Some(sid) = outcome.session_id.clone().filter(|s| !s.is_empty()) else {
            return;
        };
        let Some(cancel_rx) = self.slots.rearm(agent_id, turn_id) else {
            return;
        };
        req.agent.session_id = Some(sid);
        req.prompt = "/compact".to_string();
        req.raw_prompt = true;
        req.force_system_prompt = false;
        req.browser_mcp = None;

        let (throwaway_tx, _throwaway_rx) = mpsc::unbounded_channel::<RuntimeEvent>();
        let limit = Some(COMPACT_TIMEOUT);
        let compact_started = Arc::new(AtomicBool::new(false));
        if let Err(e) = self
            .run_cli(req, throwaway_tx, cancel_rx, limit, compact_started, None)
            .await
        {
            self.note_compact_failure(agent_id);
            tracing::warn!("agy auto-compact failed for {agent_id}: {e}");
            return;
        }
        if let Ok(mut g) = self.compact_cooldowns.lock() {
            g.remove(&agent_id);
        }
        // `agy`'s checkpoint step reports the summarization call's pre-compact
        // input size, not the post-compact context size. Reset
        // `last_context_tokens` to 0 so a subsequent idle reset does not fire on
        // stale data, and keep `after: None` until the next turn reports the
        // real context size.
        self.update_usage_stats(agent_id, "after auto-compact", |stats| {
            stats.last_context_tokens = 0;
        });
        self.emit(RuntimeEvent::SessionCompacted {
            agent_id,
            turn_id,
            before: outcome.usage.context_tokens,
            after: None,
        });
    }
}

impl StepExecutor for TurnRunner {
    fn execute_step(
        &self,
        req: TurnRequest,
    ) -> Pin<Box<dyn Future<Output = Result<TurnOutcome, String>> + Send + '_>> {
        Box::pin(async move { self.run_turn(req).await })
    }
}

pub fn spawn_runtime(store: Store, initial_scheduler_enabled: bool) -> RuntimeHandle {
    spawn_runtime_with_profile_root(store, initial_scheduler_enabled, default_agy_profile_root())
}

pub fn spawn_runtime_with_profile_root(
    store: Store,
    initial_scheduler_enabled: bool,
    agy_profile_root: std::path::PathBuf,
) -> RuntimeHandle {
    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<RuntimeCommand>();
    let (event_tx, event_rx) = mpsc::unbounded_channel::<RuntimeEvent>();
    let repaint_ctx: Arc<Mutex<Option<eframe::egui::Context>>> = Arc::new(Mutex::new(None));
    let repaint_for_thread = repaint_ctx.clone();
    let browser_frame_slot = crate::runtime::cdp::LatestBrowserFrameSlot::new();
    let browser_frame_slot_for_thread = browser_frame_slot.clone();

    std::thread::Builder::new()
        .name("agent-lab-runtime".to_string())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .expect("Failed to start Tokio runtime");

            rt.block_on(async move {
                let runner = Arc::new(TurnRunner {
                    launch_cli: launch_cli_with_profile_root(agy_profile_root.clone()),
                    store: store.clone(),
                    event_tx: event_tx.clone(),
                    repaint_ctx: repaint_for_thread.clone(),
                    slots: Arc::new(TurnSlots::default()),
                    hermes_queue: Arc::default(),
                    hermes_limits: HermesLimits::default(),
                    terminal_agents: Mutex::new(HashSet::new()),
                    session_policy: Mutex::new(SessionPolicy::default()),
                    compact_cooldowns: Mutex::new(HashMap::new()),
                    agy_profile_root,
                });

                let scheduler_enabled = Arc::new(AtomicBool::new(initial_scheduler_enabled));
                let running_workflows: RunningWorkflows = Arc::new(Mutex::new(HashSet::new()));
                let (cdp_tx, cdp_rx) =
                    mpsc::unbounded_channel::<crate::runtime::cdp::CdpWatcherCmd>();
                tokio::spawn(crate::runtime::cdp::run_cdp_watcher(
                    cdp_rx,
                    event_tx.clone(),
                    browser_frame_slot_for_thread.clone(),
                    repaint_for_thread.clone(),
                ));

                // Initial discovery & git status fetch
                spawn_discovery(event_tx.clone(), repaint_for_thread.clone());
                spawn_git_status_poll(store.clone(), event_tx.clone(), repaint_for_thread.clone());

                // Periodic discovery poller (every 60 seconds)
                let disc_tx = event_tx.clone();
                let disc_repaint = repaint_for_thread.clone();
                tokio::spawn(async move {
                    let mut ticker = interval(Duration::from_secs(60));
                    ticker.tick().await; // skip immediate
                    loop {
                        ticker.tick().await;
                        spawn_discovery(disc_tx.clone(), disc_repaint.clone());
                    }
                });

                // Periodic git status poller (every 15 seconds)
                let git_store = store.clone();
                let git_tx = event_tx.clone();
                let git_repaint = repaint_for_thread.clone();
                tokio::spawn(async move {
                    let mut ticker = interval(Duration::from_secs(15));
                    ticker.tick().await; // skip immediate
                    loop {
                        ticker.tick().await;
                        spawn_git_status_poll(
                            git_store.clone(),
                            git_tx.clone(),
                            git_repaint.clone(),
                        );
                    }
                });

                // Background workflow scheduler loop (every 5 seconds)
                let sched_store = store.clone();
                let sched_runner = runner.clone();
                let sched_tx = event_tx.clone();
                let sched_flag = scheduler_enabled.clone();
                let sched_running = running_workflows.clone();
                tokio::spawn(async move {
                    let mut ticker = interval(Duration::from_secs(5));
                    loop {
                        ticker.tick().await;
                        if !sched_flag.load(Ordering::Relaxed) {
                            continue;
                        }
                        for wf in claim_due_workflows(&sched_store, Utc::now()) {
                            let Some(guard) = RunningWorkflowGuard::acquire(&sched_running, wf.id)
                            else {
                                continue;
                            };
                            let s_clone = sched_store.clone();
                            let r_clone = sched_runner.clone();
                            let tx_clone = sched_tx.clone();
                            tokio::spawn(async move {
                                let _guard = guard;
                                let wf_depth = wf.origin_depth;
                                execute_workflow_with_depth(
                                    wf,
                                    String::new(),
                                    "Schedule".to_string(),
                                    wf_depth,
                                    s_clone,
                                    r_clone,
                                    tx_clone,
                                )
                                .await;
                            });
                        }
                    }
                });

                // Main command dispatcher
                while let Some(cmd) = cmd_rx.recv().await {
                    match cmd {
                        RuntimeCommand::SendPrompt { req } => {
                            let r = runner.clone();
                            tokio::spawn(async move {
                                let _ = r.run_turn(*req).await;
                            });
                        }
                        RuntimeCommand::CancelAgent { agent_id, through } => {
                            runner.slots.cancel(agent_id, through);
                        }
                        RuntimeCommand::ResetSession { agent_id, through } => {
                            runner.slots.reset_session(&runner.store, agent_id, through);
                        }
                        RuntimeCommand::ReleaseHermesQueue => {
                            runner.hermes_queue.release_hold();
                        }
                        RuntimeCommand::RefreshDiscovery => {
                            spawn_discovery(event_tx.clone(), repaint_for_thread.clone());
                            spawn_git_status_poll(
                                store.clone(),
                                event_tx.clone(),
                                repaint_for_thread.clone(),
                            );
                        }
                        RuntimeCommand::RefreshGitStatuses => {
                            spawn_git_status_poll(
                                store.clone(),
                                event_tx.clone(),
                                repaint_for_thread.clone(),
                            );
                        }
                        RuntimeCommand::ListFolder { lab_id, path } => {
                            crate::runtime::folders::spawn_list_folder(
                                store.clone(),
                                event_tx.clone(),
                                repaint_for_thread.clone(),
                                lab_id,
                                path,
                            );
                        }
                        RuntimeCommand::RevealPath { lab_id, path } => {
                            crate::runtime::file_manager::spawn_reveal(
                                store.clone(),
                                event_tx.clone(),
                                repaint_for_thread.clone(),
                                lab_id,
                                path,
                            );
                        }
                        RuntimeCommand::TriggerWorkflow {
                            workflow_id,
                            initial_input,
                            trigger_source,
                            origin_depth,
                        } => {
                            let workflows = store.load_all_workflows().unwrap_or_default();
                            if let Some(wf) = workflows.into_iter().find(|w| w.id == workflow_id) {
                                let Some(guard) =
                                    RunningWorkflowGuard::acquire(&running_workflows, wf.id)
                                else {
                                    continue;
                                };
                                let s_clone = store.clone();
                                let r_clone = runner.clone();
                                let tx_clone = event_tx.clone();
                                tokio::spawn(async move {
                                    let _guard = guard;
                                    crate::runtime::scheduler::execute_workflow_with_depth(
                                        wf,
                                        initial_input,
                                        trigger_source,
                                        origin_depth,
                                        s_clone,
                                        r_clone,
                                        tx_clone,
                                    )
                                    .await;
                                });
                            }
                        }
                        RuntimeCommand::SetSchedulerEnabled(val) => {
                            scheduler_enabled.store(val, Ordering::Relaxed);
                        }
                        RuntimeCommand::SetSessionPolicy(policy) => {
                            if let Ok(mut g) = runner.session_policy.lock() {
                                *g = policy;
                            }
                        }
                        RuntimeCommand::ScanSlashCommands {
                            agent_id,
                            provider,
                            lab_root,
                            scan_id,
                        } => {
                            spawn_slash_scan(
                                agent_id,
                                provider,
                                lab_root,
                                scan_id,
                                event_tx.clone(),
                                repaint_for_thread.clone(),
                            );
                        }
                        RuntimeCommand::ScanCapabilities { lab_roots } => {
                            spawn_capability_scan(
                                lab_roots,
                                event_tx.clone(),
                                repaint_for_thread.clone(),
                            );
                        }
                        RuntimeCommand::SetTerminalActive { agent_id, active } => {
                            if let Ok(mut g) = runner.terminal_agents.lock() {
                                if active {
                                    g.insert(agent_id);
                                } else {
                                    g.remove(&agent_id);
                                }
                            }
                        }
                        RuntimeCommand::CleanupAgyProfile { agent_id, wait_pid } => {
                            let r = runner.clone();
                            match wait_pid {
                                None => r.try_cleanup_agy_profile(agent_id),
                                Some(pid) => {
                                    tokio::spawn(async move {
                                        if wait_for_pid_exit(pid, Duration::from_secs(5)).await {
                                            r.try_cleanup_agy_profile(agent_id);
                                        } else {
                                            tracing::warn!(
                                                %agent_id,
                                                pid,
                                                "Timed out waiting for terminal process to exit; skipping agy profile cleanup"
                                            );
                                        }
                                    });
                                }
                            }
                        }
                        RuntimeCommand::RegisterAgyBrowser { host, port } => {
                            let tx = event_tx.clone();
                            let repaint = repaint_for_thread.clone();
                            tokio::spawn(async move {
                                let res = tokio::task::spawn_blocking(move || {
                                    crate::runtime::browser::run_agy_register(&host, port)
                                })
                                .await
                                .unwrap_or_else(|e| {
                                    Err(format!("Failed to run agy registration task: {e}"))
                                });
                                let _ = tx.send(RuntimeEvent::AgyBrowserRegistered(res));
                                if let Ok(guard) = repaint.lock() {
                                    if let Some(ref ctx) = *guard {
                                        ctx.request_repaint();
                                    }
                                }
                            });
                        }
                        RuntimeCommand::SetBrowserEndpoint { host, port } => {
                            let _ = cdp_tx.send(
                                crate::runtime::cdp::CdpWatcherCmd::ConfigureEndpoint {
                                    host,
                                    port,
                                },
                            );
                        }
                        RuntimeCommand::BrowserSubscribe { target_id } => {
                            let _ = cdp_tx
                                .send(crate::runtime::cdp::CdpWatcherCmd::Subscribe { target_id });
                        }
                        RuntimeCommand::BrowserUnsubscribe => {
                            let _ = cdp_tx.send(crate::runtime::cdp::CdpWatcherCmd::Unsubscribe);
                        }
                        RuntimeCommand::BrowserPause(paused) => {
                            let _ =
                                cdp_tx.send(crate::runtime::cdp::CdpWatcherCmd::SetPaused(paused));
                        }
                    }
                }
            });
        })
        .expect("Failed to spawn runtime thread");

    RuntimeHandle {
        cmd_tx,
        event_rx,
        repaint_ctx,
        browser_frame_slot,
    }
}

async fn wait_for_pid_exit(pid: u32, max_wait: Duration) -> bool {
    let deadline = tokio::time::Instant::now() + max_wait;
    while pid_is_alive(pid) {
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    true
}

fn pid_is_alive(pid: u32) -> bool {
    let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
        return false;
    };
    let state = stat
        .rsplit_once(')')
        .and_then(|(_, rest)| rest.split_whitespace().next());
    !matches!(state, Some("Z" | "X"))
}

fn spawn_discovery(
    event_tx: mpsc::UnboundedSender<RuntimeEvent>,
    repaint_ctx: Arc<Mutex<Option<eframe::egui::Context>>>,
) {
    tokio::spawn(async move {
        let (agy_quota, agy_models, agy_mcps, claude_mcps, claude_stats) = tokio::join!(
            fetch_agy_usage(),
            fetch_agy_models(),
            fetch_agy_mcps(),
            fetch_claude_mcps(),
            read_claude_local_stats(),
        );

        let mut mcps = agy_mcps;
        mcps.extend(claude_mcps);

        let _ = event_tx.send(RuntimeEvent::DiscoveryUpdated {
            agy_quota,
            agy_models,
            mcps,
            claude_stats,
        });

        if let Ok(guard) = repaint_ctx.lock() {
            if let Some(ref ctx) = *guard {
                ctx.request_repaint();
            }
        }
    });
}

fn spawn_usage_refresh(
    event_tx: mpsc::UnboundedSender<RuntimeEvent>,
    repaint_ctx: Arc<Mutex<Option<eframe::egui::Context>>>,
) {
    tokio::spawn(async move {
        let (agy_quota, claude_stats) = tokio::join!(fetch_agy_usage(), read_claude_local_stats());
        let _ = event_tx.send(RuntimeEvent::DiscoveryUpdated {
            agy_quota,
            agy_models: Vec::new(),
            mcps: Vec::new(),
            claude_stats,
        });
        if let Ok(guard) = repaint_ctx.lock() {
            if let Some(ref ctx) = *guard {
                ctx.request_repaint();
            }
        }
    });
}

/// Reads skill and command folders off the UI thread (blocking file IO).
fn spawn_slash_scan(
    agent_id: Uuid,
    provider: Provider,
    lab_root: std::path::PathBuf,
    scan_id: u64,
    event_tx: mpsc::UnboundedSender<RuntimeEvent>,
    repaint_ctx: Arc<Mutex<Option<eframe::egui::Context>>>,
) {
    tokio::spawn(async move {
        let Some(home) = directories::UserDirs::new().map(|d| d.home_dir().to_path_buf()) else {
            tracing::warn!("Slash command scan skipped: no home directory");
            return;
        };
        let scan = tokio::task::spawn_blocking(move || match provider {
            Provider::Claude => {
                crate::runtime::slash::scan_claude_commands(&home.join(".claude"), &lab_root)
            }
            Provider::Agy => crate::runtime::slash::scan_agy_commands(&home, &lab_root),
            Provider::Hermes | Provider::Unsupported => Vec::new(),
        })
        .await;
        let commands = match scan {
            Ok(commands) => commands,
            Err(e) => {
                tracing::error!("Slash command scan failed: {e}");
                return;
            }
        };
        let _ = event_tx.send(RuntimeEvent::SlashCommandsDiscovered {
            agent_id,
            provider,
            commands,
            from_cli: false,
            scan_id: Some(scan_id),
        });
        if let Ok(guard) = repaint_ctx.lock() {
            if let Some(ref ctx) = *guard {
                ctx.request_repaint();
            }
        }
    });
}

fn spawn_capability_scan(
    lab_roots: Vec<std::path::PathBuf>,
    event_tx: mpsc::UnboundedSender<RuntimeEvent>,
    repaint_ctx: Arc<Mutex<Option<eframe::egui::Context>>>,
) {
    tokio::spawn(async move {
        let Some(home) = directories::UserDirs::new().map(|d| d.home_dir().to_path_buf()) else {
            tracing::warn!("Capability scan skipped: no home directory");
            return;
        };
        let (scan, agy_plugins) = tokio::join!(
            tokio::task::spawn_blocking(move || {
                let user_dir = home.join(".claude");
                (
                    crate::runtime::capabilities::scan_capabilities(&user_dir, &lab_roots),
                    crate::runtime::capabilities::read_rule_mentions(&user_dir, &lab_roots),
                    crate::runtime::capabilities::scan_agy_standalone_skills(&home, &lab_roots),
                )
            }),
            crate::runtime::agy::fetch_agy_plugins(),
        );
        let (found, rule_mentions, agy_skills) = match scan {
            Ok(result) => result,
            Err(e) => {
                tracing::error!("Capability scan failed: {e}");
                return;
            }
        };
        let agy_found = crate::model::AgyCapabilityCatalog {
            skills: agy_skills,
            plugins: agy_plugins,
            mcp_servers: std::collections::BTreeSet::new(),
        };
        let _ = event_tx.send(RuntimeEvent::CapabilitiesDiscovered {
            found,
            agy_found,
            rule_mentions,
        });
        if let Ok(guard) = repaint_ctx.lock() {
            if let Some(ref ctx) = *guard {
                ctx.request_repaint();
            }
        }
    });
}

fn spawn_git_status_poll(
    store: Store,
    event_tx: mpsc::UnboundedSender<RuntimeEvent>,
    repaint_ctx: Arc<Mutex<Option<eframe::egui::Context>>>,
) {
    tokio::spawn(async move {
        let labs = store.load_all_labs().unwrap_or_default();
        let mut by_path: HashMap<std::path::PathBuf, Vec<Uuid>> = HashMap::new();
        for lab in labs.into_iter().filter(|l| !l.is_command()) {
            by_path.entry(lab.root_path).or_default().push(lab.id);
        }

        let mut statuses: HashMap<Uuid, LabGitStatus> = HashMap::new();
        for (path, lab_ids) in by_path {
            if !path.exists() {
                continue;
            }
            let path_str = path.to_string_lossy().to_string();
            if let Some(out) = run_discovery_command(
                "git",
                &["-C", &path_str, "status", "--porcelain=v1", "--branch"],
                Duration::from_secs(4),
            )
            .await
            {
                if out.status.success() {
                    let stdout = String::from_utf8_lossy(&out.stdout);
                    let parsed = parse_git_status_porcelain(&stdout);
                    for lab_id in lab_ids {
                        statuses.insert(lab_id, parsed.clone());
                    }
                }
            }
        }

        let _ = event_tx.send(RuntimeEvent::LabGitStatusesUpdated(statuses));
        if let Ok(guard) = repaint_ctx.lock() {
            if let Some(ref ctx) = *guard {
                ctx.request_repaint();
            }
        }
    });
}

#[cfg(test)]
mod tests;
