//! Slash commands in an agent's chat panel (Claude and agy): which prompts go
//! to the CLI unchanged, and how the composer's suggestion list reacts to keys.

use agent_lab::app::{agy_persona_step, sends_prompt_unchanged};
use agent_lab::db::Store;
use agent_lab::model::{AgentConfig, AgentStatus, AgentUsageStats, Lab, Provider};
use agent_lab::runtime::slash::{SlashCatalog, SlashCommandInfo};
use agent_lab::ui::agent_window::{
    composer_id, show_agent_window, AgentTab, AgentWindowAction, AgentWindowState,
};
use eframe::egui;
use std::path::PathBuf;

fn known() -> Vec<SlashCommandInfo> {
    ["plan", "review"]
        .iter()
        .map(|n| SlashCommandInfo::new(*n, true))
        .collect()
}

fn cli_catalog() -> SlashCatalog {
    SlashCatalog::default().merged(&known(), true)
}

#[test]
fn a_hermes_prompt_that_looks_like_a_command_keeps_its_instructions() {
    let lab = Lab::new("Lab", PathBuf::from("/tmp"), [0.0, 0.0]);
    let hermes = AgentConfig::new(lab.id, "H", "Worker", Provider::Hermes);
    assert!(!sends_prompt_unchanged(&hermes, "/review", None));
}

#[test]
fn claude_slash_command_is_sent_unchanged() {
    let lab = Lab::new("Lab", PathBuf::from("/tmp"), [0.0, 0.0]);
    let claude = AgentConfig::new(lab.id, "C", "Worker", Provider::Claude);
    let cli = cli_catalog();
    assert!(sends_prompt_unchanged(
        &claude,
        "/review src/app.rs",
        Some(&cli)
    ));
    assert!(!sends_prompt_unchanged(
        &claude,
        "/unknown thing",
        Some(&cli)
    ));
    assert!(!sends_prompt_unchanged(
        &claude,
        "please /review",
        Some(&cli)
    ));
    // Nothing discovered yet: command-shaped names pass, paths do not.
    assert!(sends_prompt_unchanged(&claude, "/review", None));
    assert!(!sends_prompt_unchanged(
        &claude,
        "/home/me/file is broken",
        None
    ));
}

#[test]
fn folder_scan_alone_does_not_hide_builtin_commands() {
    let lab = Lab::new("Lab", PathBuf::from("/tmp"), [0.0, 0.0]);
    let claude = AgentConfig::new(lab.id, "C", "Worker", Provider::Claude);
    let scanned = SlashCatalog::default().merged(&known(), false);
    assert!(sends_prompt_unchanged(&claude, "/compact", Some(&scanned)));
    assert!(!sends_prompt_unchanged(
        &claude,
        "/compact",
        Some(&cli_catalog())
    ));
}

#[test]
fn folder_scan_rejects_unknown_command_shaped_words() {
    let lab = Lab::new("Lab", PathBuf::from("/tmp"), [0.0, 0.0]);
    let scanned = SlashCatalog::default().merged(&known(), false);
    for provider in [Provider::Claude, Provider::Agy] {
        let agent = AgentConfig::new(lab.id, "A", "Worker", provider);
        assert!(!sends_prompt_unchanged(
            &agent,
            "/etc is broken",
            Some(&scanned)
        ));
        assert!(sends_prompt_unchanged(&agent, "/review x", Some(&scanned)));
        // An empty scan says nothing: command-shaped names still pass.
        assert!(sends_prompt_unchanged(
            &agent,
            "/etc is broken",
            Some(&SlashCatalog::default())
        ));
    }
}

#[test]
fn claude_overseer_slash_command_skips_the_snapshot_headers() {
    let lab = Lab::new("Lab", PathBuf::from("/tmp"), [0.0, 0.0]);
    let lo = AgentConfig::new_lab_overseer(lab.id, Provider::Claude);
    assert!(sends_prompt_unchanged(&lo, "/plan", Some(&cli_catalog())));
}

