use chrono::Utc;
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::{mpsc, oneshot, Mutex as AsyncMutex};
use tokio::time::{interval, timeout, Duration};
use uuid::Uuid;

use crate::db::Store;
use crate::model::{AgentStatus, AgentUsageStats, Provider};
use crate::runtime::agy::{fetch_agy_mcps, fetch_agy_models, fetch_agy_usage, run_agy_turn};
use crate::runtime::claude::{fetch_claude_mcps, read_claude_local_stats, run_claude_turn};
use crate::runtime::protocol::{RuntimeEvent, TurnOutcome, TurnRequest};
use crate::runtime::scheduler::{compute_next_run, execute_workflow, StepExecutor};

#[derive(Debug, Clone)]
pub enum RuntimeCommand {
    SendPrompt {
        req: Box<TurnRequest>,
    },
    CancelAgent {
        agent_id: Uuid,
    },
    RefreshDiscovery,
    TriggerWorkflow {
        workflow_id: Uuid,
        initial_input: String,
        trigger_source: String,
    },
    SetSchedulerEnabled(bool),
}

pub struct RuntimeHandle {
    pub cmd_tx: mpsc::UnboundedSender<RuntimeCommand>,
    pub event_rx: mpsc::UnboundedReceiver<RuntimeEvent>,
    repaint_ctx: Arc<Mutex<Option<eframe::egui::Context>>>,
}

impl RuntimeHandle {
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
}

struct TurnRunner {
    store: Store,
    event_tx: mpsc::UnboundedSender<RuntimeEvent>,
    repaint_ctx: Arc<Mutex<Option<eframe::egui::Context>>>,
    active_cancels: AsyncMutex<HashMap<Uuid, oneshot::Sender<()>>>,
}

impl TurnRunner {
    fn emit(&self, ev: RuntimeEvent) {
        let _ = self.event_tx.send(ev);
        if let Ok(guard) = self.repaint_ctx.lock() {
            if let Some(ref ctx) = *guard {
                ctx.request_repaint();
            }
        }
    }

    async fn cancel_agent(&self, agent_id: Uuid) {
        let tx = {
            let mut guard = self.active_cancels.lock().await;
            guard.remove(&agent_id)
        };
        if let Some(tx) = tx {
            let _ = tx.send(());
        }
    }

