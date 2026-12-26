use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

use super::*;
use crate::model::{
    AgentConfig, AgentKind, AgentStatus, Lab, LabKind, MessageRole, PermissionMode, Provider,
    RunStatus, StationKind, StepRun, TurnUsage, WorkflowRun,
};
use crate::overseer::actions::OverseerAction;
use crate::overseer::guard::TaskOrigin;
use crate::overseer::log::{ActionLogEntry, ActionStatus};
use crate::overseer::watch::{
    Readiness, WatchEvent, WatchKind, AUTO_WATCH_DEBOUNCE, UNAPPROVED_REMINDER,
};
use crate::remote::auth::{PairingStatus, Secret, MAX_WRONG_CODES, PAIRING_MINUTES};
use crate::remote::view::{Overview, StallReason};
use crate::remote::{PermissionChoice, Refusal, RemoteAction, RemoteCommand, RemoteReply};
use crate::runtime::terminal::{GridSize, TerminalSession};
use crate::runtime::{RuntimeCommand, RuntimeEvent, RuntimeHandle, TurnId};

fn app() -> AgentLabApp {
    let store = Store::open_in_memory().unwrap();
    let (runtime, _event_tx) = RuntimeHandle::for_test();
    AgentLabApp::new(store, runtime, false, PathBuf::from("/tmp/overseer-test"))
}

fn enable(app: &mut AgentLabApp, port: u16) {
    app.app_settings.remote_enabled = true;
    app.app_settings.remote_port = port;
    app.sync_remote_access(&egui::Context::default());
}

fn running_port(app: &AgentLabApp) -> u16 {
    match app.settings_panel_state.remote_status {
        RemoteStatus::Running(port) => port,
        ref other => panic!("remote access is not running: {other:?}"),
    }
}

fn port_is_open(port: u16) -> bool {
    TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_ok()
}

#[test]
fn no_server_runs_while_remote_access_is_off() {
    let mut app = app();
    app.sync_remote_access(&egui::Context::default());

    assert!(app.remote.session.is_none());
    assert_eq!(app.settings_panel_state.remote_status, RemoteStatus::Off);
}

#[test]
fn switching_remote_access_on_and_off_opens_and_closes_the_port() {
    let mut app = app();
    enable(&mut app, 0);
    let port = running_port(&app);
    assert!(port_is_open(port));

    app.app_settings.remote_enabled = false;
    app.sync_remote_access(&egui::Context::default());
    assert!(!port_is_open(port));
    assert_eq!(app.settings_panel_state.remote_status, RemoteStatus::Off);
}

#[test]
fn unchanged_settings_keep_the_running_server() {
    let mut app = app();
    enable(&mut app, 0);
    let port = running_port(&app);

    app.sync_remote_access(&egui::Context::default());
    assert_eq!(running_port(&app), port);
    assert!(port_is_open(port));
}

#[test]
fn port_in_use_shows_an_error_and_apply_retries() {
    let taken = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = taken.local_addr().unwrap().port();
    let mut app = app();
    enable(&mut app, port);
    match &app.settings_panel_state.remote_status {
        RemoteStatus::Failed(message) => assert!(message.contains(&port.to_string())),
        other => panic!("expected a failure, got {other:?}"),
    }
    assert!(app.remote.session.is_none());

    drop(taken);
    app.apply_remote_port(port);
    app.sync_remote_access(&egui::Context::default());
    assert_eq!(running_port(&app), port);
}

#[test]
fn applying_a_port_marks_the_settings_for_saving() {
    let mut app = app();
    app.apply_remote_port(50_123);

    assert_eq!(app.app_settings.remote_port, 50_123);
    assert!(app.settings_dirty);
}

#[test]
fn drain_answers_every_waiting_ping() {
    let mut app = app();
    enable(&mut app, 0);
    let (bridge, inbox) = RemoteBridge::new(
        Duration::from_secs(5),
        app.remote.devices.subscribe(),
        || {},
    );
    app.remote.session.as_mut().unwrap().inbox = inbox;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    runtime.block_on(async {
        let calls: Vec<_> = (0..3)
            .map(|_| {
                let bridge = bridge.clone();
                tokio::spawn(async move { bridge.call(RemoteCommand::Ping).await })
            })
            .collect();
        tokio::task::yield_now().await;
        app.drain_remote_requests();
        for call in calls {
            assert_eq!(call.await.unwrap().unwrap(), RemoteReply::Pong);
        }
    });
}

struct Bench {
    app: AgentLabApp,
    commands: UnboundedReceiver<RuntimeCommand>,
    events: UnboundedSender<RuntimeEvent>,
    lab_id: Uuid,
    agent_id: Uuid,
    token: Secret,
    acting: Option<TurnId>,
}

fn bench() -> Bench {
    let store = Store::open_in_memory().unwrap();
    let lab = Lab::new("Web", PathBuf::from("/tmp/remote-test"), [0.0, 0.0]);
    let agent = AgentConfig::new(lab.id, "Builder", "Eng", Provider::Claude);
    store.upsert_lab(&lab).unwrap();
    store.upsert_agent(&agent).unwrap();
    let (runtime, events, commands) = RuntimeHandle::for_test_with_commands();
    let mut app = AgentLabApp::new(store, runtime, false, PathBuf::from("/tmp/overseer-test"));
    let token = pair(&mut app, "Phone");
    let mut bench = Bench {
        app,
        commands,
        events,
        lab_id: lab.id,
        agent_id: agent.id,
        token,
        acting: None,
    };
    bench.sent();
    bench
}

fn live_code(app: &AgentLabApp) -> Secret {
    app.remote.pairing.as_ref().unwrap().code().clone()
}

fn try_pair(app: &mut AgentLabApp, code: Secret, device: &str) -> RemoteReply {
    app.run_remote_command(&RemoteCommand::Pair {
        code,
        device: device.to_string(),
    })
}

fn pair(app: &mut AgentLabApp, device: &str) -> Secret {
    app.create_pairing_code();
    let code = live_code(app);
    match try_pair(app, code, device) {
        RemoteReply::Paired { token } => token,
        other => panic!("not paired: {other:?}"),
    }
}

fn overview_with(app: &mut AgentLabApp, token: &Secret) -> RemoteReply {
    app.run_remote_command(&RemoteCommand::Authorized {
        token: token.clone(),
        action: RemoteAction::Overview { seen: None },
    })
}

impl Bench {
    fn run(&mut self, action: RemoteAction) -> RemoteReply {
        self.app.run_remote_command(&RemoteCommand::Authorized {
            token: self.token.clone(),
            action,
        })
    }

    fn send(&mut self, text: &str) -> RemoteReply {
        self.run(RemoteAction::Send {
            agent_id: self.agent_id,
            text: Secret::new(text),
        })
    }

    fn overview(&mut self) -> Overview {
        match self.run(RemoteAction::Overview { seen: None }) {
            RemoteReply::Overview { overview, .. } => overview,
            other => panic!("no overview: {other:?}"),
        }
    }

    fn messages(&mut self, seen: Option<String>) -> RemoteReply {
        self.run(RemoteAction::Messages {
            agent_id: self.agent_id,
            seen,
        })
    }

    fn message_version(&mut self) -> String {
        match self.messages(None) {
            RemoteReply::Messages { version, .. } => version,
            other => panic!("no messages: {other:?}"),
        }
    }

    fn resolve(&mut self, action_id: Uuid, approve: bool) -> RemoteReply {
        self.run(RemoteAction::ResolveAction { action_id, approve })
    }

    fn permission(&mut self, choice: PermissionChoice, block: &str) -> RemoteReply {
        self.run(RemoteAction::ResolvePermission {
            agent_id: self.agent_id,
            choice,
            block: block.to_string(),
        })
    }

    fn dispatched_by_lab_overseer(&mut self, depth: u8) -> TaskOrigin {
        let overseer = AgentConfig::new_lab_overseer(self.lab_id, Provider::Claude);
        let origin = TaskOrigin {
            sender: Some(overseer.id),
            depth,
        };
        self.app.agents.push(overseer);
        self.app.auto_watch_default = true;
        self.app
            .start_turn(self.agent_id, "overseer task".to_string(), None, origin);
        origin
    }

    fn dispatched_by_env_overseer(&mut self, depth: u8) -> Uuid {
        let command_lab = Lab {
            kind: LabKind::Command,
            ..Lab::new("Command", PathBuf::from("/tmp/remote-command"), [0.0, 0.0])
        };
        let chief = AgentConfig::new_env_overseer(command_lab.id, Provider::Claude);
        let sender = chief.id;
        self.app.labs.push(command_lab);
        self.app.agents.push(chief);
        let origin = TaskOrigin {
            sender: Some(sender),
            depth,
        };
        self.app
            .start_turn(self.agent_id, "ship it".to_string(), None, origin);
        sender
    }

    fn turn_id(&self) -> TurnId {
        let current = self.app.turn(self.agent_id).id;
        self.acting.unwrap_or(if current == TurnId::default() {
            TurnId::fresh()
        } else {
            current
        })
    }

    fn as_turn(&mut self, id: TurnId, act: impl FnOnce(&mut Self)) {
        self.acting = Some(id);
        act(self);
        self.acting = None;
    }

    fn workflow_step(&mut self) {
        self.as_turn(TurnId::fresh(), |b| b.set_status(AgentStatus::Thinking));
    }

    fn bind_session(&mut self, session_id: &str) {
        self.emit(RuntimeEvent::SessionBound {
            agent_id: self.agent_id,
            turn_id: self.turn_id(),
            session_id: session_id.to_string(),
        });
    }

    fn start_tool(&mut self, call_id: &str) {
        self.emit(RuntimeEvent::ToolStarted {
            agent_id: self.agent_id,
            turn_id: self.turn_id(),
            call_id: call_id.to_string(),
            tool_name: "Bash".to_string(),
            summary: "cargo test".to_string(),
            station: StationKind::ToolTerminal,
        });
    }

    fn write_text(&mut self, delta: &str) {
        self.emit(RuntimeEvent::TextDelta {
            agent_id: self.agent_id,
            turn_id: self.turn_id(),
            delta: delta.to_string(),
        });
    }

    fn origin(&self) -> Option<TaskOrigin> {
        self.app.dispatch_guard.origin(self.agent_id)
    }

    fn end_blocked_turn(&mut self, prompt: &str) {
        self.set_status(AgentStatus::NeedsApproval {
            reason: "needs shell".to_string(),
            pending_prompt: prompt.to_string(),
        });
    }

    fn emit(&mut self, event: RuntimeEvent) {
        self.events.send(event).unwrap();
        self.app.drain_runtime_events();
    }

    fn complete_turn(&mut self, reply: &str) {
        self.emit(RuntimeEvent::TurnCompleted {
            agent_id: self.agent_id,
            turn_id: self.turn_id(),
            final_text: reply.to_string(),
            usage: TurnUsage::default(),
            duration_secs: 1.0,
            is_workflow: false,
        });
    }

    fn report_blocked(&mut self, prompt: &str) {
        self.emit(RuntimeEvent::PermissionBlocked {
            agent_id: self.agent_id,
            turn_id: self.turn_id(),
            reason: "needs shell".to_string(),
            pending_prompt: prompt.to_string(),
        });
    }

    fn open_terminal(&mut self) {
        let term = TerminalSession::spawn(
            "sleep",
            &["30".into()],
            &std::env::temp_dir(),
            GridSize { cols: 80, rows: 24 },
            egui::Context::default(),
        )
        .unwrap();
        self.app.terminals.insert(self.agent_id, term);
    }

