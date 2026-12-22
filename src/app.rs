use chrono::Utc;
use eframe::egui;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use uuid::Uuid;

use crate::db::Store;
use crate::model::{
    ActivityEntry, AgentConfig, AgentStatus, AgentUsageStats, AgyQuotaSnapshot, BehaviorPreset,
    BrowserAccess, ChatMessage, ClaudeRateLimitWindow, ClaudeUsageSnapshot, DiscoveredMcp, Lab,
    LabGitStatus, LabLink, MemoryEntry, MemorySource, MessageRole, ModelOption, PermissionMode,
    PresetKind, StationKind, ToolCallRecord, ToolCallStatus, Workflow, WorkflowRun,
};
use crate::runtime::agy::build_agy_interactive_args;
use crate::runtime::cdp::{self, BrowserConnectionStatus, BrowserTarget};
use crate::runtime::claude::build_claude_interactive_args;
use crate::runtime::scheduler::{compute_next_run, resolve_linked_dirs};
use crate::runtime::slash::{builtin_slash_commands, slash_invocation, SlashCatalog};
use crate::runtime::terminal::{GridSize, TerminalSession};
use crate::runtime::{RuntimeCommand, RuntimeEvent, RuntimeHandle, TurnRequest};
use crate::sim::WorldSim;
use crate::ui::agent_window::{show_agent_window, AgentTab, AgentWindowAction, AgentWindowState};
use crate::ui::canvas::{
    show_world_canvas, CanvasAction, CanvasCamera, CanvasInteraction, CanvasTelemetry,
};
use crate::ui::lab_dialog::{
    show_add_agent_dialog, show_connect_labs_dialog, show_lab_dialog, AddAgentAction,
    AddAgentDialogState, ConnectLabsAction, ConnectLabsDialogState, LabDialogAction,
    LabDialogState,
};
use crate::ui::persona_dialog::{show_persona_dialog, PersonaDialogAction, PersonaDialogState};
use crate::ui::settings_panel::{show_settings_panel, SettingsPanelAction, SettingsPanelState};
use crate::ui::sidebar::{show_sidebar, SidebarAction};
use crate::ui::theme::{self, AppSettings, ThemeConfig};
use crate::ui::top_bar::{show_top_bar, TopBarAction};
use crate::ui::workflow_panel::{
    show_workflow_panel, WorkflowPanelAction, WorkflowPanelState, WorkflowPanelTab,
};

/// Logs a failed persistence call instead of silently dropping it.
fn log_db<E: std::fmt::Display>(what: &str, res: Result<(), E>) {
    if let Err(e) = res {
        tracing::error!("Failed to {what}: {e}");
    }
}

/// Whether a chat prompt goes to the CLI exactly as typed: both `claude -p`
/// and `agy -p` only expand a slash command when it is first in the prompt,
/// so no feedback, snapshot, or persona/reminder header may go in front of it.
///
/// The CLI's own list is authoritative. Before it arrives, a folder scan
/// lists only skills and custom commands, so the name must be in the scan or
/// in the provider's known built-ins (`/compact`, `/usage`, ...), so a stray
/// `/etc is broken` stays plain text. With nothing discovered yet, any
/// command-shaped name counts.
pub fn sends_prompt_unchanged(
    agent: &AgentConfig,
    prompt: &str,
    catalog: Option<&SlashCatalog>,
) -> bool {
    let Some(name) = slash_invocation(prompt, &[]) else {
        return false;
    };
    let Some(catalog) = catalog.filter(|c| !c.commands.is_empty()) else {
        return true;
    };
    catalog.commands.iter().any(|c| c.name == name)
        || (!catalog.from_cli && builtin_slash_commands(agent.provider).contains(&name))
}

/// Persona handling for one `agy` turn. Returns whether this turn must carry
/// `[System Persona & Instructions]` on a resumed session (`force`), and
/// whether the persona is still owed after it (`pending`).
///
/// A raw slash command skips the persona header, so when it opens a fresh
/// session the persona stays owed until the next normal turn.
pub fn agy_persona_step(
    raw_prompt: bool,
    has_session: bool,
    has_system_prompt: bool,
    pending: bool,
) -> (bool, bool) {
    if raw_prompt {
        (false, pending || (!has_session && has_system_prompt))
    } else {
        (pending, false)
    }
}

/// The agent a runtime event is about, or `None` for global events.
pub fn runtime_event_agent(ev: &RuntimeEvent) -> Option<Uuid> {
    match ev {
        RuntimeEvent::SessionBound { agent_id, .. }
        | RuntimeEvent::SessionReset { agent_id, .. }
        | RuntimeEvent::SessionCompacted { agent_id, .. }
        | RuntimeEvent::StatusChanged { agent_id, .. }
        | RuntimeEvent::TextDelta { agent_id, .. }
        | RuntimeEvent::ToolStarted { agent_id, .. }
        | RuntimeEvent::ToolFinished { agent_id, .. }
        | RuntimeEvent::SubAgentSpawned { agent_id, .. }
        | RuntimeEvent::PermissionBlocked { agent_id, .. }
        | RuntimeEvent::TurnCompleted { agent_id, .. }
        | RuntimeEvent::TurnFailed { agent_id, .. }
        | RuntimeEvent::WorkflowTriggeredMessage { agent_id, .. }
        | RuntimeEvent::SlashCommandsDiscovered { agent_id, .. } => Some(*agent_id),
        RuntimeEvent::DiscoveryUpdated { .. }
        | RuntimeEvent::ClaudeRateLimitUpdated(_)
        | RuntimeEvent::WorkflowRunUpdated(_)
        | RuntimeEvent::HandoffPacketFired { .. }
        | RuntimeEvent::LabGitStatusesUpdated(_)
        | RuntimeEvent::AgyBrowserRegistered(_)
        | RuntimeEvent::BrowserTargets(_)
        | RuntimeEvent::BrowserStatus(_)
        | RuntimeEvent::BrowserTargetClosed { .. }
        | RuntimeEvent::BrowserDecodeError { .. } => None,
    }
}

pub fn resolve_active_browser_watcher(
    current_active: Option<Uuid>,
    open_browser_agents: &[Uuid],
) -> Option<Uuid> {
    if let Some(active) = current_active {
        if open_browser_agents.contains(&active) {
            return Some(active);
        }
    }
    open_browser_agents.first().copied()
}

/// Adds a tool call to a message, or refreshes the existing record with the same
/// call id (summary, name, station). Returns the replaced record's old values
/// when it was an update. Status and start time of an existing record are kept.
pub fn upsert_tool_call(
    calls: &mut Vec<ToolCallRecord>,
    incoming: ToolCallRecord,
) -> Option<ToolCallRecord> {
    match calls.iter_mut().find(|t| t.id == incoming.id) {
        Some(existing) => {
            let old = existing.clone();
            existing.name = incoming.name;
            existing.summary = incoming.summary;
            existing.station = incoming.station;
            Some(old)
        }
        None => {
            calls.push(incoming);
            None
        }
    }
}

/// Applies an agent edited in the Config tab on top of the live agent.
///
/// The tab edits a snapshot taken earlier; the live session binding is not
/// editable there, so the current one is kept instead of being overwritten by
/// the stale copy. A session belongs to one CLI, and Claude sessions are also
/// looked up by working directory, so the session is dropped when the provider
/// changes or a Claude agent moves to a lab with a different folder.
///
/// The permission mode can also change while the tab is open (the approval
/// banner's "Switch Agent to Auto"). `baseline` is the agent as it was when the
/// draft was taken: the draft's mode only wins if the user actually changed it
/// there; otherwise the live mode is kept. Without a baseline the live mode is
/// kept, since silently re-applying a stale (possibly weaker or stronger) mode
/// is the worse failure.
pub fn merge_saved_agent(
    existing: &AgentConfig,
    mut updated: AgentConfig,
    baseline: Option<&AgentConfig>,
    labs: &[Lab],
) -> AgentConfig {
    let user_changed_permission =
        baseline.is_some_and(|b| b.permission_mode != updated.permission_mode);
    if !user_changed_permission {
        updated.permission_mode = existing.permission_mode;
    }
    let user_changed_browser = baseline.is_some_and(|b| b.browser_access != updated.browser_access);
    if !user_changed_browser {
        updated.browser_access = existing.browser_access;
    }
    // The kind is never edited in the Config tab. Overseers stay in their Lab,
    // and nothing moves into the Command Lab (it holds only the EO).
    updated.kind = existing.kind;
    let target_is_command = labs
        .iter()
        .any(|l| l.id == updated.lab_id && l.is_command());
    if existing.is_overseer() || target_is_command {
        updated.lab_id = existing.lab_id;
    }
    let root_of = |id: Uuid| labs.iter().find(|l| l.id == id).map(|l| &l.root_path);
    updated.session_id = existing.session_id.clone();
    let provider_changed = existing.provider != updated.provider;
    let claude_cwd_changed = updated.provider == crate::model::Provider::Claude
        && root_of(existing.lab_id) != root_of(updated.lab_id);
    if provider_changed || claude_cwd_changed {
        updated.session_id = None;
    }
    updated
}

/// Applies a Lab saved in the Lab dialog on top of the live Lab.
///
/// The dialog is non-modal and edits a snapshot: canvas geometry and
/// collapse state may have changed on the canvas meanwhile, and an overseer
/// may have changed `auto_watch`. Those live values are kept unless the user
/// edited them in the dialog (`auto_watch_baseline` is the value it opened
/// with). The kind is never edited there, and the Command Lab keeps its
/// generated name and folder. A new Lab (`existing` is `None`) is Standard.
pub fn merge_saved_lab(
    existing: Option<&Lab>,
    mut draft: Lab,
    auto_watch_baseline: Option<bool>,
) -> Lab {
    match existing {
        Some(live) => {
            draft.canvas_pos = live.canvas_pos;
            draft.canvas_size = live.canvas_size;
            draft.collapsed = live.collapsed;
            draft.kind = live.kind;
            if draft.auto_watch == auto_watch_baseline {
                draft.auto_watch = live.auto_watch;
            }
            if live.is_command() {
                draft.name = live.name.clone();
                draft.root_path = live.root_path.clone();
                draft.auto_watch = None;
            }
        }
        None => draft.kind = crate::model::LabKind::Standard,
    }
    draft
}

/// Removes expired unlocked memories for agents with `memory_auto_prune` enabled.
fn prune_expired_memories(store: &Store) -> usize {
    let cutoff = Utc::now() - chrono::Duration::days(crate::overseer::memory::MEMORY_TTL_DAYS);
    match store.prune_memories(cutoff) {
        Ok(0) => 0,
        Ok(n) => {
            tracing::info!(pruned = n, "Pruned expired agent memories");
            n
        }
        Err(e) => {
            tracing::error!("Failed to prune expired agent memories: {e}");
            0
        }
    }
}

pub struct AgentLabApp {
    store: Store,
    runtime: RuntimeHandle,
    repaint_registered: bool,

    // Domain state
    labs: Vec<Lab>,
    links: Vec<LabLink>,
    agents: Vec<AgentConfig>,
    statuses: HashMap<Uuid, AgentStatus>,
    messages: HashMap<Uuid, Vec<ChatMessage>>,
    activities: HashMap<Uuid, Vec<ActivityEntry>>,
    usage_stats: HashMap<Uuid, AgentUsageStats>,
    workflows: Vec<Workflow>,
    runs: Vec<WorkflowRun>,

    // Live discovery state
    agy_quota: Option<AgyQuotaSnapshot>,
    agy_models: Vec<ModelOption>,
    mcps: Vec<DiscoveredMcp>,
    claude_stats: Option<ClaudeUsageSnapshot>,
    claude_rate_limits: Vec<ClaudeRateLimitWindow>,
    git_statuses: HashMap<Uuid, LabGitStatus>,

    // Simulation & canvas state
    sim: WorldSim,
    camera: CanvasCamera,
    canvas_interaction: CanvasInteraction,
    last_frame: Instant,
    initial_fit_done: bool,

    // UI chrome state
    sidebar_open: bool,
    workflows_open: bool,
    settings_open: bool,
    settings_panel_state: SettingsPanelState,
    theme_config: ThemeConfig,
    app_settings: AppSettings,
    /// Theme edited since it was last written to SQLite. Saved once the pointer
    /// is released (not on every slider tick) or when the panel closes.
    theme_dirty: bool,
    /// App settings edited since last written to SQLite.
    settings_dirty: bool,
    scheduler_enabled: bool,
    open_agent_windows: Vec<Uuid>,
    agent_window_states: HashMap<Uuid, AgentWindowState>,
    /// Interactive CLI sessions (Terminal tab), kept alive when the window closes.
    terminals: HashMap<Uuid, TerminalSession>,
    /// Terminals whose exit was already reported to the runtime and the chat.
    terminal_exit_seen: HashSet<Uuid>,
    /// Slash commands and skills per agent (chat composer suggestions).
    slash_catalogs: HashMap<Uuid, SlashCatalog>,
    /// Folder scan id per agent whose skill folders were scanned (or are being
    /// scanned). A result whose id no longer matches is stale and dropped.
    slash_scans: HashMap<Uuid, u64>,
    /// Last folder scan id handed out.
    last_slash_scan_id: u64,
    /// `agy` agents whose first turn was a `raw_prompt` slash command and
    /// therefore still need `[System Persona & Instructions]` on their next
    /// normal turn. Mirrored in the store so it survives a restart.
    agy_persona_pending: HashSet<Uuid>,
    lab_dialog: Option<LabDialogState>,
    add_agent_dialog: Option<AddAgentDialogState>,
    connect_labs_dialog: Option<ConnectLabsDialogState>,
    persona_dialog: Option<PersonaDialogState>,
    /// User-created Role & Personality presets (built-ins live in `model::preset`).
    custom_presets: Vec<BehaviorPreset>,
    workflow_panel_state: WorkflowPanelState,