#[test]
fn agy_slash_command_is_sent_unchanged() {
    let lab = Lab::new("Lab", PathBuf::from("/tmp"), [0.0, 0.0]);
    let agy = AgentConfig::new(lab.id, "A", "Worker", Provider::Agy);
    let scanned = SlashCatalog::default().merged(&known(), false);
    assert!(sends_prompt_unchanged(
        &agy,
        "/review src/app.rs",
        Some(&scanned)
    ));
    // Known built-ins pass when only a folder scan is present.
    assert!(sends_prompt_unchanged(&agy, "/compact", Some(&scanned)));
    assert!(sends_prompt_unchanged(&agy, "/usage", Some(&scanned)));
    assert!(!sends_prompt_unchanged(&agy, "/etc", Some(&scanned)));
    assert!(sends_prompt_unchanged(&agy, "/plan", None));
    assert!(!sends_prompt_unchanged(
        &agy,
        "/home/me/file is broken",
        Some(&scanned)
    ));
    assert!(!sends_prompt_unchanged(
        &agy,
        "please /review",
        Some(&scanned)
    ));

    let lo = AgentConfig::new_lab_overseer(lab.id, Provider::Agy);
    assert!(sends_prompt_unchanged(&lo, "/plan", Some(&scanned)));
}

#[test]
fn agy_raw_slash_first_turn_defers_persona_to_next_normal_turn() {
    // Fresh session, persona set, raw slash first: persona owed, not forced.
    let (force, pending) = agy_persona_step(true, false, true, false);
    assert!(!force && pending);
    // Another raw slash on the now-bound session keeps it owed.
    let (force, pending) = agy_persona_step(true, true, true, pending);
    assert!(!force && pending);
    // Next normal turn forces the persona and clears the debt.
    let (force, pending) = agy_persona_step(false, true, true, pending);
    assert!(force && !pending);
    // Later normal turns do not force it again.
    assert_eq!(agy_persona_step(false, true, true, pending), (false, false));
    // No persona configured, or a resumed session: nothing owed.
    assert_eq!(agy_persona_step(true, false, false, false), (false, false));
    assert_eq!(agy_persona_step(true, true, true, false), (false, false));
}

#[test]
fn agy_persona_debt_survives_reopening_the_store() {
    let path = std::env::temp_dir().join(format!("agentlab-persona-{}.db", uuid::Uuid::new_v4()));
    let lab = Lab::new("Lab", PathBuf::from("/tmp"), [0.0, 0.0]);
    let agy = AgentConfig::new(lab.id, "A", "Worker", Provider::Agy);
    {
        let store = Store::open(&path).unwrap();
        store.upsert_lab(&lab).unwrap();
        store.upsert_agent(&agy).unwrap();
        assert!(!store.agy_persona_pending(agy.id));
        store.set_agy_persona_pending(agy.id, true).unwrap();
    }
    let store = Store::open(&path).unwrap();
    assert!(store.agy_persona_pending(agy.id));
    store.set_agy_persona_pending(agy.id, false).unwrap();
    assert!(!store.agy_persona_pending(agy.id));
    store.set_agy_persona_pending(agy.id, true).unwrap();
    store.delete_agent(agy.id).unwrap();
    assert!(!store.agy_persona_pending(agy.id));
    drop(store);
    std::fs::remove_file(&path).ok();
}

fn key(k: egui::Key) -> egui::Event {
    egui::Event::Key {
        key: k,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}

/// Renders the agent's Chat tab with the composer focused, feeding `keys`
/// one per frame after two warm-up frames. Returns every action emitted.
fn drive_composer(
    agent: &AgentConfig,
    lab: &Lab,
    win_state: &mut AgentWindowState,
    commands: &[SlashCommandInfo],
    keys: &[egui::Key],
) -> Vec<AgentWindowAction> {
    let ctx = egui::Context::default();
    let stats = AgentUsageStats::empty(agent.id);
    let labs = vec![lab.clone()];
    let mut actions = Vec::new();
    let frames: Vec<Option<egui::Key>> = [None, None]
        .into_iter()
        .chain(keys.iter().copied().map(Some))
        .collect();
    for (frame, k) in frames.into_iter().enumerate() {
        if frame == 1 {
            ctx.memory_mut(|m| m.request_focus(composer_id(agent.id)));
        }
        let raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1400.0, 900.0),
            )),
            time: Some(frame as f64 * 0.05),
            events: k.map(key).into_iter().collect(),
            ..Default::default()
        };
        let _ = ctx.run(raw_input, |ctx| {
            actions.extend(show_agent_window(
                ctx,
                agent,
                &labs,
                &AgentStatus::Idle,
                &[],
                &[],
                &stats,
                None,
                &[],
                None,
                win_state,
                None,
                &[],
                &[],
                commands,
                &[],
            ));
        });
    }
    actions
}