    fn frame(
        &mut self,
        ctx: &egui::Context,
        events: Vec<egui::Event>,
    ) -> Vec<(String, egui::Pos2)> {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1400.0, 900.0),
            )),
            events,
            ..Default::default()
        };
        let output = ctx.run(input, |ctx| {
            eframe::App::update(&mut self.app, ctx, &mut eframe::Frame::_new_kittest());
        });
        output
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some((
                    t.galley.text().to_string(),
                    t.visual_bounding_rect().center(),
                )),
                _ => None,
            })
            .collect()
    }

    fn click_in_window(&mut self, label: &str) {
        self.app.open_agent_window(self.agent_id);
        let ctx = egui::Context::default();
        for _ in 0..3 {
            self.frame(&ctx, vec![]);
        }
        let button = self
            .frame(&ctx, vec![])
            .into_iter()
            .find_map(|(text, center)| (text == label).then_some(center))
            .unwrap_or_else(|| panic!("no {label:?} button is drawn"));
        self.frame(&ctx, vec![egui::Event::PointerMoved(button)]);
        for pressed in [true, false] {
            let click = egui::Event::PointerButton {
                pos: button,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            self.frame(&ctx, vec![click]);
        }
    }

    fn stop_from_phone(&mut self) {
        let agent_id = self.agent_id;
        done(self.run(RemoteAction::Stop { agent_id }));
    }

    fn fail_turn(&mut self, error: &str) {
        self.emit(RuntimeEvent::TurnFailed {
            agent_id: self.agent_id,
            turn_id: self.turn_id(),
            error: error.to_string(),
            cli_started: true,
        });
        self.set_status(AgentStatus::Error(error.to_string()));
    }

    fn cancel_turn(&mut self) {
        self.fail_turn("Turn cancelled by user");
    }

    fn cancels_sent(&mut self) -> usize {
        self.sent()
            .iter()
            .filter(|c| {
                matches!(
                    c,
                    RuntimeCommand::CancelAgent { .. } | RuntimeCommand::ResetSession { .. }
                )
            })
            .count()
    }

    fn block_running_turn(&mut self, prompt: &str) {
        let agent_id = self.agent_id;
        self.report_blocked(prompt);
        self.set_status(AgentStatus::Thinking);
        self.complete_turn("I was blocked");
        self.emit(RuntimeEvent::StatusChanged {
            agent_id,
            turn_id: self.turn_id(),
            status: AgentStatus::NeedsApproval {
                reason: "needs shell".to_string(),
                pending_prompt: prompt.to_string(),
            },
        });
    }

    fn set_status(&mut self, status: AgentStatus) {
        self.emit(RuntimeEvent::StatusChanged {
            agent_id: self.agent_id,
            turn_id: self.turn_id(),
            status,
        });
    }

    fn task_notices(&mut self) -> Vec<WatchKind> {
        self.take_watch_events()
            .into_iter()
            .map(|e| e.kind)
            .filter(|kind| !matches!(kind, WatchKind::NeedsApproval(_)))
            .collect()
    }

    fn take_watch_events(&mut self) -> Vec<WatchEvent> {
        self.app
            .auto_watch
            .take_due(Instant::now() + AUTO_WATCH_DEBOUNCE, |_| Readiness::Ready)
            .into_iter()
            .flat_map(|batch| batch.events)
            .collect()
    }

    fn block(&mut self, reason: &str, prompt: &str) -> String {
        self.app.statuses.insert(
            self.agent_id,
            AgentStatus::NeedsApproval {
                reason: reason.to_string(),
                pending_prompt: prompt.to_string(),
            },
        );
        self.permission_block()
    }

    fn permission_block(&mut self) -> String {
        self.overview()
            .stalls
            .into_iter()
            .find_map(|s| match s.reason {
                StallReason::PermissionBlock { block, .. } => Some(block),
                _ => None,
            })
            .expect("a permission block is listed")
    }

    fn log_action(&mut self, action: OverseerAction, status: ActionStatus) -> Uuid {
        self.app.agents[0].kind = AgentKind::EnvOverseer;
        let entry = ActionLogEntry::new(self.agent_id, action, status, &[]);
        let id = entry.id;
        self.app.action_log.push(entry);
        id
    }

    fn add_agent(&mut self, name: &str) -> Uuid {
        let agent = AgentConfig::new(self.lab_id, name, "Eng", Provider::Claude);
        let id = agent.id;
        self.app.store.upsert_agent(&agent).unwrap();
        self.app.agents.push(agent);
        self.app.statuses.insert(id, AgentStatus::Idle);
        id
    }

    fn sent(&mut self) -> Vec<RuntimeCommand> {
        std::iter::from_fn(|| self.commands.try_recv().ok()).collect()
    }

    fn sent_prompts(&mut self) -> Vec<(String, Option<PermissionMode>)> {
        self.sent()
            .into_iter()
            .filter_map(|c| match c {
                RuntimeCommand::SendPrompt { req } => Some((req.prompt, req.permission_override)),
                _ => None,
            })
            .collect()
    }

    fn remote_audit(&self) -> Vec<String> {
        self.app
            .activities
            .get(&self.agent_id)
            .into_iter()
            .flatten()
            .filter(|e| e.kind == "REMOTE")
            .map(|e| e.detail.clone())
            .collect()
    }
}

fn refused(reply: RemoteReply) -> Refusal {
    match reply {
        RemoteReply::Refused(refusal) => refusal,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

fn done(reply: RemoteReply) -> String {
    match reply {
        RemoteReply::Done(message) => message,
        other => panic!("expected success, got {other:?}"),
    }
}

fn delete_agent(name: &str) -> OverseerAction {
    OverseerAction::DeleteAgent {
        agent: name.to_string(),
    }
}

#[test]
fn unknown_token_gets_nothing_and_changes_nothing() {
    let mut b = bench();
    b.token = Secret::new("wrong");

    assert_eq!(refused(b.send("hello")), Refusal::NotPaired);
    assert_eq!(
        refused(b.run(RemoteAction::Overview { seen: None })),
        Refusal::NotPaired
    );
    assert!(b.sent().is_empty());
    assert!(b.app.messages[&b.agent_id].is_empty());
}

#[test]
fn removed_device_is_cut_off_and_the_others_keep_working() {
    let mut b = bench();
    let laptop = pair(&mut b.app, "Laptop");
    let phone_id = b.app.remote.devices.borrow()[0].id;

    b.app.remove_remote_device(phone_id);

    let phone = b.token.clone();
    assert_eq!(
        refused(overview_with(&mut b.app, &phone)),
        Refusal::NotPaired
    );
    assert!(matches!(
        overview_with(&mut b.app, &laptop),
        RemoteReply::Overview { .. }
    ));
    let stored = load_devices(&b.app.store).unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].name, "Laptop");
}

#[test]
fn paired_devices_survive_a_restart_without_storing_the_token() {
    let b = bench();
    let raw = b.app.store.get_setting(DEVICE_TOKENS_KEY).unwrap().unwrap();
    assert!(!raw.contains(b.token.expose()));

    let reloaded = RemoteAccess::load(&b.app.store);
    assert_eq!(*reloaded.devices.borrow(), *b.app.remote.devices.borrow());
    assert!(reloaded.device_error.is_none());
}

#[test]
fn unreadable_device_list_is_reported() {
    let store = Store::open_in_memory().unwrap();
    store.set_setting(DEVICE_TOKENS_KEY, "not json").unwrap();

    let loaded = RemoteAccess::load(&store);
    assert!(loaded.devices.borrow().is_empty());
    assert!(loaded.device_error.is_some());
}

#[test]
fn pairing_code_works_once() {
    let mut b = bench();
    b.app.create_pairing_code();
    let code = live_code(&b.app);

    assert!(matches!(
        try_pair(&mut b.app, code.clone(), "Tablet"),
        RemoteReply::Paired { .. }
    ));
    assert_eq!(
        refused(try_pair(&mut b.app, code, "Again")),
        Refusal::WrongCode
    );
    assert_eq!(b.app.remote.devices.borrow().len(), 2);
}

#[test]
fn expired_code_pairs_nothing() {
    let mut b = bench();
    let long_ago = Utc::now() - chrono::Duration::minutes(PAIRING_MINUTES + 1);
    b.app.remote.pairing = Some(PairingCode::generate(long_ago));
    let code = live_code(&b.app);

    assert_eq!(
        refused(try_pair(&mut b.app, code, "Late")),
        Refusal::WrongCode
    );
    b.app.refresh_remote_panel();
    assert_eq!(
        b.app.settings_panel_state.remote_pairing,
        Some(PairingStatus::Expired)
    );
}

#[test]
fn sixth_pairing_attempt_is_refused_until_a_new_code_is_made() {
    let mut b = bench();
    b.app.create_pairing_code();
    let code = live_code(&b.app);
    for _ in 0..MAX_WRONG_CODES {
        assert_eq!(
            refused(try_pair(&mut b.app, Secret::new("WRONG"), "Guess")),
            Refusal::WrongCode
        );
    }

    assert_eq!(
        refused(try_pair(&mut b.app, code, "Guess")),
        Refusal::TooManyAttempts
    );
    pair(&mut b.app, "Tablet");
}

#[test]
fn switching_remote_access_off_voids_the_code_but_keeps_the_devices() {
    let mut b = bench();
    enable(&mut b.app, 0);
    b.app.create_pairing_code();
    b.app.app_settings.remote_enabled = false;
    b.app.sync_remote_access(&egui::Context::default());

    assert!(b.app.remote.pairing.is_none());
    assert_eq!(b.app.remote.devices.borrow().len(), 1);
}

#[test]
fn overview_lists_every_agent_with_its_state() {
    let mut b = bench();
    let command_lab = Lab {
        kind: LabKind::Command,
        ..Lab::new("Command", PathBuf::from("/tmp/remote-command"), [0.0, 0.0])
    };
    let mut overseer = AgentConfig::new(command_lab.id, "Chief", "Lead", Provider::Claude);
    overseer.kind = AgentKind::EnvOverseer;
    b.app.labs.push(command_lab);
    b.app.agents.push(overseer);
    b.app.statuses.insert(b.agent_id, AgentStatus::Thinking);

    let agents = b.overview().agents;
    assert_eq!(agents.len(), 2);
    assert_eq!(agents[0].name, "Builder");
    assert_eq!(agents[0].lab, "Web");
    assert_eq!(agents[0].status, "Thinking...");
    assert!(agents[0].busy);
    assert!(!agents[0].terminal_open);
    assert_eq!(agents[0].attention, None);
    assert_eq!(agents[1].kind, "Environment Overseer");
    assert_eq!(agents[1].lab, "Command");
}

#[test]
fn overview_shows_pending_approvals_on_the_overseer_that_asked() {
    let mut b = bench();
    b.log_action(
        delete_agent("Old"),
        ActionStatus::Pending("deletes agent \"Old\" and its chat".to_string()),
    );

    assert_eq!(
        b.overview().agents[0].attention.as_deref(),
        Some("1 to approve")
    );
}

#[test]
fn overview_is_unchanged_until_something_changes() {
    let mut b = bench();
    let version = match b.run(RemoteAction::Overview { seen: None }) {
        RemoteReply::Overview { version, .. } => version,
        other => panic!("no overview: {other:?}"),
    };
    let again = RemoteAction::Overview {
        seen: Some(version),
    };
    assert_eq!(b.run(again.clone()), RemoteReply::Unchanged);

    b.app.statuses.insert(b.agent_id, AgentStatus::Thinking);
    assert!(matches!(b.run(again), RemoteReply::Overview { .. }));
}

#[test]
fn messages_return_the_last_fifty_including_a_partial_reply() {
    let mut b = bench();
    for i in 0..60 {
        b.app.push_system_message(b.agent_id, format!("note {i}"));
    }
    b.events
        .send(RuntimeEvent::TextDelta {
            agent_id: b.agent_id,
            turn_id: b.turn_id(),
            delta: "Half a rep".to_string(),
        })
        .unwrap();
    b.app.drain_runtime_events();

    let messages = match b.messages(None) {
        RemoteReply::Messages { messages, .. } => messages,
        other => panic!("no messages: {other:?}"),
    };
    assert_eq!(messages.len(), 50);
    let last = messages.last().unwrap();
    assert_eq!(last.text, "Half a rep");
    assert!(last.streaming);
}