    // Overseers
    /// Command Lab folder: knowledge pack files and overseer memory.
    overseer_root: PathBuf,
    /// Global Lab Overseer auto-watch default (`app_settings`).
    auto_watch_default: bool,
    /// Per-overseer results of its last actions, prepended to its next turn.
    pending_feedback: HashMap<Uuid, Vec<String>>,
    /// Task origin, chain depth and rate limit of overseer dispatches.
    dispatch_guard: crate::overseer::guard::DispatchGuard,
    /// Worker events queued for each Lab's overseer (auto-watch).
    auto_watch: crate::overseer::watch::AutoWatch,
    /// Per overseer: length of its streaming reply when its last tool call
    /// started. Actions are read only from the text after it.
    reply_offsets: HashMap<Uuid, usize>,
    /// Applied, pending and rejected overseer actions (Actions tab).
    action_log: Vec<crate::overseer::log::ActionLogEntry>,
    /// Per-agent memory notes cached from SQLite (Memory tab, snapshots, worker prompts).
    agent_memories: HashMap<Uuid, Vec<MemoryEntry>>,
    /// When expired unlocked memories were last pruned.
    last_memory_prune: Instant,
    /// The theme was changed outside the theme dialog; apply it next frame.
    theme_reapply: bool,
    browser_status: BrowserConnectionStatus,
    browser_targets: Vec<BrowserTarget>,
    active_browser_watcher_agent: Option<Uuid>,
    browser_watcher_active: bool,
    browser_subscribed_target: Option<String>,
    browser_watcher_paused: bool,
    in_flight_browser_tools: HashMap<Uuid, HashSet<String>>,
    browser_target_owners: HashMap<String, Uuid>,
}

impl AgentLabApp {
    pub fn new(
        store: Store,
        runtime: RuntimeHandle,
        scheduler_enabled: bool,
        overseer_root: PathBuf,
    ) -> Self {
        let auto_watch_default = store.auto_watch_default();
        let labs = store.load_all_labs().unwrap_or_default();
        let links = store.load_all_links().unwrap_or_default();
        let agents = store.load_all_agents().unwrap_or_default();
        let custom_presets = store.load_custom_presets().unwrap_or_default();
        let workflows = store.load_all_workflows().unwrap_or_default();
        let runs = store.load_recent_workflow_runs(40).unwrap_or_default();

        match store.import_legacy_memory(&overseer_root) {
            Ok(0) => {}
            Ok(n) => tracing::info!(imported = n, "Imported legacy overseer memory notes"),
            Err(e) => tracing::error!("Failed to import legacy overseer memory: {e}"),
        }
        prune_expired_memories(&store);
        let agent_memories = store.load_all_memories().unwrap_or_default();
        let last_memory_prune = Instant::now();

        let mut usage_stats = HashMap::new();
        for st in store.load_all_usage_stats().unwrap_or_default() {
            usage_stats.insert(st.agent_id, st);
        }

        let agy_persona_pending: HashSet<Uuid> = agents
            .iter()
            .filter(|a| a.provider == crate::model::Provider::Agy)
            .map(|a| a.id)
            .filter(|id| store.agy_persona_pending(*id))
            .collect();

        let mut messages = HashMap::new();
        let mut statuses = HashMap::new();
        for a in &agents {
            let msgs = store.load_messages(a.id, 100).unwrap_or_default();
            messages.insert(a.id, msgs);
            statuses.insert(a.id, AgentStatus::Idle);
        }

        let now = Utc::now();
        let claude_rate_limits: Vec<ClaudeRateLimitWindow> = store
            .get_setting("claude_rate_limits_json")
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str::<Vec<ClaudeRateLimitWindow>>(&raw).ok())
            .unwrap_or_default()
            .into_iter()
            .filter(|rl| !rl.is_expired(now))
            .collect();