fn sent_prompts(actions: &[AgentWindowAction]) -> Vec<String> {
    actions
        .iter()
        .filter_map(|a| match a {
            AgentWindowAction::SendPrompt { prompt, .. } => Some(prompt.clone()),
            _ => None,
        })
        .collect()
}

fn chat_state(draft: &str) -> AgentWindowState {
    AgentWindowState {
        active_tab: AgentTab::Chat,
        prompt_draft: draft.to_string(),
        ..Default::default()
    }
}

#[test]
fn enter_fills_in_the_suggestion_then_a_second_enter_sends_it() {
    let lab = Lab::new("Lab", PathBuf::from("/tmp"), [0.0, 0.0]);
    let agent = AgentConfig::new(lab.id, "C", "Worker", Provider::Claude);
    let mut state = chat_state("/rev");

    let actions = drive_composer(&agent, &lab, &mut state, &known(), &[egui::Key::Enter]);
    assert!(sent_prompts(&actions).is_empty(), "Enter must not send");
    assert_eq!(state.prompt_draft, "/review ");

    let actions = drive_composer(&agent, &lab, &mut state, &known(), &[egui::Key::Enter]);
    assert_eq!(sent_prompts(&actions), vec!["/review".to_string()]);
}

#[test]
fn arrow_and_tab_pick_the_second_suggestion() {
    let lab = Lab::new("Lab", PathBuf::from("/tmp"), [0.0, 0.0]);
    let agent = AgentConfig::new(lab.id, "C", "Worker", Provider::Claude);
    let mut state = chat_state("/");
    let actions = drive_composer(
        &agent,
        &lab,
        &mut state,
        &known(),
        &[egui::Key::ArrowDown, egui::Key::Tab],
    );
    assert!(sent_prompts(&actions).is_empty());
    assert_eq!(state.prompt_draft, "/review ");
}

#[test]
fn enter_on_a_fully_typed_name_sends_and_escape_closes_the_list() {
    let lab = Lab::new("Lab", PathBuf::from("/tmp"), [0.0, 0.0]);
    let agent = AgentConfig::new(lab.id, "C", "Worker", Provider::Claude);

    let mut state = chat_state("/review");
    let actions = drive_composer(&agent, &lab, &mut state, &known(), &[egui::Key::Enter]);
    assert_eq!(sent_prompts(&actions), vec!["/review".to_string()]);

    let mut state = chat_state("/re");
    let actions = drive_composer(
        &agent,
        &lab,
        &mut state,
        &known(),
        &[egui::Key::Escape, egui::Key::Enter],
    );
    assert_eq!(sent_prompts(&actions), vec!["/re".to_string()]);
}

#[test]
fn arrow_up_wraps_to_the_last_suggestion() {
    let lab = Lab::new("Lab", PathBuf::from("/tmp"), [0.0, 0.0]);
    let agent = AgentConfig::new(lab.id, "C", "Worker", Provider::Claude);
    let mut state = chat_state("/");
    let actions = drive_composer(
        &agent,
        &lab,
        &mut state,
        &known(),
        &[egui::Key::ArrowUp, egui::Key::Enter],
    );
    assert!(sent_prompts(&actions).is_empty());
    assert_eq!(state.prompt_draft, "/review ");
}