#[test]
fn message_version_follows_text_and_tool_changes() {
    let mut b = bench();
    let turn_id = b.turn_id();
    let agent_id = b.agent_id;
    let empty = b.message_version();
    assert_eq!(b.messages(Some(empty.clone())), RemoteReply::Unchanged);

    b.events
        .send(RuntimeEvent::ToolStarted {
            agent_id,
            turn_id,
            call_id: "t1".to_string(),
            tool_name: "Bash".to_string(),
            summary: "cargo test".to_string(),
            station: StationKind::ThinkingDesk,
        })
        .unwrap();
    b.app.drain_runtime_events();
    let running = b.message_version();
    assert_ne!(running, empty);

    b.events
        .send(RuntimeEvent::ToolFinished {
            agent_id,
            turn_id,
            call_id: "t1".to_string(),
            ok: true,
            summary: "ok".to_string(),
        })
        .unwrap();
    b.app.drain_runtime_events();
    let finished = b.message_version();
    assert_ne!(finished, running);

    b.events
        .send(RuntimeEvent::TextDelta {
            agent_id,
            turn_id,
            delta: "Done".to_string(),
        })
        .unwrap();
    b.app.drain_runtime_events();
    let written = b.message_version();
    assert_ne!(written, finished);

    let last = b.app.messages.get_mut(&agent_id).unwrap().last_mut();
    last.unwrap().content = "Gone".to_string();
    assert_ne!(b.message_version(), written);
}

#[test]
fn unknown_agent_is_refused_everywhere() {
    let mut b = bench();
    b.agent_id = Uuid::new_v4();
    let agent_id = b.agent_id;

    assert_eq!(refused(b.messages(None)), Refusal::UnknownAgent);
    assert_eq!(refused(b.send("hi")), Refusal::UnknownAgent);
    assert_eq!(
        refused(b.run(RemoteAction::Stop { agent_id })),
        Refusal::UnknownAgent
    );
    assert_eq!(
        refused(b.permission(PermissionChoice::Dismiss, "x")),
        Refusal::UnknownAgent
    );
    assert!(b.sent().is_empty());
}

#[test]
fn send_starts_one_turn_and_a_double_tap_is_refused() {
    let mut b = bench();
    done(b.send("  build it  "));

    assert_eq!(b.app.statuses[&b.agent_id], AgentStatus::Thinking);
    assert_eq!(refused(b.send("build it")), Refusal::AgentBusy);
    assert_eq!(b.sent_prompts(), [("build it".to_string(), None)]);
    assert_eq!(b.app.messages[&b.agent_id].len(), 1);
    assert_eq!(b.app.dispatch_guard.depth(b.agent_id), 0);
    let audit = b.remote_audit();
    assert_eq!(audit.len(), 1);
    assert!(audit[0].contains("Phone"), "got: {audit:?}");
    assert!(!audit[0].contains("build it"), "got: {audit:?}");
}

#[test]
fn agent_without_a_lab_is_not_left_looking_busy() {
    let mut b = bench();
    b.app.labs.clear();

    assert_eq!(refused(b.send("hi")), Refusal::UnknownAgent);
    assert_eq!(b.app.statuses[&b.agent_id], AgentStatus::Idle);
}

#[test]
fn send_never_cancels_a_running_step() {
    let mut b = bench();
    b.app.statuses.insert(
        b.agent_id,
        AgentStatus::RunningTool {
            tool_name: "Bash".to_string(),
            summary: String::new(),
            target_station: StationKind::ThinkingDesk,
        },
    );

    assert_eq!(refused(b.send("hi")), Refusal::AgentBusy);
    assert!(b.sent().is_empty());
}

#[test]
fn send_never_replaces_a_turn_that_was_just_requested() {
    let mut b = bench();
    b.app
        .send_prompt_to_agent(b.agent_id, "from the PC".to_string());
    assert_eq!(b.app.statuses[&b.agent_id], AgentStatus::Idle);

    assert_eq!(refused(b.send("hi")), Refusal::AgentBusy);
    assert_eq!(b.sent_prompts(), [("from the PC".to_string(), None)]);

    b.events
        .send(RuntimeEvent::TurnFailed {
            agent_id: b.agent_id,
            turn_id: b.turn_id(),
            error: "cancelled".to_string(),
            cli_started: true,
        })
        .unwrap();
    b.app.drain_runtime_events();
    done(b.send("hi"));
}

#[test]
fn empty_message_is_refused() {
    let mut b = bench();
    assert_eq!(refused(b.send(" \n ")), Refusal::EmptyMessage);
    assert!(b.sent().is_empty());
}

#[test]
fn send_waits_until_the_runtime_knows_a_terminal_closed() {
    let mut b = bench();
    b.open_terminal();

    assert!(b.overview().agents[0].terminal_open);
    assert_eq!(refused(b.send("hi")), Refusal::TerminalOpen);

    b.app.terminals[&b.agent_id].kill();
    let deadline = Instant::now() + Duration::from_secs(5);
    while b.app.terminal_live(b.agent_id) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!b.app.terminal_live(b.agent_id));
    assert_eq!(refused(b.send("hi")), Refusal::TerminalOpen);

    b.app.poll_terminal_exits();
    done(b.send("hi"));
}

#[test]
fn stop_cancels_the_agent_and_is_audited() {
    let mut b = bench();
    let agent_id = b.agent_id;
    done(b.run(RemoteAction::Stop { agent_id }));

    assert!(matches!(
        b.sent().as_slice(),
        [RuntimeCommand::CancelAgent { agent_id: id, .. }] if *id == agent_id
    ));
    assert_eq!(b.remote_audit().len(), 1);
}

#[test]
fn stall_list_is_newest_first_and_explains_each_stall() {
    let mut b = bench();
    let failing = b.add_agent("Tester");
    b.log_action(
        delete_agent("Old"),
        ActionStatus::Pending("deletes agent".to_string()),
    );
    b.app.action_log[0].at = Utc::now() - chrono::Duration::hours(2);
    b.log_action(
        OverseerAction::SendTask {
            target: "Tester".to_string(),
            prompt: "go".to_string(),
            session: None,
        },
        ActionStatus::Rejected("dispatch chain too deep (max 10)".to_string()),
    );
    b.app.action_log[1].at = Utc::now() - chrono::Duration::hours(1);
    b.events
        .send(RuntimeEvent::StatusChanged {
            agent_id: failing,
            turn_id: TurnId::fresh(),
            status: AgentStatus::Error("cli failed".to_string()),
        })
        .unwrap();
    b.app.drain_runtime_events();

    let stalls = b.overview().stalls;
    assert_eq!(stalls.len(), 3, "got: {stalls:?}");
    assert_eq!(stalls[0].agent, "Tester");
    assert_eq!(
        stalls[0].reason,
        StallReason::AgentError {
            message: "cli failed".to_string()
        }
    );
    assert!(matches!(
        &stalls[1].reason,
        StallReason::RejectedAction { message, .. } if message.contains("chain too deep")
    ));
    assert!(matches!(
        &stalls[2].reason,
        StallReason::PendingAction { action, .. } if action == "DeleteAgent Old"
    ));
}

#[test]
fn stall_list_leaves_out_old_rejections_and_the_users_own() {
    let mut b = bench();
    b.log_action(
        delete_agent("A"),
        ActionStatus::Rejected("unknown agent".to_string()),
    );
    b.app.action_log[0].at = Utc::now() - chrono::Duration::hours(25);
    let pending = b.log_action(
        delete_agent("B"),
        ActionStatus::Pending("deletes agent".to_string()),
    );
    done(b.resolve(pending, false));

    assert!(b.overview().stalls.is_empty());
}

#[test]
fn failed_workflow_runs_name_the_step_that_failed() {
    let mut b = bench();
    let now = Utc::now();
    let run = |finished_at, status| WorkflowRun {
        id: Uuid::new_v4(),
        workflow_id: Uuid::new_v4(),
        workflow_name: "Nightly".to_string(),
        trigger_source: "Manual".to_string(),
        initial_input: String::new(),
        status,
        step_runs: vec![StepRun {
            step_id: Uuid::new_v4(),
            agent_id: b.agent_id,
            order: 0,
            status,
            rendered_prompt: String::new(),
            output: String::new(),
            error: Some("exit code 1".to_string()),
            tokens_used: 0,
            started_at: None,
            finished_at: Some(finished_at),
        }],
        started_at: finished_at,
        finished_at: Some(finished_at),
    };
    let runs = vec![
        run(now, RunStatus::Failed),
        run(now, RunStatus::Succeeded),
        run(now - chrono::Duration::hours(25), RunStatus::Failed),
    ];
    b.app.runs = runs;

    let stalls = b.overview().stalls;
    assert_eq!(stalls.len(), 1, "got: {stalls:?}");
    assert_eq!(stalls[0].agent, "Builder");
    assert_eq!(
        stalls[0].reason,
        StallReason::FailedRun {
            workflow: "Nightly".to_string(),
            message: "exit code 1".to_string()
        }
    );
}

#[test]
fn approving_an_action_applies_it_once() {
    let mut b = bench();
    let old = b.add_agent("Old");
    let id = b.log_action(
        delete_agent("Old"),
        ActionStatus::Pending("deletes agent".to_string()),
    );

    let message = done(b.resolve(id, true));
    assert!(message.starts_with("Applied"), "got: {message}");
    assert!(!b.app.agents.iter().any(|a| a.id == old));
    assert_eq!(b.remote_audit().len(), 1);

    assert!(matches!(
        refused(b.resolve(id, true)),
        Refusal::AlreadyResolved(status) if status.starts_with("Applied")
    ));
    assert_eq!(b.remote_audit().len(), 1);
}

#[test]
fn rejecting_an_action_leaves_the_target_alone() {
    let mut b = bench();
    let old = b.add_agent("Old");
    let id = b.log_action(
        delete_agent("Old"),
        ActionStatus::Pending("deletes agent".to_string()),
    );

    done(b.resolve(id, false));
    assert!(b.app.agents.iter().any(|a| a.id == old));
}

#[test]
fn approval_is_checked_again_against_the_current_state() {
    let mut b = bench();
    let id = b.log_action(
        delete_agent("Gone"),
        ActionStatus::Pending("deletes agent".to_string()),
    );

    let message = done(b.resolve(id, true));
    assert!(message.starts_with("Rejected"), "got: {message}");
    assert!(message.contains("Gone"), "got: {message}");
}

#[test]
fn unknown_action_is_refused() {
    let mut b = bench();
    assert_eq!(
        refused(b.resolve(Uuid::new_v4(), true)),
        Refusal::UnknownAction
    );
}

#[test]
fn allowing_a_block_once_resends_the_prompt_with_auto() {
    let mut b = bench();
    let block = b.block("needs shell", "run it");
    done(b.permission(PermissionChoice::Once, &block));

    assert_eq!(
        b.sent_prompts(),
        [("run it".to_string(), Some(PermissionMode::Auto))]
    );
    assert_eq!(b.app.statuses[&b.agent_id], AgentStatus::Thinking);
    let agent = &b.app.agents[0];
    assert_ne!(agent.permission_mode, PermissionMode::Auto);
    assert_eq!(b.remote_audit().len(), 1);
}

#[test]
fn allowing_an_overseer_task_once_still_reports_back_to_the_overseer() {
    let mut b = bench();
    let origin = b.dispatched_by_lab_overseer(3);
    b.block_running_turn("run it");
    b.sent();

    let block = b.permission_block();
    done(b.permission(PermissionChoice::Once, &block));
    assert_eq!(b.app.dispatch_guard.origin(b.agent_id), Some(origin));

    b.app
        .poll_auto_watch(Instant::now() + UNAPPROVED_REMINDER * 2);
    b.complete_turn("All built");
    let events = b.take_watch_events();
    let kinds: Vec<_> = events.iter().map(|e| e.kind.clone()).collect();
    assert_eq!(kinds, [task_done("All built")]);
    assert_eq!(events[0].depth, 3);
}

fn task_done(reply: &str) -> WatchKind {
    WatchKind::TaskDone(reply.to_string())
}

fn blocked_task_closed() -> WatchKind {
    WatchKind::BlockedTaskClosed("I was blocked".to_string())
}