        let theme_config: ThemeConfig = store
            .get_setting(theme::THEME_SETTINGS_KEY)
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str::<ThemeConfig>(&raw).ok())
            .unwrap_or_default();

        let app_settings: AppSettings = store
            .get_setting(theme::APP_SETTINGS_KEY)
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str::<AppSettings>(&raw).ok())
            .unwrap_or_default();
        let sidebar_open = app_settings.sidebar_open_on_startup;
        runtime.send(RuntimeCommand::SetSessionPolicy(
            app_settings.session_policy(),
        ));
        runtime.send(RuntimeCommand::SetBrowserEndpoint {
            host: app_settings.browser_cdp_host.clone(),
            port: app_settings.browser_cdp_port,
        });
        let mut dispatch_guard = crate::overseer::guard::DispatchGuard::default();
        dispatch_guard.set_max_depth(app_settings.max_chain_depth);

        Self {
            store,
            runtime,
            repaint_registered: false,
            labs,
            links,
            agents,
            statuses,
            messages,
            activities: HashMap::new(),
            usage_stats,
            workflows,
            runs,
            agy_quota: None,
            agy_models: Vec::new(),
            mcps: Vec::new(),
            claude_stats: None,
            claude_rate_limits,
            git_statuses: HashMap::new(),
            sim: WorldSim::default(),
            camera: CanvasCamera::default(),
            canvas_interaction: CanvasInteraction::default(),
            last_frame: Instant::now(),
            initial_fit_done: false,
            sidebar_open,
            workflows_open: false,
            settings_open: false,
            settings_panel_state: SettingsPanelState::default(),
            theme_config,
            app_settings,
            theme_dirty: false,
            settings_dirty: false,
            scheduler_enabled,
            open_agent_windows: Vec::new(),
            agent_window_states: HashMap::new(),
            terminals: HashMap::new(),
            terminal_exit_seen: HashSet::new(),
            slash_catalogs: HashMap::new(),
            slash_scans: HashMap::new(),
            last_slash_scan_id: 0,
            agy_persona_pending,
            lab_dialog: None,
            add_agent_dialog: None,
            connect_labs_dialog: None,
            persona_dialog: None,
            custom_presets,
            workflow_panel_state: WorkflowPanelState::default(),
            overseer_root,
            auto_watch_default,
            pending_feedback: HashMap::new(),
            dispatch_guard,
            auto_watch: Default::default(),
            reply_offsets: HashMap::new(),
            action_log: Vec::new(),
            agent_memories,
            last_memory_prune,
            theme_reapply: false,
            browser_status: BrowserConnectionStatus::Disconnected {
                reason: "Not watching".to_string(),
            },
            browser_targets: Vec::new(),
            active_browser_watcher_agent: None,
            browser_watcher_active: false,
            browser_subscribed_target: None,
            browser_watcher_paused: false,
            in_flight_browser_tools: HashMap::new(),
            browser_target_owners: HashMap::new(),
        }
    }

    fn agent_name(&self, agent_id: Uuid) -> String {
        self.agents
            .iter()
            .find(|a| a.id == agent_id)
            .map(|a| a.name.clone())
            .unwrap_or_else(|| "?".to_string())
    }

    /// Runs `f` on the executor's view of the app state.
    fn with_overseer_world<R>(
        &mut self,
        f: impl FnOnce(
            &mut crate::overseer::executor::OverseerWorld<'_>,
            &mut crate::overseer::guard::DispatchGuard,
        ) -> R,
    ) -> R {
        let live_terminals: HashSet<Uuid> = self
            .terminals
            .iter()
            .filter(|(_, t)| !t.has_exited())
            .map(|(id, _)| *id)
            .collect();
        let mut world = crate::overseer::executor::OverseerWorld {
            store: &self.store,
            labs: &mut self.labs,
            agents: &mut self.agents,
            links: &mut self.links,
            workflows: &mut self.workflows,
            statuses: &self.statuses,
            live_terminals: &live_terminals,
            scheduler_enabled: &mut self.scheduler_enabled,
            auto_watch_default: &mut self.auto_watch_default,
            theme: &mut self.theme_config,
            custom_presets: &self.custom_presets,
            command_root: &self.overseer_root,
        };
        f(&mut world, &mut self.dispatch_guard)
    }

    /// Approves (re-validates and applies) or rejects a pending overseer action.
    fn resolve_pending_action(&mut self, entry_id: Uuid, approve: bool) {
        use crate::overseer::executor::{execute_action, ActionOutcome};
        use crate::overseer::log::{target_of, ActionStatus};
        let Some(idx) = self
            .action_log
            .iter()
            .position(|e| e.id == entry_id && e.is_pending())
        else {
            return;
        };
        let entry = self.action_log[idx].clone();
        let (outcome, effects) = if approve {
            // The target may have changed or gone since the action was queued.
            self.with_overseer_world(|world, guard| {
                execute_action(
                    world,
                    guard,
                    entry.actor,
                    &entry.action,
                    true,
                    Instant::now(),
                )
            })
        } else {
            (
                ActionOutcome::Rejected("rejected by the user".to_string()),
                Vec::new(),
            )
        };
        let line = match &outcome {
            ActionOutcome::Applied(m) => {
                format!("APPROVED AND APPLIED {}: {m}", entry.action.describe())
            }
            ActionOutcome::Rejected(m) => format!("REJECTED {}: {m}", entry.action.describe()),
            ActionOutcome::Pending(m) => format!("STILL PENDING {}: {m}", entry.action.describe()),
        };
        if let Some(e) = self.action_log.iter_mut().find(|e| e.id == entry_id) {
            e.status = ActionStatus::from(outcome);
            e.target = target_of(&effects);
        }
        if self.agents.iter().any(|a| a.id == entry.actor) {
            self.push_system_message(entry.actor, line.clone());
            self.pending_feedback
                .entry(entry.actor)
                .or_default()
                .push(line);
        }
        self.apply_overseer_effects(effects);
    }

    /// Parses and applies the actions in an agent's final reply (an overseer's
    /// actions or a worker's report), logs them, queues feedback for its next
    /// turn and carries out the effects.
    fn handle_overseer_reply(&mut self, actor: Uuid, final_reply: &str) {
        use crate::overseer::executor::process_reply;
        use crate::overseer::log::{push_entries, ActionLogEntry};
        let report = self.with_overseer_world(|world, guard| {
            process_reply(world, guard, actor, final_reply, Instant::now())
        });
        if report.results.is_empty() && report.parse_errors.is_empty() {
            return;
        }
        let lines = report.feedback_lines();
        let heading = if self.agents.iter().any(|a| a.id == actor && a.is_overseer()) {
            "Overseer actions"
        } else {
            "Agent Lab actions"
        };
        self.push_system_message(actor, format!("{heading}:\n- {}", lines.join("\n- ")));
        self.pending_feedback
            .entry(actor)
            .or_default()
            .extend(lines);
        let entries: Vec<ActionLogEntry> = report
            .results
            .iter()
            .map(|(a, o)| ActionLogEntry::new(actor, a.clone(), o.clone().into(), &report.effects))
            .collect();
        push_entries(&mut self.action_log, entries);
        self.apply_overseer_effects(report.effects);
    }

    /// Carries out executor effects that need the app (runtime, sim, memory).
    fn apply_overseer_effects(&mut self, effects: Vec<crate::overseer::executor::Effect>) {
        use crate::overseer::executor::Effect;
        for effect in effects {
            match effect {
                Effect::Dispatch {
                    from,
                    to,
                    prompt,
                    depth,
                } => {
                    let from_name = self.agent_name(from);
                    self.start_turn(
                        to,
                        format!("[Task from {from_name}]\n{prompt}"),
                        None,
                        crate::overseer::guard::TaskOrigin {
                            sender: Some(from),
                            depth,
                        },
                    );
                }
                Effect::Packet {
                    from_lab,
                    to_lab,
                    from_agent,
                    to_agent,
                    label,
                } => self
                    .sim
                    .fire_packet(from_lab, to_lab, from_agent, to_agent, label),
                Effect::Report {
                    from,
                    to,
                    summary,
                    depth,
                } => {
                    let from_name = self.agent_name(from);
                    let lab_name = self
                        .agents
                        .iter()
                        .find(|a| a.id == from)
                        .and_then(|a| self.labs.iter().find(|l| l.id == a.lab_id))
                        .map(|l| l.name.clone())
                        .unwrap_or_default();
                    let text = format!("REPORT from {from_name} (Lab {lab_name}): {summary}");
                    self.push_system_message(to, text.clone());
                    self.pending_feedback.entry(to).or_default().push(text);
                    // A worker's report wakes its Lab Overseer when auto-watch
                    // is on; otherwise the LO reads it on its next turn.
                    let to_lo = self
                        .agents
                        .iter()
                        .any(|a| a.id == to && a.kind == crate::model::AgentKind::LabOverseer);
                    if to_lo {
                        self.note_watch_event(
                            from,
                            crate::overseer::watch::WatchKind::WorkerReport(summary),
                            depth,
                        );
                    }
                }
                Effect::TriggerWorkflow { workflow_id, input } => {
                    self.runtime.send(RuntimeCommand::TriggerWorkflow {
                        workflow_id,
                        initial_input: input,
                        trigger_source: "Overseer".to_string(),
                    });
                }
                Effect::SchedulerChanged(v) => {
                    self.runtime.send(RuntimeCommand::SetSchedulerEnabled(v));
                }
                Effect::ThemeChanged => {
                    self.theme_dirty = true;
                    self.theme_reapply = true;
                }
                Effect::LabCreated(_) => self.runtime.send(RuntimeCommand::RefreshGitStatuses),
                Effect::LabRemoved(id) => self.forget_lab(id),
                Effect::AgentCreated(id) => {
                    self.statuses.insert(id, AgentStatus::Idle);
                    self.messages.entry(id).or_default();
                }
                Effect::AgentEdited(id) => {
                    // An open Config draft is now stale; re-take it on next open.
                    if let Some(st) = self.agent_window_states.get_mut(&id) {
                        st.config_draft = None;
                        st.config_baseline = None;
                    }
                }
                Effect::AgentRemoved(id) => self.forget_agent(id),
                Effect::MemoryChanged(id) => self.reload_agent_memories(id),
            }
        }
    }

    fn reload_agent_memories(&mut self, agent_id: Uuid) {
        match self.store.list_memories(agent_id) {
            Ok(list) => {
                if list.is_empty() {
                    self.agent_memories.remove(&agent_id);
                } else {
                    self.agent_memories.insert(agent_id, list);
                }
            }
            Err(e) => tracing::error!(%agent_id, "Failed to reload agent memories: {e}"),
        }
    }

    fn memories_for(&self, agent_id: Uuid) -> &[MemoryEntry] {
        self.agent_memories
            .get(&agent_id)
            .map(|v| v.as_slice())
            .unwrap_or(&[])
    }

    /// Snapshot an overseer sees at the start of a turn.
    fn overseer_snapshot(&self, agent: &AgentConfig) -> String {
        use crate::overseer::snapshot::{build_env_snapshot, build_lab_snapshot, SnapshotInput};
        let input = SnapshotInput {
            labs: &self.labs,
            agents: &self.agents,
            statuses: &self.statuses,
            links: &self.links,
            workflows: &self.workflows,
            messages: &self.messages,
            scheduler_enabled: self.scheduler_enabled,
            theme_name: &self.theme_config.preset_name,
            auto_watch_default: self.auto_watch_default,
            custom_presets: &self.custom_presets,
            memory: self.memories_for(agent.id),
            memory_auto_prune: agent.memory_auto_prune,
        };
        if agent.kind == crate::model::AgentKind::EnvOverseer {
            build_env_snapshot(&input)
        } else {
            build_lab_snapshot(agent.lab_id, &input)
        }
    }

    fn drain_runtime_events(&mut self) {
        while let Some(ev) = self.runtime.try_recv_event() {
            // Late events from a turn of an agent deleted meanwhile (e.g. the
            // cancellation result) must not resurrect its in-memory state.
            if let Some(agent_id) = runtime_event_agent(&ev) {
                if !self.agents.iter().any(|a| a.id == agent_id) {
                    continue;
                }
            }
            match ev {
                RuntimeEvent::SessionBound {
                    agent_id,
                    session_id,
                } => {
                    if let Some(a) = self.agents.iter_mut().find(|a| a.id == agent_id) {
                        a.session_id = Some(session_id);
                    }
                }
                RuntimeEvent::SessionReset {
                    agent_id,
                    idle_secs,
                } => {
                    if let Some(a) = self.agents.iter_mut().find(|a| a.id == agent_id) {
                        a.session_id = None;
                    }
                    self.set_agy_persona_pending(agent_id, false);
                    let mins = (idle_secs / 60).max(1);
                    let note = format!("Session auto-reset after {mins} min idle");
                    self.push_system_message(agent_id, note.clone());
                    self.push_activity(agent_id, "RESET", note, None);
                }
                RuntimeEvent::SessionCompacted {
                    agent_id,
                    before,
                    after,
                } => {
                    if let Some(st) = self.usage_stats.get_mut(&agent_id) {
                        st.last_context_tokens = after.unwrap_or(0);
                    }
                    let fmt_k = |n: u64| {
                        if n >= 1_000 {
                            format!("{}K", n / 1_000)
                        } else {
                            n.to_string()
                        }
                    };
                    let note = match after {
                        Some(after) => format!(
                            "Session auto-compacted ({} → {} tokens)",
                            fmt_k(before),
                            fmt_k(after)
                        ),
                        None => format!("Session auto-compacted (was {} tokens)", fmt_k(before)),
                    };
                    self.push_system_message(agent_id, note.clone());
                    self.push_activity(agent_id, "COMPACT", note, None);
                }
                RuntimeEvent::StatusChanged { agent_id, status } => {
                    self.note_entering_approval(agent_id, &status);
                    self.sim.record_status_changed(agent_id, &status);
                    self.push_activity(
                        agent_id,
                        "STATUS",
                        status.short_text(),
                        Some(status.target_station()),
                    );
                    self.statuses.insert(agent_id, status);
                }
                RuntimeEvent::TextDelta { agent_id, delta } => {
                    let msg = self.ensure_streaming_assistant_message(agent_id);
                    msg.content.push_str(&delta);
                }
                RuntimeEvent::ToolStarted {
                    agent_id,
                    call_id,
                    tool_name,
                    summary,
                    station,
                } => {
                    if let Some(lab_id) = self
                        .agents
                        .iter()
                        .find(|a| a.id == agent_id)
                        .map(|a| a.lab_id)
                    {
                        self.sim.record_tool_started(
                            lab_id, agent_id, &call_id, &tool_name, &summary, &station,
                        );
                    }
                    if station == StationKind::ToolBrowser {
                        self.in_flight_browser_tools
                            .entry(agent_id)
                            .or_default()
                            .insert(call_id.clone());
                    }
                    let detail = format!("{} -> {}", summary, station.short_label());
                    let reply_len = self
                        .ensure_streaming_assistant_message(agent_id)
                        .content
                        .len();
                    self.reply_offsets.insert(agent_id, reply_len);
                    let msg = self.ensure_streaming_assistant_message(agent_id);
                    // The runtime may re-report a call id with richer input; update
                    // the existing record instead of listing the tool twice.
                    let previous = upsert_tool_call(
                        &mut msg.tool_calls,
                        ToolCallRecord {
                            id: call_id,
                            name: tool_name,
                            summary: summary.clone(),
                            station: station.clone(),
                            status: ToolCallStatus::Running,
                            started_at: Utc::now(),
                            finished_at: None,
                        },
                    );
                    match previous {
                        Some(old) => {
                            let old_detail =
                                format!("{} -> {}", old.summary, old.station.short_label());
                            let log = self.activities.entry(agent_id).or_default();
                            if let Some(entry) = log
                                .iter_mut()
                                .rev()
                                .find(|e| e.kind == "TOOL" && e.detail == old_detail)
                            {
                                entry.detail = detail;
                                entry.station = Some(station);
                            } else {
                                self.push_activity(agent_id, "TOOL", detail, Some(station));
                            }
                        }
                        None => self.push_activity(agent_id, "TOOL", detail, Some(station)),
                    }
                }
                RuntimeEvent::ToolFinished {
                    agent_id,
                    call_id,
                    ok,
                    summary,
                } => {
                    self.sim.record_tool_finished(agent_id, &call_id);
                    if let Some(calls) = self.in_flight_browser_tools.get_mut(&agent_id) {
                        calls.remove(&call_id);
                        if calls.is_empty() {
                            self.in_flight_browser_tools.remove(&agent_id);
                        }
                    }
                    if let Some(msgs) = self.messages.get_mut(&agent_id) {
                        if let Some(last) = msgs.iter_mut().rev().find(|m| m.streaming) {
                            if let Some(tc) =
                                last.tool_calls.iter_mut().rev().find(|t| t.id == call_id)
                            {
                                tc.status = if ok {
                                    ToolCallStatus::Completed
                                } else {
                                    ToolCallStatus::Failed
                                };
                                tc.finished_at = Some(Utc::now());
                            }
                        }
                    }
                    self.push_activity(
                        agent_id,
                        if ok { "TOOL OK" } else { "TOOL ERR" },
                        summary,
                        None,
                    );
                }
                RuntimeEvent::SubAgentSpawned {
                    agent_id,
                    key,
                    label,
                    kind,
                    background,
                } => match self.sim.record_subagent_spawned(
                    agent_id,
                    key,
                    label.clone(),
                    kind,
                    background,
                ) {
                    None => self.push_activity(agent_id, "SUBAGENT", label, None),
                    Some(old_label) => {
                        if old_label != label {
                            let log = self.activities.entry(agent_id).or_default();
                            if let Some(entry) = log
                                .iter_mut()
                                .rev()
                                .find(|e| e.kind == "SUBAGENT" && e.detail == old_label)
                            {
                                entry.detail = label;
                            }
                        }
                    }
                },
                RuntimeEvent::PermissionBlocked {
                    agent_id,
                    reason,
                    pending_prompt,
                } => {
                    self.sim.record_status_changed(agent_id, &AgentStatus::Idle);
                    if let Some(msgs) = self.messages.get_mut(&agent_id) {
                        if let Some(last) = msgs.iter_mut().rev().find(|m| m.streaming) {
                            if let Some(tc) = last.tool_calls.last_mut() {
                                tc.status = ToolCallStatus::Blocked;
                            }
                        }
                    }
                    self.push_activity(agent_id, "APPROVAL", reason.clone(), None);
                    let status = AgentStatus::NeedsApproval {
                        reason,
                        pending_prompt,
                    };
                    self.note_entering_approval(agent_id, &status);
                    self.statuses.insert(agent_id, status);
                }
                RuntimeEvent::TurnCompleted {
                    agent_id,
                    final_text,
                    usage,
                    duration_secs,
                    is_workflow,
                } => {
                    self.in_flight_browser_tools.remove(&agent_id);
                    self.sim.record_status_changed(agent_id, &AgentStatus::Idle);
                    let msg = self.ensure_streaming_assistant_message(agent_id);
                    if msg.content.trim().is_empty() {
                        msg.content = final_text;
                    }
                    msg.streaming = false;
                    for tc in &mut msg.tool_calls {
                        if tc.status == ToolCallStatus::Running {
                            tc.status = ToolCallStatus::Completed;
                            tc.finished_at = Some(Utc::now());
                        }
                    }
                    let msg_clone = msg.clone();
                    let _ = self.store.upsert_message(&msg_clone);

                    // Actions (overseers) and reports (workers): only from the
                    // text after the last tool call, and never from
                    // workflow-step turns. The executor enforces each kind's scope.
                    let offset = self.reply_offsets.remove(&agent_id).unwrap_or(0);
                    if !is_workflow {
                        let reply =
                            crate::overseer::actions::final_reply(&msg_clone.content, offset);
                        self.handle_overseer_reply(agent_id, reply);
                    }
                    let origin = self.dispatch_guard.take_origin(agent_id);
                    // A worker finished a task its Lab Overseer sent: tell the LO.
                    if let Some(origin) = origin {
                        let sender_is_lab_lo = origin.sender.is_some_and(|s| {
                            self.agents.iter().any(|a| {
                                a.id == s
                                    && a.kind == crate::model::AgentKind::LabOverseer
                                    && self
                                        .agents
                                        .iter()
                                        .any(|w| w.id == agent_id && w.lab_id == a.lab_id)
                            })
                        });
                        if sender_is_lab_lo {
                            self.note_watch_event(
                                agent_id,
                                crate::overseer::watch::WatchKind::TaskDone(
                                    msg_clone.content.clone(),
                                ),
                                origin.depth,
                            );
                        }
                    }

                    let stats = self
                        .usage_stats
                        .entry(agent_id)
                        .or_insert_with(|| AgentUsageStats::empty(agent_id));
                    stats.record_turn(&usage, duration_secs);

                    self.push_activity(
                        agent_id,
                        "DONE",
                        format!(
                            "Completed in {:.1}s ({} tok, {} tools)",
                            duration_secs,
                            usage.effective_total(),
                            usage.tool_calls
                        ),
                        None,
                    );
                }
                RuntimeEvent::TurnFailed { agent_id, error } => {
                    self.in_flight_browser_tools.remove(&agent_id);
                    self.reply_offsets.remove(&agent_id);
                    let origin = self.dispatch_guard.take_origin(agent_id);
                    if let Some(kind) = crate::overseer::watch::WatchKind::from_turn_error(&error) {
                        self.note_watch_event(agent_id, kind, origin.map_or(0, |o| o.depth));
                    }
                    self.sim.record_status_changed(agent_id, &AgentStatus::Idle);
                    // Close any open streaming message first
                    if let Some(msgs) = self.messages.get_mut(&agent_id) {
                        if let Some(last) = msgs.iter_mut().rev().find(|m| m.streaming) {
                            last.streaming = false;
                            let _ = self.store.upsert_message(last);
                        }
                    }
                    let err_msg = ChatMessage::new(agent_id, MessageRole::System, error.clone());
                    let _ = self.store.upsert_message(&err_msg);
                    self.messages.entry(agent_id).or_default().push(err_msg);
                    self.push_activity(agent_id, "ERROR", error, None);
                }
                RuntimeEvent::DiscoveryUpdated {
                    agy_quota,
                    agy_models,
                    mcps,
                    claude_stats,
                } => {
                    if agy_quota.is_some() {
                        self.agy_quota = agy_quota;
                    }
                    if !agy_models.is_empty() {
                        self.agy_models = agy_models;
                    }
                    if !mcps.is_empty() {
                        self.mcps = mcps;
                    }
                    if let Some(mut cs) = claude_stats {
                        let now = Utc::now();
                        self.claude_rate_limits.retain(|rl| !rl.is_expired(now));
                        cs.rate_limits = self.claude_rate_limits.clone();
                        self.claude_stats = Some(cs);
                    }
                }
                RuntimeEvent::ClaudeRateLimitUpdated(rl) => {
                    let now = Utc::now();
                    self.claude_rate_limits.retain(|existing| {
                        existing.window != rl.window && !existing.is_expired(now)
                    });
                    if !rl.is_expired(now) {
                        self.claude_rate_limits.push(rl);
                    }
                    if let Ok(json) = serde_json::to_string(&self.claude_rate_limits) {
                        let _ = self.store.set_setting("claude_rate_limits_json", &json);
                    }
                    if let Some(ref mut cs) = self.claude_stats {
                        cs.rate_limits = self.claude_rate_limits.clone();
                    }
                }
                RuntimeEvent::WorkflowRunUpdated(run) => {
                    let finished = run.status.is_terminal();
                    if let Some(existing) = self.runs.iter_mut().find(|r| r.id == run.id) {
                        *existing = run;
                    } else {
                        self.runs.insert(0, run);
                        self.runs.truncate(60);
                    }
                    if finished {
                        self.workflows = self.store.load_all_workflows().unwrap_or_default();
                    }
                }
                RuntimeEvent::HandoffPacketFired {
                    from_lab,
                    to_lab,
                    from_agent,
                    to_agent,
                    label,
                } => {
                    self.sim
                        .fire_packet(from_lab, to_lab, from_agent, to_agent, label);
                }
                RuntimeEvent::WorkflowTriggeredMessage {
                    agent_id,
                    prompt,
                    workflow_name,
                } => {
                    let msg = ChatMessage::new(
                        agent_id,
                        MessageRole::WorkflowHandoff,
                        format!("[Workflow: {}]\n{}", workflow_name, prompt),
                    );
                    let _ = self.store.upsert_message(&msg);
                    self.messages.entry(agent_id).or_default().push(msg);
                }
                RuntimeEvent::LabGitStatusesUpdated(map) => {
                    self.git_statuses = map;
                }
                RuntimeEvent::SlashCommandsDiscovered {
                    agent_id,
                    provider,
                    commands,
                    from_cli,
                    scan_id,
                } => {
                    // Drop results for deleted agents, provider switches, and
                    // folder scans made stale by a lab/provider change meanwhile
                    // (even when a newer scan is already running).
                    let provider_matches = self
                        .agents
                        .iter()
                        .any(|a| a.id == agent_id && a.provider == provider);
                    let scan_current = match scan_id {
                        None => from_cli,
                        Some(id) => self.slash_scans.get(&agent_id) == Some(&id),
                    };
                    if !provider_matches || !scan_current {
                        continue;
                    }
                    let merged = self
                        .slash_catalogs
                        .get(&agent_id)
                        .cloned()
                        .unwrap_or_default()
                        .merged(&commands, from_cli);
                    self.slash_catalogs.insert(agent_id, merged);
                    // The CLI list has no descriptions; the folder scan has them.
                    if from_cli {
                        self.request_slash_scan(agent_id);
                    }
                }
                RuntimeEvent::AgyBrowserRegistered(res) => {
                    self.settings_panel_state.browser_register_in_flight = false;
                    let ok = res.is_ok();
                    self.settings_panel_state.browser_register_status = Some(res);
                    if ok {
                        self.runtime.send(RuntimeCommand::RefreshDiscovery);
                    }
                }
                RuntimeEvent::BrowserStatus(status) => {
                    self.browser_status = status;
                }
                RuntimeEvent::BrowserTargets(next_targets) => {
                    let newly_attributed = cdp::attribute_browser_targets(
                        &self.browser_targets,
                        &next_targets,
                        &self.in_flight_browser_tools,
                        &mut self.browser_target_owners,
                    );
                    self.browser_targets = next_targets;
                    for &agent_id in &self.open_agent_windows {
                        if let Some(win_state) = self.agent_window_states.get_mut(&agent_id) {
                            if !win_state.browser.follow_agent {
                                continue;
                            }
                            if let Some((owner_id, ref changed_tid)) = newly_attributed {
                                if owner_id == agent_id {
                                    win_state.browser.selected_target_id =
                                        Some(changed_tid.clone());
                                    win_state.browser.last_error = None;
                                    continue;
                                }
                            }
                            if win_state.browser.selected_target_id.is_none() {
                                if let Some(owned) = self.browser_targets.iter().rev().find(|t| {
                                    self.browser_target_owners.get(&t.target_id) == Some(&agent_id)
                                }) {
                                    win_state.browser.selected_target_id =
                                        Some(owned.target_id.clone());
                                    win_state.browser.last_error = None;
                                }
                            }
                        }
                    }
                    self.reconcile_browser_watcher();
                }
                RuntimeEvent::BrowserTargetClosed { target_id } => {
                    self.browser_target_owners.remove(&target_id);
                    for win_state in self.agent_window_states.values_mut() {
                        let matched_selected = win_state.browser.selected_target_id.as_deref()
                            == Some(target_id.as_str());
                        let matched_auto = win_state.active_tab == AgentTab::Browser
                            && win_state.browser.selected_target_id.is_none();
                        if matched_selected || matched_auto {
                            if matched_selected {
                                win_state.browser.selected_target_id = None;
                            }
                            win_state.browser.drop_texture();
                            win_state.browser.last_error = Some(
                                "Watched tab was closed. Pick another tab or wait for the agent to open one."
                                    .to_string(),
                            );
                        }
                    }
                    self.reconcile_browser_watcher();
                }
                RuntimeEvent::BrowserDecodeError { target_id, message } => {
                    if let Some(active_agent_id) = self.active_browser_watcher_agent {
                        if let Some(win_state) = self.agent_window_states.get_mut(&active_agent_id)
                        {
                            let matches_target = win_state.browser.selected_target_id.is_none()
                                || win_state.browser.selected_target_id.as_deref()
                                    == Some(target_id.as_str());
                            if matches_target {
                                win_state.browser.last_error = Some(message);
                            }
                        }
                    }
                }
            }
        }
        if let Some(frame) = self.runtime.take_latest_browser_frame() {
            if let Some(active_agent_id) = self.active_browser_watcher_agent {
                if self.open_agent_windows.contains(&active_agent_id) {
                    if let Some(win_state) = self.agent_window_states.get_mut(&active_agent_id) {
                        if win_state.active_tab == AgentTab::Browser {
                            let matches_target = win_state.browser.selected_target_id.is_none()
                                || win_state.browser.selected_target_id.as_deref()
                                    == Some(frame.target_id.as_str());
                            if matches_target {
                                win_state.browser.pending_image = Some(frame.image);
                                win_state.browser.last_url = frame.url;
                                win_state.browser.last_title = frame.title;
                                win_state.browser.last_error = None;
                            }
                        }
                    }
                }
            }
        }
    }

    fn ensure_streaming_assistant_message(&mut self, agent_id: Uuid) -> &mut ChatMessage {
        let list = self.messages.entry(agent_id).or_default();
        let needs_new = list
            .last()
            .map(|m| !(m.role == MessageRole::Assistant && m.streaming))
            .unwrap_or(true);
        if needs_new {
            let mut msg = ChatMessage::new(agent_id, MessageRole::Assistant, "");
            msg.streaming = true;
            list.push(msg);
        }
        list.last_mut().expect("message pushed")
    }

    fn push_activity(
        &mut self,
        agent_id: Uuid,
        kind: &str,
        detail: String,
        station: Option<crate::model::StationKind>,
    ) {
        let log = self.activities.entry(agent_id).or_default();
        log.push(ActivityEntry {
            timestamp: Utc::now(),
            kind: kind.to_string(),
            detail,
            station,
        });
        if log.len() > 150 {
            log.drain(0..(log.len() - 150));
        }
    }

    fn open_agent_window(&mut self, agent_id: Uuid) {
        let was_open = self.open_agent_windows.contains(&agent_id);
        if !was_open {
            self.open_agent_windows.push(agent_id);
        }
        let state = self.agent_window_states.entry(agent_id).or_default();
        if !was_open {
            // A config draft kept from an earlier session of this window is stale.
            state.config_draft = None;
            state.config_baseline = None;
            state.avatar_picker = None;
        }
    }

    /// Cancels any running turn for a deleted agent and drops all of its
    /// in-memory state. The caller is responsible for the SQLite delete.
    fn forget_agent(&mut self, agent_id: Uuid) {
        self.runtime.send(RuntimeCommand::CancelAgent { agent_id });
        self.agents.retain(|a| a.id != agent_id);
        self.open_agent_windows.retain(|id| *id != agent_id);
        self.agent_window_states.remove(&agent_id);
        self.close_terminal(agent_id);
        self.messages.remove(&agent_id);
        self.statuses.remove(&agent_id);
        self.activities.remove(&agent_id);
        self.usage_stats.remove(&agent_id);
        self.sim.agents.remove(&agent_id);
        self.sim.agent_chips.remove(&agent_id);
        self.sim.sub_agents.remove(&agent_id);
        self.sim.turn_started_at.remove(&agent_id);
        self.dispatch_guard.forget(agent_id);
        self.pending_feedback.remove(&agent_id);
        self.reply_offsets.remove(&agent_id);
        self.slash_catalogs.remove(&agent_id);
        self.slash_scans.remove(&agent_id);
        self.agy_persona_pending.remove(&agent_id);
        self.action_log.retain(|e| e.actor != agent_id);
        self.agent_memories.remove(&agent_id);
        self.auto_watch.forget_agent(agent_id);
        self.in_flight_browser_tools.remove(&agent_id);
        self.browser_target_owners
            .retain(|_, owner| *owner != agent_id);
        self.reconcile_browser_watcher();
    }

    fn reconcile_browser_watcher(&mut self) {
        let mut open_browser_agents: Vec<Uuid> = Vec::new();
        for &agent_id in &self.open_agent_windows {
            let has_browser = self
                .agents
                .iter()
                .any(|a| a.id == agent_id && a.browser_access == BrowserAccess::Attach);
            let on_browser_tab = self
                .agent_window_states
                .get(&agent_id)
                .is_some_and(|w| w.active_tab == AgentTab::Browser);
            if has_browser && on_browser_tab {
                open_browser_agents.push(agent_id);
            }
        }

        let active_browser_agent =
            resolve_active_browser_watcher(self.active_browser_watcher_agent, &open_browser_agents);
        self.active_browser_watcher_agent = active_browser_agent;

        for (agent_id, win_state) in &mut self.agent_window_states {
            if active_browser_agent != Some(*agent_id)
                && (win_state.browser.texture.is_some()
                    || win_state.browser.pending_image.is_some())
            {
                win_state.browser.drop_texture();
            }
        }

        match active_browser_agent {
            None => {
                if self.browser_watcher_active {
                    self.browser_watcher_active = false;
                    self.browser_subscribed_target = None;
                    self.browser_watcher_paused = false;
                    self.runtime.send(RuntimeCommand::BrowserUnsubscribe);
                }
            }
            Some(agent_id) => {
                let (desired_target, desired_paused) = self
                    .agent_window_states
                    .get(&agent_id)
                    .map(|w| (w.browser.selected_target_id.clone(), w.browser.paused))
                    .unwrap_or((None, false));
                if !self.browser_watcher_active || self.browser_subscribed_target != desired_target
                {
                    self.browser_watcher_active = true;
                    self.browser_subscribed_target = desired_target.clone();
                    self.runtime.send(RuntimeCommand::BrowserSubscribe {
                        target_id: desired_target,
                    });
                }
                if self.browser_watcher_paused != desired_paused {
                    self.browser_watcher_paused = desired_paused;
                    self.runtime
                        .send(RuntimeCommand::BrowserPause(desired_paused));
                }
            }
        }
    }

    /// Queues an auto-watch event when a worker starts waiting for approval
    /// (not again while it already waits).
    fn note_entering_approval(&mut self, agent_id: Uuid, status: &AgentStatus) {
        let AgentStatus::NeedsApproval { reason, .. } = status else {
            return;
        };
        let already = matches!(
            self.statuses.get(&agent_id),
            Some(AgentStatus::NeedsApproval { .. })
        );
        if !already {
            let depth = self.dispatch_guard.depth(agent_id);
            self.note_watch_event(
                agent_id,
                crate::overseer::watch::WatchKind::NeedsApproval(reason.clone()),
                depth,
            );
        }
    }

    /// Queues a worker event for its Lab's overseer when that Lab watches.
    fn note_watch_event(
        &mut self,
        agent_id: Uuid,
        kind: crate::overseer::watch::WatchKind,
        depth: u8,
    ) {
        use crate::overseer::watch::{should_watch, WatchEvent};
        let Some(agent) = self.agents.iter().find(|a| a.id == agent_id) else {
            return;
        };
        let Some(lab) = self.labs.iter().find(|l| l.id == agent.lab_id) else {
            return;
        };
        if !should_watch(lab, agent, self.auto_watch_default) {
            return;
        }
        let has_lo = self
            .agents
            .iter()
            .any(|a| a.lab_id == lab.id && a.kind == crate::model::AgentKind::LabOverseer);
        if !has_lo {
            return;
        }
        let event = WatchEvent {
            agent_id,
            agent_name: agent.name.clone(),
            kind,
            depth,
        };
        self.auto_watch.record(lab.id, event, Instant::now());
    }

    /// Starts one overseer turn for each Lab whose auto-watch window closed.
    fn poll_auto_watch(&mut self, now: Instant) {
        use crate::overseer::watch::{compose_watch_prompt, Readiness};
        if self.auto_watch.is_empty() {
            return;
        }
        let mut watch = std::mem::take(&mut self.auto_watch);
        let batches = watch.take_due(now, |lab_id| {
            let Some(lab) = self.labs.iter().find(|l| l.id == lab_id) else {
                return Readiness::Drop;
            };
            if !lab.effective_auto_watch(self.auto_watch_default) {
                return Readiness::Drop;
            }
            let Some(lo) = self
                .agents
                .iter()
                .find(|a| a.lab_id == lab_id && a.kind == crate::model::AgentKind::LabOverseer)
            else {
                return Readiness::Drop;
            };
            let busy = self
                .statuses
                .get(&lo.id)
                .is_some_and(|s| s.is_busy() || matches!(s, AgentStatus::NeedsApproval { .. }));
            let terminal_open = self.terminals.get(&lo.id).is_some_and(|t| !t.has_exited());
            if busy || terminal_open {
                Readiness::Wait
            } else {
                Readiness::Ready
            }
        });
        self.auto_watch = watch;
        for batch in batches {
            let Some(lo_id) = self
                .agents
                .iter()
                .find(|a| {
                    a.lab_id == batch.lab_id && a.kind == crate::model::AgentKind::LabOverseer
                })
                .map(|a| a.id)
            else {
                continue;
            };
            let origin = crate::overseer::guard::TaskOrigin {
                sender: None,
                depth: batch.depth.max(1),
            };
            self.start_turn(lo_id, compose_watch_prompt(&batch), None, origin);
        }
    }

    /// A user prompt from the chat: a fresh chain (depth 0, no sender).
    fn send_prompt_to_agent(
        &mut self,
        agent_id: Uuid,
        prompt: String,
        permission_override: Option<PermissionMode>,
    ) {
        self.start_turn(
            agent_id,
            prompt,
            permission_override,
            crate::overseer::guard::TaskOrigin {
                sender: None,
                depth: 0,
            },
        );
    }

    /// Records the user message and sends a headless turn. `origin` says who
    /// started it (user, overseer dispatch, auto-watch) for the loop guard.
    fn start_turn(
        &mut self,
        agent_id: Uuid,
        prompt: String,
        permission_override: Option<PermissionMode>,
        origin: crate::overseer::guard::TaskOrigin,
    ) {
        let Some(agent) = self.agents.iter().find(|a| a.id == agent_id).cloned() else {
            return;
        };
        let Some(lab) = self.labs.iter().find(|l| l.id == agent.lab_id).cloned() else {
            return;
        };
        if self.terminal_live(agent_id) {
            self.push_system_message(
                agent_id,
                "Not sent: this agent has an interactive terminal session open. \
                 Stop the terminal first."
                    .to_string(),
            );
            return;
        }

        let user_msg = ChatMessage::new(agent_id, MessageRole::User, prompt.clone());
        let _ = self.store.upsert_message(&user_msg);
        self.messages.entry(agent_id).or_default().push(user_msg);
        self.dispatch_guard.set_origin(agent_id, origin);

        let labs_map: HashMap<Uuid, Lab> = self.labs.iter().map(|l| (l.id, l.clone())).collect();
        let linked_dirs = resolve_linked_dirs(lab.id, &labs_map, &self.links);

        // Overseers see feedback on their last actions and a fresh snapshot
        // before the request; the stored chat message keeps the raw prompt.
        // The knowledge pack rides on a per-turn copy of the system prompt.
        let mut agent = agent;
        // A slash command must reach the CLI first in the prompt or it is not
        // expanded, so it goes out unchanged; pending feedback waits for the
        // next normal turn, and `agy` skips its persona/reminder prefix too.
        let catalog = self.slash_catalogs.get(&agent_id);
        let raw_prompt = sends_prompt_unchanged(&agent, &prompt, catalog);
        let prompt = if raw_prompt {
            prompt
        } else if agent.is_overseer() {
            let feedback = self
                .pending_feedback
                .remove(&agent_id)
                .unwrap_or_default()
                .join("\n");
            let snapshot = self.overseer_snapshot(&agent);
            crate::overseer::knowledge::compose_overseer_prompt(&feedback, &snapshot, &prompt)
        } else {
            // A worker sees the result of its last report (e.g. rejected
            // because its Lab has no overseer) before the request.
            let feedback = self
                .pending_feedback
                .remove(&agent_id)
                .unwrap_or_default()
                .join("\n");
            if feedback.trim().is_empty() {
                prompt
            } else {
                format!("[Agent Lab feedback]\n{}\n\n{prompt}", feedback.trim())
            }
        };
        let worker_ctx =
            crate::overseer::knowledge::WorkerContext::for_agent(&agent, &self.labs, &self.agents);
        let worker_reminder = worker_ctx
            .as_ref()
            .map(crate::overseer::knowledge::worker_reminder);
        let memories = self.memories_for(agent_id);
        agent.system_prompt = crate::overseer::knowledge::effective_system_prompt(
            &agent,
            &self.custom_presets,
            worker_ctx.as_ref(),
            memories,
        );
        let behavior_reminder =
            crate::overseer::knowledge::active_behavior_reminder(&agent, &self.custom_presets);
        let has_session = agent.session_id.as_deref().is_some_and(|s| !s.is_empty());
        let force_system_prompt = if agent.provider == crate::model::Provider::Agy {
            let was_pending = self.agy_persona_pending.contains(&agent_id);
            let (force, pending) = agy_persona_step(
                raw_prompt,
                has_session,
                !agent.system_prompt.trim().is_empty(),
                was_pending,
            );
            if pending != was_pending {
                self.set_agy_persona_pending(agent_id, pending);
            }
            force
        } else {
            false
        };

        let browser_mcp = (agent.browser_access == BrowserAccess::Attach)
            .then(|| self.app_settings.browser_mcp_raw());

        self.runtime.send(RuntimeCommand::SendPrompt {
            req: Box::new(TurnRequest {
                agent,
                lab,
                linked_dirs,
                prompt,
                permission_override,
                timeout_secs: None,
                is_workflow: false,
                behavior_reminder,
                worker_reminder,
                raw_prompt,
                force_system_prompt,
                auto_compact_window: None,
                browser_mcp,
            }),
        });
    }

    /// Starts one folder scan of an agent's skills and commands.
    fn request_slash_scan(&mut self, agent_id: Uuid) {
        if self.slash_scans.contains_key(&agent_id) {
            return;
        }
        let Some(agent) = self.agents.iter().find(|a| a.id == agent_id) else {
            return;
        };
        let Some(lab) = self.labs.iter().find(|l| l.id == agent.lab_id) else {
            return;
        };
        self.last_slash_scan_id += 1;
        let scan_id = self.last_slash_scan_id;
        self.slash_scans.insert(agent_id, scan_id);
        self.runtime.send(RuntimeCommand::ScanSlashCommands {
            agent_id,
            provider: agent.provider,
            lab_root: lab.root_path.clone(),
            scan_id,
        });
    }

    /// Updates the persona-owed flag in memory and in the store.
    fn set_agy_persona_pending(&mut self, agent_id: Uuid, pending: bool) {
        if pending {
            self.agy_persona_pending.insert(agent_id);
        } else {
            self.agy_persona_pending.remove(&agent_id);
        }
        log_db(
            "save agy persona flag",
            self.store.set_agy_persona_pending(agent_id, pending),
        );
    }

    fn push_system_message(&mut self, agent_id: Uuid, text: String) {
        let msg = ChatMessage::new(agent_id, MessageRole::System, text);
        let _ = self.store.upsert_message(&msg);
        self.messages.entry(agent_id).or_default().push(msg);
    }

    fn terminal_live(&self, agent_id: Uuid) -> bool {
        self.terminals
            .get(&agent_id)
            .is_some_and(|t| !t.has_exited())
    }

    /// Starts the agent's interactive CLI in a PTY, resuming its stored session.
    fn start_terminal(&mut self, agent_id: Uuid, ctx: &egui::Context) {
        if self.terminals.contains_key(&agent_id) {
            return;
        }
        let Some(agent) = self.agents.iter().find(|a| a.id == agent_id).cloned() else {
            return;
        };
        let Some(lab) = self.labs.iter().find(|l| l.id == agent.lab_id).cloned() else {
            return;
        };
        let labs_map: HashMap<Uuid, Lab> = self.labs.iter().map(|l| (l.id, l.clone())).collect();
        let linked_dirs = resolve_linked_dirs(lab.id, &labs_map, &self.links);
        let cwd = lab.root_path.clone();
        let mut turn_agent = agent.clone();
        // No worker pack: the app does not parse replies in a terminal, so a
        // report written there would never be delivered.
        let memories = self.memories_for(agent_id);
        turn_agent.system_prompt = crate::overseer::knowledge::effective_system_prompt(
            &agent,
            &self.custom_presets,
            None,
            memories,
        );
        let behavior_reminder =
            crate::overseer::knowledge::active_behavior_reminder(&agent, &self.custom_presets);
        let browser_mcp = match crate::runtime::browser::preflight_terminal_browser(
            &turn_agent,
            &self.app_settings.browser_cdp_host,
            self.app_settings.browser_cdp_port,
            self.app_settings.browser_profile_dir.clone(),
        ) {
            Ok(mcp) => mcp,
            Err(err) => {
                self.push_system_message(agent_id, err.clone());
                self.push_activity(agent_id, "TERMINAL", err, None);
                return;
            }
        };
        let req = TurnRequest {
            agent: turn_agent,
            lab,
            linked_dirs,
            prompt: String::new(),
            permission_override: None,
            timeout_secs: None,
            is_workflow: false,
            behavior_reminder,
            worker_reminder: None,
            raw_prompt: false,
            force_system_prompt: false,
            auto_compact_window: None,
            browser_mcp,
        };

        let has_session = agent.session_id.as_deref().is_some_and(|s| !s.is_empty());
        let (program, args, fresh_sid) = match agent.provider {
            crate::model::Provider::Claude => {
                let fresh = (!has_session).then(|| Uuid::new_v4().to_string());
                let args = build_claude_interactive_args(&req, fresh.as_deref());
                ("claude", args, fresh)
            }
            crate::model::Provider::Agy => ("agy", build_agy_interactive_args(&req), None),
        };

        match TerminalSession::spawn(
            program,
            &args,
            &cwd,
            GridSize {
                cols: 100,
                rows: 30,
            },
            ctx.clone(),
        ) {
            Ok(term) => {
                if let Some(sid) = fresh_sid {
                    if let Some(a) = self.agents.iter_mut().find(|a| a.id == agent_id) {
                        a.session_id = Some(sid.clone());
                    }
                    log_db(
                        "save agent session",
                        self.store.update_agent_session(agent_id, Some(&sid)),
                    );
                }
                self.push_activity(
                    agent_id,
                    "TERMINAL",
                    format!("Started interactive {program}"),
                    None,
                );
                self.terminals.insert(agent_id, term);
                self.terminal_exit_seen.remove(&agent_id);
                self.runtime.send(RuntimeCommand::SetTerminalActive {
                    agent_id,
                    active: true,
                });
            }
            Err(e) => self.push_system_message(agent_id, e),
        }
    }

    /// Reports terminals that exited since the last frame: unblocks headless
    /// turns and notes in the chat that terminal turns are not shown there.
    fn poll_terminal_exits(&mut self) {
        let newly_exited: Vec<Uuid> = self
            .terminals
            .iter()
            .filter(|(id, t)| t.has_exited() && !self.terminal_exit_seen.contains(id))
            .map(|(id, _)| *id)
            .collect();
        for agent_id in newly_exited {
            self.terminal_exit_seen.insert(agent_id);
            self.runtime.send(RuntimeCommand::SetTerminalActive {
                agent_id,
                active: false,
            });
            self.push_activity(
                agent_id,
                "TERMINAL",
                "Interactive CLI exited".to_string(),
                None,
            );
            self.push_system_message(
                agent_id,
                "Terminal session ended. Turns made there are saved in the CLI session \
                 but are not shown in this chat."
                    .to_string(),
            );
        }
    }

    /// Kills (if needed) and drops the agent's terminal session.
    fn close_terminal(&mut self, agent_id: Uuid) {
        if let Some(term) = self.terminals.remove(&agent_id) {
            term.kill();
            if !self.terminal_exit_seen.contains(&agent_id) {
                self.runtime.send(RuntimeCommand::SetTerminalActive {
                    agent_id,
                    active: false,
                });
            }
        }
        self.terminal_exit_seen.remove(&agent_id);
    }

    fn persist_theme_if_dirty(&mut self) {
        if !self.theme_dirty {
            return;
        }
        self.theme_dirty = false;
        match serde_json::to_string(&self.theme_config) {
            Ok(raw) => log_db(
                "save theme",
                self.store.set_setting(theme::THEME_SETTINGS_KEY, &raw),
            ),
            Err(e) => tracing::error!("Failed to serialize theme: {e}"),
        }
    }

    fn persist_app_settings_if_dirty(&mut self) {
        if !self.settings_dirty {
            return;
        }
        self.settings_dirty = false;
        match serde_json::to_string(&self.app_settings) {
            Ok(raw) => log_db(
                "save app settings",
                self.store.set_setting(theme::APP_SETTINGS_KEY, &raw),
            ),
            Err(e) => tracing::error!("Failed to serialize app settings: {e}"),
        }
    }

    /// Drops a deleted Lab from memory: its agents, links, git status, and
    /// references held by workflows and open dialogs. The caller deletes the row.
    fn forget_lab(&mut self, lab_id: Uuid) {
        self.auto_watch.forget_lab(lab_id);
        self.labs.retain(|l| l.id != lab_id);
        self.git_statuses.remove(&lab_id);
        self.links
            .retain(|lk| lk.from_lab_id != lab_id && lk.to_lab_id != lab_id);
        let removed_agents: Vec<Uuid> = self
            .agents
            .iter()
            .filter(|a| a.lab_id == lab_id)
            .map(|a| a.id)
            .collect();
        for aid in removed_agents {
            self.forget_agent(aid);
        }
        for wf in self.workflows.iter_mut() {
            if wf.lab_id == Some(lab_id) {
                wf.lab_id = None;
            }
        }
        if let Some(draft) = self.workflow_panel_state.draft.as_mut() {
            if draft.lab_id == Some(lab_id) {
                draft.lab_id = None;
            }
        }
        // Non-modal dialogs may still point at the deleted lab.
        if let Some(d) = self.add_agent_dialog.as_mut() {
            if d.agent.lab_id == lab_id {
                match self.labs.iter().find(|l| !l.is_command()) {
                    Some(l) => d.agent.lab_id = l.id,
                    None => self.add_agent_dialog = None,
                }
            }
        }
        if let Some(d) = self.connect_labs_dialog.as_mut() {
            if d.from_lab_id == Some(lab_id) {
                d.from_lab_id = None;
            }
            if d.to_lab_id == Some(lab_id) {
                d.to_lab_id = None;
            }
        }
    }

    fn is_command_lab(&self, lab_id: Uuid) -> bool {
        self.labs.iter().any(|l| l.id == lab_id && l.is_command())
    }

    /// Creates the default Lab Overseer of a newly created Lab.
    fn create_lab_overseer(
        &mut self,
        lab_id: Uuid,
        provider: crate::model::Provider,
        role_id: Option<String>,
        role_label: String,
        personality_id: Option<String>,
    ) {
        let mut lo = AgentConfig::new_lab_overseer(lab_id, provider);
        lo.role_id = role_id;
        lo.role = role_label;
        lo.personality_id = personality_id;
        match self.store.upsert_agent(&lo) {
            Ok(()) => {
                self.statuses.insert(lo.id, AgentStatus::Idle);
                self.messages.insert(lo.id, Vec::new());
                self.agents.push(lo);
            }
            Err(e) => tracing::error!(%lab_id, "Failed to create Lab Overseer: {e}"),
        }
    }

    fn open_persona_manager(&mut self, kind: PresetKind) {
        if let Some(ref mut dlg) = self.persona_dialog {
            dlg.switch_tab(kind);
        } else {
            self.persona_dialog = Some(PersonaDialogState::open(kind));
        }
    }

    fn suggested_new_lab_pos(&self) -> [f32; 2] {
        if let Some(last) = self.labs.iter().rev().find(|l| !l.is_command()) {
            [
                last.canvas_pos[0] + last.canvas_size[0] + 90.0,
                last.canvas_pos[1],
            ]
        } else {
            [80.0, 90.0]
        }
    }
}