#[test]
fn escaped_list_reopens_once_the_draft_changes() {
    let lab = Lab::new("Lab", PathBuf::from("/tmp"), [0.0, 0.0]);
    let agent = AgentConfig::new(lab.id, "C", "Worker", Provider::Claude);
    let mut state = chat_state("/p");
    let _ = drive_composer(&agent, &lab, &mut state, &known(), &[egui::Key::Escape]);
    state.prompt_draft = "/pl".to_string();
    let actions = drive_composer(&agent, &lab, &mut state, &known(), &[egui::Key::Tab]);
    assert!(sent_prompts(&actions).is_empty());
    assert_eq!(state.prompt_draft, "/plan ");
}

#[test]
fn composer_asks_for_a_scan_when_no_commands_are_known() {
    let lab = Lab::new("Lab", PathBuf::from("/tmp"), [0.0, 0.0]);
    let claude = AgentConfig::new(lab.id, "C", "Worker", Provider::Claude);
    let mut state = chat_state("/");
    let actions = drive_composer(&claude, &lab, &mut state, &[], &[]);
    assert!(actions
        .iter()
        .any(|a| matches!(a, AgentWindowAction::RequestSlashCommands(id) if *id == claude.id)));

    let agy = AgentConfig::new(lab.id, "A", "Worker", Provider::Agy);
    let mut state = chat_state("/");
    let actions = drive_composer(&agy, &lab, &mut state, &[], &[]);
    assert!(actions
        .iter()
        .any(|a| matches!(a, AgentWindowAction::RequestSlashCommands(id) if *id == agy.id)));
}

#[test]
fn agy_composer_accepts_and_sends_slash_skill() {
    let lab = Lab::new("Lab", PathBuf::from("/tmp"), [0.0, 0.0]);
    let agy = AgentConfig::new(lab.id, "A", "Worker", Provider::Agy);
    let mut state = chat_state("/rev");

    let actions = drive_composer(&agy, &lab, &mut state, &known(), &[egui::Key::Tab]);
    assert!(sent_prompts(&actions).is_empty(), "Tab must not send");
    assert_eq!(state.prompt_draft, "/review ");

    let actions = drive_composer(&agy, &lab, &mut state, &known(), &[egui::Key::Enter]);
    assert_eq!(sent_prompts(&actions), vec!["/review".to_string()]);
}

#[test]
fn pressing_a_row_with_the_mouse_fills_it_in() {
    let lab = Lab::new("Lab", PathBuf::from("/tmp"), [0.0, 0.0]);
    let agent = AgentConfig::new(lab.id, "C", "Worker", Provider::Claude);
    let mut state = chat_state("/");
    let ctx = egui::Context::default();
    let stats = AgentUsageStats::empty(agent.id);
    let labs = vec![lab.clone()];
    let popup_id = egui::Id::new(("slash_popup", agent.id));
    let commands = known();

    let run = |frame: usize, events: Vec<egui::Event>, state: &mut AgentWindowState| {
        let raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1400.0, 900.0),
            )),
            time: Some(frame as f64 * 0.05),
            events,
            ..Default::default()
        };
        let _ = ctx.run(raw_input, |ctx| {
            let _ = show_agent_window(
                ctx,
                &agent,
                &labs,
                &AgentStatus::Idle,
                &[],
                &[],
                &stats,
                None,
                &[],
                None,
                state,
                None,
                &[],
                &[],
                &commands,
                &[],
            );
        });
    };

    run(0, vec![], &mut state);
    ctx.memory_mut(|m| m.request_focus(composer_id(agent.id)));
    run(1, vec![], &mut state);
    run(2, vec![], &mut state);
    let area = ctx
        .memory(|m| m.area_rect(popup_id))
        .expect("suggestion list is shown");
    // Rows are sorted: "plan" first, "review" second (~22 px per row).
    let second_row = egui::pos2(area.left() + 30.0, area.top() + 4.0 + 22.0 + 11.0);
    run(3, vec![egui::Event::PointerMoved(second_row)], &mut state);
    run(
        4,
        vec![egui::Event::PointerButton {
            pos: second_row,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }],
        &mut state,
    );
    assert_eq!(state.prompt_draft, "/review ");
    assert!(ctx.memory(|m| m.has_focus(composer_id(agent.id))));
}