#[test]
fn a_task_that_was_not_blocked_reports_done_at_once() {
    let mut b = bench();
    b.dispatched_by_lab_overseer(3);
    b.complete_turn("All built");

    assert_eq!(b.task_notices(), [task_done("All built")]);
}

#[test]
fn a_block_is_reported_before_the_blocked_turn_ends() {
    let mut b = bench();
    b.dispatched_by_lab_overseer(3);
    b.report_blocked("run it");

    let events = b.take_watch_events();
    assert_eq!(events.len(), 1, "got: {events:?}");
    let needs_approval = WatchKind::NeedsApproval("needs shell".to_string());
    assert_eq!(events[0].kind, needs_approval);
    assert_eq!(events[0].depth, 3);
}

#[test]
fn an_approved_task_is_reported_finished_only_once() {
    let mut b = bench();
    b.dispatched_by_lab_overseer(3);
    b.block_running_turn("run it");
    b.app.approve_once(b.agent_id);
    b.set_status(AgentStatus::Thinking);
    b.complete_turn("All built");
    b.set_status(AgentStatus::Idle);

    assert_eq!(b.task_notices(), [task_done("All built")]);
}

#[test]
fn a_task_blocked_twice_is_reported_finished_only_once() {
    let mut b = bench();
    b.dispatched_by_lab_overseer(3);
    b.block_running_turn("run it");
    b.app.approve_once(b.agent_id);
    b.block_running_turn("run it");
    b.app.approve_once(b.agent_id);
    b.complete_turn("All built");

    assert_eq!(b.task_notices(), [task_done("All built")]);
}

#[test]
fn closing_a_blocked_task_without_a_rerun_tells_the_overseer() {
    for choice in [PermissionChoice::Dismiss, PermissionChoice::Switch] {
        let mut b = bench();
        b.dispatched_by_lab_overseer(3);
        b.block_running_turn("run it");
        assert!(b.task_notices().is_empty());

        let block = b.permission_block();
        done(b.permission(choice, &block));

        let events = b.take_watch_events();
        assert_eq!(events.len(), 1, "got: {events:?}");
        assert_eq!(events[0].kind, blocked_task_closed());
        assert_eq!(events[0].depth, 3);
    }
}

#[test]
fn replacing_a_blocked_task_with_another_turn_tells_the_overseer_once() {
    let mut b = bench();
    b.dispatched_by_lab_overseer(3);
    b.block_running_turn("run it");
    assert!(b.task_notices().is_empty());

    done(b.send("do something else"));
    assert_eq!(b.task_notices(), [blocked_task_closed()]);
    b.set_status(AgentStatus::Thinking);
    b.complete_turn("Something else is done");
    b.set_status(AgentStatus::Idle);

    assert!(b.task_notices().is_empty());
}

#[test]
fn a_task_nobody_approves_reminds_the_overseer_once() {
    let mut b = bench();
    b.dispatched_by_lab_overseer(3);
    b.block_running_turn("run it");
    assert!(b.task_notices().is_empty());
    b.sent();

    b.app.poll_auto_watch(Instant::now());
    assert!(b.task_notices().is_empty());

    let later = Instant::now() + UNAPPROVED_REMINDER;
    b.app.poll_auto_watch(later);
    let prompts = b.sent_prompts();
    assert_eq!(prompts.len(), 1, "got: {prompts:?}");
    assert!(prompts[0].0.contains("Builder has not finished your task"));
    assert!(prompts[0].0.contains("I was blocked"));

    b.app.poll_auto_watch(later + UNAPPROVED_REMINDER);
    assert!(b.sent().is_empty());
    assert!(b.task_notices().is_empty());

    b.app.dismiss_approval(b.agent_id);
    assert_eq!(b.task_notices(), [blocked_task_closed()]);
}

#[test]
fn an_approval_refused_by_an_open_terminal_keeps_the_blocked_task() {
    let mut b = bench();
    b.dispatched_by_lab_overseer(3);
    b.block_running_turn("run it");
    assert!(b.task_notices().is_empty());
    b.open_terminal();
    b.app.approve_once(b.agent_id);
    assert!(b.task_notices().is_empty());

    b.app.dismiss_approval(b.agent_id);
    assert_eq!(b.task_notices(), [blocked_task_closed()]);
}

#[test]
fn dismissing_a_block_of_the_users_own_message_tells_no_overseer() {
    let mut b = bench();
    b.dispatched_by_lab_overseer(3);
    b.complete_turn("All built");
    b.take_watch_events();
    done(b.send("my own message"));
    b.block_running_turn("my own message");
    b.app.dismiss_approval(b.agent_id);

    assert!(b.task_notices().is_empty());
}

fn needs_approval() -> WatchKind {
    WatchKind::NeedsApproval("needs shell".to_string())
}

fn watched(events: &[WatchEvent]) -> Vec<(WatchKind, u8)> {
    events.iter().map(|e| (e.kind.clone(), e.depth)).collect()
}

#[test]
fn one_block_sends_one_approval_notice_at_the_tasks_depth() {
    let mut b = bench();
    b.dispatched_by_lab_overseer(3);
    b.block_running_turn("run it");

    assert_eq!(watched(&b.take_watch_events()), [(needs_approval(), 3)]);
}

#[test]
fn a_block_whose_notice_was_already_delivered_does_not_restart_the_chain_depth() {
    let mut b = bench();
    let overseer = b.dispatched_by_lab_overseer(3).sender.unwrap();
    b.sent();
    b.report_blocked("run it");
    b.app.poll_auto_watch(Instant::now() + AUTO_WATCH_DEBOUNCE);
    assert_eq!(b.sent_prompts().len(), 1);
    assert_eq!(b.app.dispatch_guard.depth(overseer), 3);

    b.set_status(AgentStatus::Thinking);
    b.complete_turn("I was blocked");
    b.set_status(AgentStatus::NeedsApproval {
        reason: "needs shell".to_string(),
        pending_prompt: "run it".to_string(),
    });
    b.app.poll_auto_watch(Instant::now() + AUTO_WATCH_DEBOUNCE);

    assert!(b.sent_prompts().is_empty());
    assert_eq!(b.app.dispatch_guard.depth(overseer), 3);
}

#[test]
fn several_blocks_in_one_turn_send_one_notice_and_the_next_turn_sends_its_own() {
    let mut b = bench();
    b.dispatched_by_lab_overseer(3);
    b.report_blocked("run it");
    b.set_status(AgentStatus::Thinking);
    b.block_running_turn("run it");
    assert_eq!(watched(&b.take_watch_events()), [(needs_approval(), 3)]);

    b.app.approve_once(b.agent_id);
    b.block_running_turn("run it");
    assert_eq!(watched(&b.take_watch_events()), [(needs_approval(), 3)]);
}

#[test]
fn an_approval_status_after_the_turn_ended_uses_the_blocked_turns_depth() {
    let mut b = bench();
    b.dispatched_by_lab_overseer(3);
    b.block_running_turn("run it");
    b.take_watch_events();
    b.set_status(AgentStatus::NeedsApproval {
        reason: "needs shell".to_string(),
        pending_prompt: "run it".to_string(),
    });

    assert_eq!(watched(&b.take_watch_events()), [(needs_approval(), 3)]);
}

#[test]
fn deleting_a_blocked_worker_tells_the_overseer_once() {
    for already_delivered in [false, true] {
        let mut b = bench();
        b.dispatched_by_lab_overseer(3);
        b.block_running_turn("run it");
        if already_delivered {
            b.take_watch_events();
        }

        b.app.forget_agent(b.agent_id);
        b.cancel_turn();

        let events = b.take_watch_events();
        assert_eq!(watched(&events), [(WatchKind::WorkerDeleted, 3)]);
        assert_eq!(events[0].agent_name, "Builder");
        assert!(b.app.blocked_tasks.is_empty());
    }
}

#[test]
fn deleting_a_running_worker_tells_the_overseer_once() {
    let mut b = bench();
    b.dispatched_by_lab_overseer(3);
    b.set_status(AgentStatus::Thinking);
    b.stop_from_phone();
    b.app.forget_agent(b.agent_id);
    b.cancel_turn();

    assert_eq!(
        watched(&b.take_watch_events()),
        [(WatchKind::WorkerDeleted, 3)]
    );
}

#[test]
fn an_approved_delete_of_a_running_worker_tells_the_overseer() {
    let mut b = bench();
    b.dispatched_by_lab_overseer(3);
    let worker = b.add_agent("Tester");
    b.emit(RuntimeEvent::StatusChanged {
        agent_id: worker,
        turn_id: TurnId::fresh(),
        status: AgentStatus::Thinking,
    });
    let id = b.log_action(
        delete_agent("Tester"),
        ActionStatus::Pending("deletes agent".to_string()),
    );
    b.take_watch_events();

    done(b.resolve(id, true));

    let events = b.take_watch_events();
    assert_eq!(watched(&events), [(WatchKind::WorkerDeleted, 0)]);
    assert_eq!(events[0].agent_name, "Tester");
}

#[test]
fn deleting_a_worker_in_the_middle_of_a_blocked_turn_tells_the_overseer_once() {
    let mut b = bench();
    b.dispatched_by_lab_overseer(3);
    b.report_blocked("run it");
    b.app.forget_agent(b.agent_id);
    b.cancel_turn();

    assert_eq!(
        watched(&b.take_watch_events()),
        [(WatchKind::WorkerDeleted, 3)]
    );
    assert!(b.app.agent_turns.is_empty());
}

#[test]
fn deleting_an_idle_worker_tells_nobody() {
    let mut b = bench();
    b.dispatched_by_lab_overseer(3);
    b.complete_turn("All built");
    b.set_status(AgentStatus::Idle);
    b.take_watch_events();
    b.app.forget_agent(b.agent_id);

    assert!(b.take_watch_events().is_empty());
}

#[test]
fn deleting_a_worker_keeps_the_notice_of_an_earlier_stop_or_dismissal() {
    let mut b = bench();
    b.dispatched_by_lab_overseer(3);
    b.stop_from_phone();
    b.cancel_turn();
    b.app.forget_agent(b.agent_id);
    assert_eq!(
        watched(&b.take_watch_events()),
        [(WatchKind::StoppedByUser, 3)]
    );

    let mut b = bench();
    b.dispatched_by_lab_overseer(3);
    b.block_running_turn("run it");
    b.app.dismiss_approval(b.agent_id);
    b.app.forget_agent(b.agent_id);
    assert_eq!(
        watched(&b.take_watch_events()),
        [(blocked_task_closed(), 3)]
    );
}

#[test]
fn stopping_a_worker_tells_its_overseer_once_whoever_started_the_turn() {
    type Start = fn(&mut Bench);
    let starts: [(&str, Start, u8); 4] = [
        ("overseer task", |_| {}, 3),
        (
            "approved rerun",
            |b| {
                b.block_running_turn("run it");
                b.app.approve_once(b.agent_id);
            },
            3,
        ),
        (
            "user message",
            |b| {
                b.complete_turn("All built");
                b.set_status(AgentStatus::Idle);
                done(b.send("my own message"));
            },
            0,
        ),
        (
            "workflow step",
            |b| {
                b.complete_turn("All built");
                b.set_status(AgentStatus::Idle);
                b.workflow_step();
            },
            0,
        ),
    ];
    for (what, start, depth) in starts {
        for on_pc in [false, true] {
            let mut b = bench();
            b.dispatched_by_lab_overseer(3);
            start(&mut b);
            b.set_status(AgentStatus::Thinking);
            b.take_watch_events();
            b.sent();

            if on_pc {
                b.click_in_window("Stop");
            } else {
                b.stop_from_phone();
                b.stop_from_phone();
            }
            assert!(b.cancels_sent() > 0, "{what}, pc: {on_pc}");
            b.cancel_turn();

            assert_eq!(
                watched(&b.take_watch_events()),
                [(WatchKind::StoppedByUser, depth)],
                "{what}, pc: {on_pc}"
            );
        }
    }
}