    async fn run_turn(&self, req: TurnRequest) -> Result<TurnOutcome, String> {
        let agent_id = req.agent.id;
        let is_workflow = req.is_workflow;

        // Cancel any lingering run for the same agent before starting
        self.cancel_agent(agent_id).await;

        let (cancel_tx, cancel_rx) = oneshot::channel::<()>();
        {
            let mut guard = self.active_cancels.lock().await;
            guard.insert(agent_id, cancel_tx);
        }

        self.emit(RuntimeEvent::StatusChanged {
            agent_id,
            status: AgentStatus::Thinking,
        });

        // Bridge child events so each one triggers UI repaint
        let (inner_tx, mut inner_rx) = mpsc::unbounded_channel::<RuntimeEvent>();
        let ui_tx = self.event_tx.clone();
        let repaint_clone = self.repaint_ctx.clone();
        let store_clone = self.store.clone();
        let forwarder = tokio::spawn(async move {
            while let Some(ev) = inner_rx.recv().await {
                if let RuntimeEvent::SessionBound {
                    agent_id,
                    ref session_id,
                } = ev
                {
                    let _ = store_clone.update_agent_session(agent_id, Some(session_id));
                }
                let _ = ui_tx.send(ev);
                if let Ok(guard) = repaint_clone.lock() {
                    if let Some(ref ctx) = *guard {
                        ctx.request_repaint();
                    }
                }
            }
        });

        let timeout_limit = req.timeout_secs.map(Duration::from_secs);
        let provider = req.agent.provider;

        let fut = async {
            match provider {
                Provider::Agy => run_agy_turn(req, inner_tx, cancel_rx).await,
                Provider::Claude => run_claude_turn(req, inner_tx, cancel_rx).await,
            }
        };

        let result = match timeout_limit {
            Some(dur) => match timeout(dur, fut).await {
                Ok(res) => res,
                Err(_) => Err(format!("Agent turn timed out after {}s", dur.as_secs())),
            },
            None => fut.await,
        };

        let _ = forwarder.await;
        {
            let mut guard = self.active_cancels.lock().await;
            guard.remove(&agent_id);
        }

        match &result {
            Ok(outcome) => {
                if let Some(ref sid) = outcome.session_id {
                    let _ = self.store.update_agent_session(agent_id, Some(sid));
                }

                // Update persistent usage stats
                let mut stats = self
                    .store
                    .load_all_usage_stats()
                    .unwrap_or_default()
                    .into_iter()
                    .find(|s| s.agent_id == agent_id)
                    .unwrap_or_else(|| AgentUsageStats::empty(agent_id));
                stats.record_turn(&outcome.usage, outcome.duration_secs);
                let _ = self.store.upsert_usage_stats(&stats);

                self.emit(RuntimeEvent::TurnCompleted {
                    agent_id,
                    final_text: outcome.final_text.clone(),
                    usage: outcome.usage.clone(),
                    duration_secs: outcome.duration_secs,
                    is_workflow,
                });

                // Refresh subscription quota and local usage right after a completed turn
                spawn_usage_refresh(self.event_tx.clone(), self.repaint_ctx.clone());

                if let Some(ref reason) = outcome.permission_blocked {
                    self.emit(RuntimeEvent::StatusChanged {
                        agent_id,
                        status: AgentStatus::NeedsApproval {
                            reason: reason.clone(),
                            pending_prompt: String::new(),
                        },
                    });
                } else {
                    self.emit(RuntimeEvent::StatusChanged {
                        agent_id,
                        status: AgentStatus::Idle,
                    });
                }
            }
            Err(err) => {
                self.emit(RuntimeEvent::TurnFailed {
                    agent_id,
                    error: err.clone(),
                });
                self.emit(RuntimeEvent::StatusChanged {
                    agent_id,
                    status: AgentStatus::Error(err.clone()),
                });
            }
        }

        result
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
    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<RuntimeCommand>();
    let (event_tx, event_rx) = mpsc::unbounded_channel::<RuntimeEvent>();
    let repaint_ctx: Arc<Mutex<Option<eframe::egui::Context>>> = Arc::new(Mutex::new(None));
    let repaint_for_thread = repaint_ctx.clone();

    std::thread::Builder::new()
        .name("agent-lab-runtime".to_string())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .expect("Failed to start Tokio runtime");

            rt.block_on(async move {
                let runner = Arc::new(TurnRunner {
                    store: store.clone(),
                    event_tx: event_tx.clone(),
                    repaint_ctx: repaint_for_thread.clone(),
                    active_cancels: AsyncMutex::new(HashMap::new()),
                });

                let scheduler_enabled = Arc::new(AtomicBool::new(initial_scheduler_enabled));

                // Initial discovery fetch
                spawn_discovery(event_tx.clone(), repaint_for_thread.clone());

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

                // Background workflow scheduler loop (every 5 seconds)
                let sched_store = store.clone();
                let sched_runner = runner.clone();
                let sched_tx = event_tx.clone();
                let sched_flag = scheduler_enabled.clone();
                tokio::spawn(async move {
                    let mut ticker = interval(Duration::from_secs(5));
                    loop {
                        ticker.tick().await;
                        if !sched_flag.load(Ordering::Relaxed) {
                            continue;
                        }
                        let now = Utc::now();
                        let workflows = sched_store.load_all_workflows().unwrap_or_default();
                        for mut wf in workflows {
                            if !wf.enabled {
                                continue;
                            }
                            match wf.next_run_at {
                                Some(next_at) if next_at <= now => {
                                    // Advance next_run_at immediately so it won't double-fire
                                    wf.next_run_at =
                                        compute_next_run(&wf.trigger, now).ok().flatten();
                                    let _ = sched_store.upsert_workflow(&wf);

                                    let s_clone = sched_store.clone();
                                    let r_clone = sched_runner.clone();
                                    let tx_clone = sched_tx.clone();
                                    tokio::spawn(async move {
                                        execute_workflow(
                                            wf,
                                            String::new(),
                                            "Schedule".to_string(),
                                            s_clone,
                                            r_clone,
                                            tx_clone,
                                        )
                                        .await;
                                    });
                                }
                                None => {
                                    if let Ok(Some(next_at)) = compute_next_run(&wf.trigger, now) {
                                        wf.next_run_at = Some(next_at);
                                        let _ = sched_store.upsert_workflow(&wf);
                                    }
                                }
                                _ => {}
                            }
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
                        RuntimeCommand::CancelAgent { agent_id } => {
                            runner.cancel_agent(agent_id).await;
                        }
                        RuntimeCommand::RefreshDiscovery => {
                            spawn_discovery(event_tx.clone(), repaint_for_thread.clone());
                        }
                        RuntimeCommand::TriggerWorkflow {
                            workflow_id,
                            initial_input,
                            trigger_source,
                        } => {
                            let workflows = store.load_all_workflows().unwrap_or_default();
                            if let Some(wf) = workflows.into_iter().find(|w| w.id == workflow_id) {
                                let s_clone = store.clone();
                                let r_clone = runner.clone();
                                let tx_clone = event_tx.clone();
                                tokio::spawn(async move {
                                    execute_workflow(
                                        wf,
                                        initial_input,
                                        trigger_source,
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
                    }
                }
            });
        })
        .expect("Failed to spawn runtime thread");

    RuntimeHandle {
        cmd_tx,
        event_rx,
        repaint_ctx,
    }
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
        let (agy_quota, claude_stats) =
            tokio::join!(fetch_agy_usage(), read_claude_local_stats());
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