impl eframe::App for AgentLabApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if !self.repaint_registered {
            theme::apply_all(ctx, &self.theme_config, &self.app_settings);
            self.runtime.set_repaint_ctx(ctx.clone());
            self.repaint_registered = true;
        }

        // 1. Drain background CLI / workflow / discovery events
        self.drain_runtime_events();
        self.poll_terminal_exits();
        if self.theme_reapply {
            // Set by an overseer SetTheme action (no egui context in the drain).
            self.theme_reapply = false;
            theme::apply_all(ctx, &self.theme_config, &self.app_settings);
        }
        self.poll_auto_watch(Instant::now());
        if self.last_memory_prune.elapsed() >= Duration::from_secs(24 * 60 * 60) {
            self.last_memory_prune = Instant::now();
            if prune_expired_memories(&self.store) > 0 {
                self.agent_memories = self.store.load_all_memories().unwrap_or_default();
            }
        }

        // 2. Step 2D simulation
        let now = Instant::now();
        let dt = now.duration_since(self.last_frame).as_secs_f32();
        self.last_frame = now;
        self.sim.step(dt, &self.labs, &self.agents, &self.statuses);

        // Request smooth animation repaints (60fps when active/animating, calm idle breathing)
        let any_active =
            self.statuses.values().any(|s| s.is_busy()) || !self.sim.packets.is_empty();
        if any_active {
            ctx.request_repaint_after(Duration::from_millis(16));
        } else if self.app_settings.low_power_idle {
            ctx.request_repaint_after(Duration::from_millis(100));
        } else {
            ctx.request_repaint_after(Duration::from_millis(40));
        }

        // 3. Top HUD Bar
        let top_actions = show_top_bar(
            ctx,
            self.sidebar_open,
            self.workflows_open,
            self.persona_dialog.is_some(),
            self.settings_open,
            self.scheduler_enabled,
            &self.statuses,
            self.agy_quota.as_ref(),
            self.claude_stats.as_ref(),
            &self.runs,
            crate::overseer::log::pending_count(&self.action_log, None),
        );
        for act in top_actions {
            match act {
                TopBarAction::NewLab => {
                    let default_dir =
                        std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
                    self.lab_dialog = Some(LabDialogState::new_lab(
                        self.suggested_new_lab_pos(),
                        default_dir,
                    ));
                }
                TopBarAction::ConnectLabs => {
                    self.connect_labs_dialog = Some(ConnectLabsDialogState::new(&self.labs));
                }
                TopBarAction::ToggleWorkflows => {
                    self.workflows_open = !self.workflows_open;
                }
                TopBarAction::FitView => {
                    if let Some(vp) = self.canvas_interaction.last_viewport {
                        self.camera.fit_labs(vp, &self.labs);
                    }
                }
                TopBarAction::RefreshDiscovery => {
                    self.runtime.send(RuntimeCommand::RefreshDiscovery);
                }
                TopBarAction::ToggleSidebar => {
                    self.sidebar_open = !self.sidebar_open;
                }
                TopBarAction::ToggleSettings => {
                    self.settings_open = !self.settings_open;
                }
                TopBarAction::TogglePersonaManager => {
                    if self.persona_dialog.is_some() {
                        self.persona_dialog = None;
                    } else {
                        self.persona_dialog = Some(PersonaDialogState::open(PresetKind::Role));
                    }
                }
                TopBarAction::OpenApprovals => {
                    let target = self
                        .action_log
                        .iter()
                        .find(|e| e.is_pending())
                        .map(|e| e.actor);
                    if let Some(actor) = target {
                        self.open_agent_window(actor);
                        if let Some(st) = self.agent_window_states.get_mut(&actor) {
                            st.active_tab = crate::ui::agent_window::AgentTab::Actions;
                        }
                    }
                }
                TopBarAction::SetSchedulerEnabled(val) => {
                    self.scheduler_enabled = val;
                    log_db(
                        "save scheduler setting",
                        self.store
                            .set_setting("scheduler_enabled", if val { "true" } else { "false" }),
                    );
                    self.runtime.send(RuntimeCommand::SetSchedulerEnabled(val));
                }
            }
        }

        // 4. Collapsible Left Navigator Sidebar
        if self.sidebar_open {
            let side_actions = show_sidebar(
                ctx,
                &self.labs,
                &self.agents,
                &self.statuses,
                &self.workflows,
                &self.runs,
            );
            for act in side_actions {
                match act {
                    SidebarAction::FocusLab(lab_id) => {
                        if let (Some(vp), Some(lab)) = (
                            self.canvas_interaction.last_viewport,
                            self.labs.iter().find(|l| l.id == lab_id),
                        ) {
                            self.camera.focus_lab(vp, lab);
                        }
                    }
                    SidebarAction::OpenAgent(agent_id) => {
                        self.open_agent_window(agent_id);
                    }
                    SidebarAction::OpenAddAgent(lab_id) => {
                        if !self.is_command_lab(lab_id) {
                            self.add_agent_dialog = Some(AddAgentDialogState::new(lab_id));
                        }
                    }
                    SidebarAction::RunWorkflow(wf_id) => {
                        self.runtime.send(RuntimeCommand::TriggerWorkflow {
                            workflow_id: wf_id,
                            initial_input: String::new(),
                            trigger_source: "Manual".to_string(),
                        });
                    }
                    SidebarAction::EditWorkflow(wf_id) => {
                        if let Some(wf) = self.workflows.iter().find(|w| w.id == wf_id) {
                            self.workflow_panel_state.select_workflow(wf);
                            self.workflow_panel_state.tab = WorkflowPanelTab::Editor;
                        }
                        self.workflows_open = true;
                    }
                    SidebarAction::OpenWorkflowPanel => {
                        self.workflows_open = true;
                    }
                }
            }
        }

        // 4b. Collapsible Right Settings Panel (must be added before CentralPanel)
        if self.settings_open {
            let settings_actions = show_settings_panel(
                ctx,
                &mut self.settings_panel_state,
                &mut self.theme_config,
                &mut self.app_settings,
                self.scheduler_enabled,
                self.auto_watch_default,
            );
            for act in settings_actions {
                match act {
                    SettingsPanelAction::UpdateTheme(cfg) => {
                        self.theme_config = cfg;
                        theme::apply_all(ctx, &self.theme_config, &self.app_settings);
                        self.theme_dirty = true;
                    }
                    SettingsPanelAction::UpdateAppSettings(cfg) => {
                        let endpoint_changed = cfg.browser_cdp_host
                            != self.app_settings.browser_cdp_host
                            || cfg.browser_cdp_port != self.app_settings.browser_cdp_port;
                        self.dispatch_guard.set_max_depth(cfg.max_chain_depth);
                        self.runtime
                            .send(RuntimeCommand::SetSessionPolicy(cfg.session_policy()));
                        if endpoint_changed {
                            self.runtime.send(RuntimeCommand::SetBrowserEndpoint {
                                host: cfg.browser_cdp_host.clone(),
                                port: cfg.browser_cdp_port,
                            });
                        }
                        self.app_settings = cfg;
                        theme::apply_all(ctx, &self.theme_config, &self.app_settings);
                        self.settings_dirty = true;
                    }
                    SettingsPanelAction::SetSchedulerEnabled(val) => {
                        self.scheduler_enabled = val;
                        log_db(
                            "save scheduler setting",
                            self.store.set_setting(
                                "scheduler_enabled",
                                if val { "true" } else { "false" },
                            ),
                        );
                        self.runtime.send(RuntimeCommand::SetSchedulerEnabled(val));
                    }
                    SettingsPanelAction::SetGlobalAutoWatch(on) => {
                        self.auto_watch_default = on;
                        log_db(
                            "save auto-watch default",
                            self.store.set_auto_watch_default(on),
                        );
                    }
                    SettingsPanelAction::RegisterBrowserWithAgy => {
                        match self.app_settings.try_browser_mcp() {
                            Ok(mcp) => {
                                self.runtime.send(RuntimeCommand::RegisterAgyBrowser {
                                    host: mcp.host,
                                    port: mcp.port,
                                });
                            }
                            Err(err) => {
                                self.settings_panel_state.browser_register_in_flight = false;
                                self.settings_panel_state.browser_register_status = Some(Err(err));
                            }
                        }
                    }
                    SettingsPanelAction::Close => {
                        self.settings_open = false;
                        self.persist_theme_if_dirty();
                        self.persist_app_settings_if_dirty();
                    }
                }
            }
        }

        // 5. Central 2D World Blueprint Canvas
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(theme::palette().bg_canvas))
            .show(ctx, |ui| {
                let canvas_actions = show_world_canvas(
                    ui,
                    &mut self.camera,
                    &mut self.canvas_interaction,
                    &mut self.labs,
                    &self.agents,
                    &self.statuses,
                    &self.links,
                    &self.workflows,
                    &self.mcps,
                    &self.sim,
                    &self.open_agent_windows,
                    CanvasTelemetry {
                        usage_stats: Some(&self.usage_stats),
                        git_statuses: Some(&self.git_statuses),
                        pending_approvals: crate::overseer::log::pending_count(
                            &self.action_log,
                            None,
                        ),
                        auto_watch_default: self.auto_watch_default,
                        custom_presets: &self.custom_presets,
                        action_log: &self.action_log,
                    },
                );

                if !self.initial_fit_done {
                    if let Some(vp) = self.canvas_interaction.last_viewport {
                        self.camera.fit_labs(vp, &self.labs);
                        self.initial_fit_done = true;
                    }
                }

                for act in canvas_actions {
                    match act {
                        CanvasAction::OpenAgent(agent_id) => self.open_agent_window(agent_id),
                        CanvasAction::OpenAddAgent(lab_id) => {
                            if !self.is_command_lab(lab_id) {
                                self.add_agent_dialog = Some(AddAgentDialogState::new(lab_id));
                            }
                        }
                        CanvasAction::OpenEditLab(lab_id) => {
                            if let Some(lab) = self.labs.iter().find(|l| l.id == lab_id).cloned() {
                                self.lab_dialog = Some(LabDialogState::edit_lab(lab));
                            }
                        }
                        CanvasAction::LabMovedOrResized(lab_id) => {
                            if let Some(lab) = self.labs.iter().find(|l| l.id == lab_id) {
                                log_db("save lab", self.store.upsert_lab(lab));
                            }
                        }
                        CanvasAction::ToggleLabCollapsed(lab_id) => {
                            if let Some(lab) = self.labs.iter_mut().find(|l| l.id == lab_id) {
                                lab.collapsed = !lab.collapsed;
                                log_db("save lab collapsed", self.store.upsert_lab(lab));
                            }
                        }
                        CanvasAction::OpenConnectLabs => {
                            self.connect_labs_dialog =
                                Some(ConnectLabsDialogState::new(&self.labs));
                        }
                    }
                }
            });

        // 6. Floating Agent Inspector & Chat Windows
        let browser_endpoint_display = cdp::format_endpoint(
            &self.app_settings.browser_cdp_host,
            self.app_settings.browser_cdp_port,
        );
        let browser_launch_command = self.app_settings.try_browser_mcp().and_then(|mcp| {
            crate::runtime::browser::chrome_launch_command(&mcp.host, mcp.port, &mcp.profile_dir)
        });
        let open_ids = self.open_agent_windows.clone();
        let mut collected_agent_actions = Vec::new();
        for agent_id in open_ids {
            let Some(agent) = self.agents.iter().find(|a| a.id == agent_id).cloned() else {
                continue;
            };
            let status = self
                .statuses
                .get(&agent_id)
                .cloned()
                .unwrap_or(AgentStatus::Idle);
            let msgs = self
                .messages
                .get(&agent_id)
                .map(|v| v.as_slice())
                .unwrap_or(&[]);
            let acts = self
                .activities
                .get(&agent_id)
                .map(|v| v.as_slice())
                .unwrap_or(&[]);
            let stats = self
                .usage_stats
                .get(&agent_id)
                .cloned()
                .unwrap_or_else(|| AgentUsageStats::empty(agent_id));
            let active_watcher_owner = match self.active_browser_watcher_agent {
                Some(owner_id) if owner_id != agent_id => Some(self.agent_name(owner_id)),
                _ => None,
            };
            let win_state = self.agent_window_states.entry(agent_id).or_default();
            if agent.browser_access == BrowserAccess::Attach {
                win_state.browser.status = self.browser_status.clone();
                win_state.browser.active_watcher_owner = active_watcher_owner;
                if win_state.active_tab == AgentTab::Browser {
                    win_state.browser.targets = self.browser_targets.clone();
                    win_state.browser.endpoint_display = browser_endpoint_display.clone();
                    win_state.browser.launch_command = browser_launch_command.clone();
                }
            }

            let memories = self
                .agent_memories
                .get(&agent_id)
                .map(|v| v.as_slice())
                .unwrap_or(&[]);
            let a_acts = show_agent_window(
                ctx,
                &agent,
                &self.labs,
                &status,
                msgs,
                acts,
                &stats,
                self.agy_quota.as_ref(),
                &self.agy_models,
                self.claude_stats.as_ref(),
                win_state,
                self.terminals.get_mut(&agent_id),
                &self.action_log,
                &self.custom_presets,
                self.slash_catalogs
                    .get(&agent_id)
                    .map(|c| c.commands.as_slice())
                    .unwrap_or_default(),
                memories,
            );
            collected_agent_actions.extend(a_acts);
        }

        for act in collected_agent_actions {
            match act {
                AgentWindowAction::SendPrompt {
                    agent_id,
                    prompt,
                    permission_override,
                } => {
                    self.send_prompt_to_agent(agent_id, prompt, permission_override);
                }
                AgentWindowAction::CancelTurn(agent_id) => {
                    self.runtime.send(RuntimeCommand::CancelAgent { agent_id });
                }
                AgentWindowAction::ResetSession(agent_id) => {
                    self.close_terminal(agent_id);
                    if let Some(a) = self.agents.iter_mut().find(|a| a.id == agent_id) {
                        a.session_id = None;
                    }
                    log_db(
                        "clear agent session",
                        self.store.update_agent_session(agent_id, None),
                    );
                    log_db("clear messages", self.store.clear_messages(agent_id));
                    self.messages.insert(agent_id, Vec::new());
                    self.statuses.insert(agent_id, AgentStatus::Idle);
                    self.set_agy_persona_pending(agent_id, false);
                }
                AgentWindowAction::SaveConfig(updated) => {
                    let updated = *updated;
                    let updated_id = updated.id;
                    let mut commands_stale = false;
                    if let Some(existing) = self.agents.iter_mut().find(|a| a.id == updated.id) {
                        let state = self.agent_window_states.entry(updated.id).or_default();
                        let merged = merge_saved_agent(
                            existing,
                            updated,
                            state.config_baseline.as_ref(),
                            &self.labs,
                        );
                        log_db("save agent", self.store.upsert_agent(&merged));
                        // Re-base the editor on what is now saved.
                        state.config_draft = Some(merged.clone());
                        state.config_baseline = Some(merged.clone());
                        commands_stale = existing.lab_id != merged.lab_id
                            || existing.provider != merged.provider;
                        *existing = merged;
                    }
                    // Commands depend on the Lab folder and the CLI: rediscover.
                    if commands_stale {
                        self.slash_catalogs.remove(&updated_id);
                        self.slash_scans.remove(&updated_id);
                        self.set_agy_persona_pending(updated_id, false);
                    }
                }
                AgentWindowAction::RequestSlashCommands(agent_id) => {
                    self.request_slash_scan(agent_id);
                }
                AgentWindowAction::SwitchPermissionMode { agent_id, mode } => {
                    if let Some(a) = self.agents.iter_mut().find(|a| a.id == agent_id) {
                        a.permission_mode = mode;
                        log_db("save agent", self.store.upsert_agent(a));
                    }
                    self.statuses.insert(agent_id, AgentStatus::Idle);
                }
                AgentWindowAction::DismissApproval(agent_id) => {
                    self.statuses.insert(agent_id, AgentStatus::Idle);
                }
                AgentWindowAction::DeleteAgent(agent_id) => {
                    // A refused delete (e.g. the Environment Overseer) must not
                    // drop the agent from memory either.
                    match self.store.delete_agent(agent_id) {
                        Ok(()) => self.forget_agent(agent_id),
                        Err(e) => {
                            tracing::error!(%agent_id, "Failed to delete agent: {e}");
                            self.push_system_message(agent_id, format!("Not deleted: {e}"));
                        }
                    }
                }
                AgentWindowAction::CloseWindow(agent_id) => {
                    // A running terminal keeps going; reopening the window reattaches.
                    self.open_agent_windows.retain(|id| *id != agent_id);
                    if let Some(win_state) = self.agent_window_states.get_mut(&agent_id) {
                        win_state.browser.drop_texture();
                    }
                }
                AgentWindowAction::StartTerminal(agent_id) => {
                    self.start_terminal(agent_id, ctx);
                }
                AgentWindowAction::StopTerminal(agent_id) => {
                    if let Some(term) = self.terminals.get(&agent_id) {
                        term.kill();
                    }
                }
                AgentWindowAction::CloseTerminal(agent_id) => {
                    self.close_terminal(agent_id);
                }
                AgentWindowAction::ApproveAction(entry_id) => {
                    self.resolve_pending_action(entry_id, true);
                }
                AgentWindowAction::RejectAction(entry_id) => {
                    self.resolve_pending_action(entry_id, false);
                }
                AgentWindowAction::JumpToTarget(target) => match target {
                    crate::overseer::log::LogTarget::Agent(id) => {
                        if self.agents.iter().any(|a| a.id == id) {
                            self.open_agent_window(id);
                        }
                    }
                    crate::overseer::log::LogTarget::Lab(id) => {
                        if let (Some(vp), Some(lab)) = (
                            self.canvas_interaction.last_viewport,
                            self.labs.iter().find(|l| l.id == id),
                        ) {
                            self.camera.focus_lab(vp, lab);
                        }
                    }
                },
                AgentWindowAction::OpenPersonaManager(kind) => {
                    self.open_persona_manager(kind);
                }
                AgentWindowAction::MemoryAdd { agent_id, note } => {
                    let clean: String = note
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ")
                        .chars()
                        .take(crate::overseer::memory::MAX_USER_NOTE_CHARS)
                        .collect();
                    if !clean.is_empty() {
                        log_db(
                            "add memory",
                            self.store
                                .add_memory(agent_id, &clean, true, MemorySource::User)
                                .map(|_| ()),
                        );
                        self.reload_agent_memories(agent_id);
                    }
                }
                AgentWindowAction::MemoryEdit { id, note } => {
                    let clean: String = note
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ")
                        .chars()
                        .take(crate::overseer::memory::MAX_USER_NOTE_CHARS)
                        .collect();
                    if !clean.is_empty() {
                        let owner = self.store.get_memory(id).ok().flatten().map(|e| e.agent_id);
                        log_db(
                            "edit memory",
                            self.store
                                .update_memory(id, &clean, true, MemorySource::User)
                                .map(|_| ()),
                        );
                        if let Some(agent_id) = owner {
                            self.reload_agent_memories(agent_id);
                        }
                    }
                }
                AgentWindowAction::MemoryDelete(id) => {
                    let owner = self.store.get_memory(id).ok().flatten().map(|e| e.agent_id);
                    log_db(
                        "delete memory",
                        self.store.delete_memories(&[id]).map(|_| ()),
                    );
                    if let Some(agent_id) = owner {
                        self.reload_agent_memories(agent_id);
                    }
                }
                AgentWindowAction::MemorySetLocked { id, locked } => {
                    let owner = self.store.get_memory(id).ok().flatten().map(|e| e.agent_id);
                    log_db(
                        "set memory lock",
                        self.store.set_memory_locked(id, locked).map(|_| ()),
                    );
                    if let Some(agent_id) = owner {
                        self.reload_agent_memories(agent_id);
                    }
                }
                AgentWindowAction::BrowserSelectTarget {
                    agent_id,
                    target_id,
                } => {
                    self.active_browser_watcher_agent = Some(agent_id);
                    if let Some(win_state) = self.agent_window_states.get_mut(&agent_id) {
                        win_state.browser.selected_target_id = target_id;
                        win_state.browser.last_error = None;
                        win_state.browser.drop_texture();
                    }
                }
                AgentWindowAction::BrowserSetPaused { agent_id, paused } => {
                    self.active_browser_watcher_agent = Some(agent_id);
                    if let Some(win_state) = self.agent_window_states.get_mut(&agent_id) {
                        win_state.browser.paused = paused;
                    }
                }
                AgentWindowAction::BrowserSetFollow { agent_id, follow } => {
                    if let Some(win_state) = self.agent_window_states.get_mut(&agent_id) {
                        win_state.browser.follow_agent = follow;
                    }
                }
                AgentWindowAction::BrowserTakeWatch(agent_id) => {
                    self.active_browser_watcher_agent = Some(agent_id);
                }
            }
        }
        self.reconcile_browser_watcher();

        // 7. Create/Edit Lab Dialog
        if let Some(mut dialog) = self.lab_dialog.take() {
            match show_lab_dialog(
                ctx,
                &mut dialog,
                &self.mcps,
                self.auto_watch_default,
                &self.custom_presets,
            ) {
                Some(LabDialogAction::SaveLab(draft)) => {
                    let existing = self.labs.iter().find(|l| l.id == draft.id);
                    let is_new = existing.is_none();
                    let old_root = existing.map(|l| l.root_path.clone());
                    let lab = merge_saved_lab(existing, draft, dialog.auto_watch_baseline);
                    let root_changed = old_root.as_ref().is_some_and(|r| *r != lab.root_path);
                    log_db("save lab", self.store.upsert_lab(&lab));
                    let lab_id = lab.id;
                    if let Some(existing) = self.labs.iter_mut().find(|l| l.id == lab.id) {
                        *existing = lab;
                    } else {
                        self.labs.push(lab);
                    }
                    if root_changed {
                        for agent in self.agents.iter().filter(|a| a.lab_id == lab_id) {
                            self.slash_catalogs.remove(&agent.id);
                            self.slash_scans.remove(&agent.id);
                        }
                    }
                    if is_new {
                        self.create_lab_overseer(
                            lab_id,
                            dialog.lo_provider,
                            dialog.lo_role_id,
                            dialog.lo_role_label,
                            dialog.lo_personality_id,
                        );
                    }
                    self.runtime.send(RuntimeCommand::RefreshGitStatuses);
                }
                Some(LabDialogAction::DeleteLab(lab_id)) => {
                    // A refused delete (the Command Lab) must leave memory as is.
                    match self.store.delete_lab(lab_id) {
                        Ok(()) => self.forget_lab(lab_id),
                        Err(e) => tracing::error!(%lab_id, "Failed to delete lab: {e}"),
                    }
                }
                Some(LabDialogAction::SetGlobalAutoWatch(on)) => {
                    self.auto_watch_default = on;
                    log_db(
                        "save auto-watch default",
                        self.store.set_auto_watch_default(on),
                    );
                    self.lab_dialog = Some(dialog);
                }
                Some(LabDialogAction::OpenPersonaManager(kind)) => {
                    self.open_persona_manager(kind);
                    self.lab_dialog = Some(dialog);
                }
                Some(LabDialogAction::Close) => {}
                None => {
                    self.lab_dialog = Some(dialog);
                }
            }
        }

        // 8. Add Agent Dialog
        if let Some(mut dialog) = self.add_agent_dialog.take() {
            match show_add_agent_dialog(
                ctx,
                &mut dialog,
                &self.labs,
                &self.agy_models,
                &self.custom_presets,
            ) {
                Some(AddAgentAction::Create(agent)) => {
                    let mut agent = *agent;
                    let aid = agent.id;
                    // Agents added here are always workers, never in the Command Lab.
                    agent.kind = crate::model::AgentKind::Worker;
                    if !self
                        .labs
                        .iter()
                        .any(|l| l.id == agent.lab_id && !l.is_command())
                    {
                        // Lab was deleted while the dialog was open; keep it open
                        // so another lab can be picked.
                        self.add_agent_dialog = Some(dialog);
                    } else if let Err(e) = self.store.upsert_agent(&agent) {
                        tracing::error!(%aid, "Failed to create agent: {e}");
                        self.add_agent_dialog = Some(dialog);
                    } else {
                        self.statuses.insert(aid, AgentStatus::Idle);
                        self.messages.insert(aid, Vec::new());
                        self.agents.push(agent);
                        self.open_agent_window(aid);
                    }
                }
                Some(AddAgentAction::OpenPersonaManager(kind)) => {
                    self.open_persona_manager(kind);
                    self.add_agent_dialog = Some(dialog);
                }
                Some(AddAgentAction::Close) => {}
                None => {
                    self.add_agent_dialog = Some(dialog);
                }
            }
        }

        // 9. Connect Labs Dialog
        if let Some(mut dialog) = self.connect_labs_dialog.take() {
            match show_connect_labs_dialog(
                ctx,
                &mut dialog,
                &self.labs,
                &self.agents,
                &self.links,
                &self.workflows,
            ) {
                Some(ConnectLabsAction::AddLink(link)) => {
                    let standard =
                        |id: Uuid| self.labs.iter().any(|l| l.id == id && !l.is_command());
                    let labs_exist = standard(link.from_lab_id) && standard(link.to_lab_id);
                    if labs_exist {
                        match self.store.upsert_link(&link) {
                            Ok(()) => self.links.push(link),
                            Err(e) => tracing::error!("Failed to save lab link: {e}"),
                        }
                    }
                    self.connect_labs_dialog = Some(dialog);
                }
                Some(ConnectLabsAction::DeleteLink(id)) => {
                    log_db("delete lab link", self.store.delete_link(id));
                    self.links.retain(|l| l.id != id);
                    self.connect_labs_dialog = Some(dialog);
                }
                Some(ConnectLabsAction::Close) => {}
                None => {
                    self.connect_labs_dialog = Some(dialog);
                }
            }
        }

        // 10. Workflows & Automation Window
        if self.workflows_open {
            let wf_actions = show_workflow_panel(
                ctx,
                &mut self.workflow_panel_state,
                &self.workflows,
                &self.runs,
                &self.labs,
                &self.agents,
            );
            for act in wf_actions {
                match act {
                    WorkflowPanelAction::SaveWorkflow(mut wf) => {
                        // The editor works on a snapshot; run bookkeeping is owned
                        // by the scheduler, so do not overwrite it with stale data.
                        if let Some(existing) = self.workflows.iter().find(|w| w.id == wf.id) {
                            wf.last_run_at = existing.last_run_at;
                        }
                        log_db("save workflow", self.store.upsert_workflow(&wf));
                        if let Some(existing) = self.workflows.iter_mut().find(|w| w.id == wf.id) {
                            *existing = wf;
                        } else {
                            self.workflows.push(wf);
                        }
                    }
                    WorkflowPanelAction::DeleteWorkflow(wf_id) => {
                        log_db("delete workflow", self.store.delete_workflow(wf_id));
                        self.workflows.retain(|w| w.id != wf_id);
                    }
                    WorkflowPanelAction::RunWorkflow {
                        workflow_id,
                        initial_input,
                    } => {
                        self.runtime.send(RuntimeCommand::TriggerWorkflow {
                            workflow_id,
                            initial_input,
                            trigger_source: "Manual".to_string(),
                        });
                    }
                    WorkflowPanelAction::ToggleWorkflowEnabled {
                        workflow_id,
                        enabled,
                    } => {
                        if let Some(wf) = self.workflows.iter_mut().find(|w| w.id == workflow_id) {
                            wf.enabled = enabled;
                            wf.next_run_at = if enabled {
                                compute_next_run(&wf.trigger, Utc::now()).ok().flatten()
                            } else {
                                None
                            };
                            log_db("save workflow", self.store.upsert_workflow(wf));
                            // Keep an open editor draft in step with the toggle.
                            if let Some(d) = self
                                .workflow_panel_state
                                .draft
                                .as_mut()
                                .filter(|d| d.id == workflow_id)
                            {
                                d.enabled = wf.enabled;
                                d.next_run_at = wf.next_run_at;
                            }
                        }
                    }
                    WorkflowPanelAction::OpenAgent(agent_id) => {
                        self.open_agent_window(agent_id);
                    }
                    WorkflowPanelAction::Close => {
                        self.workflows_open = false;
                    }
                }
            }
        }

        // 11. Flush slider-edited theme & app settings once pointer is released
        if !ctx.input(|i| i.pointer.any_down()) {
            if self.theme_dirty {
                self.persist_theme_if_dirty();
            }
            if self.settings_dirty {
                self.persist_app_settings_if_dirty();
            }
        }

        // 12. Roles & Personalities Manager Window
        if let Some(mut dialog) = self.persona_dialog.take() {
            match show_persona_dialog(ctx, &mut dialog, &self.custom_presets, &self.agents) {
                Some(PersonaDialogAction::SavePreset(preset)) => {
                    match self.store.upsert_custom_preset(&preset) {
                        Ok(()) => {
                            if let Some(existing) =
                                self.custom_presets.iter_mut().find(|p| p.id == preset.id)
                            {
                                *existing = preset.clone();
                            } else {
                                self.custom_presets.push(preset.clone());
                            }
                            // Keep display `agent.role` synced across agents and open drafts
                            // if a custom Role was renamed.
                            if preset.kind == PresetKind::Role {
                                for a in &mut self.agents {
                                    if a.role_id.as_deref() == Some(preset.id.as_str())
                                        && a.role != preset.name
                                    {
                                        a.role = preset.name.clone();
                                        log_db("sync agent role label", self.store.upsert_agent(a));
                                    }
                                }
                                for st in self.agent_window_states.values_mut() {
                                    for cfg in
                                        [st.config_draft.as_mut(), st.config_baseline.as_mut()]
                                            .into_iter()
                                            .flatten()
                                    {
                                        if cfg.role_id.as_deref() == Some(preset.id.as_str()) {
                                            cfg.role = preset.name.clone();
                                        }
                                    }
                                }
                                if let Some(d) = self.add_agent_dialog.as_mut() {
                                    if d.agent.role_id.as_deref() == Some(preset.id.as_str()) {
                                        d.agent.role = preset.name.clone();
                                    }
                                }
                                if let Some(d) = self.lab_dialog.as_mut() {
                                    if d.lo_role_id.as_deref() == Some(preset.id.as_str()) {
                                        d.lo_role_label = preset.name.clone();
                                    }
                                }
                            }
                        }
                        Err(e) => {
                            tracing::error!("Failed to save preset: {e}");
                            dialog.error = Some(format!("Failed to save preset: {e}"));
                            dialog.editing = Some(preset);
                        }
                    }
                    self.persona_dialog = Some(dialog);
                }
                Some(PersonaDialogAction::DeletePreset(id)) => {
                    match self.store.delete_custom_preset(&id) {
                        Ok(()) => {
                            self.custom_presets.retain(|p| p.id != id);
                            for a in &mut self.agents {
                                if a.role_id.as_deref() == Some(id.as_str()) {
                                    a.role_id = None;
                                    a.role.clear();
                                }
                                if a.personality_id.as_deref() == Some(id.as_str()) {
                                    a.personality_id = None;
                                }
                            }
                            for st in self.agent_window_states.values_mut() {
                                for cfg in [st.config_draft.as_mut(), st.config_baseline.as_mut()]
                                    .into_iter()
                                    .flatten()
                                {
                                    if cfg.role_id.as_deref() == Some(id.as_str()) {
                                        cfg.role_id = None;
                                        cfg.role.clear();
                                    }
                                    if cfg.personality_id.as_deref() == Some(id.as_str()) {
                                        cfg.personality_id = None;
                                    }
                                }
                            }
                            if let Some(d) = self.add_agent_dialog.as_mut() {
                                if d.agent.role_id.as_deref() == Some(id.as_str()) {
                                    d.agent.role_id = None;
                                    d.agent.role.clear();
                                }
                                if d.agent.personality_id.as_deref() == Some(id.as_str()) {
                                    d.agent.personality_id = None;
                                }
                            }
                            if let Some(d) = self.lab_dialog.as_mut() {
                                if d.lo_role_id.as_deref() == Some(id.as_str()) {
                                    d.lo_role_id = None;
                                    d.lo_role_label.clear();
                                }
                                if d.lo_personality_id.as_deref() == Some(id.as_str()) {
                                    d.lo_personality_id = None;
                                }
                            }
                        }
                        Err(e) => {
                            tracing::error!("Failed to delete preset: {e}");
                            dialog.error = Some(format!("Failed to delete preset: {e}"));
                        }
                    }
                    self.persona_dialog = Some(dialog);
                }
                Some(PersonaDialogAction::Close) => {}
                None => {
                    self.persona_dialog = Some(dialog);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subagent_stream_start_then_populated_upsert_updates_single_activity_entry() {
        let store = Store::open_in_memory().unwrap();
        let lab = Lab::new("Test Lab", PathBuf::from("/tmp/test-lab"), [0.0, 0.0]);
        let agent = AgentConfig::new(lab.id, "Worker", "Eng", crate::model::Provider::Claude);
        let agent_id = agent.id;
        store.upsert_lab(&lab).unwrap();
        store.upsert_agent(&agent).unwrap();

        let (runtime, event_tx) = RuntimeHandle::for_test();
        let mut app = AgentLabApp::new(store, runtime, false, PathBuf::from("/tmp/overseer-test"));

        event_tx
            .send(RuntimeEvent::SubAgentSpawned {
                agent_id,
                key: "toolu_1".to_string(),
                label: "sub-agent".to_string(),
                kind: String::new(),
                background: false,
            })
            .unwrap();
        event_tx
            .send(RuntimeEvent::SubAgentSpawned {
                agent_id,
                key: "toolu_1".to_string(),
                label: "List Cargo.toml files".to_string(),
                kind: "Explore".to_string(),
                background: false,
            })
            .unwrap();

        app.drain_runtime_events();

        let sats = app.sim.sub_agents.get(&agent_id).unwrap();
        assert_eq!(sats.len(), 1);
        assert_eq!(sats[0].label, "List Cargo.toml files");
        assert_eq!(sats[0].kind, "Explore");

        let sub_entries: Vec<&ActivityEntry> = app
            .activities
            .get(&agent_id)
            .unwrap()
            .iter()
            .filter(|e| e.kind == "SUBAGENT")
            .collect();
        assert_eq!(sub_entries.len(), 1);
        assert_eq!(sub_entries[0].detail, "List Cargo.toml files");
    }

    #[test]
    fn browser_decode_error_filters_by_active_watcher_and_selected_target() {
        let store = Store::open_in_memory().unwrap();
        let lab = Lab::new("Test Lab", PathBuf::from("/tmp/test-lab"), [0.0, 0.0]);
        let agent_a = AgentConfig::new(lab.id, "Worker A", "Eng", crate::model::Provider::Claude);
        let agent_b = AgentConfig::new(lab.id, "Worker B", "Eng", crate::model::Provider::Claude);
        let id_a = agent_a.id;
        let id_b = agent_b.id;
        store.upsert_lab(&lab).unwrap();
        store.upsert_agent(&agent_a).unwrap();
        store.upsert_agent(&agent_b).unwrap();

        let (runtime, event_tx) = RuntimeHandle::for_test();
        let mut app = AgentLabApp::new(store, runtime, false, PathBuf::from("/tmp/overseer-test"));
        app.active_browser_watcher_agent = Some(id_a);
        let mut state_a = AgentWindowState::default();
        state_a.browser.selected_target_id = Some("t1".to_string());
        let mut state_b = AgentWindowState::default();
        state_b.browser.selected_target_id = Some("t1".to_string());
        app.agent_window_states.insert(id_a, state_a);
        app.agent_window_states.insert(id_b, state_b);

        event_tx
            .send(RuntimeEvent::BrowserDecodeError {
                target_id: "t2".to_string(),
                message: "wrong tab".to_string(),
            })
            .unwrap();
        app.drain_runtime_events();
        assert_eq!(app.agent_window_states[&id_a].browser.last_error, None);
        assert_eq!(app.agent_window_states[&id_b].browser.last_error, None);

        event_tx
            .send(RuntimeEvent::BrowserDecodeError {
                target_id: "t1".to_string(),
                message: "bad jpeg".to_string(),
            })
            .unwrap();
        app.drain_runtime_events();
        assert_eq!(
            app.agent_window_states[&id_a].browser.last_error.as_deref(),
            Some("bad jpeg")
        );
        assert_eq!(app.agent_window_states[&id_b].browser.last_error, None);

        app.agent_window_states
            .get_mut(&id_a)
            .unwrap()
            .browser
            .selected_target_id = None;
        event_tx
            .send(RuntimeEvent::BrowserDecodeError {
                target_id: "t9".to_string(),
                message: "auto mode err".to_string(),
            })
            .unwrap();
        app.drain_runtime_events();
        assert_eq!(
            app.agent_window_states[&id_a].browser.last_error.as_deref(),
            Some("auto mode err")
        );
        assert_eq!(app.agent_window_states[&id_b].browser.last_error, None);
    }
}