#[test]
fn the_overseer_reads_a_stop_at_the_tasks_depth() {
    let mut b = bench();
    let overseer = b.dispatched_by_lab_overseer(3).sender.unwrap();
    b.stop_from_phone();
    b.cancel_turn();
    b.sent();
    b.app.poll_auto_watch(Instant::now() + AUTO_WATCH_DEBOUNCE);

    let prompts = b.sent_prompts();
    assert_eq!(prompts.len(), 1, "got: {prompts:?}");
    let text = &prompts[0].0;
    assert!(text.contains("Builder was stopped by the user"), "{text}");
    assert!(text.contains("unless the user asks"), "{text}");
    assert_eq!(b.app.dispatch_guard.depth(overseer), 3);
}

#[test]
fn stopping_a_blocked_turn_that_still_runs_tells_the_overseer_once() {
    let mut b = bench();
    b.dispatched_by_lab_overseer(3);
    b.report_blocked("run it");
    b.take_watch_events();
    b.stop_from_phone();
    b.set_status(AgentStatus::Thinking);
    b.cancel_turn();

    assert_eq!(
        watched(&b.take_watch_events()),
        [(WatchKind::StoppedByUser, 3)]
    );
}

#[test]
fn stopping_a_blocked_workflow_step_that_still_runs_tells_the_overseer_once() {
    let mut b = bench();
    b.dispatched_by_lab_overseer(3);
    b.complete_turn("All built");
    b.workflow_step();
    b.report_blocked("");
    b.take_watch_events();
    b.stop_from_phone();
    b.fail_turn("claude exited with code 143");

    assert_eq!(
        watched(&b.take_watch_events()),
        [(WatchKind::StoppedByUser, 0)]
    );
}

#[test]
fn stopping_a_worker_that_waits_for_approval_closes_the_request_once() {
    let mut b = bench();
    b.dispatched_by_lab_overseer(3);
    b.block_running_turn("run it");
    b.take_watch_events();
    b.stop_from_phone();
    b.stop_from_phone();
    b.app
        .poll_auto_watch(Instant::now() + UNAPPROVED_REMINDER * 2);

    assert_eq!(b.app.statuses[&b.agent_id], AgentStatus::Idle);
    let overseer = b.app.agents[1].id;
    assert_eq!(b.app.dispatch_guard.depth(overseer), 3);
    let prompts = b.sent_prompts();
    let last = &prompts.last().unwrap().0;
    assert_eq!(last.matches("- Builder was").count(), 1, "{last}");
    assert!(last.contains("stopped by the user"), "{last}");
    assert!(b.take_watch_events().is_empty());
}

#[test]
fn a_stop_that_loses_against_a_block_still_stops_the_task() {
    let mut b = bench();
    b.dispatched_by_lab_overseer(3);
    b.stop_from_phone();
    b.block_running_turn("run it");

    assert_eq!(b.app.statuses[&b.agent_id], AgentStatus::Idle);
    assert!(b.app.blocked_tasks.is_empty());
    assert_eq!(b.task_notices(), [WatchKind::StoppedByUser]);
}

#[test]
fn a_stop_that_comes_too_late_reports_the_finished_task_only() {
    let mut b = bench();
    b.dispatched_by_lab_overseer(3);
    b.stop_from_phone();
    b.complete_turn("All built");
    b.set_status(AgentStatus::Idle);
    assert_eq!(b.task_notices(), [task_done("All built")]);

    done(b.send("next"));
    b.fail_turn("exit code 1");
    assert_eq!(
        b.task_notices(),
        [WatchKind::Failed("exit code 1".to_string())]
    );
}

#[test]
fn a_stopped_turn_that_ends_with_another_error_is_not_reported_as_failed() {
    let mut b = bench();
    b.dispatched_by_lab_overseer(3);
    b.stop_from_phone();
    b.fail_turn("browser is not reachable");

    assert_eq!(b.task_notices(), [WatchKind::StoppedByUser]);
}

#[test]
fn a_stop_sends_one_cancel_however_often_the_turn_reports_its_status() {
    let mut b = bench();
    b.dispatched_by_lab_overseer(3);
    b.sent();
    b.stop_from_phone();
    b.set_status(AgentStatus::Thinking);
    b.set_status(AgentStatus::Thinking);

    assert_eq!(b.cancels_sent(), 1);
}

#[test]
fn a_turn_started_over_a_pending_stop_is_not_stopped_itself() {
    let mut b = bench();
    b.dispatched_by_lab_overseer(3);
    b.stop_from_phone();
    b.app
        .send_prompt_to_agent(b.agent_id, "my own message".to_string());
    b.sent();
    b.set_status(AgentStatus::Thinking);

    assert_eq!(b.cancels_sent(), 0);
    assert_eq!(
        watched(&b.take_watch_events()),
        [(WatchKind::StoppedByUser, 3)]
    );
}

#[test]
fn a_cancel_nobody_asked_for_and_a_stop_of_an_idle_worker_tell_nobody() {
    let mut b = bench();
    b.dispatched_by_lab_overseer(3);
    b.cancel_turn();
    b.set_status(AgentStatus::Idle);
    b.stop_from_phone();

    assert!(b.take_watch_events().is_empty());
}

#[test]
fn stops_and_deletes_tell_nobody_while_auto_watch_is_off() {
    let mut b = bench();
    b.dispatched_by_lab_overseer(3);
    b.app.auto_watch_default = false;
    b.stop_from_phone();
    b.cancel_turn();
    done(b.send("next"));
    b.app.forget_agent(b.agent_id);
    b.app.auto_watch_default = true;

    assert!(b.take_watch_events().is_empty());
}

#[test]
fn stopping_a_task_of_the_environment_overseer_tells_it_once() {
    for blocked in [false, true] {
        let mut b = bench();
        b.app.agents[0].kind = AgentKind::LabOverseer;
        b.app.auto_watch_default = true;
        let chief_id = b.dispatched_by_env_overseer(1);
        if blocked {
            b.block_running_turn("ship it");
        }
        b.sent();

        b.stop_from_phone();
        b.stop_from_phone();
        if !blocked {
            b.cancel_turn();
        }

        let feedback = &b.app.pending_feedback[&chief_id];
        assert_eq!(feedback.len(), 1, "got: {feedback:?}");
        assert!(feedback[0].contains("Builder (Lab Web) was stopped by the user"));
        assert!(feedback[0].contains("unless the user asks"));
        assert_eq!(b.app.messages[&chief_id].len(), 1);
        assert!(b.sent_prompts().is_empty());
        assert!(b.take_watch_events().is_empty());
    }
}

#[test]
fn stopping_an_overseer_that_runs_the_users_message_tells_nobody() {
    let mut b = bench();
    b.dispatched_by_lab_overseer(3);
    b.app.agents[0].kind = AgentKind::LabOverseer;
    b.stop_from_phone();
    b.cancel_turn();

    assert!(b.app.pending_feedback.is_empty());
    assert!(b.take_watch_events().is_empty());
}

#[test]
fn a_stop_that_came_too_late_is_not_reported_when_the_next_turn_starts() {
    for stopped_while_compacting in [false, true] {
        let mut b = bench();
        b.dispatched_by_lab_overseer(3);
        b.set_status(AgentStatus::Thinking);
        if stopped_while_compacting {
            b.complete_turn("All built");
            b.stop_from_phone();
        } else {
            b.stop_from_phone();
            b.complete_turn("All built");
        }
        b.app
            .send_prompt_to_agent(b.agent_id, "my own message".to_string());

        assert_eq!(
            watched(&b.take_watch_events()),
            [(task_done("All built"), 3)],
            "while compacting: {stopped_while_compacting}"
        );
    }
}

#[test]
fn a_turn_started_over_a_stopped_block_reports_the_stop_at_the_tasks_depth() {
    let mut b = bench();
    b.dispatched_by_lab_overseer(3);
    b.report_blocked("run it");
    b.stop_from_phone();
    b.complete_turn("I was blocked");
    let blocked = b.turn_id();
    b.app
        .send_prompt_to_agent(b.agent_id, "my own message".to_string());
    b.as_turn(blocked, |b| b.end_blocked_turn("run it"));

    assert_eq!(
        watched(&b.take_watch_events()),
        [(needs_approval(), 3), (WatchKind::StoppedByUser, 3)]
    );
    assert_eq!(b.origin(), Some(TaskOrigin::USER));

    let mut b = bench();
    let chief = b.dispatched_by_env_overseer(1);
    b.report_blocked("ship it");
    b.stop_from_phone();
    b.complete_turn("I was blocked");
    b.app
        .send_prompt_to_agent(b.agent_id, "my own message".to_string());
    assert_eq!(b.app.pending_feedback[&chief].len(), 1);
}

#[test]
fn the_end_of_a_replaced_turn_does_not_touch_the_turn_that_replaced_it() {
    for error in ["claude exited with code 143", "Turn cancelled by user"] {
        let mut b = bench();
        let first = b.dispatched_by_lab_overseer(3);
        b.report_blocked("run it");
        b.stop_from_phone();
        let replaced = b.turn_id();
        let second = TaskOrigin { depth: 5, ..first };
        b.app
            .start_turn(b.agent_id, "second task".to_string(), None, second);
        b.set_status(AgentStatus::Thinking);
        b.as_turn(replaced, |b| b.fail_turn(error));

        assert_eq!(b.origin(), Some(second), "{error}");
        assert_eq!(b.app.statuses[&b.agent_id], AgentStatus::Thinking);
        assert_eq!(b.task_notices(), [WatchKind::StoppedByUser], "{error}");

        b.complete_turn("Second is built");
        b.set_status(AgentStatus::Idle);
        assert_eq!(
            watched(&b.take_watch_events()),
            [(task_done("Second is built"), 5)]
        );
        assert_eq!(b.app.statuses[&b.agent_id], AgentStatus::Idle);
    }
}

#[test]
fn a_replaced_turn_that_still_finishes_is_not_reported_after_its_stop() {
    let mut b = bench();
    b.dispatched_by_lab_overseer(3);
    b.report_blocked("run it");
    b.stop_from_phone();
    let replaced = b.turn_id();
    b.app
        .send_prompt_to_agent(b.agent_id, "my own message".to_string());
    b.as_turn(replaced, |b| b.complete_turn("I was blocked"));

    assert_eq!(b.task_notices(), [WatchKind::StoppedByUser]);
    assert_eq!(b.origin(), Some(TaskOrigin::USER));
    b.report_blocked("my own message");
    assert_eq!(watched(&b.take_watch_events()), [(needs_approval(), 0)]);
}

#[test]
fn a_closed_block_leaves_no_overseer_link_for_later_workflow_steps() {
    type Close = fn(&mut Bench);
    let ways: [(&str, Close); 6] = [
        ("dismiss", |b| b.app.dismiss_approval(b.agent_id)),
        ("switch", |b| {
            b.app
                .switch_permission_mode(b.agent_id, PermissionMode::Auto)
        }),
        ("stop", |b| b.stop_from_phone()),
        ("new session", |b| b.click_in_window("New Session")),
        ("workflow step starts", |b| b.workflow_step()),
        ("blocked turn fails", |b| {
            b.app.approve_once(b.agent_id);
            b.report_blocked("run it");
            b.fail_turn("exit code 1");
        }),
    ];
    for (what, close) in ways {
        let mut b = bench();
        let overseer = AgentConfig::new_lab_overseer(b.lab_id, Provider::Claude);
        b.app.agents.push(overseer);
        b.app.auto_watch_default = true;
        b.dispatched_by_env_overseer(4);
        b.block_running_turn("run it");
        close(&mut b);
        assert_eq!(
            b.app.dispatch_guard.blocked_origin(b.agent_id),
            None,
            "{what}"
        );
        b.take_watch_events();
        b.app.pending_feedback.clear();

        b.workflow_step();
        b.app.forget_agent(b.agent_id);

        assert_eq!(
            watched(&b.take_watch_events()),
            [(WatchKind::WorkerDeleted, 0)],
            "{what}"
        );
        assert!(b.app.pending_feedback.is_empty(), "{what}");
    }
}

#[test]
fn dismissing_a_block_while_the_turn_still_runs_keeps_the_overseer_link() {
    let mut b = bench();
    let origin = b.dispatched_by_lab_overseer(3);
    b.report_blocked("run it");
    b.app.dismiss_approval(b.agent_id);
    b.set_status(AgentStatus::Thinking);
    b.complete_turn("I was blocked");
    b.end_blocked_turn("run it");
    assert!(b.task_notices().is_empty());

    b.app.approve_once(b.agent_id);
    assert_eq!(b.origin(), Some(origin));
}

#[test]
fn a_late_approval_status_does_not_overwrite_the_approved_run() {
    let mut b = bench();
    b.dispatched_by_lab_overseer(3);
    b.report_blocked("run it");
    b.complete_turn("I was blocked");
    let blocked = b.turn_id();
    b.app.approve_once(b.agent_id);
    b.as_turn(blocked, |b| b.end_blocked_turn("run it"));
    assert_eq!(b.app.statuses[&b.agent_id], AgentStatus::Thinking);

    b.set_status(AgentStatus::Thinking);
    b.complete_turn("All built");
    b.set_status(AgentStatus::Idle);
    assert_eq!(b.task_notices(), [task_done("All built")]);
    assert_eq!(b.app.statuses[&b.agent_id], AgentStatus::Idle);
}

#[test]
fn a_late_approval_status_does_not_reopen_a_dismissed_request() {
    let mut b = bench();
    b.dispatched_by_lab_overseer(3);
    b.report_blocked("run it");
    b.complete_turn("I was blocked");
    b.app.dismiss_approval(b.agent_id);
    b.end_blocked_turn("run it");

    assert_eq!(b.app.statuses[&b.agent_id], AgentStatus::Idle);
    assert_eq!(b.task_notices(), [blocked_task_closed()]);
}

#[test]
fn a_task_blocked_while_auto_watch_is_off_is_not_held() {
    let mut b = bench();
    b.dispatched_by_lab_overseer(3);
    b.app.auto_watch_default = false;
    b.block_running_turn("run it");
    assert!(b.app.blocked_tasks.is_empty());

    b.app.auto_watch_default = true;
    b.app
        .poll_auto_watch(Instant::now() + UNAPPROVED_REMINDER * 2);
    b.app.dismiss_approval(b.agent_id);
    assert!(b.take_watch_events().is_empty());
}

#[test]
fn resetting_the_session_of_a_running_worker_stops_it_like_the_user() {
    for blocked in [false, true] {
        let mut b = bench();
        b.dispatched_by_lab_overseer(3);
        b.set_status(AgentStatus::Thinking);
        if blocked {
            b.report_blocked("run it");
        }
        b.take_watch_events();
        b.sent();

        b.app
            .store
            .update_agent_session(b.agent_id, Some("old-session"))
            .unwrap();

        b.click_in_window("New Session");
        assert_eq!(b.cancels_sent(), 1, "blocked: {blocked}");
        b.bind_session("old-session");
        b.cancel_turn();

        assert_eq!(
            watched(&b.take_watch_events()),
            [(WatchKind::StoppedByUser, 3)],
            "blocked: {blocked}"
        );
        assert_eq!(b.app.agents[0].session_id, None);
        let saved = b.app.store.load_all_agents().unwrap();
        let saved = saved.iter().find(|a| a.id == b.agent_id).unwrap();
        assert_eq!(saved.session_id, None);

        done(b.send("next"));
        b.bind_session("new-session");
        b.complete_turn("Done");
        assert_eq!(
            b.app.agents[0].session_id.as_deref(),
            Some("new-session"),
            "only the reset turn loses its session"
        );
    }
}

#[test]
fn resetting_the_session_during_compaction_cancels_it_without_a_notice() {
    let mut b = bench();
    b.dispatched_by_lab_overseer(3);
    b.set_status(AgentStatus::Thinking);
    b.complete_turn("All built");
    b.take_watch_events();
    b.sent();

    b.click_in_window("New Session");

    assert_eq!(b.cancels_sent(), 1);
    assert_eq!(b.app.statuses[&b.agent_id], AgentStatus::Idle);
    b.set_status(AgentStatus::Idle);
    assert!(b.take_watch_events().is_empty());
}

#[test]
fn deleting_a_worker_on_a_task_of_the_environment_overseer_tells_it_once() {
    type Setup = fn(&mut Bench);
    let states: [(&str, Setup, usize); 6] = [
        ("running", |b| b.set_status(AgentStatus::Thinking), 1),
        ("stop pending", |b| b.stop_from_phone(), 1),
        ("blocked", |b| b.block_running_turn("ship it"), 1),
        (
            "lab overseer",
            |b| b.app.agents[0].kind = AgentKind::LabOverseer,
            1,
        ),
        (
            "finished",
            |b| {
                b.complete_turn("Shipped");
                b.set_status(AgentStatus::Idle);
            },
            0,
        ),
        (
            "compacting",
            |b| {
                b.set_status(AgentStatus::Thinking);
                b.complete_turn("Shipped");
            },
            0,
        ),
    ];
    for (what, setup, expected) in states {
        for whole_lab in [false, true] {
            let mut b = bench();
            let chief = b.dispatched_by_env_overseer(1);
            setup(&mut b);
            b.sent();
            if whole_lab {
                b.app.forget_lab(b.lab_id);
            } else {
                b.app.forget_agent(b.agent_id);
            }
            b.cancel_turn();

            let feedback = b.app.pending_feedback.remove(&chief).unwrap_or_default();
            assert_eq!(feedback.len(), expected, "{what}: {feedback:?}");
            if let Some(text) = feedback.first() {
                assert!(text.contains("(Lab Web) was deleted"), "{text}");
                assert!(text.contains("unless the user asks"), "{text}");
            }
            assert!(b.sent_prompts().is_empty(), "{what}");
        }
    }
}

#[test]
fn deleting_a_worker_that_compacts_after_its_task_tells_nobody() {
    let mut b = bench();
    b.dispatched_by_lab_overseer(3);
    b.set_status(AgentStatus::Thinking);
    b.complete_turn("All built");
    b.take_watch_events();
    b.app.forget_agent(b.agent_id);

    assert!(b.take_watch_events().is_empty());
}

#[test]
fn a_late_block_of_a_replaced_turn_does_not_close_the_new_task() {
    let mut b = bench();
    let first = b.dispatched_by_lab_overseer(3);
    b.report_blocked("run it");
    let replaced = b.turn_id();
    let second = TaskOrigin { depth: 5, ..first };
    b.app
        .start_turn(b.agent_id, "second task".to_string(), None, second);
    b.take_watch_events();
    b.as_turn(replaced, |b| {
        b.report_blocked("run it");
        b.cancel_turn();
    });
    b.set_status(AgentStatus::Thinking);
    b.complete_turn("Second is built");
    b.set_status(AgentStatus::Idle);

    assert_eq!(
        watched(&b.take_watch_events()),
        [(task_done("Second is built"), 5)]
    );
}

#[test]
fn a_turn_that_fails_before_the_one_it_replaced_has_ended_keeps_its_own_result() {
    let mut b = bench();
    let first = b.dispatched_by_lab_overseer(3);
    b.set_status(AgentStatus::Thinking);
    let replaced = b.turn_id();
    let second = TaskOrigin { depth: 5, ..first };
    b.app
        .start_turn(b.agent_id, "second task".to_string(), None, second);
    b.fail_turn("Failed to spawn `claude`");
    let turns_counted = b
        .app
        .usage_stats
        .get(&b.agent_id)
        .map_or(0, |s| s.total_turns);
    b.as_turn(replaced, |b| {
        b.bind_session("replaced-session");
        b.complete_turn("First is built");
        b.set_status(AgentStatus::Idle);
    });

    let failed = WatchKind::Failed("Failed to spawn `claude`".to_string());
    assert_eq!(watched(&b.take_watch_events()), [(failed, 5)]);
    assert!(matches!(b.app.statuses[&b.agent_id], AgentStatus::Error(_)));
    assert_eq!(b.app.agents[0].session_id, None);
    assert!(!b.app.messages[&b.agent_id]
        .iter()
        .any(|m| m.content == "First is built"));
    assert_eq!(
        b.app.usage_stats[&b.agent_id].total_turns,
        turns_counted + 1,
        "the replaced turn still used tokens"
    );
}

#[test]
fn late_output_of_a_replaced_turn_stays_out_of_the_new_reply() {
    let mut b = bench();
    b.dispatched_by_lab_overseer(3);
    b.write_text("old text");
    b.start_tool("first");
    b.report_blocked("run it");
    let replaced = b.turn_id();
    b.app.send_prompt_to_agent(b.agent_id, "next".to_string());
    b.as_turn(replaced, |b| {
        b.write_text(" and late text");
        b.start_tool("late");
        b.cancel_turn();
    });
    assert!(b.app.reply_offsets.is_empty());
    b.write_text("new reply");
    b.complete_turn("new reply");

    let chat = &b.app.messages[&b.agent_id];
    let replies: Vec<_> = chat
        .iter()
        .filter(|m| m.role == MessageRole::Assistant)
        .map(|m| (m.content.as_str(), m.streaming, m.tool_calls.len()))
        .collect();
    assert_eq!(replies, [("old text", false, 1), ("new reply", false, 0)]);
}

#[test]
fn a_workflow_step_that_replaces_a_turn_inherits_nothing_from_it() {
    let mut b = bench();
    b.dispatched_by_lab_overseer(3);
    b.set_status(AgentStatus::Thinking);
    b.stop_from_phone();
    b.workflow_step();
    b.fail_turn("exit code 1");

    assert_eq!(
        watched(&b.take_watch_events()),
        [
            (WatchKind::StoppedByUser, 3),
            (WatchKind::Failed("exit code 1".to_string()), 0)
        ]
    );
}

#[test]
fn a_stop_covers_a_step_that_started_before_the_click_but_was_not_shown_yet() {
    let mut b = bench();
    b.dispatched_by_lab_overseer(3);
    b.complete_turn("All built");
    b.set_status(AgentStatus::Idle);
    b.take_watch_events();
    let unseen_step = TurnId::fresh();
    b.stop_from_phone();
    b.as_turn(unseen_step, |b| {
        b.set_status(AgentStatus::Thinking);
        b.cancel_turn();
    });
    b.workflow_step();
    b.fail_turn("exit code 1");

    assert_eq!(
        watched(&b.take_watch_events()),
        [
            (WatchKind::StoppedByUser, 0),
            (WatchKind::Failed("exit code 1".to_string()), 0)
        ]
    );
}

#[test]
fn a_new_session_on_a_block_that_just_ended_does_not_reach_the_next_step() {
    let mut b = bench();
    b.dispatched_by_lab_overseer(3);
    b.report_blocked("run it");
    b.set_status(AgentStatus::Thinking);
    b.complete_turn("I was blocked");
    b.click_in_window("New Session");
    b.end_blocked_turn("run it");
    assert_eq!(b.app.statuses[&b.agent_id], AgentStatus::Idle);
    assert_eq!(b.task_notices(), [WatchKind::StoppedByUser]);

    b.workflow_step();
    b.bind_session("step-session");
    b.complete_turn("Step done");
    b.set_status(AgentStatus::Idle);
    assert_eq!(b.app.agents[0].session_id.as_deref(), Some("step-session"));
}

#[test]
fn a_new_session_survives_a_replacement_before_the_old_turn_has_ended() {
    let mut b = bench();
    b.dispatched_by_lab_overseer(3);
    b.report_blocked("run it");
    let replaced = b.turn_id();
    b.click_in_window("New Session");
    b.app.send_prompt_to_agent(b.agent_id, "next".to_string());
    b.as_turn(replaced, |b| {
        b.bind_session("old-session");
        b.cancel_turn();
    });
    assert_eq!(b.app.agents[0].session_id, None);

    b.bind_session("new-session");
    assert_eq!(b.app.agents[0].session_id.as_deref(), Some("new-session"));
}

#[test]
fn a_new_session_on_an_idle_agent_clears_its_session_and_chat() {
    let mut b = bench();
    b.dispatched_by_lab_overseer(3);
    b.bind_session("old-session");
    b.complete_turn("All built");
    b.set_status(AgentStatus::Idle);
    b.app
        .store
        .update_agent_session(b.agent_id, Some("old-session"))
        .unwrap();
    b.take_watch_events();
    b.sent();

    b.click_in_window("New Session");

    let saved = b.app.store.load_all_agents().unwrap();
    let saved = saved.iter().find(|a| a.id == b.agent_id).unwrap();
    assert_eq!(saved.session_id, None);
    assert_eq!(b.app.agents[0].session_id, None);
    assert!(b.app.messages[&b.agent_id].is_empty());
    assert!(b.sent().iter().any(
        |c| matches!(c, RuntimeCommand::ResetSession { agent_id, .. } if *agent_id == b.agent_id)
    ));
    assert!(b.take_watch_events().is_empty());
}

#[test]
fn resetting_the_session_closes_a_blocked_task() {
    let mut b = bench();
    b.dispatched_by_lab_overseer(3);
    b.block_running_turn("run it");
    b.take_watch_events();

    b.click_in_window("New Session");

    assert_eq!(b.app.statuses[&b.agent_id], AgentStatus::Idle);
    assert!(b.app.blocked_tasks.is_empty());
    assert_eq!(
        watched(&b.take_watch_events()),
        [(blocked_task_closed(), 3)]
    );
}

#[test]
fn a_fresh_session_is_refused_while_a_request_waits_for_approval() {
    let mut b = bench();
    let origin = b.dispatched_by_lab_overseer(3);
    b.bind_session("old-session");
    b.block_running_turn("run it");
    b.take_watch_events();
    b.sent();

    b.app.start_fresh_session(b.agent_id);

    assert!(matches!(
        &b.app.statuses[&b.agent_id],
        AgentStatus::NeedsApproval { pending_prompt, .. } if pending_prompt == "run it"
    ));
    assert!(b.app.blocked_tasks.contains_key(&b.agent_id));
    assert_eq!(b.app.agents[0].session_id.as_deref(), Some("old-session"));
    assert!(b.sent().is_empty());
    assert!(b.take_watch_events().is_empty());
    let last = b.app.messages[&b.agent_id].last().unwrap();
    assert!(last.content.contains("approval"), "{}", last.content);

    b.app.approve_once(b.agent_id);
    assert_eq!(
        b.sent_prompts(),
        [("run it".to_string(), Some(PermissionMode::Auto))]
    );
    assert_eq!(b.app.dispatch_guard.origin(b.agent_id), Some(origin));
}

#[test]
fn allowing_once_on_the_pc_keeps_the_overseer_link_too() {
    let mut b = bench();
    let origin = b.dispatched_by_lab_overseer(3);
    b.block_running_turn("run it");
    b.sent();

    b.app.approve_once(b.agent_id);

    assert_eq!(b.app.dispatch_guard.origin(b.agent_id), Some(origin));
    assert_eq!(
        b.sent_prompts(),
        [("run it".to_string(), Some(PermissionMode::Auto))]
    );
}

#[test]
fn a_block_of_the_users_own_message_does_not_reuse_an_older_overseer_link() {
    let mut b = bench();
    b.dispatched_by_lab_overseer(3);
    b.block_running_turn("overseer task");
    let block = b.permission_block();
    done(b.permission(PermissionChoice::Dismiss, &block));

    done(b.send("my own message"));
    b.block_running_turn("my own message");
    b.app.approve_once(b.agent_id);

    assert_eq!(
        b.app.dispatch_guard.origin(b.agent_id),
        Some(TaskOrigin::USER)
    );
}

#[test]
fn a_blocked_turn_without_an_origin_drops_an_older_overseer_link() {
    let mut b = bench();
    b.dispatched_by_lab_overseer(3);
    b.block_running_turn("overseer task");
    b.block_running_turn("later turn");
    b.app.approve_once(b.agent_id);

    assert_eq!(
        b.app.dispatch_guard.origin(b.agent_id),
        Some(TaskOrigin::USER)
    );
}

#[test]
fn double_clicking_approve_once_on_the_pc_starts_one_linked_turn() {
    let mut b = bench();
    let origin = b.dispatched_by_lab_overseer(3);
    b.block_running_turn("run it");
    b.sent();

    b.app.approve_once(b.agent_id);
    b.app.approve_once(b.agent_id);

    assert_eq!(b.sent_prompts().len(), 1);
    assert_eq!(b.app.dispatch_guard.origin(b.agent_id), Some(origin));
}

#[test]
fn approving_once_never_cancels_a_blocked_turn_that_still_runs() {
    let mut b = bench();
    let origin = b.dispatched_by_lab_overseer(3);
    b.sent();
    b.report_blocked("run it");

    b.app.approve_once(b.agent_id);

    assert!(b.sent().is_empty());
    assert_eq!(b.app.dispatch_guard.origin(b.agent_id), Some(origin));
    let last = b.app.messages[&b.agent_id].last().unwrap();
    assert!(last.content.contains("still running"), "{}", last.content);
}

#[test]
fn a_phone_cannot_allow_a_blocked_turn_that_still_runs() {
    let mut b = bench();
    let origin = b.dispatched_by_lab_overseer(3);
    b.sent();
    b.report_blocked("run it");
    let block = b.permission_block();

    assert_eq!(
        refused(b.permission(PermissionChoice::Once, &block)),
        Refusal::AgentBusy
    );
    assert!(b.sent().is_empty());
    assert_eq!(b.app.dispatch_guard.origin(b.agent_id), Some(origin));
    assert!(b.remote_audit().is_empty());
}

#[test]
fn a_double_tap_on_allow_once_starts_one_linked_turn() {
    let mut b = bench();
    let origin = b.dispatched_by_lab_overseer(3);
    b.block_running_turn("run it");
    b.sent();
    let block = b.permission_block();

    done(b.permission(PermissionChoice::Once, &block));
    assert_eq!(
        refused(b.permission(PermissionChoice::Once, &block)),
        Refusal::StaleRequest
    );

    assert_eq!(b.sent_prompts().len(), 1);
    assert_eq!(b.app.dispatch_guard.origin(b.agent_id), Some(origin));
    assert_eq!(b.remote_audit().len(), 1);
}

#[test]
fn an_approved_run_that_is_blocked_again_keeps_the_overseer_link() {
    let mut b = bench();
    let origin = b.dispatched_by_lab_overseer(3);
    b.block_running_turn("run it");
    b.app.approve_once(b.agent_id);
    b.block_running_turn("run it");
    assert_eq!(b.app.dispatch_guard.origin(b.agent_id), None);

    b.app.approve_once(b.agent_id);

    assert_eq!(b.app.dispatch_guard.origin(b.agent_id), Some(origin));
}

#[test]
fn approving_once_does_not_lift_the_chain_depth_limit() {
    let mut b = bench();
    let worker = b.add_agent("Tester");
    b.app.agents[0].kind = AgentKind::LabOverseer;
    b.app.dispatch_guard.set_max_depth(3);
    let origin = TaskOrigin {
        sender: Some(Uuid::new_v4()),
        depth: 3,
    };
    b.app
        .start_turn(b.agent_id, "coordinate".to_string(), None, origin);
    b.block_running_turn("coordinate");
    b.app.approve_once(b.agent_id);
    b.sent();

    b.complete_turn(
        "```agentlab-actions\n{\"action\":\"SendTask\",\"target\":\"Tester\",\"prompt\":\"go\"}\n```",
    );

    assert!(b.sent_prompts().is_empty());
    assert_eq!(b.app.dispatch_guard.origin(worker), None);
    let entry = b.app.action_log.last().unwrap();
    assert!(
        matches!(&entry.status, ActionStatus::Rejected(m) if m.contains("chain too deep")),
        "got: {:?}",
        entry.status
    );
}

#[test]
fn approving_once_on_the_pc_waits_for_an_open_terminal() {
    let mut b = bench();
    let origin = b.dispatched_by_lab_overseer(3);
    b.block_running_turn("run it");
    b.sent();
    b.open_terminal();

    b.app.approve_once(b.agent_id);
    assert!(b.sent().is_empty());
    assert!(matches!(
        b.app.statuses[&b.agent_id],
        AgentStatus::NeedsApproval { .. }
    ));
    let last = b.app.messages[&b.agent_id].last().unwrap();
    assert!(last.content.contains("terminal"), "{}", last.content);

    b.app.close_terminal(b.agent_id);
    b.app.approve_once(b.agent_id);
    assert_eq!(b.app.dispatch_guard.origin(b.agent_id), Some(origin));
}

#[test]
fn deleting_a_blocked_agent_forgets_its_overseer_link() {
    let mut b = bench();
    let origin = b.dispatched_by_lab_overseer(3);
    b.block_running_turn("run it");
    assert_eq!(
        b.app.dispatch_guard.blocked_origin(b.agent_id),
        Some(origin)
    );

    b.app.forget_agent(b.agent_id);

    assert_eq!(b.app.dispatch_guard.blocked_origin(b.agent_id), None);
}

#[test]
fn clicking_approve_once_in_the_chat_window_resends_the_blocked_turn() {
    let mut b = bench();
    let origin = b.dispatched_by_lab_overseer(3);
    b.block_running_turn("run it");
    b.sent();
    b.click_in_window("Approve Once (Auto)");

    assert_eq!(
        b.sent_prompts(),
        [("run it".to_string(), Some(PermissionMode::Auto))]
    );
    assert_eq!(b.app.dispatch_guard.origin(b.agent_id), Some(origin));
}

#[test]
fn approving_once_on_the_pc_sends_nothing_without_a_kept_prompt() {
    for prompt in ["", " \n "] {
        let mut b = bench();
        let origin = b.dispatched_by_lab_overseer(3);
        b.block_running_turn(prompt);
        b.sent();
        let messages = b.app.messages[&b.agent_id].len();

        b.app.approve_once(b.agent_id);

        assert!(b.sent().is_empty(), "{prompt:?}");
        assert_eq!(b.app.messages[&b.agent_id].len(), messages, "{prompt:?}");
        assert!(matches!(
            b.app.statuses[&b.agent_id],
            AgentStatus::NeedsApproval { .. }
        ));
        assert_eq!(
            b.app.dispatch_guard.blocked_origin(b.agent_id),
            Some(origin)
        );
    }
}

#[test]
fn approving_once_does_nothing_when_nothing_is_blocked() {
    let mut b = bench();
    b.app.approve_once(b.agent_id);

    assert!(b.sent().is_empty());
    assert_eq!(b.app.dispatch_guard.origin(b.agent_id), None);
}

#[test]
fn block_without_a_kept_prompt_cannot_be_allowed_once() {
    let mut b = bench();
    let block = b.block("needs shell", "");

    assert_eq!(
        refused(b.permission(PermissionChoice::Once, &block)),
        Refusal::NothingToResend
    );
    assert!(b.sent().is_empty());
}

#[test]
fn switching_a_blocked_agent_saves_the_auto_mode() {
    let mut b = bench();
    let block = b.block("needs shell", "run it");
    done(b.permission(PermissionChoice::Switch, &block));

    assert_eq!(b.app.agents[0].permission_mode, PermissionMode::Auto);
    assert_eq!(
        b.app.store.load_all_agents().unwrap()[0].permission_mode,
        PermissionMode::Auto
    );
    assert_eq!(b.app.statuses[&b.agent_id], AgentStatus::Idle);
    assert!(b.sent().is_empty());
}

#[test]
fn dismissing_a_block_only_clears_it() {
    let mut b = bench();
    let before = b.app.agents[0].permission_mode;
    let block = b.block("needs shell", "run it");
    done(b.permission(PermissionChoice::Dismiss, &block));

    assert_eq!(b.app.agents[0].permission_mode, before);
    assert_eq!(b.app.statuses[&b.agent_id], AgentStatus::Idle);
}

#[test]
fn old_screen_cannot_approve_a_newer_request() {
    let mut b = bench();
    let old = b.block("needs shell", "ls");
    b.block("needs shell", "rm -rf build");

    for choice in [
        PermissionChoice::Once,
        PermissionChoice::Switch,
        PermissionChoice::Dismiss,
    ] {
        assert_eq!(refused(b.permission(choice, &old)), Refusal::StaleRequest);
    }
    b.app.statuses.insert(b.agent_id, AgentStatus::Idle);
    assert_eq!(
        refused(b.permission(PermissionChoice::Switch, &old)),
        Refusal::StaleRequest
    );
    assert!(b.sent().is_empty());
    assert_ne!(b.app.agents[0].permission_mode, PermissionMode::Auto);
}

#[test]
fn an_overseer_turn_keeps_the_typed_text_apart_from_the_composed_prompt() {
    let mut b = bench();
    b.app.agents[0].kind = AgentKind::EnvOverseer;
    assert!(matches!(b.send("check the labs"), RemoteReply::Done(_)));

    let requests: Vec<_> = b
        .sent()
        .into_iter()
        .filter_map(|c| match c {
            RuntimeCommand::SendPrompt { req } => Some((req.user_prompt, req.prompt)),
            _ => None,
        })
        .collect();
    let [(typed, composed)] = requests.as_slice() else {
        panic!("expected one turn, got {}", requests.len());
    };
    assert_eq!(typed, "check the labs");
    assert_ne!(composed, typed);
    assert!(composed.contains(typed.as_str()));
}

#[test]
fn old_screen_cannot_approve_the_same_request_blocked_again() {
    let mut b = bench();
    let blocked = |b: &Bench| {
        b.events
            .send(RuntimeEvent::PermissionBlocked {
                agent_id: b.agent_id,
                turn_id: b.turn_id(),
                reason: "needs shell".to_string(),
                pending_prompt: "run it".to_string(),
            })
            .unwrap();
    };
    blocked(&b);
    b.app.drain_runtime_events();
    let old = b.block("needs shell", "run it");
    std::thread::sleep(Duration::from_millis(2));
    blocked(&b);
    b.app.drain_runtime_events();

    assert_eq!(
        refused(b.permission(PermissionChoice::Once, &old)),
        Refusal::StaleRequest
    );
    assert!(b.sent_prompts().is_empty());
}

#[test]
fn a_busy_activity_log_does_not_change_the_block_on_screen() {
    let mut b = bench();
    b.events
        .send(RuntimeEvent::PermissionBlocked {
            agent_id: b.agent_id,
            turn_id: b.turn_id(),
            reason: "needs shell".to_string(),
            pending_prompt: "run it".to_string(),
        })
        .unwrap();
    b.app.drain_runtime_events();
    let before = b.overview().stalls;
    let shown = b.block("needs shell", "run it");

    for n in 0..200 {
        b.app
            .push_activity(b.agent_id, "REMOTE", format!("entry {n}"), None);
    }

    assert_eq!(b.overview().stalls, before);
    assert!(matches!(
        b.permission(PermissionChoice::Once, &shown),
        RemoteReply::Done(_)
    ));
}

fn http(port: u16, request: String) -> String {
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    stream.write_all(request.as_bytes()).unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    response
}

fn drive(app: &mut AgentLabApp, request: String) -> String {
    let port = running_port(app);
    let client = std::thread::spawn(move || http(port, request));
    let deadline = Instant::now() + Duration::from_secs(10);
    while !client.is_finished() && Instant::now() < deadline {
        app.drain_remote_requests();
        std::thread::sleep(Duration::from_millis(2));
    }
    client.join().unwrap()
}

fn post(path: &str, token: &str, body: &str) -> String {
    format!(
        "POST {path} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

#[test]
fn a_phone_can_pair_and_send_over_http() {
    let mut b = bench();
    enable(&mut b.app, 0);
    b.app.create_pairing_code();
    let code = live_code(&b.app);

    let paired = drive(
        &mut b.app,
        post(
            "/api/pair",
            "",
            &format!(r#"{{"code":"{}","device":"Pixel"}}"#, code.expose()),
        ),
    );
    assert!(paired.starts_with("HTTP/1.1 200"), "got: {paired}");
    let body = paired.split("\r\n\r\n").nth(1).unwrap();
    let body: serde_json::Value = serde_json::from_str(body).unwrap();
    let token = body["token"].as_str().unwrap();

    let path = format!("/api/agents/{}/messages", b.agent_id);
    let sent = drive(&mut b.app, post(&path, token, r#"{"text":"hello"}"#));
    assert!(sent.starts_with("HTTP/1.1 200"), "got: {sent}");
    assert_eq!(b.sent_prompts(), [("hello".to_string(), None)]);

    let again = drive(&mut b.app, post(&path, token, r#"{"text":"hello"}"#));
    assert!(again.starts_with("HTTP/1.1 409"), "got: {again}");
    let stranger = drive(&mut b.app, post(&path, "nope", r#"{"text":"hello"}"#));
    assert!(stranger.starts_with("HTTP/1.1 401"), "got: {stranger}");
}

#[test]
fn fresh_task_dispatch_keeps_chat_posts_note_and_does_not_report_user_stop() {
    use crate::model::{ChatMessage, MessageRole, TaskSession};
    use crate::runtime::SessionResetReason;

    let mut b = bench();
    let worker = b.add_agent("Tester");
    b.app.agents[0].kind = AgentKind::LabOverseer;
    b.app.agents[1].session_id = Some("old-worker-sess".to_string());
    let earlier = ChatMessage::new(worker, MessageRole::Assistant, "Previous work done.");
    b.app.messages.entry(worker).or_default().push(earlier);

    b.app.handle_overseer_reply(
        b.agent_id,
        "```agentlab-actions\n{\"action\":\"SendTask\",\"target\":\"Tester\",\"prompt\":\"new task\",\"session\":\"fresh\"}\n```",
    );

    let sent = b.sent();
    let req = sent
        .iter()
        .find_map(|cmd| match cmd {
            RuntimeCommand::SendPrompt { req } if req.agent.id == worker => Some(req.as_ref()),
            _ => None,
        })
        .expect("worker turn should be dispatched");
    assert_eq!(req.task_session, Some(TaskSession::Fresh));

    let turn_id = req.turn_id;
    b.events
        .send(RuntimeEvent::SessionReset {
            agent_id: worker,
            turn_id,
            reason: SessionResetReason::NewTask,
        })
        .unwrap();
    b.app.drain_runtime_events();

    let msgs = &b.app.messages[&worker];
    assert!(
        msgs.iter().any(|m| m.content == "Previous work done."),
        "earlier chat messages must be kept"
    );
    assert!(
        msgs.iter()
            .any(|m| m.content == "New task: started a fresh session"),
        "expected fresh-session note in chat: {msgs:?}"
    );
    assert!(
        !msgs
            .iter()
            .any(|m| m.content.to_lowercase().contains("stopped by the user")),
        "fresh dispatch must not report stopped by the user"
    );
    assert_eq!(b.app.agents[1].session_id, None);
    assert!(!b.app.turn(worker).was_stopped());
}

#[test]
fn turn_failed_touches_usage_only_when_cli_started() {
    use crate::model::AgentUsageStats;

    let mut b = bench();
    let agent_id = b.agent_id;
    let old_time = Utc::now() - chrono::Duration::seconds(600);
    let mut stats = AgentUsageStats::empty(agent_id);
    stats.total_turns = 2;
    stats.last_context_tokens = 85_000;
    stats.last_active = Some(old_time);
    b.app.usage_stats.insert(agent_id, stats);

    let t1 = TurnId::fresh();
    b.app.begin_turn(agent_id, t1);
    b.events
        .send(RuntimeEvent::TurnFailed {
            agent_id,
            turn_id: t1,
            error: "terminal open".to_string(),
            cli_started: false,
        })
        .unwrap();
    b.app.drain_runtime_events();
    assert_eq!(
        b.app.usage_stats[&agent_id].last_active,
        Some(old_time),
        "failure before CLI start must not update in-memory last_active"
    );

    let t2 = TurnId::fresh();
    b.app.begin_turn(agent_id, t2);
    b.events
        .send(RuntimeEvent::TurnFailed {
            agent_id,
            turn_id: t2,
            error: "timed out".to_string(),
            cli_started: true,
        })
        .unwrap();
    b.app.drain_runtime_events();
    assert!(
        b.app.usage_stats[&agent_id]
            .last_active
            .is_some_and(|t| t > old_time),
        "failure after CLI start must update in-memory last_active"
    );
    assert_eq!(b.app.usage_stats[&agent_id].total_turns, 2);
}

#[test]
fn user_approval_and_auto_watch_turns_never_request_fresh_session() {
    use crate::overseer::watch::{WatchEvent, WatchKind};

    let mut b = bench();
    let worker = b.add_agent("Tester");
    b.app.agents[0].kind = AgentKind::LabOverseer;
    b.app.auto_watch_default = true;

    b.app
        .send_prompt_to_agent(worker, "user prompt".to_string());
    let sent = b.sent();
    let user_req = sent
        .iter()
        .find_map(|c| match c {
            RuntimeCommand::SendPrompt { req } if req.agent.id == worker => Some(req.as_ref()),
            _ => None,
        })
        .expect("user prompt dispatched");
    assert_eq!(user_req.task_session, None);

    b.app.statuses.insert(
        worker,
        AgentStatus::NeedsApproval {
            reason: "needs shell".to_string(),
            pending_prompt: "run it".to_string(),
        },
    );
    b.app.dispatch_guard.take_origin(worker);
    b.app.approve_once(worker);
    let sent = b.sent();
    let approval_req = sent
        .iter()
        .find_map(|c| match c {
            RuntimeCommand::SendPrompt { req } if req.agent.id == worker => Some(req.as_ref()),
            _ => None,
        })
        .expect("approval turn dispatched");
    assert_eq!(approval_req.task_session, None);

    let lab_id = b.app.labs[0].id;
    let now = Instant::now();
    b.app.auto_watch.record(
        lab_id,
        WatchEvent {
            agent_id: worker,
            agent_name: "Tester".to_string(),
            kind: WatchKind::WorkerReport("done".to_string()),
            depth: 1,
        },
        now,
    );
    b.app.poll_auto_watch(now + Duration::from_secs(60));
    let sent = b.sent();
    let watch_req = sent
        .iter()
        .find_map(|c| match c {
            RuntimeCommand::SendPrompt { req } if req.agent.id == b.agent_id => Some(req.as_ref()),
            _ => None,
        })
        .expect("auto-watch turn dispatched");
    assert_eq!(watch_req.task_session, None);
}

#[test]
fn replaced_turn_failure_touches_usage_only_when_cli_started() {
    use crate::model::AgentUsageStats;

    let mut b = bench();
    let agent_id = b.agent_id;
    let t1 = TurnId::fresh();
    let t2 = TurnId::fresh();
    b.app.begin_turn(agent_id, t1);
    b.app.begin_turn(agent_id, t2);

    let old_time = Utc::now() - chrono::Duration::seconds(600);
    let mut stats = AgentUsageStats::empty(agent_id);
    stats.total_turns = 3;
    stats.last_active = Some(old_time);
    b.app.usage_stats.insert(agent_id, stats);

    b.events
        .send(RuntimeEvent::TurnFailed {
            agent_id,
            turn_id: t1,
            error: "refused".to_string(),
            cli_started: false,
        })
        .unwrap();
    b.app.drain_runtime_events();
    assert_eq!(b.app.usage_stats[&agent_id].last_active, Some(old_time));

    b.events
        .send(RuntimeEvent::TurnFailed {
            agent_id,
            turn_id: t1,
            error: "cancelled".to_string(),
            cli_started: true,
        })
        .unwrap();
    b.app.drain_runtime_events();
    assert!(
        b.app.usage_stats[&agent_id]
            .last_active
            .is_some_and(|t| t > old_time),
        "replaced turn failure after CLI start must update in-memory last_active"
    );
    assert_eq!(b.app.usage_stats[&agent_id].total_turns, 3);
}
