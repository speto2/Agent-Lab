use agent_lab::db::Store;
use agent_lab::model::{
    AgentConfig, AgentStatus, AgentUsageStats, AgyQuotaSnapshot, ClaudeDailyActivity,
    ClaudeRateLimitWindow, ClaudeUsageSnapshot, EffortLevel, Lab, PermissionMode, Provider,
    QuotaBucket, QuotaGroup,
};
use agent_lab::remote::auth::{PairedDevice, PairingCode, PairingStatus};
use agent_lab::remote::RemoteStatus;
use agent_lab::sim::WorldSim;
use agent_lab::ui::agent_window::{
    is_config_dirty, show_agent_window, AgentTab, AgentWindowAction, AgentWindowState,
};
use agent_lab::ui::canvas::{
    hit_test_resize_edge, show_world_canvas, CanvasCamera, CanvasInteraction, CanvasTelemetry,
    ResizeEdge,
};
use agent_lab::ui::settings_panel::{show_settings_panel, SettingsPanelState, SettingsTab};
use agent_lab::ui::sidebar::{show_sidebar, SidebarSection, SidebarState, SIDEBAR_STATE_KEY};
use agent_lab::ui::theme::{
    self, AppSettings, ThemeConfig, UiDensity, APP_SETTINGS_KEY, THEME_SETTINGS_KEY,
};
use agent_lab::ui::top_bar::show_top_bar;
use chrono::{Duration, Utc};
use eframe::egui;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

/// The theme config, palette and `AppSettings` live in process-wide statics
/// (`ui::theme`), and every render reads them. Tests that render or change
/// them hold this lock, so a parallel test cannot swap density, fonts or
/// colors mid-frame. Taking it resets the theme to defaults, so state left by
/// a test (even one that panicked) does not leak into the next.
static THEME_LOCK: Mutex<()> = Mutex::new(());

fn theme_guard() -> MutexGuard<'static, ()> {
    let guard = THEME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    theme::apply_all(
        &egui::Context::default(),
        &ThemeConfig::default(),
        &AppSettings::default(),
    );
    guard
}

#[test]
fn agent_usage_tab_and_top_bar_render_finite_geometry_without_panicking() {
    let _theme = theme_guard();
    let lab = Lab::new("Test Lab", PathBuf::from("/tmp"), [40.0, 40.0]);
    let agy_agent = AgentConfig::new(lab.id, "Nova", "Researcher", Provider::Agy);
    let claude_agent = AgentConfig::new(lab.id, "Atlas", "Engineer", Provider::Claude);

    let agy_quota = AgyQuotaSnapshot {
        fetched_at: Utc::now(),
        groups: vec![
            QuotaGroup {
                name: "Gemini Models".to_string(),
                description: "Gemini".to_string(),
                buckets: vec![
                    QuotaBucket {
                        id: "gemini-weekly".to_string(),
                        name: "Weekly Limit Remaining".to_string(),
                        window: "weekly".to_string(),
                        remaining_fraction: 0.3768,
                        reset_time: None,
                        description: Some("Refreshes in 34 minutes.".to_string()),
                    },
                    QuotaBucket {
                        id: "gemini-5h".to_string(),
                        name: "Five Hour Limit Remaining".to_string(),
                        window: "5h".to_string(),
                        remaining_fraction: 0.84,
                        reset_time: None,
                        description: None,
                    },
                ],
            },
            QuotaGroup {
                name: "Claude and GPT models".to_string(),
                description: "3P".to_string(),
                buckets: vec![QuotaBucket {
                    id: "3p-5h".to_string(),
                    name: "Five Hour Limit Remaining".to_string(),
                    window: "5h".to_string(),
                    remaining_fraction: 1.0,
                    reset_time: None,
                    description: None,
                }],
            },
        ],
    };

    let claude_stats = ClaudeUsageSnapshot {
        fetched_at: Utc::now(),
        source: "history.jsonl".to_string(),
        last_computed_date: Some("2026-12-14".to_string()),
        prompts_today: 39,
        sessions_today: 4,
        prompts_7d: 346,
        sessions_7d: 25,
        latest_messages: 39,
        latest_sessions: 4,
        latest_tool_calls: 0,
        total_messages_7d: 346,
        total_tool_calls_7d: 0,
        recent_days: vec![ClaudeDailyActivity {
            date: "2026-12-14".to_string(),
            message_count: 39,
            session_count: 4,
            tool_call_count: 0,
        }],
        rate_limits: vec![ClaudeRateLimitWindow {
            window: "five_hour".to_string(),
            utilization: 0.25,
            resets_at: Some(Utc::now() + Duration::hours(2)),
            status: "allowed".to_string(),
        }],
    };

    let ctx = egui::Context::default();
    let mut statuses = HashMap::new();
    statuses.insert(agy_agent.id, AgentStatus::Idle);
    statuses.insert(claude_agent.id, AgentStatus::Idle);

    for agent in [&agy_agent, &claude_agent] {
        for tab in [
            AgentTab::Chat,
            AgentTab::Terminal,
            AgentTab::Status,
            AgentTab::Usage,
            AgentTab::Config,
            AgentTab::Memory,
        ] {
            let mut win_state = AgentWindowState {
                active_tab: tab,
                ..Default::default()
            };
            let stats = AgentUsageStats::empty(agent.id);
            let labs = vec![lab.clone()];

            // Run 3 consecutive frames to exercise layout memory + ScrollArea sizing
            for _ in 0..3 {
                let raw_input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1400.0, 860.0),
                    )),
                    ..Default::default()
                };
                let full_output = ctx.run(raw_input, |ctx| {
                    let _ = show_top_bar(
                        ctx,
                        true,
                        false,
                        false,
                        false,
                        true,
                        &statuses,
                        Some(&agy_quota),
                        Some(&claude_stats),
                        &[],
                        0,
                    );
                    let _ = show_agent_window(
                        ctx,
                        agent,
                        &labs,
                        &AgentStatus::Idle,
                        &[],
                        &[],
                        &stats,
                        Some(&agy_quota),
                        &[],
                        Some(&claude_stats),
                        &mut win_state,
                        None,
                        &[],
                        &[],
                        &[],
                        &[],
                    );
                });

                let clipped = ctx.tessellate(full_output.shapes, full_output.pixels_per_point);
                for prim in clipped {
                    assert!(
                        prim.clip_rect.is_finite(),
                        "Non-finite clip_rect on {:?} tab {:?}",
                        agent.provider,
                        tab
                    );
                    if let egui::epaint::Primitive::Mesh(mesh) = prim.primitive {
                        for v in &mesh.vertices {
                            assert!(
                                v.pos.x.is_finite() && v.pos.y.is_finite(),
                                "Non-finite vertex {:?} on {:?} tab {:?}",
                                v.pos,
                                agent.provider,
                                tab
                            );
                        }
                    }
                }
            }
        }
    }
}

fn relative_luminance(c: egui::Color32) -> f64 {
    fn channel(v: u8) -> f64 {
        let s = v as f64 / 255.0;
        if s <= 0.03928 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * channel(c.r()) + 0.7152 * channel(c.g()) + 0.0722 * channel(c.b())
}

fn contrast_ratio(a: egui::Color32, b: egui::Color32) -> f64 {
    let la = relative_luminance(a);
    let lb = relative_luminance(b);
    let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

#[test]
fn default_observatory_void_theme_meets_brief_and_wcag_aa_without_glare() {
    let cfg = ThemeConfig::default();
    assert_eq!(
        cfg.canvas_bg,
        [0, 0, 0],
        "main window background must default to void black"
    );
    assert_eq!(
        cfg.pane_bg,
        [0, 0, 0],
        "pane background must default to void black"
    );
    assert!(
        cfg.grid_color[1] > cfg.grid_color[0] * 2 && cfg.grid_color[1] > cfg.grid_color[2],
        "canvas grid must default to terminal green"
    );

    let pal = cfg.to_palette();
    let primary_cr = contrast_ratio(pal.text_primary, pal.bg_panel);
    let muted_cr = contrast_ratio(pal.text_muted, pal.bg_panel);
    assert!(
        (7.0..=14.0).contains(&primary_cr),
        "primary text contrast ({primary_cr:.2}) should be clearly legible without harsh pure-white glare"
    );
    assert!(
        muted_cr >= 4.5,
        "muted text contrast ({muted_cr:.2}) must meet WCAG AA >= 4.5:1"
    );
    assert!(
        pal.text_primary.r() < 220 && pal.text_primary.g() < 220 && pal.text_primary.b() < 220,
        "primary text should stay below harsh pure-white brightness"
    );
}

#[test]
fn theme_config_persists_in_sqlite_and_renders_canvas_sidebar_and_dialog() {
    let _theme = theme_guard();
    let store = Store::open_in_memory().expect("in-memory sqlite store");
    let custom = ThemeConfig::phosphor_crt();
    let raw = serde_json::to_string(&custom).unwrap();
    store.set_setting(THEME_SETTINGS_KEY, &raw).unwrap();
    let loaded_raw = store.get_setting(THEME_SETTINGS_KEY).unwrap().unwrap();
    let loaded: ThemeConfig = serde_json::from_str(&loaded_raw).unwrap();
    assert_eq!(loaded, custom);

    let ctx = egui::Context::default();
    let mut theme_cfg = ThemeConfig::default();
    let mut app_cfg = AppSettings::default();
    let mut panel_state = SettingsPanelState::default();
    theme::apply_all(&ctx, &theme_cfg, &app_cfg);

    let mut labs = vec![Lab::new(
        "Observatory Lab",
        PathBuf::from("/tmp"),
        [40.0, 40.0],
    )];
    let agent = AgentConfig::new(labs[0].id, "Nova", "Engineer", Provider::Agy);
    let agents = vec![agent.clone()];
    let mut statuses = HashMap::new();
    statuses.insert(agent.id, AgentStatus::Thinking);
    let sim = WorldSim::default();
    let mut camera = CanvasCamera::default();
    let mut interaction = CanvasInteraction::default();

    for tab in SettingsTab::all() {
        panel_state.tab = tab;
        let raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1400.0, 860.0),
            )),
            ..Default::default()
        };
        let full_output = ctx.run(raw_input, |ctx| {
            let _ = show_top_bar(
                ctx,
                true,
                false,
                false,
                true,
                true,
                &statuses,
                None,
                None,
                &[],
                0,
            );
            let _ = show_sidebar(
                ctx,
                &labs,
                &agents,
                &statuses,
                &[],
                &[],
                &SidebarState::default(),
            );
            let _ = show_settings_panel(
                ctx,
                &mut panel_state,
                &mut theme_cfg,
                &mut app_cfg,
                true,
                true,
            );
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE.fill(theme::palette().bg_canvas))
                .show(ctx, |ui| {
                    let _ = show_world_canvas(
                        ui,
                        &mut camera,
                        &mut interaction,
                        &mut labs,
                        &agents,
                        &statuses,
                        &[],
                        &[],
                        &[],
                        &sim,
                        &[],
                        CanvasTelemetry::default(),
                    );
                });
        });

        let clipped = ctx.tessellate(full_output.shapes, full_output.pixels_per_point);
        assert!(
            !clipped.is_empty(),
            "redesigned workspace should emit render primitives on tab {tab:?}"
        );
        for prim in clipped {
            assert!(prim.clip_rect.is_finite());
            if let egui::epaint::Primitive::Mesh(mesh) = prim.primitive {
                for v in &mesh.vertices {
                    assert!(v.pos.x.is_finite() && v.pos.y.is_finite());
                }
            }
        }
    }
}

#[test]
fn settings_panel_replaces_theme_button_and_persists_typography_and_colors() {
    let _theme = theme_guard();
    // 1. Legacy ThemeConfig JSON without new semantic color fields deserializes cleanly.
    let legacy_json = r#"{
        "preset_name": "Observatory Void",
        "canvas_bg": [0, 0, 0],
        "pane_bg": [0, 0, 0],
        "grid_color": [28, 178, 86],
        "grid_intensity": 0.36,
        "text_brightness": 0.74,
        "show_grid_reticles": true
    }"#;
    let parsed: ThemeConfig = serde_json::from_str(legacy_json).expect("legacy theme json");
    assert_eq!(parsed, ThemeConfig::observatory_void());

    // 2. AppSettings round-trips through SQLite and applies font sizes & density to egui::Context.
    let store = Store::open_in_memory().expect("in-memory sqlite store");
    let mut custom_settings = AppSettings::default();
    custom_settings.typography.ui_font_size = 16.0;
    custom_settings.typography.chat_font_size = 15.5;
    custom_settings.typography.terminal_font_size = 15.0;
    custom_settings.typography.mono_font_size = 13.0;
    custom_settings.typography.canvas_font_scale = 1.25;
    custom_settings.density = UiDensity::Comfortable;
    custom_settings.show_minimap = false;
    custom_settings.low_power_idle = true;

    let raw = serde_json::to_string(&custom_settings).unwrap();
    store.set_setting(APP_SETTINGS_KEY, &raw).unwrap();
    let loaded: AppSettings =
        serde_json::from_str(&store.get_setting(APP_SETTINGS_KEY).unwrap().unwrap()).unwrap();
    assert_eq!(loaded, custom_settings);

    let ctx = egui::Context::default();
    let mut custom_theme = ThemeConfig::default();
    custom_theme.accent_color = Some([80, 210, 140]);
    theme::apply_all(&ctx, &custom_theme, &custom_settings);

    let body_size = ctx.style().text_styles[&egui::TextStyle::Body].size;
    let mono_size = ctx.style().text_styles[&egui::TextStyle::Monospace].size;
    assert_eq!(body_size, 16.0);
    assert_eq!(mono_size, 13.0);
    assert_eq!(
        theme::palette().accent_brand,
        egui::Color32::from_rgb(80, 210, 140)
    );

    // 3. Top bar has "Settings" button and no standalone "Theme" button.
    let statuses = HashMap::new();
    let top_texts = frame_texts(&ctx, |ctx| {
        let _ = show_top_bar(
            ctx,
            true,
            false,
            false,
            false,
            false,
            &statuses,
            None,
            None,
            &[],
            0,
        );
    });
    assert!(top_texts.iter().any(|t| t == "Settings"), "{top_texts:?}");
    assert!(!top_texts.iter().any(|t| t == "Theme"), "{top_texts:?}");

    // Reset global theme/settings lock back to defaults so other tests are unaffected.
    theme::apply_all(&ctx, &ThemeConfig::default(), &AppSettings::default());
}

/// Runs the canvas for four frames (draw, hover, press, drag) with the pointer
/// pressing the given lab header spot, optionally with a floating window on top
/// of it, and returns the lab's `canvas_pos` afterwards.
fn drag_lab_header_with_optional_window_on_top(window_on_top: bool) -> [f32; 2] {
    let ctx = egui::Context::default();
    theme::apply_theme(&ctx, &ThemeConfig::default());
    let mut labs = vec![Lab::new("Lab", PathBuf::from("/tmp"), [40.0, 40.0])];
    let agents: Vec<AgentConfig> = Vec::new();
    let statuses = HashMap::new();
    let sim = WorldSim::default();
    let mut camera = CanvasCamera::default();
    let mut interaction = CanvasInteraction::default();

    // Default camera pan is (40, 30) at zoom 1: the lab header starts at (80, 70).
    let press = egui::pos2(200.0, 85.0);
    let drag_to = egui::pos2(300.0, 160.0);
    let frames: [Vec<egui::Event>; 4] = [
        vec![],
        vec![egui::Event::PointerMoved(press)],
        vec![egui::Event::PointerButton {
            pos: press,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }],
        vec![egui::Event::PointerMoved(drag_to)],
    ];
    for (i, events) in frames.into_iter().enumerate() {
        let raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1400.0, 860.0),
            )),
            time: Some(i as f64 * 0.05),
            events,
            ..Default::default()
        };
        let _ = ctx.run(raw_input, |ctx| {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ctx, |ui| {
                    let _ = show_world_canvas(
                        ui,
                        &mut camera,
                        &mut interaction,
                        &mut labs,
                        &agents,
                        &statuses,
                        &[],
                        &[],
                        &[],
                        &sim,
                        &[],
                        CanvasTelemetry::default(),
                    );
                });
            if window_on_top {
                egui::Window::new("blocker")
                    .fixed_pos(egui::pos2(150.0, 60.0))
                    .fixed_size(egui::vec2(260.0, 120.0))
                    .show(ctx, |ui| {
                        ui.label("floating agent window");
                    });
            }
        });
    }
    labs[0].canvas_pos
}

#[test]
fn pressing_a_window_over_a_lab_header_does_not_drag_the_lab() {
    let _theme = theme_guard();
    // Sanity: without a window the header press drags the lab.
    let moved = drag_lab_header_with_optional_window_on_top(false);
    assert!(
        moved[0] > 40.0 && moved[1] > 40.0,
        "control: lab should follow the drag, got {moved:?}"
    );
    // With a floating window covering the header, the press belongs to the window.
    let blocked = drag_lab_header_with_optional_window_on_top(true);
    assert_eq!(
        blocked,
        [40.0, 40.0],
        "a press on a window above the canvas must not start a lab drag"
    );
}

#[test]
fn alt_text_is_sent_with_an_escape_prefix_to_the_terminal() {
    use agent_lab::ui::terminal_view::text_bytes;
    assert_eq!(text_bytes("b", false), b"b".to_vec());
    assert_eq!(text_bytes("b", true), b"\x1bb".to_vec());
    assert!(text_bytes("", true).is_empty());
}

#[test]
fn invalid_enabled_schedule_is_rejected_instead_of_saved_without_next_run() {
    use agent_lab::model::{Workflow, WorkflowTrigger};
    use agent_lab::ui::workflow_panel::prepare_for_save;

    let mut wf = Workflow::new("Nightly");
    wf.trigger = WorkflowTrigger::Cron {
        expression: "not a cron".to_string(),
    };
    wf.enabled = true;
    assert!(prepare_for_save(&wf).is_err());

    wf.trigger = WorkflowTrigger::Interval { minutes: 30 };
    let saved = prepare_for_save(&wf).expect("valid interval");
    assert!(saved.next_run_at.is_some());

    // Disabled drafts never keep a stale next run.
    wf.enabled = false;
    wf.next_run_at = Some(Utc::now());
    assert!(prepare_for_save(&wf).unwrap().next_run_at.is_none());
}

#[test]
fn saving_config_keeps_live_session_unless_provider_or_claude_folder_changes() {
    use agent_lab::app::merge_saved_agent;

    let lab_a = Lab::new("A", PathBuf::from("/tmp/a"), [0.0, 0.0]);
    let lab_b = Lab::new("B", PathBuf::from("/tmp/b"), [0.0, 0.0]);
    let labs = vec![lab_a.clone(), lab_b.clone()];

    let mut live = AgentConfig::new(lab_a.id, "Atlas", "Eng", Provider::Claude);
    live.session_id = Some("live-session".to_string());

    // Config tab opened before the session was bound: stale draft has none.
    let mut draft = live.clone();
    draft.session_id = None;
    draft.name = "Renamed".to_string();
    let merged = merge_saved_agent(&live, draft, None, &labs);
    assert_eq!(merged.name, "Renamed");
    assert_eq!(merged.session_id.as_deref(), Some("live-session"));

    // Claude agent moved to a lab with a different folder: session is unusable.
    let mut moved = live.clone();
    moved.lab_id = lab_b.id;
    assert_eq!(
        merge_saved_agent(&live, moved, None, &labs).session_id,
        None
    );

    // Provider switch: the session belongs to the other CLI.
    let mut switched = live.clone();
    switched.provider = Provider::Agy;
    assert_eq!(
        merge_saved_agent(&live, switched, None, &labs).session_id,
        None
    );
}

#[test]
fn runtime_events_are_attributed_to_their_agent() {
    use agent_lab::app::{runtime_event_agent, runtime_event_turn};
    use agent_lab::runtime::{RuntimeEvent, TurnId};

    let id = uuid::Uuid::new_v4();
    let turn_id = TurnId::fresh();
    let ev = RuntimeEvent::TurnFailed {
        agent_id: id,
        turn_id,
        error: "cancelled".to_string(),
        cli_started: false,
    };
    assert_eq!(runtime_event_agent(&ev), Some(id));
    let sub = RuntimeEvent::SubAgentSpawned {
        agent_id: id,
        turn_id,
        key: "toolu_1".to_string(),
        label: "Audit".to_string(),
        kind: "Explore".to_string(),
        background: false,
    };
    assert_eq!(runtime_event_agent(&sub), Some(id));
    let global = RuntimeEvent::ClaudeRateLimitUpdated(ClaudeRateLimitWindow {
        window: "five_hour".to_string(),
        utilization: 0.1,
        resets_at: None,
        status: "allowed".to_string(),
    });
    assert_eq!(runtime_event_agent(&global), None);
    assert_eq!(runtime_event_turn(&ev), Some(turn_id));
    assert_eq!(runtime_event_turn(&global), None);
}

#[test]
fn saving_config_keeps_live_permission_mode_unless_user_edited_it() {
    use agent_lab::app::merge_saved_agent;
    use agent_lab::model::PermissionMode;

    let lab = Lab::new("A", PathBuf::from("/tmp/a"), [0.0, 0.0]);
    let labs = vec![lab.clone()];

    // Draft opened while Plan; the approval banner then switched the agent to Auto.
    let mut baseline = AgentConfig::new(lab.id, "Atlas", "Eng", Provider::Claude);
    baseline.permission_mode = PermissionMode::Plan;
    let mut live = baseline.clone();
    live.permission_mode = PermissionMode::Auto;

    // User only renamed: the live Auto mode must survive.
    let mut draft = baseline.clone();
    draft.name = "Renamed".to_string();
    let merged = merge_saved_agent(&live, draft, Some(&baseline), &labs);
    assert_eq!(merged.name, "Renamed");
    assert_eq!(merged.permission_mode, PermissionMode::Auto);

    // User explicitly picked a mode in the draft: that wins.
    let mut draft = baseline.clone();
    draft.permission_mode = PermissionMode::AcceptEdits;
    let merged = merge_saved_agent(&live, draft, Some(&baseline), &labs);
    assert_eq!(merged.permission_mode, PermissionMode::AcceptEdits);

    // No baseline: keep the live mode.
    let draft = baseline.clone();
    assert_eq!(
        merge_saved_agent(&live, draft, None, &labs).permission_mode,
        PermissionMode::Auto
    );
}

#[test]
fn repeated_tool_started_for_same_call_id_updates_one_record() {
    use agent_lab::app::upsert_tool_call;
    use agent_lab::model::{StationKind, ToolCallRecord, ToolCallStatus};

    let rec = |summary: &str| ToolCallRecord {
        id: "toolu_1".to_string(),
        name: "Bash".to_string(),
        summary: summary.to_string(),
        station: StationKind::ToolTerminal,
        status: ToolCallStatus::Running,
        started_at: Utc::now(),
        finished_at: None,
    };
    let mut calls = Vec::new();
    assert!(upsert_tool_call(&mut calls, rec("Bash")).is_none());
    let old = upsert_tool_call(&mut calls, rec("Bash: cargo test")).expect("update");
    assert_eq!(old.summary, "Bash");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].summary, "Bash: cargo test");

    // A different call id is a new record.
    let mut other = rec("Read");
    other.id = "toolu_2".to_string();
    assert!(upsert_tool_call(&mut calls, other).is_none());
    assert_eq!(calls.len(), 2);
}

#[test]
fn rich_canvas_renders_expanded_and_collapsed_labs_across_zoom_levels() {
    let _theme = theme_guard();
    use agent_lab::model::{DiscoveredMcp, LabGitStatus, McpStatus, StationKind, TurnUsage};

    let ctx = egui::Context::default();
    theme::apply_theme(&ctx, &ThemeConfig::default());

    let mut expanded = Lab::new("Expanded Lab", PathBuf::from("/tmp/repo-a"), [40.0, 40.0]);
    expanded.notes = "Night Shift mission: refactor canvas\nSecond line details".to_string();
    let mut collapsed = Lab::new("Collapsed Lab", PathBuf::from("/tmp/repo-b"), [640.0, 40.0]);
    collapsed.collapsed = true;
    let mut labs = vec![expanded.clone(), collapsed.clone()];

    let nova = AgentConfig::new(expanded.id, "Nova", "Architect", Provider::Agy);
    let forge = AgentConfig::new(expanded.id, "Forge", "Builder", Provider::Claude);
    let scout = AgentConfig::new(collapsed.id, "Scout", "QA", Provider::Agy);
    let agents = vec![nova.clone(), forge.clone(), scout.clone()];

    let mut statuses = HashMap::new();
    statuses.insert(
        nova.id,
        AgentStatus::RunningTool {
            tool_name: "Skill".to_string(),
            summary: "skill: impeccable".to_string(),
            target_station: StationKind::Skill("impeccable".to_string()),
        },
    );
    statuses.insert(
        forge.id,
        AgentStatus::NeedsApproval {
            reason: "Allow write".to_string(),
            pending_prompt: "continue".to_string(),
        },
    );
    statuses.insert(scout.id, AgentStatus::Error("timeout".to_string()));

    let mut sim = WorldSim::default();
    sim.record_status_changed(nova.id, statuses.get(&nova.id).unwrap());
    sim.record_tool_started(
        expanded.id,
        nova.id,
        "c1",
        "Skill",
        "skill: impeccable",
        &StationKind::Skill("impeccable".to_string()),
    );
    sim.record_tool_started(
        expanded.id,
        nova.id,
        "c2",
        "edit_file",
        "edit canvas.rs",
        &StationKind::ToolCode,
    );
    sim.record_tool_finished(nova.id, "c2");

    let mcps = vec![DiscoveredMcp {
        name: "context7".to_string(),
        provider: Provider::Agy,
        transport: "http".to_string(),
        status: McpStatus::Connected,
        endpoint: "https://mcp.context7.com/mcp".to_string(),
    }];
    sim.step(0.05, &labs, &agents, &statuses);

    let mut usage_stats = HashMap::new();
    let mut st = AgentUsageStats::empty(nova.id);
    st.record_turn(
        &TurnUsage {
            input_tokens: 12000,
            output_tokens: 3400,
            thinking_tokens: 800,
            cache_read_tokens: 0,
            cache_creation_tokens: 0,
            context_tokens: 0,
            total_tokens: 16200,
            tool_calls: 4,
        },
        12.5,
    );
    usage_stats.insert(nova.id, st);

    let mut git_statuses = HashMap::new();
    git_statuses.insert(
        expanded.id,
        LabGitStatus {
            branch: "main".to_string(),
            dirty_count: 3,
            is_git_repo: true,
        },
    );
    git_statuses.insert(
        collapsed.id,
        LabGitStatus {
            branch: "feat/ui".to_string(),
            dirty_count: 0,
            is_git_repo: true,
        },
    );

    let mut camera = CanvasCamera::default();
    let mut interaction = CanvasInteraction::default();

    for zoom in [0.4_f32, 0.8, 1.0, 1.6] {
        camera.zoom = zoom;
        let raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1400.0, 860.0),
            )),
            ..Default::default()
        };
        let full_output = ctx.run(raw_input, |ctx| {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE.fill(theme::palette().bg_canvas))
                .show(ctx, |ui| {
                    let _ = show_world_canvas(
                        ui,
                        &mut camera,
                        &mut interaction,
                        &mut labs,
                        &agents,
                        &statuses,
                        &[],
                        &[],
                        &mcps,
                        &sim,
                        &[],
                        CanvasTelemetry {
                            usage_stats: Some(&usage_stats),
                            git_statuses: Some(&git_statuses),
                            ..Default::default()
                        },
                    );
                });
        });

        let clipped = ctx.tessellate(full_output.shapes, full_output.pixels_per_point);
        assert!(!clipped.is_empty());
        for prim in clipped {
            assert!(prim.clip_rect.is_finite(), "non-finite clip at zoom {zoom}");
            if let egui::epaint::Primitive::Mesh(mesh) = prim.primitive {
                for v in &mesh.vertices {
                    assert!(
                        v.pos.x.is_finite() && v.pos.y.is_finite(),
                        "non-finite vertex at zoom {zoom}"
                    );
                }
            }
        }
    }
}

#[test]
fn resize_edge_hit_testing_and_auto_fit_sizing_behave_as_specified() {
    use agent_lab::model::{DiscoveredMcp, McpStatus};
    use agent_lab::sim::world::compute_lab_auto_fit_size;

    let rect = egui::Rect::from_min_size(egui::pos2(100.0, 100.0), egui::vec2(400.0, 300.0));
    // Corners (12px zone)
    assert_eq!(
        hit_test_resize_edge(rect, egui::pos2(104.0, 104.0), false),
        Some(ResizeEdge::Nw)
    );
    assert_eq!(
        hit_test_resize_edge(rect, egui::pos2(496.0, 104.0), false),
        Some(ResizeEdge::Ne)
    );
    assert_eq!(
        hit_test_resize_edge(rect, egui::pos2(104.0, 396.0), false),
        Some(ResizeEdge::Sw)
    );
    assert_eq!(
        hit_test_resize_edge(rect, egui::pos2(496.0, 396.0), false),
        Some(ResizeEdge::Se)
    );
    // Edges (8px zone)
    assert_eq!(
        hit_test_resize_edge(rect, egui::pos2(300.0, 103.0), false),
        Some(ResizeEdge::N)
    );
    assert_eq!(
        hit_test_resize_edge(rect, egui::pos2(300.0, 397.0), false),
        Some(ResizeEdge::S)
    );
    assert_eq!(
        hit_test_resize_edge(rect, egui::pos2(103.0, 250.0), false),
        Some(ResizeEdge::W)
    );
    assert_eq!(
        hit_test_resize_edge(rect, egui::pos2(497.0, 250.0), false),
        Some(ResizeEdge::E)
    );
    // Interior and outside return None
    assert_eq!(
        hit_test_resize_edge(rect, egui::pos2(300.0, 250.0), false),
        None
    );
    assert_eq!(
        hit_test_resize_edge(rect, egui::pos2(50.0, 50.0), false),
        None
    );
    // Collapsed labs only allow E / W horizontal resizing
    assert_eq!(
        hit_test_resize_edge(rect, egui::pos2(300.0, 102.0), true),
        None
    );
    assert_eq!(
        hit_test_resize_edge(rect, egui::pos2(300.0, 398.0), true),
        None
    );
    assert_eq!(
        hit_test_resize_edge(rect, egui::pos2(102.0, 140.0), true),
        Some(ResizeEdge::W)
    );
    assert_eq!(
        hit_test_resize_edge(rect, egui::pos2(498.0, 140.0), true),
        Some(ResizeEdge::E)
    );

    // Auto-fit sizing scales with folders, MCPs, skills, and snaps to 32px grid
    let mut lab = Lab::new("Fit", PathBuf::from("/tmp/root"), [0.0, 0.0]);
    let minimal = compute_lab_auto_fit_size(&lab, &[], &[], &[], &[]);
    assert!(minimal[0] >= 512.0 && minimal[1] >= 352.0);
    assert_eq!(minimal[0] % 32.0, 0.0);
    assert_eq!(minimal[1] % 32.0, 0.0);

    lab.notes = "Mission banner".to_string();
    lab.extra_dirs = (0..5)
        .map(|i| PathBuf::from(format!("/tmp/extra-{i}")))
        .collect();
    let mcps: Vec<DiscoveredMcp> = (0..4)
        .map(|i| DiscoveredMcp {
            name: format!("mcp-{i}"),
            provider: Provider::Agy,
            transport: "http".to_string(),
            status: McpStatus::Connected,
            endpoint: "http://localhost".to_string(),
        })
        .collect();
    let skills = vec!["impeccable".to_string(), "ponytail".to_string()];
    let crowded = compute_lab_auto_fit_size(&lab, &[], &[], &mcps, &skills);
    assert!(crowded[0] > minimal[0], "width should grow with skills");
    assert!(
        crowded[1] > minimal[1],
        "height should grow with folders/MCPs/skills"
    );
    assert_eq!(crowded[0] % 32.0, 0.0);
    assert_eq!(crowded[1] % 32.0, 0.0);
}

// --- Overseer invariants on UI save paths (Phase 1) ---

#[test]
fn saving_config_keeps_agent_kind_and_overseer_lab() {
    use agent_lab::app::merge_saved_agent;
    use agent_lab::model::AgentKind;

    let lab_a = Lab::new("A", PathBuf::from("/tmp/a"), [0.0, 0.0]);
    let lab_b = Lab::new("B", PathBuf::from("/tmp/b"), [0.0, 0.0]);
    let labs = vec![lab_a.clone(), lab_b.clone()];

    let live = AgentConfig::new_lab_overseer(lab_a.id, Provider::Claude);
    let mut draft = live.clone();
    draft.kind = AgentKind::Worker; // stale or tampered draft
    draft.lab_id = lab_b.id; // an overseer may not move Labs
    draft.provider = Provider::Agy; // provider choice stays editable
    let merged = merge_saved_agent(&live, draft, None, &labs);
    assert_eq!(merged.kind, AgentKind::LabOverseer);
    assert_eq!(merged.lab_id, lab_a.id);
    assert_eq!(merged.provider, Provider::Agy);

    // A worker may still move between Standard Labs.
    let worker = AgentConfig::new(lab_a.id, "W", "r", Provider::Agy);
    let mut moved = worker.clone();
    moved.lab_id = lab_b.id;
    assert_eq!(
        merge_saved_agent(&worker, moved, None, &labs).lab_id,
        lab_b.id
    );
}

#[test]
fn saving_config_never_moves_a_worker_into_the_command_lab() {
    use agent_lab::app::merge_saved_agent;

    let lab_a = Lab::new("A", PathBuf::from("/tmp/a"), [0.0, 0.0]);
    let cmd = Lab::new_command_lab(PathBuf::from("/tmp/cmd"), [0.0, 0.0]);
    let labs = vec![lab_a.clone(), cmd.clone()];
    let worker = AgentConfig::new(lab_a.id, "W", "r", Provider::Agy);
    let mut moved = worker.clone();
    moved.lab_id = cmd.id;
    assert_eq!(
        merge_saved_agent(&worker, moved, None, &labs).lab_id,
        lab_a.id
    );
}

#[test]
fn dialogs_default_to_standard_labs_and_linked_dirs_skip_the_command_lab() {
    let _theme = theme_guard();
    use agent_lab::model::{LabLink, LinkKind};
    use agent_lab::runtime::scheduler::resolve_linked_dirs;
    use agent_lab::ui::lab_dialog::ConnectLabsDialogState;

    let cmd = Lab::new_command_lab(PathBuf::from("/tmp/cmd"), [0.0, 0.0]);
    let a = Lab::new("A", PathBuf::from("/tmp/a"), [0.0, 0.0]);
    let b = Lab::new("B", PathBuf::from("/tmp/b"), [0.0, 0.0]);
    let labs = vec![cmd.clone(), a.clone(), b.clone()];

    let st = ConnectLabsDialogState::new(&labs);
    assert_eq!(st.from_lab_id, Some(a.id));
    assert_eq!(st.to_lab_id, Some(b.id));

    // A stale link into the Command Lab must not grant its folder via --add-dir.
    let link = LabLink::new(a.id, cmd.id, LinkKind::SharedFolder, "", true);
    let map: HashMap<_, _> = labs.iter().map(|l| (l.id, l.clone())).collect();
    assert!(resolve_linked_dirs(a.id, &map, &[link]).is_empty());
}

// --- Phase 4: Actions tab, approval badges, auto-watch toggles ---

fn rendered_texts(shapes: &[egui::epaint::ClippedShape]) -> Vec<String> {
    fn walk(shape: &egui::Shape, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(t) => out.push(t.galley.text().to_string()),
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for s in shapes {
        walk(&s.shape, &mut out);
    }
    out
}

fn frame_texts(ctx: &egui::Context, mut ui_fn: impl FnMut(&egui::Context)) -> Vec<String> {
    let mut texts = Vec::new();
    for _ in 0..3 {
        let raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1400.0, 900.0),
            )),
            ..Default::default()
        };
        let out = ctx.run(raw_input, &mut ui_fn);
        for prim in ctx.tessellate(out.shapes.clone(), out.pixels_per_point) {
            assert!(prim.clip_rect.is_finite());
        }
        texts = rendered_texts(&out.shapes);
    }
    texts
}

#[test]
fn actions_tab_lists_pending_applied_and_rejected_items_with_approve_buttons() {
    let _theme = theme_guard();
    use agent_lab::overseer::actions::OverseerAction;
    use agent_lab::overseer::log::{ActionLogEntry, ActionStatus};

    let cmd = Lab::new_command_lab(PathBuf::from("/tmp/cmd"), [0.0, 0.0]);
    let eo = AgentConfig::new_env_overseer(cmd.id, Provider::Claude);
    let log = vec![
        ActionLogEntry::new(
            eo.id,
            OverseerAction::DeleteLab {
                lab: "Old Lab".into(),
            },
            ActionStatus::Pending("deletes Lab \"Old Lab\"".into()),
            &[],
        ),
        ActionLogEntry::new(
            eo.id,
            OverseerAction::SetScheduler { enabled: true },
            ActionStatus::Applied("scheduler on".into()),
            &[],
        ),
        ActionLogEntry::new(
            eo.id,
            OverseerAction::SetTheme {
                preset: "Neon".into(),
            },
            ActionStatus::Rejected("unknown theme preset".into()),
            &[],
        ),
    ];
    let ctx = egui::Context::default();
    let mut win_state = AgentWindowState {
        active_tab: AgentTab::Actions,
        ..Default::default()
    };
    let stats = AgentUsageStats::empty(eo.id);
    let labs = vec![cmd.clone()];
    let texts = frame_texts(&ctx, |ctx| {
        let _ = show_agent_window(
            ctx,
            &eo,
            &labs,
            &AgentStatus::Idle,
            &[],
            &[],
            &stats,
            None,
            &[],
            None,
            &mut win_state,
            None,
            &log,
            &[],
            &[],
            &[],
        );
    });
    let joined = texts.join("\n");
    for needle in [
        "Actions",
        "Approve",
        "Reject",
        "DeleteLab Old Lab",
        "SetScheduler on",
        "unknown theme preset",
    ] {
        assert!(joined.contains(needle), "missing {needle:?} in:\n{joined}");
    }

    // Workers have no Actions tab.
    let lab = Lab::new("A", PathBuf::from("/tmp/a"), [0.0, 0.0]);
    let worker = AgentConfig::new(lab.id, "W", "r", Provider::Agy);
    let mut ws = AgentWindowState::default();
    let labs = vec![lab];
    let texts = frame_texts(&ctx, |ctx| {
        let _ = show_agent_window(
            ctx,
            &worker,
            &labs,
            &AgentStatus::Idle,
            &[],
            &[],
            &stats,
            None,
            &[],
            None,
            &mut ws,
            None,
            &[],
            &[],
            &[],
            &[],
        );
    });
    assert!(!texts.iter().any(|t| t == "Actions"));
}

#[test]
fn command_lab_dialog_has_global_auto_watch_and_no_delete_button() {
    let _theme = theme_guard();
    use agent_lab::ui::lab_dialog::{show_lab_dialog, LabDialogState};

    let ctx = egui::Context::default();
    let cmd = Lab::new_command_lab(PathBuf::from("/tmp"), [0.0, 0.0]);
    let mut st = LabDialogState::edit_lab(cmd);
    let texts = frame_texts(&ctx, |ctx| {
        let _ = show_lab_dialog(ctx, &mut st, &[], true, &[]);
    })
    .join("\n");
    assert!(!texts.contains("Delete Lab"), "{texts}");
    assert!(
        texts.contains("Lab Overseer auto-watch (global default)"),
        "{texts}"
    );

    let ctx = egui::Context::default();
    let lab = Lab::new("A", PathBuf::from("/tmp"), [0.0, 0.0]);
    let mut st = LabDialogState::edit_lab(lab);
    let texts = frame_texts(&ctx, |ctx| {
        let _ = show_lab_dialog(ctx, &mut st, &[], true, &[]);
    })
    .join("\n");
    assert!(texts.contains("Delete Lab"));
    assert!(texts.contains("Auto-watch"));
    assert!(texts.contains("Default (on)"));
}

#[test]
fn top_bar_shows_the_pending_approval_count() {
    let _theme = theme_guard();
    let ctx = egui::Context::default();
    let statuses = HashMap::new();
    let texts = frame_texts(&ctx, |ctx| {
        let _ = show_top_bar(
            ctx,
            true,
            false,
            false,
            false,
            false,
            &statuses,
            None,
            None,
            &[],
            2,
        );
    })
    .join("\n");
    assert!(texts.contains("2 to approve"), "{texts}");
    let texts = frame_texts(&ctx, |ctx| {
        let _ = show_top_bar(
            ctx,
            true,
            false,
            false,
            false,
            false,
            &statuses,
            None,
            None,
            &[],
            0,
        );
    })
    .join("\n");
    assert!(!texts.contains("to approve"));
}

#[test]
fn saving_a_lab_keeps_live_kind_geometry_and_auto_watch_changed_elsewhere() {
    use agent_lab::app::merge_saved_lab;
    use agent_lab::model::LabKind;

    let mut live = Lab::new("A", PathBuf::from("/tmp/a"), [10.0, 20.0]);
    live.auto_watch = Some(false); // changed by an overseer while the dialog was open
    let mut draft = live.clone();
    draft.auto_watch = None; // the dialog's stale value (its baseline)
    draft.canvas_pos = [0.0, 0.0];
    draft.kind = LabKind::Command;
    draft.notes = "edited".into();
    let merged = merge_saved_lab(Some(&live), draft.clone(), None);
    assert_eq!(merged.kind, LabKind::Standard);
    assert_eq!(merged.canvas_pos, [10.0, 20.0]);
    assert_eq!(
        merged.auto_watch,
        Some(false),
        "untouched toggle keeps live value"
    );
    assert_eq!(merged.notes, "edited");

    // The user changed the toggle in the dialog: their value wins.
    draft.auto_watch = Some(true);
    assert_eq!(
        merge_saved_lab(Some(&live), draft, None).auto_watch,
        Some(true)
    );

    // The Command Lab keeps its generated name and folder.
    let cmd = Lab::new_command_lab(PathBuf::from("/data/overseer"), [0.0, 0.0]);
    let mut d = cmd.clone();
    d.name = "Mine".into();
    d.root_path = PathBuf::from("/elsewhere");
    let m = merge_saved_lab(Some(&cmd), d, None);
    assert_eq!(m.name, "Command Lab");
    assert_eq!(m.root_path, PathBuf::from("/data/overseer"));

    // New Labs are always Standard.
    let mut fresh = Lab::new("N", PathBuf::from("/tmp/n"), [0.0, 0.0]);
    fresh.kind = LabKind::Command;
    assert_eq!(merge_saved_lab(None, fresh, None).kind, LabKind::Standard);
}

// --- Phase 5: Command Lab visuals and Overseer conduits ---

fn overseer_world() -> (Lab, Lab, Lab, AgentConfig, AgentConfig, AgentConfig) {
    let cmd = Lab::new_command_lab(PathBuf::from("/tmp/cmd"), [-700.0, 40.0]);
    let a = Lab::new("Alpha", PathBuf::from("/tmp/alpha"), [40.0, 40.0]);
    let b = Lab::new("Beta", PathBuf::from("/tmp/beta"), [40.0, 520.0]);
    let eo = AgentConfig::new_env_overseer(cmd.id, Provider::Claude);
    let lo = AgentConfig::new_lab_overseer(a.id, Provider::Claude);
    let w = AgentConfig::new(a.id, "Worker", "Engineer", Provider::Agy);
    (cmd, a, b, eo, lo, w)
}

#[test]
fn every_standard_lab_gets_exactly_one_derived_overseer_conduit() {
    use agent_lab::model::{LabLink, LinkKind};
    use agent_lab::sim::derive_effective_conduits;

    let (cmd, a, b, eo, lo, w) = overseer_world();
    let labs = vec![cmd.clone(), a.clone(), b.clone()];
    let agents = vec![eo, lo, w];
    let links = vec![LabLink::new(a.id, b.id, LinkKind::Manual, "", false)];
    let conduits = derive_effective_conduits(&labs, &agents, &links, &[]);
    let overseer: Vec<_> = conduits
        .iter()
        .filter(|c| c.kind == LinkKind::Overseer)
        .collect();
    assert_eq!(overseer.len(), 2);
    for lab in [&a, &b] {
        let hits: Vec<_> = overseer.iter().filter(|c| c.to_lab_id == lab.id).collect();
        assert_eq!(hits.len(), 1, "one conduit to {}", lab.name);
        assert_eq!(hits[0].from_lab_id, cmd.id);
        assert!(hits[0].is_auto);
        assert!(hits[0].id.is_none(), "derived, never a stored link");
        assert!(!hits[0].share_workspace_dir);
    }
    // The explicit link is still there, untouched.
    assert_eq!(
        conduits
            .iter()
            .filter(|c| c.kind == LinkKind::Manual)
            .count(),
        1
    );

    // No Command Lab, no Overseer conduits.
    let conduits = derive_effective_conduits(&labs[1..], &[], &links, &[]);
    assert!(conduits.iter().all(|c| c.kind != LinkKind::Overseer));
}

#[test]
fn overseer_link_kind_round_trips_and_is_never_stored() {
    use agent_lab::db::DbError;
    use agent_lab::model::{LabLink, LinkKind};

    for (kind, json) in [
        (LinkKind::Manual, "\"Manual\""),
        (LinkKind::SharedFolder, "\"SharedFolder\""),
        (LinkKind::WorkflowHandoff, "\"WorkflowHandoff\""),
        (LinkKind::Overseer, "\"Overseer\""),
    ] {
        assert_eq!(serde_json::to_string(&kind).unwrap(), json);
        assert_eq!(serde_json::from_str::<LinkKind>(json).unwrap(), kind);
    }
    let store = Store::open_in_memory().unwrap();
    let a = Lab::new("A", PathBuf::from("/tmp/a"), [0.0, 0.0]);
    let b = Lab::new("B", PathBuf::from("/tmp/b"), [0.0, 0.0]);
    store.upsert_lab(&a).unwrap();
    store.upsert_lab(&b).unwrap();
    let link = LabLink::new(a.id, b.id, LinkKind::Overseer, "", false);
    assert!(matches!(
        store.upsert_link(&link),
        Err(DbError::Protected(_))
    ));
    assert!(store.load_all_links().unwrap().is_empty());
}

#[test]
fn packets_from_the_command_lab_advance_and_expire() {
    let (cmd, a, b, eo, lo, w) = overseer_world();
    let labs = vec![cmd.clone(), a.clone(), b];
    let agents = vec![eo.clone(), lo.clone(), w];
    let statuses = HashMap::new();
    let mut sim = WorldSim::default();
    sim.fire_packet(cmd.id, a.id, eo.id, lo.id, "Fix the build".into());
    sim.step(0.1, &labs, &agents, &statuses);
    let p = sim.packets[0].progress;
    assert!(p > 0.0 && p < 1.0, "progress {p}");
    sim.step(0.1, &labs, &agents, &statuses);
    assert!(sim.packets[0].progress > p);
    for _ in 0..40 {
        sim.step(0.1, &labs, &agents, &statuses);
    }
    assert!(sim.packets.is_empty());
}

#[test]
fn command_lab_has_no_console_and_its_overseer_sits_at_the_center() {
    use agent_lab::model::StationKind;
    use agent_lab::sim::compute_lab_stations;
    use agent_lab::sim::world::ring_center;

    let (cmd, a, b, eo, lo, w) = overseer_world();
    let eo_ref = [&eo];
    let stations = compute_lab_stations(&cmd, &eo_ref, &[], &[], &[]);
    let kinds: Vec<_> = stations.iter().map(|s| s.kind.clone()).collect();
    for gone in [
        StationKind::Command,
        StationKind::ThinkingDesk,
        StationKind::IdleLounge,
    ] {
        assert!(!kinds.contains(&gone), "{gone:?} is no longer laid out");
    }
    assert!(kinds.contains(&StationKind::ToolCode), "tool bay stays");
    assert!(
        !kinds.iter().any(|k| matches!(k, StationKind::Mcp(_))),
        "no MCP rack in the Command Lab"
    );
    // The variant itself survives for stored tool calls.
    assert_eq!(StationKind::Command.short_label(), "Console");
    assert_eq!(
        agent_lab::sim::world::station_heat_key(&StationKind::Command),
        "command"
    );

    let labs = vec![cmd.clone(), a, b];
    let agents = vec![eo.clone(), lo, w];
    let statuses = HashMap::new();
    let mut sim = WorldSim::default();
    for _ in 0..200 {
        sim.step(0.1, &labs, &agents, &statuses);
    }
    let notes_offset = if cmd.notes.trim().is_empty() {
        0.0
    } else {
        18.0
    };
    let (center, _) = ring_center(cmd.canvas_size, notes_offset);
    assert_eq!(sim.agents[&eo.id].local_pos, center, "EO at the Lab center");
}

#[test]
fn canvas_renders_the_command_lab_badge_and_conduits() {
    let _theme = theme_guard();
    use agent_lab::model::{LabLink, LinkKind};
    use agent_lab::ui::lab_dialog::{show_connect_labs_dialog, ConnectLabsDialogState};

    let (cmd, a, b, eo, lo, w) = overseer_world();
    let mut labs = vec![cmd.clone(), a.clone(), b.clone()];
    let agents = vec![eo.clone(), lo, w];
    let statuses = HashMap::new();
    let mut sim = WorldSim::default();
    sim.fire_packet(cmd.id, a.id, eo.id, eo.id, "Review".into());
    sim.step(0.1, &labs, &agents, &statuses);
    let mut camera = CanvasCamera::default();
    let mut interaction = CanvasInteraction::default();
    let ctx = egui::Context::default();
    let texts = frame_texts(&ctx, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let _ = show_world_canvas(
                ui,
                &mut camera,
                &mut interaction,
                &mut labs,
                &agents,
                &statuses,
                &[],
                &[],
                &[],
                &sim,
                &[],
                CanvasTelemetry {
                    pending_approvals: 1,
                    ..Default::default()
                },
            );
        });
    })
    .join("\n");
    assert!(texts.contains("COMMAND"), "{texts}");
    assert!(texts.contains("1 to approve"), "{texts}");

    // The Connect Labs list only shows links the user can manage.
    let links = vec![LabLink::new(a.id, b.id, LinkKind::Manual, "", false)];
    let mut st = ConnectLabsDialogState::new(&labs);
    let ctx = egui::Context::default();
    let texts = frame_texts(&ctx, |ctx| {
        let _ = show_connect_labs_dialog(ctx, &mut st, &labs, &agents, &links, &[]);
    })
    .join("\n");
    assert!(texts.contains("Manual Link"), "{texts}");
    assert!(!texts.contains("Overseer"), "{texts}");
}

// --- Phase 6: Lab Overseer visuals ---

#[test]
fn standard_lab_overseer_sits_at_the_center_and_workers_on_the_ring() {
    use agent_lab::model::StationKind;
    use agent_lab::sim::compute_lab_stations;
    use agent_lab::sim::world::{ring_center, ring_layout};

    let (cmd, a, b, eo, lo, w) = overseer_world();
    let with_lo = [&lo, &w];
    let stations = compute_lab_stations(&a, &with_lo, &[], &[], &[]);
    assert!(
        stations.iter().all(|s| s.kind != StationKind::Command),
        "no overseer desk"
    );
    for s in &stations {
        assert!(s.local_min[0] >= 0.0 && s.local_min[1] >= 0.0);
        assert!(s.local_min[0] + s.local_size[0] <= a.canvas_size[0]);
    }

    let labs = vec![cmd, a.clone(), b];
    let agents = vec![eo, lo.clone(), w.clone()];
    let statuses = HashMap::new();
    let mut sim = WorldSim::default();
    for _ in 0..200 {
        sim.step(0.1, &labs, &agents, &statuses);
    }
    let (center, _) = ring_center(a.canvas_size, 0.0);
    assert_eq!(sim.agents[&lo.id].local_pos, center, "LO at the Lab center");
    let slot = ring_layout(a.canvas_size, 0.0, 1)[0];
    assert_eq!(sim.agents[&w.id].local_pos, slot, "worker on ring slot 0");
}

#[test]
fn ring_positions_stay_fixed_across_status_changes() {
    use agent_lab::model::StationKind;

    let (cmd, a, b, eo, lo, w) = overseer_world();
    let w2 = AgentConfig::new(a.id, "Second", "QA", Provider::Claude);
    let labs = vec![cmd, a, b];
    let agents = vec![eo, lo.clone(), w.clone(), w2.clone()];
    let mut statuses = HashMap::new();
    let mut sim = WorldSim::default();
    sim.step(0.1, &labs, &agents, &statuses);
    let start: HashMap<_, _> = sim.agents.iter().map(|(k, v)| (*k, v.local_pos)).collect();
    let cycle = [
        AgentStatus::Thinking,
        AgentStatus::RunningTool {
            tool_name: "bash".into(),
            summary: "cargo test".into(),
            target_station: StationKind::ToolTerminal,
        },
        AgentStatus::Error("boom".into()),
        AgentStatus::Idle,
    ];
    for i in 0..200 {
        let st = cycle[(i / 10) % cycle.len()].clone();
        statuses.insert(w.id, st.clone());
        statuses.insert(lo.id, st);
        statuses.insert(w2.id, cycle[(i / 7) % cycle.len()].clone());
        sim.step(0.1, &labs, &agents, &statuses);
        for (id, pos) in &start {
            assert_eq!(sim.agents[id].local_pos, *pos, "agent moved at step {i}");
        }
    }
}

#[test]
fn live_edges_follow_active_chips_and_fade_out() {
    use agent_lab::model::StationKind;
    use agent_lab::sim::compute_lab_stations;
    use agent_lab::sim::world::{agent_live_edges, CHIP_FADE_SECS};

    let (cmd, a, b, eo, lo, w) = overseer_world();
    let labs = vec![cmd, a.clone(), b];
    let agents = vec![eo, lo.clone(), w.clone()];
    let refs = [&lo, &w];
    let stations = compute_lab_stations(&a, &refs, &[], &[], &[]);
    let statuses = HashMap::new();
    let mut sim = WorldSim::default();
    sim.step(0.1, &labs, &agents, &statuses);

    assert!(
        agent_live_edges(&sim, w.id, &stations).is_empty(),
        "idle: no edges"
    );

    sim.record_tool_started(a.id, w.id, "c1", "bash", "ls", &StationKind::ToolTerminal);
    sim.record_tool_started(a.id, w.id, "c2", "edit", "x", &StationKind::ToolCode);
    // A skill outside the rack (no Skill station laid out) gets no edge.
    sim.record_tool_started(
        a.id,
        w.id,
        "c3",
        "Skill",
        "s",
        &StationKind::Skill("nope".into()),
    );
    let edges = agent_live_edges(&sim, w.id, &stations);
    assert_eq!(edges.len(), 2, "{edges:?}");
    assert!(edges.iter().all(|e| e.active && e.glow == 1.0));
    let shell = stations
        .iter()
        .find(|s| s.kind == StationKind::ToolTerminal)
        .unwrap();
    assert!(edges
        .iter()
        .any(|e| e.kind == StationKind::ToolTerminal && e.anchor == shell.center()));
    assert!(
        agent_live_edges(&sim, lo.id, &stations).is_empty(),
        "LO used nothing"
    );

    sim.record_tool_finished(w.id, "c1");
    sim.record_tool_finished(w.id, "c2");
    for _ in 0..60 {
        sim.step(0.1, &labs, &agents, &statuses);
    }
    let edges = agent_live_edges(&sim, w.id, &stations);
    assert_eq!(edges.len(), 2);
    for e in &edges {
        assert!(!e.active);
        assert!(
            e.glow > 0.4 && e.glow < 0.6,
            "half faded after 6 s: {}",
            e.glow
        );
    }
    let steps = ((CHIP_FADE_SECS / 0.1) as usize) - 60 + 5;
    for _ in 0..steps {
        sim.step(0.1, &labs, &agents, &statuses);
    }
    assert!(
        agent_live_edges(&sim, w.id, &stations).is_empty(),
        "gone after fade"
    );
}

#[test]
fn ring_canvas_renders_1_3_9_workers_across_zoom_levels() {
    let _theme = theme_guard();
    use agent_lab::model::StationKind;
    use agent_lab::sim::world::{compute_lab_auto_fit_size, ring_agent_count};

    let ctx = egui::Context::default();
    theme::apply_theme(&ctx, &ThemeConfig::default());
    for n in [1usize, 3, 9] {
        let mut lab = Lab::new("Ring Lab", PathBuf::from("/tmp/ring"), [40.0, 40.0]);
        let lo = AgentConfig::new_lab_overseer(lab.id, Provider::Claude);
        let mut agents = vec![lo.clone()];
        for i in 0..n {
            agents.push(AgentConfig::new(
                lab.id,
                format!("W{i}"),
                "Eng",
                Provider::Agy,
            ));
        }
        let refs: Vec<&AgentConfig> = agents.iter().collect();
        assert_eq!(ring_agent_count(&lab, &refs), n);
        lab.canvas_size = compute_lab_auto_fit_size(&lab, &refs, &[], &[], &[]);
        let mut labs = vec![lab.clone()];

        let mut statuses = HashMap::new();
        let mut sim = WorldSim::default();
        let busy = &agents[1];
        let st = AgentStatus::RunningTool {
            tool_name: "bash".into(),
            summary: "cargo test".into(),
            target_station: StationKind::ToolTerminal,
        };
        sim.record_status_changed(busy.id, &st);
        statuses.insert(busy.id, st);
        sim.record_tool_started(
            lab.id,
            busy.id,
            "c1",
            "bash",
            "",
            &StationKind::ToolTerminal,
        );
        sim.record_tool_started(lab.id, busy.id, "c2", "edit", "", &StationKind::ToolCode);
        sim.record_tool_finished(busy.id, "c2");
        sim.step(0.05, &labs, &agents, &statuses);

        for zoom in [0.35_f32, 0.6, 1.0, 1.8] {
            let mut camera = CanvasCamera {
                zoom,
                ..Default::default()
            };
            let mut interaction = CanvasInteraction::default();
            let texts = frame_texts(&ctx, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let _ = show_world_canvas(
                        ui,
                        &mut camera,
                        &mut interaction,
                        &mut labs,
                        &agents,
                        &statuses,
                        &[],
                        &[],
                        &[],
                        &sim,
                        &[],
                        CanvasTelemetry::default(),
                    );
                });
            })
            .join("\n");
            assert!(!texts.contains("LOUNGE") && !texts.contains("THINK DESK"));
            if zoom >= 1.0 {
                assert!(texts.contains("W0"), "n={n} zoom={zoom}: {texts}");
            }
        }
    }
}

#[test]
fn effective_auto_watch_falls_back_to_the_global_default() {
    let mut lab = Lab::new("A", PathBuf::from("/tmp/a"), [0.0, 0.0]);
    assert!(lab.effective_auto_watch(true));
    assert!(!lab.effective_auto_watch(false));
    lab.auto_watch = Some(false);
    assert!(!lab.effective_auto_watch(true));
    lab.auto_watch = Some(true);
    assert!(lab.effective_auto_watch(false));
    let cmd = Lab::new_command_lab(PathBuf::from("/tmp"), [0.0, 0.0]);
    assert!(
        !cmd.effective_auto_watch(true),
        "the Command Lab has no LO to watch"
    );
}

#[test]
fn same_lab_packets_and_watch_lines_render_finite_geometry() {
    let _theme = theme_guard();
    let (cmd, a, b, eo, lo, w) = overseer_world();
    let mut labs = vec![cmd, a.clone(), b];
    let agents = vec![eo, lo.clone(), w.clone()];
    let mut statuses = HashMap::new();
    statuses.insert(w.id, AgentStatus::Thinking);
    let mut sim = WorldSim::default();
    sim.step(0.1, &labs, &agents, &statuses);
    sim.fire_packet(a.id, a.id, lo.id, w.id, "Run the tests".into());
    sim.step(0.1, &labs, &agents, &statuses);
    // Also a packet to an agent with no sim state yet.
    sim.fire_packet(a.id, a.id, lo.id, uuid::Uuid::new_v4(), "ghost".into());

    let mut camera = CanvasCamera::default();
    let mut interaction = CanvasInteraction::default();
    let ctx = egui::Context::default();
    for zoom in [0.4_f32, 1.0, 1.8] {
        camera.zoom = zoom;
        let raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1400.0, 900.0),
            )),
            ..Default::default()
        };
        let out = ctx.run(raw_input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let _ = show_world_canvas(
                    ui,
                    &mut camera,
                    &mut interaction,
                    &mut labs,
                    &agents,
                    &statuses,
                    &[],
                    &[],
                    &[],
                    &sim,
                    &[],
                    CanvasTelemetry {
                        auto_watch_default: true,
                        ..Default::default()
                    },
                );
            });
        });
        for prim in ctx.tessellate(out.shapes, out.pixels_per_point) {
            assert!(prim.clip_rect.is_finite());
            if let egui::epaint::Primitive::Mesh(mesh) = prim.primitive {
                for v in &mesh.vertices {
                    assert!(v.pos.x.is_finite() && v.pos.y.is_finite(), "zoom {zoom}");
                }
            }
        }
    }
}

#[test]
fn persona_manager_and_add_agent_dialogs_render_finite_geometry() {
    let _theme = theme_guard();
    use agent_lab::model::{BehaviorPreset, PresetKind};
    use agent_lab::ui::lab_dialog::{show_add_agent_dialog, AddAgentDialogState};
    use agent_lab::ui::persona_dialog::{show_persona_dialog, PersonaDialogState};

    let lab = Lab::new("Main", PathBuf::from("/tmp"), [0.0, 0.0]);
    let agent = AgentConfig::new_lab_overseer(lab.id, Provider::Claude);
    let custom = vec![BehaviorPreset::new_custom(
        PresetKind::Role,
        "Security Auditor",
        "Checks auth",
        "Audit every boundary.",
    )];

    let ctx = egui::Context::default();
    let mut dlg = PersonaDialogState::open(PresetKind::Role);
    let mut add_dlg = AddAgentDialogState::new(lab.id);

    for step in 0..3 {
        if step == 1 {
            dlg.switch_tab(PresetKind::Personality);
        } else if step == 2 {
            dlg.start_new(PresetKind::Role);
        }
        let raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 800.0),
            )),
            ..Default::default()
        };
        let out = ctx.run(raw_input, |ctx| {
            let _ = show_persona_dialog(ctx, &mut dlg, &custom, std::slice::from_ref(&agent));
            let _ = show_add_agent_dialog(
                ctx,
                &mut add_dlg,
                std::slice::from_ref(&lab),
                &[],
                &custom,
                &[],
            );
        });
        for prim in ctx.tessellate(out.shapes, out.pixels_per_point) {
            assert!(prim.clip_rect.is_finite());
            if let egui::epaint::Primitive::Mesh(mesh) = prim.primitive {
                for v in &mesh.vertices {
                    assert!(v.pos.x.is_finite() && v.pos.y.is_finite());
                }
            }
        }
    }
}

#[test]
fn agy_usage_displays_used_percent_in_top_bar_and_usage_tab() {
    let _theme = theme_guard();
    let lab = Lab::new("Test Lab", PathBuf::from("/tmp"), [40.0, 40.0]);
    let agy_agent = AgentConfig::new(lab.id, "Nova", "Researcher", Provider::Agy);
    let agy_quota = AgyQuotaSnapshot {
        fetched_at: Utc::now(),
        groups: vec![
            QuotaGroup {
                name: "Gemini Models".to_string(),
                description: "Gemini".to_string(),
                buckets: vec![
                    QuotaBucket {
                        id: "gemini-weekly".to_string(),
                        name: "Weekly Limit Remaining".to_string(),
                        window: "weekly".to_string(),
                        remaining_fraction: 0.3768,
                        reset_time: None,
                        description: None,
                    },
                    QuotaBucket {
                        id: "gemini-5h".to_string(),
                        name: "Five Hour Limit Remaining".to_string(),
                        window: "5h".to_string(),
                        remaining_fraction: 0.84,
                        reset_time: None,
                        description: None,
                    },
                ],
            },
            QuotaGroup {
                name: "Claude and GPT models".to_string(),
                description: "3P".to_string(),
                buckets: vec![QuotaBucket {
                    id: "3p-5h".to_string(),
                    name: "Five Hour Limit Remaining".to_string(),
                    window: "5h".to_string(),
                    remaining_fraction: 1.0,
                    reset_time: None,
                    description: None,
                }],
            },
        ],
    };

    let ctx = egui::Context::default();
    let statuses = HashMap::new();
    let top_texts = frame_texts(&ctx, |ctx| {
        let _ = show_top_bar(
            ctx,
            true,
            false,
            false,
            false,
            false,
            &statuses,
            Some(&agy_quota),
            None,
            &[],
            0,
        );
    })
    .join("\n");
    assert!(
        top_texts.contains("AGY used: Gemini 5h:16%/Wk:62% · 3P 5h:0%"),
        "{top_texts}"
    );
    assert!(!top_texts.contains("AGY left:"), "{top_texts}");

    let mut win_state = AgentWindowState {
        active_tab: AgentTab::Usage,
        ..Default::default()
    };
    let stats = AgentUsageStats::empty(agy_agent.id);
    let labs = vec![lab];
    let win_texts = frame_texts(&ctx, |ctx| {
        let _ = show_agent_window(
            ctx,
            &agy_agent,
            &labs,
            &AgentStatus::Idle,
            &[],
            &[],
            &stats,
            Some(&agy_quota),
            &[],
            None,
            &mut win_state,
            None,
            &[],
            &[],
            &[],
            &[],
        );
    })
    .join("\n");
    assert!(
        win_texts.contains("Weekly Limit Remaining — 62% used (38% remaining)"),
        "{win_texts}"
    );
    assert!(
        win_texts.contains("Five Hour Limit Remaining — 16% used (84% remaining)"),
        "{win_texts}"
    );
}

#[test]
fn redesigned_agent_window_renders_markdown_tool_timeline_and_all_tabs() {
    let _theme = theme_guard();
    use agent_lab::model::{
        ActivityEntry, ChatMessage, MessageRole, StationKind, ToolCallRecord, ToolCallStatus,
    };
    use agent_lab::ui::markdown::{parse_blocks, parse_inline, InlineSpan, MdBlock};

    // 1. Markdown block & inline parser handles code blocks, lists, headings, and unclosed fences.
    let sample_md = "\
## Summary\n\
Updated `canvas.rs` with **priority** corners and *clean* edges.\n\
\n\
```rust\n\
if dist <= 12.0 { return Some(ResizeEdge::Nw); }\n\
```\n\
\n\
- Corner zone: 12px\n\
- Edge zone: 8px\n\
\n\
> Verified on all zoom levels.\n\
\n\
```bash\n\
cargo test";
    let blocks = parse_blocks(sample_md);
    assert!(blocks
        .iter()
        .any(|b| matches!(b, MdBlock::Heading { level: 2, .. })));
    assert!(blocks
        .iter()
        .any(|b| matches!(b, MdBlock::CodeBlock { lang, .. } if lang == "rust")));
    assert!(blocks.iter().any(
        |b| matches!(b, MdBlock::CodeBlock { lang, code } if lang == "bash" && code == "cargo test")
    ));
    assert!(blocks.iter().any(|b| matches!(b, MdBlock::ListItem { .. })));
    assert!(blocks
        .iter()
        .any(|b| matches!(b, MdBlock::Blockquote { .. })));

    let spans = parse_inline(
        "Use `cargo test` and ``foo `bar` `` for **fast** *checks* ***both*** [1] and [docs](https://example.com)",
    );
    assert!(spans
        .iter()
        .any(|s| matches!(s, InlineSpan::Code(c) if c == "cargo test")));
    assert!(spans
        .iter()
        .any(|s| matches!(s, InlineSpan::Code(c) if c == "foo `bar`")));
    assert!(spans
        .iter()
        .any(|s| matches!(s, InlineSpan::Strong(t) if t == "fast")));
    assert!(spans
        .iter()
        .any(|s| matches!(s, InlineSpan::Emphasis(t) if t == "checks")));
    assert!(spans
        .iter()
        .any(|s| matches!(s, InlineSpan::StrongEmphasis(t) if t == "both")));
    assert!(spans.iter().any(|s| matches!(s, InlineSpan::Link { label, url } if label == "docs" && url == "https://example.com")));

    // 4-backtick fence containing inner 3-backtick fence + H5 heading
    let nested_fence = "##### Deep Heading\n````markdown\n```rust\nfn main() {}\n```\n````";
    let nested_blocks = parse_blocks(nested_fence);
    assert!(nested_blocks
        .iter()
        .any(|b| matches!(b, MdBlock::Heading { level: 5, .. })));
    assert!(nested_blocks.iter().any(|b| matches!(
        b,
        MdBlock::CodeBlock { lang, code } if lang == "markdown" && code.contains("```rust")
    )));

    // 2. Headless render of redesigned AgentWindow with rich chat, tool timeline, and telemetry.
    let ctx = egui::Context::default();
    theme::apply_theme(&ctx, &ThemeConfig::default());

    let lab = Lab::new("Backend Lab", PathBuf::from("/tmp/backend"), [40.0, 40.0]);
    let mut agent = AgentConfig::new(lab.id, "Nova", "Architect", Provider::Agy);
    agent.model = Some("gemini-3.1-pro".to_string());
    agent.session_id = Some("sess-a8f3c190".to_string());

    let mut assistant_msg = ChatMessage::new(agent.id, MessageRole::Assistant, sample_md);
    assistant_msg.streaming = true;
    assistant_msg.tool_calls = vec![
        ToolCallRecord {
            id: "tc1".to_string(),
            name: "edit_file".to_string(),
            summary: "edit_file: src/ui/canvas.rs".to_string(),
            station: StationKind::ToolCode,
            status: ToolCallStatus::Completed,
            started_at: Utc::now() - Duration::seconds(2),
            finished_at: Some(Utc::now() - Duration::seconds(1)),
        },
        ToolCallRecord {
            id: "tc2".to_string(),
            name: "run_command".to_string(),
            summary: "cargo test --test ui_rendering".to_string(),
            station: StationKind::ToolTerminal,
            status: ToolCallStatus::Running,
            started_at: Utc::now() - Duration::seconds(1),
            finished_at: None,
        },
    ];

    let messages = vec![
        ChatMessage::new(agent.id, MessageRole::User, "Refactor resize hit-testing."),
        assistant_msg,
        ChatMessage::new(
            agent.id,
            MessageRole::WorkflowHandoff,
            "Handoff from Scout.",
        ),
        ChatMessage::new(agent.id, MessageRole::System, "Rate limit warning."),
    ];
    let activities = vec![ActivityEntry {
        timestamp: Utc::now(),
        kind: "ToolCode".to_string(),
        detail: "Edited src/ui/canvas.rs".to_string(),
        station: Some(StationKind::ToolCode),
    }];
    let stats = AgentUsageStats::empty(agent.id);
    let labs = vec![lab];
    let status = AgentStatus::NeedsApproval {
        reason: "Write outside workspace".to_string(),
        pending_prompt: "continue".to_string(),
    };

    let mut win_state = AgentWindowState {
        active_tab: AgentTab::Chat,
        ..Default::default()
    };

    let texts = frame_texts(&ctx, |ctx| {
        let _ = show_agent_window(
            ctx,
            &agent,
            &labs,
            &status,
            &messages,
            &activities,
            &stats,
            None,
            &[],
            None,
            &mut win_state,
            None,
            &[],
            &[],
            &[],
            &[],
        );
    })
    .join("\n");

    assert!(texts.contains("Nova"), "{texts}");
    assert!(texts.contains("PERMISSION APPROVAL NEEDED"), "{texts}");
    assert!(texts.contains("BASH"), "{texts}");
    assert!(texts.contains("WORKFLOW HANDOFF"), "{texts}");
    assert!(texts.contains("Copy"), "{texts}");

    // Render single assistant message so the top of the message (tool trace + Rust fence) is visible.
    let single_msg = vec![messages[1].clone()];
    let single_texts = frame_texts(&ctx, |ctx| {
        let _ = show_agent_window(
            ctx,
            &agent,
            &labs,
            &AgentStatus::Idle,
            &single_msg,
            &activities,
            &stats,
            None,
            &[],
            None,
            &mut win_state,
            None,
            &[],
            &[],
            &[],
            &[],
        );
    })
    .join("\n");
    assert!(single_texts.contains("TRACE · 2 tools"), "{single_texts}");
    assert!(single_texts.contains("RUST"), "{single_texts}");
}

#[test]
fn agent_window_size_stays_stable_across_frames_on_all_tabs() {
    let _theme = theme_guard();
    use agent_lab::model::{
        ActivityEntry, ChatMessage, MessageRole, StationKind, ToolCallRecord, ToolCallStatus,
    };

    let lab = Lab::new("Stability Lab", PathBuf::from("/tmp/stab"), [40.0, 40.0]);
    let mut agy_agent = AgentConfig::new(lab.id, "Nova", "Architect", Provider::Agy);
    agy_agent.model = Some("gemini-3.1-pro".to_string());
    let claude_agent = AgentConfig::new(lab.id, "Atlas", "Engineer", Provider::Claude);

    let agy_quota = AgyQuotaSnapshot {
        fetched_at: Utc::now(),
        groups: vec![QuotaGroup {
            name: "Gemini Models".to_string(),
            description: "Gemini".to_string(),
            buckets: vec![QuotaBucket {
                id: "gemini-5h".to_string(),
                name: "Five Hour Limit Remaining".to_string(),
                window: "5h".to_string(),
                remaining_fraction: 0.72,
                reset_time: None,
                description: Some("Refreshes in 2 hours.".to_string()),
            }],
        }],
    };
    let claude_stats = ClaudeUsageSnapshot {
        fetched_at: Utc::now(),
        source: "history.jsonl".to_string(),
        last_computed_date: Some("2026-12-14".to_string()),
        prompts_today: 24,
        sessions_today: 3,
        prompts_7d: 180,
        sessions_7d: 15,
        latest_messages: 24,
        latest_sessions: 3,
        latest_tool_calls: 12,
        total_messages_7d: 180,
        total_tool_calls_7d: 60,
        recent_days: vec![ClaudeDailyActivity {
            date: "2026-12-14".to_string(),
            message_count: 24,
            session_count: 3,
            tool_call_count: 12,
        }],
        rate_limits: vec![ClaudeRateLimitWindow {
            window: "five_hour".to_string(),
            utilization: 0.35,
            resets_at: Some(Utc::now() + Duration::hours(3)),
            status: "allowed".to_string(),
        }],
    };

    let mut msg = ChatMessage::new(
        agy_agent.id,
        MessageRole::Assistant,
        "## Plan\n- Check layout\n```rust\nlet x = 1;\n```",
    );
    msg.tool_calls = vec![ToolCallRecord {
        id: "t1".to_string(),
        name: "read_file".to_string(),
        summary: "read_file: src/ui/agent_window.rs".to_string(),
        station: StationKind::ToolCode,
        status: ToolCallStatus::Completed,
        started_at: Utc::now() - Duration::seconds(2),
        finished_at: Some(Utc::now() - Duration::seconds(1)),
    }];
    let messages = vec![
        ChatMessage::new(agy_agent.id, MessageRole::User, "Audit layout stability."),
        msg,
    ];
    let activities = vec![ActivityEntry {
        timestamp: Utc::now(),
        kind: "ToolCode".to_string(),
        detail: "Checked window bounds".to_string(),
        station: Some(StationKind::ToolCode),
    }];
    let labs = vec![lab];

    let mut comfortable_large = AppSettings::default();
    comfortable_large.density = UiDensity::Comfortable;
    comfortable_large.typography.ui_font_size = 18.0;
    comfortable_large.typography.mono_font_size = 16.0;
    comfortable_large.typography.chat_font_size = 18.0;

    for settings_variant in [AppSettings::default(), comfortable_large] {
        for (agent, msgs) in [
            (&agy_agent, messages.as_slice()),
            (&agy_agent, &[] as &[ChatMessage]),
            (&claude_agent, &[] as &[ChatMessage]),
        ] {
            for tab in [
                AgentTab::Chat,
                AgentTab::Terminal,
                AgentTab::Status,
                AgentTab::Usage,
                AgentTab::Config,
                AgentTab::Memory,
            ] {
                let ctx = egui::Context::default();
                theme::apply_all(&ctx, &ThemeConfig::default(), &settings_variant);
                let mut win_state = AgentWindowState {
                    active_tab: tab,
                    prompt_draft: "line 1\nline 2\nline 3\nline 4\nline 5\nline 6\nline 7\nline 8"
                        .to_string(),
                    ..Default::default()
                };
                let stats = AgentUsageStats::empty(agent.id);
                let win_id = egui::Id::new(("agent_win", agent.id));

                let mut rect_frame5 = None;
                let mut rect_frame20 = None;
                for frame in 0..20 {
                    let raw_input = egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(1400.0, 900.0),
                        )),
                        time: Some(frame as f64 * 0.05),
                        ..Default::default()
                    };
                    let _ = ctx.run(raw_input, |ctx| {
                        let _ = show_agent_window(
                            ctx,
                            agent,
                            &labs,
                            &AgentStatus::Idle,
                            msgs,
                            &activities,
                            &stats,
                            Some(&agy_quota),
                            &[],
                            Some(&claude_stats),
                            &mut win_state,
                            None,
                            &[],
                            &[],
                            &[],
                            &[],
                        );
                    });
                    let cur = ctx.memory(|m| m.area_rect(win_id));
                    if frame == 5 {
                        rect_frame5 = cur;
                    }
                    if frame == 19 {
                        rect_frame20 = cur;
                    }
                }

                let r5 = rect_frame5.expect("window rect on frame 5");
                let r20 = rect_frame20.expect("window rect on frame 20");
                assert!(
                    (r20.width() - r5.width()).abs() < 0.5
                        && (r20.height() - r5.height()).abs() < 0.5,
                    "window size drifted on {:?} {:?} (density={:?}, msgs={}): frame5={:?} -> frame20={:?}",
                    agent.provider,
                    tab,
                    settings_variant.density,
                    msgs.len(),
                    r5.size(),
                    r20.size()
                );
            }
        }
    }

    // Restore global defaults so other parallel tests are unaffected.
    let reset_ctx = egui::Context::default();
    theme::apply_all(&reset_ctx, &ThemeConfig::default(), &AppSettings::default());
}

#[test]
fn memory_tab_renders_empty_and_populated_for_worker_and_overseer() {
    let _theme = theme_guard();
    use agent_lab::model::{MemoryEntry, MemorySource};
    use chrono::Utc;

    let ctx = egui::Context::default();
    let lab = Lab::new("Mem", PathBuf::from("/tmp/mem"), [0.0, 0.0]);
    let lo = AgentConfig::new_lab_overseer(lab.id, Provider::Claude);
    let worker = AgentConfig::new(lab.id, "Forge", "Engineer", Provider::Agy);
    let labs = vec![lab];

    // Empty state: overseer and worker show their respective messages.
    let mut lo_state = AgentWindowState {
        active_tab: AgentTab::Memory,
        ..Default::default()
    };
    let lo_stats = AgentUsageStats::empty(lo.id);
    let lo_empty = frame_texts(&ctx, |ctx| {
        let _ = show_agent_window(
            ctx,
            &lo,
            &labs,
            &AgentStatus::Idle,
            &[],
            &[],
            &lo_stats,
            None,
            &[],
            None,
            &mut lo_state,
            None,
            &[],
            &[],
            &[],
            &[],
        );
    })
    .join("\n");
    assert!(
        lo_empty.contains("No notes yet. This overseer saves durable facts here."),
        "{lo_empty}"
    );
    assert!(lo_empty.contains("auto-remove 45d"), "{lo_empty}");

    let mut w_state = AgentWindowState {
        active_tab: AgentTab::Memory,
        ..Default::default()
    };
    let w_stats = AgentUsageStats::empty(worker.id);
    let w_empty = frame_texts(&ctx, |ctx| {
        let _ = show_agent_window(
            ctx,
            &worker,
            &labs,
            &AgentStatus::Idle,
            &[],
            &[],
            &w_stats,
            None,
            &[],
            None,
            &mut w_state,
            None,
            &[],
            &[],
            &[],
            &[],
        );
    })
    .join("\n");
    assert!(
        w_empty.contains("Workers do not write memories yet."),
        "{w_empty}"
    );
    assert!(
        w_empty.contains("Notes you add here are sent to this agent with each task."),
        "{w_empty}"
    );

    // Populated state: lock badge, source labels, controls.
    let now = Utc::now();
    let entries = vec![
        MemoryEntry {
            id: 1,
            agent_id: lo.id,
            note: "Prefer claude for reviews".into(),
            locked: true,
            source: MemorySource::User,
            created_at: now,
            updated_at: now,
        },
        MemoryEntry {
            id: 2,
            agent_id: lo.id,
            note: "Repo uses cargo test".into(),
            locked: false,
            source: MemorySource::Overseer,
            created_at: now,
            updated_at: now,
        },
    ];
    let lo_pop = frame_texts(&ctx, |ctx| {
        let _ = show_agent_window(
            ctx,
            &lo,
            &labs,
            &AgentStatus::Idle,
            &[],
            &[],
            &lo_stats,
            None,
            &[],
            None,
            &mut lo_state,
            None,
            &[],
            &[],
            &[],
            &entries,
        );
    })
    .join("\n");
    for needle in [
        "LOCKED",
        "you",
        "overseer",
        "Prefer claude for reviews",
        "Repo uses cargo test",
        "Unlock",
        "Lock",
        "Edit",
        "Delete",
    ] {
        assert!(lo_pop.contains(needle), "missing {needle:?} in:\n{lo_pop}");
    }

    // Config tab shows auto-prune toggle for overseers, not workers.
    // Scroll the Config ScrollArea down so sections below the fold are painted.
    let render_config_scrolled = |agent: &AgentConfig,
                                  win_state: &mut AgentWindowState,
                                  stats: &AgentUsageStats,
                                  entries: &[MemoryEntry]|
     -> String {
        let cfg_ctx = egui::Context::default();
        win_state.active_tab = AgentTab::Config;
        let win_id = egui::Id::new(("agent_win", agent.id));
        let mut last_texts = Vec::new();
        for frame in 0..6 {
            let mut events = Vec::new();
            if frame == 2 {
                if let Some(rect) = cfg_ctx.memory(|m| m.area_rect(win_id)) {
                    let center = rect.center();
                    events.push(egui::Event::PointerMoved(center));
                    events.push(egui::Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: egui::vec2(0.0, -500.0),
                        modifiers: egui::Modifiers::NONE,
                    });
                }
            }
            let out = cfg_ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1400.0, 900.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    let _ = show_agent_window(
                        ctx,
                        agent,
                        &labs,
                        &AgentStatus::Idle,
                        &[],
                        &[],
                        stats,
                        None,
                        &[],
                        None,
                        win_state,
                        None,
                        &[],
                        &[],
                        &[],
                        entries,
                    );
                },
            );
            last_texts = rendered_texts(&out.shapes);
        }
        last_texts.join("\n")
    };
    let lo_cfg = render_config_scrolled(&lo, &mut lo_state, &lo_stats, &entries);
    assert!(
        lo_cfg.contains("Automatically remove old memories (45 days)"),
        "{lo_cfg}"
    );

    let w_cfg = render_config_scrolled(&worker, &mut w_state, &w_stats, &[]);
    assert!(
        !w_cfg.contains("Automatically remove old memories"),
        "{w_cfg}"
    );
}

#[test]
fn settings_workspace_tab_renders_sessions_and_tokens_section() {
    let _theme = theme_guard();
    let ctx = egui::Context::default();
    let mut theme_cfg = ThemeConfig::default();
    let mut app_cfg = AppSettings::default();
    theme::apply_all(&ctx, &theme_cfg, &app_cfg);

    let mut panel_state = SettingsPanelState {
        tab: SettingsTab::Workspace,
        ..Default::default()
    };
    let raw_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, 1600.0),
        )),
        ..Default::default()
    };
    let full_output = ctx.run(raw_input, |ctx| {
        let _ = show_settings_panel(
            ctx,
            &mut panel_state,
            &mut theme_cfg,
            &mut app_cfg,
            true,
            true,
        );
    });
    let joined = rendered_texts(&full_output.shapes).join("\n");
    assert!(joined.contains("SESSIONS & TOKENS"), "got: {joined}");
    assert!(joined.contains("Idle session reset"), "got: {joined}");
    assert!(joined.contains("Auto-compact"), "got: {joined}");
    assert!(joined.contains("Max handoff chain depth"), "got: {joined}");
    assert!(joined.contains("BROWSER (CHROME CDP)"), "got: {joined}");
    assert!(
        joined.contains("--remote-debugging-port=4444"),
        "got: {joined}"
    );
    assert!(joined.contains("--user-data-dir="), "got: {joined}");
    assert!(joined.contains("Copy Chrome Command"), "got: {joined}");
    assert!(
        joined.contains("Register browser with agy"),
        "got: {joined}"
    );
    assert!(
        joined.contains("chrome-devtools-mcp@1.17.0"),
        "got: {joined}"
    );
    assert!(!joined.to_lowercase().contains("advisory"), "got: {joined}");

    app_cfg.browser_cdp_host = "0.0.0.0".to_string();
    let bad_output = ctx.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 1600.0),
            )),
            ..Default::default()
        },
        |ctx| {
            let _ = show_settings_panel(
                ctx,
                &mut panel_state,
                &mut theme_cfg,
                &mut app_cfg,
                true,
                true,
            );
        },
    );
    let bad_joined = rendered_texts(&bad_output.shapes).join("\n");
    assert!(bad_joined.contains("loopback"), "got: {bad_joined}");
    assert!(
        !bad_joined.contains("Copy Chrome Command"),
        "got: {bad_joined}"
    );
    assert!(
        !bad_joined.contains("Register browser with agy"),
        "got: {bad_joined}"
    );
}

#[test]
fn canvas_renders_sub_agent_satellites_across_zoom_levels() {
    let _theme = theme_guard();
    let ctx = egui::Context::default();
    theme::apply_theme(&ctx, &ThemeConfig::default());

    let cmd = Lab::new_command_lab(PathBuf::from("/tmp/cmd"), [40.0, 40.0]);
    let eo = AgentConfig::new_env_overseer(cmd.id, Provider::Claude);
    let std_lab = Lab::new("Std Lab", PathBuf::from("/tmp/std"), [640.0, 40.0]);
    let worker = AgentConfig::new(std_lab.id, "Worker", "Eng", Provider::Agy);
    let agents = vec![eo.clone(), worker.clone()];
    let statuses = HashMap::from([
        (eo.id, AgentStatus::Thinking),
        (worker.id, AgentStatus::Thinking),
    ]);

    let mut base_sim = WorldSim::default();
    base_sim.step(0.05, &[cmd.clone(), std_lab.clone()], &agents, &statuses);
    let base_eo_pos = base_sim.agents[&eo.id].local_pos;
    let base_worker_pos = base_sim.agents[&worker.id].local_pos;

    for count in [0usize, 1, 6, 9] {
        let mut sim = WorldSim::default();
        for i in 0..count {
            sim.record_subagent_spawned(
                worker.id,
                format!("w-{i}"),
                format!("Task {i}"),
                "Explore".into(),
                false,
            );
        }
        if count > 0 {
            sim.record_subagent_spawned(
                eo.id,
                "eo-0".into(),
                "git-preflight".into(),
                "Explore".into(),
                false,
            );
        }
        sim.step(0.05, &[cmd.clone(), std_lab.clone()], &agents, &statuses);
        assert_eq!(sim.agents[&eo.id].local_pos, base_eo_pos);
        assert_eq!(sim.agents[&worker.id].local_pos, base_worker_pos);

        for collapsed in [false, true] {
            let mut labs = vec![cmd.clone(), std_lab.clone()];
            labs[1].collapsed = collapsed;
            let mut camera = CanvasCamera::default();
            let mut interaction = CanvasInteraction::default();

            for zoom in [0.35_f32, 0.55, 1.0, 1.5, 2.0] {
                camera.zoom = zoom;
                let raw_input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1400.0, 860.0),
                    )),
                    ..Default::default()
                };
                let full_output = ctx.run(raw_input, |ctx| {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::NONE.fill(theme::palette().bg_canvas))
                        .show(ctx, |ui| {
                            let _ = show_world_canvas(
                                ui,
                                &mut camera,
                                &mut interaction,
                                &mut labs,
                                &agents,
                                &statuses,
                                &[],
                                &[],
                                &[],
                                &sim,
                                &[],
                                CanvasTelemetry::default(),
                            );
                        });
                });

                if count == 9 && !collapsed && (zoom - 1.0).abs() < 0.01 {
                    let texts = rendered_texts(&full_output.shapes);
                    assert!(
                        texts.iter().any(|t| t == "+3"),
                        "expected +3 overflow badge in {texts:?}"
                    );
                }

                let clipped = ctx.tessellate(full_output.shapes, full_output.pixels_per_point);
                assert!(!clipped.is_empty());
                for prim in clipped {
                    assert!(prim.clip_rect.is_finite());
                    if let egui::epaint::Primitive::Mesh(mesh) = prim.primitive {
                        for v in &mesh.vertices {
                            assert!(v.pos.x.is_finite() && v.pos.y.is_finite());
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn agy_active_and_done_fixture_yields_one_satellite_and_one_activity() {
    use agent_lab::runtime::protocol::{parse_stream_json_line, ParsedStreamItem};

    let fixture = include_str!("fixtures/sub_agents/agy_single_subagent.ndjson");
    let mut sim = WorldSim::default();
    let agent_id = uuid::Uuid::new_v4();
    let mut activities = 0usize;

    for line in fixture.lines() {
        for item in parse_stream_json_line(line) {
            if let ParsedStreamItem::SubAgents { spawns, .. } = item {
                for spawn in spawns {
                    if sim
                        .record_subagent_spawned(
                            agent_id,
                            spawn.key,
                            spawn.label,
                            spawn.kind,
                            spawn.background,
                        )
                        .is_none()
                    {
                        activities += 1;
                    }
                }
            }
        }
    }

    assert_eq!(sim.sub_agents[&agent_id].len(), 1);
    assert_eq!(activities, 1);
}

#[test]
fn canvas_renders_fading_finished_sub_agent_satellites() {
    let _theme = theme_guard();
    let ctx = egui::Context::default();
    theme::apply_theme(&ctx, &ThemeConfig::default());

    let lab = Lab::new("Fade Lab", PathBuf::from("/tmp/fade"), [40.0, 40.0]);
    let worker = AgentConfig::new(lab.id, "Worker", "Eng", Provider::Claude);
    let agents = vec![worker.clone()];
    let statuses = HashMap::from([(worker.id, AgentStatus::Thinking)]);

    let mut sim = WorldSim {
        elapsed: 1.0,
        ..Default::default()
    };
    sim.record_subagent_spawned(
        worker.id,
        "f1".into(),
        "Finished task".into(),
        "Explore".into(),
        false,
    );
    sim.record_subagent_spawned(
        worker.id,
        "r1".into(),
        "Running task".into(),
        "Explore".into(),
        false,
    );
    sim.elapsed = 2.0;
    sim.record_tool_finished(worker.id, "f1");
    sim.elapsed = 3.25;
    sim.step(0.05, std::slice::from_ref(&lab), &agents, &statuses);

    let mut labs = vec![lab];
    let mut camera = CanvasCamera {
        zoom: 1.0,
        ..Default::default()
    };
    let mut interaction = CanvasInteraction::default();
    let raw_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1400.0, 860.0),
        )),
        ..Default::default()
    };
    let full_output = ctx.run(raw_input, |ctx| {
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(theme::palette().bg_canvas))
            .show(ctx, |ui| {
                let _ = show_world_canvas(
                    ui,
                    &mut camera,
                    &mut interaction,
                    &mut labs,
                    &agents,
                    &statuses,
                    &[],
                    &[],
                    &[],
                    &sim,
                    &[],
                    CanvasTelemetry::default(),
                );
            });
    });

    let clipped = ctx.tessellate(full_output.shapes, full_output.pixels_per_point);
    assert!(!clipped.is_empty());
    for prim in clipped {
        assert!(prim.clip_rect.is_finite());
        if let egui::epaint::Primitive::Mesh(mesh) = prim.primitive {
            for v in &mesh.vertices {
                assert!(v.pos.x.is_finite() && v.pos.y.is_finite());
            }
        }
    }
}

#[test]
fn canvas_renders_agent_attention_pills_at_normal_and_low_zoom() {
    let _theme = theme_guard();
    use agent_lab::overseer::actions::OverseerAction;
    use agent_lab::overseer::log::{ActionLogEntry, ActionStatus};

    let ctx = egui::Context::default();
    theme::apply_theme(&ctx, &ThemeConfig::default());

    let lab = Lab::new("Attention Lab", PathBuf::from("/tmp/attn"), [40.0, 40.0]);
    let cmd = Lab::new_command_lab(PathBuf::from("/tmp/cmd"), [560.0, 40.0]);
    let lo = AgentConfig::new_lab_overseer(lab.id, Provider::Claude);
    let approval_worker = AgentConfig::new(lab.id, "Approver", "Eng", Provider::Claude);
    let error_worker = AgentConfig::new(lab.id, "Faulted", "Eng", Provider::Agy);
    let eo = AgentConfig::new_env_overseer(cmd.id, Provider::Claude);

    let agents = vec![
        lo.clone(),
        approval_worker.clone(),
        error_worker.clone(),
        eo.clone(),
    ];
    let statuses = HashMap::from([
        (lo.id, AgentStatus::Idle),
        (
            approval_worker.id,
            AgentStatus::NeedsApproval {
                reason: "needs shell".into(),
                pending_prompt: "run".into(),
            },
        ),
        (error_worker.id, AgentStatus::Error("cli exited 1".into())),
        (eo.id, AgentStatus::Thinking),
    ]);

    let action_log = vec![
        ActionLogEntry::new(
            lo.id,
            OverseerAction::DeleteLab {
                lab: "Old Lab".into(),
            },
            ActionStatus::Pending("deletes Lab".into()),
            &[],
        ),
        ActionLogEntry::new(
            lo.id,
            OverseerAction::SetScheduler { enabled: true },
            ActionStatus::Applied("ok".into()),
            &[],
        ),
        ActionLogEntry::new(
            eo.id,
            OverseerAction::DeleteLab {
                lab: "Another Lab".into(),
            },
            ActionStatus::Pending("deletes Lab".into()),
            &[],
        ),
        ActionLogEntry::new(
            eo.id,
            OverseerAction::DeleteLab {
                lab: "Third Lab".into(),
            },
            ActionStatus::Pending("deletes Lab".into()),
            &[],
        ),
    ];

    let mut labs = vec![lab, cmd];
    let mut sim = WorldSim::default();
    sim.step(0.05, &labs, &agents, &statuses);

    for zoom in [1.0_f32, 0.42_f32] {
        let mut camera = CanvasCamera {
            zoom,
            ..Default::default()
        };
        let mut interaction = CanvasInteraction::default();
        let raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1400.0, 860.0),
            )),
            ..Default::default()
        };
        let full_output = ctx.run(raw_input, |ctx| {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE.fill(theme::palette().bg_canvas))
                .show(ctx, |ui| {
                    let _ = show_world_canvas(
                        ui,
                        &mut camera,
                        &mut interaction,
                        &mut labs,
                        &agents,
                        &statuses,
                        &[],
                        &[],
                        &[],
                        &sim,
                        &[],
                        CanvasTelemetry {
                            action_log: &action_log,
                            ..Default::default()
                        },
                    );
                });
        });

        let texts = rendered_texts(&full_output.shapes);
        assert!(
            texts.iter().any(|t| t == "Needs Approval"),
            "missing 'Needs Approval' at zoom {zoom}: {texts:?}"
        );
        assert!(
            texts.iter().any(|t| t == "Error"),
            "missing 'Error' at zoom {zoom}: {texts:?}"
        );
        assert!(
            texts.iter().any(|t| t == "1 to approve"),
            "missing '1 to approve' at zoom {zoom}: {texts:?}"
        );
        assert!(
            !texts.iter().any(|t| t == "2 to approve"),
            "busy overseer should keep busy pill, not '2 to approve', at zoom {zoom}: {texts:?}"
        );
        if zoom >= 0.55 {
            assert!(
                texts.iter().any(|t| t == "Thinking..."),
                "missing 'Thinking...' at zoom {zoom}: {texts:?}"
            );
        } else {
            assert!(
                !texts.iter().any(|t| t == "Thinking..."),
                "busy pill should hide below 0.55 zoom: {texts:?}"
            );
        }

        let clipped = ctx.tessellate(full_output.shapes, full_output.pixels_per_point);
        assert!(!clipped.is_empty());
        for prim in clipped {
            assert!(prim.clip_rect.is_finite());
            if let egui::epaint::Primitive::Mesh(mesh) = prim.primitive {
                for v in &mesh.vertices {
                    assert!(v.pos.x.is_finite() && v.pos.y.is_finite());
                }
            }
        }
    }
}

#[test]
fn agent_config_tab_renders_browser_access_and_attach_warning_and_tool_bay_has_browser() {
    use agent_lab::model::{BrowserAccess, StationKind};
    use agent_lab::sim::compute_lab_stations;

    let _theme = theme_guard();
    let lab = Lab::new("Browser Lab", PathBuf::from("/tmp/blab"), [40.0, 40.0]);
    let mut agent = AgentConfig::new(lab.id, "Surf", "Researcher", Provider::Agy);
    let labs = vec![lab.clone()];

    let stations = compute_lab_stations(&lab, &[&agent], &[], &[], &[]);
    assert!(
        stations
            .iter()
            .any(|s| s.kind == StationKind::ToolBrowser && s.label == "BROWSER"),
        "ToolBrowser must appear in the Lab tool bay"
    );

    let render_config = |a: &AgentConfig| -> String {
        let cfg_ctx = egui::Context::default();
        theme::apply_all(&cfg_ctx, &ThemeConfig::default(), &AppSettings::default());
        let mut win_state = AgentWindowState {
            active_tab: AgentTab::Config,
            ..Default::default()
        };
        let stats = AgentUsageStats::empty(a.id);
        let win_id = egui::Id::new(("agent_win", a.id));
        let mut last_texts = Vec::new();
        for frame in 0..6 {
            let mut events = Vec::new();
            if frame == 2 {
                if let Some(rect) = cfg_ctx.memory(|m| m.area_rect(win_id)) {
                    let center = rect.center();
                    events.push(egui::Event::PointerMoved(center));
                    events.push(egui::Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: egui::vec2(0.0, -500.0),
                        modifiers: egui::Modifiers::NONE,
                    });
                }
            }
            let out = cfg_ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1400.0, 900.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    let _ = show_agent_window(
                        ctx,
                        a,
                        &labs,
                        &AgentStatus::Idle,
                        &[],
                        &[],
                        &stats,
                        None,
                        &[],
                        None,
                        &mut win_state,
                        None,
                        &[],
                        &[],
                        &[],
                        &[],
                    );
                },
            );
            last_texts = rendered_texts(&out.shapes);
        }
        last_texts.join("\n")
    };

    let off_text = render_config(&agent);
    assert!(off_text.contains("Browser Access:"), "{off_text}");
    assert!(
        !off_text.contains("This agent can act in your logged-in Chrome profile."),
        "{off_text}"
    );
    assert!(!off_text.to_lowercase().contains("advisory"), "{off_text}");

    agent.browser_access = BrowserAccess::Attach;
    let attach_text = render_config(&agent);
    assert!(attach_text.contains("Browser Access:"), "{attach_text}");
    assert!(
        attach_text.contains("This agent can act in your logged-in Chrome profile."),
        "{attach_text}"
    );
}

#[test]
fn browser_watch_tab_renders_disconnected_connected_paused_closed_and_action_log() {
    use agent_lab::model::{ActivityEntry, BrowserAccess, StationKind};
    use agent_lab::runtime::cdp::{BrowserConnectionStatus, BrowserTarget};
    use chrono::Utc;
    use std::sync::Arc;

    let _theme = theme_guard();
    let lab = Lab::new("Watch Lab", PathBuf::from("/tmp/wlab"), [40.0, 40.0]);
    let mut agent = AgentConfig::new(lab.id, "Watcher", "Researcher", Provider::Claude);
    let labs = vec![lab];
    let stats = AgentUsageStats::empty(agent.id);

    let ctx_off = egui::Context::default();
    theme::apply_all(&ctx_off, &ThemeConfig::default(), &AppSettings::default());
    let mut off_state = AgentWindowState {
        active_tab: AgentTab::Browser,
        ..Default::default()
    };
    let off_text = frame_texts(&ctx_off, |ctx| {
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
            &mut off_state,
            None,
            &[],
            &[],
            &[],
            &[],
        );
    })
    .join("\n");
    assert_eq!(off_state.active_tab, AgentTab::Chat);
    assert!(!off_text.contains("VIEW-ONLY"), "{off_text}");

    agent.browser_access = BrowserAccess::Attach;
    let activities = vec![
        ActivityEntry {
            timestamp: Utc::now(),
            kind: "TOOL".into(),
            detail: "read_file -> CODE".into(),
            station: Some(StationKind::ToolCode),
        },
        ActivityEntry {
            timestamp: Utc::now(),
            kind: "TOOL".into(),
            detail: "navigate_page -> BROWSER".into(),
            station: Some(StationKind::ToolBrowser),
        },
    ];

    let ctx = egui::Context::default();
    theme::apply_all(&ctx, &ThemeConfig::default(), &AppSettings::default());
    let mut win_state = AgentWindowState {
        active_tab: AgentTab::Browser,
        ..Default::default()
    };
    win_state.browser.status = BrowserConnectionStatus::Disconnected {
        reason: "Chrome not reachable at 127.0.0.1:9222".into(),
    };
    win_state.browser.launch_command = Ok(
        "google-chrome --remote-debugging-address=127.0.0.1 --remote-debugging-port=9222 --user-data-dir='/tmp/profile'".into(),
    );

    let disc_text = frame_texts(&ctx, |ctx| {
        let _ = show_agent_window(
            ctx,
            &agent,
            &labs,
            &AgentStatus::Idle,
            &[],
            &activities,
            &stats,
            None,
            &[],
            None,
            &mut win_state,
            None,
            &[],
            &[],
            &[],
            &[],
        );
    })
    .join("\n");
    assert!(disc_text.contains("VIEW-ONLY"), "{disc_text}");
    assert!(
        disc_text.contains("Chrome CDP not connected"),
        "{disc_text}"
    );
    assert!(disc_text.contains("--user-data-dir="), "{disc_text}");
    assert!(
        disc_text.contains("navigate_page -> BROWSER"),
        "{disc_text}"
    );
    assert!(!disc_text.contains("read_file -> CODE"), "{disc_text}");

    win_state.browser.status = BrowserConnectionStatus::Connected {
        endpoint: "127.0.0.1:9222".into(),
    };
    win_state.browser.targets = vec![BrowserTarget {
        target_id: "t1".into(),
        title: "Docs Home".into(),
        url: "https://docs.example.test".into(),
    }];
    win_state.browser.selected_target_id = Some("t1".into());
    win_state.browser.pending_image = Some(Arc::new(egui::ColorImage::from_rgba_unmultiplied(
        [2, 2],
        &[255; 16],
    )));

    let conn_out = ctx.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1400.0, 900.0),
            )),
            ..Default::default()
        },
        |ctx| {
            let _ = show_agent_window(
                ctx,
                &agent,
                &labs,
                &AgentStatus::Idle,
                &[],
                &activities,
                &stats,
                None,
                &[],
                None,
                &mut win_state,
                None,
                &[],
                &[],
                &[],
                &[],
            );
        },
    );
    let conn_text = rendered_texts(&conn_out.shapes).join("\n");
    assert!(win_state.browser.texture.is_some());
    assert!(win_state.browser.pending_image.is_none());
    assert!(conn_text.contains("Docs Home"), "{conn_text}");
    assert!(
        conn_text.contains("https://docs.example.test"),
        "{conn_text}"
    );
    assert!(conn_text.contains("Pause"), "{conn_text}");
    assert!(conn_text.contains("Follow agent"), "{conn_text}");

    win_state.browser.paused = true;
    win_state.browser.last_error = Some("Watched tab was closed.".into());
    let paused_text = frame_texts(&ctx, |ctx| {
        let _ = show_agent_window(
            ctx,
            &agent,
            &labs,
            &AgentStatus::Idle,
            &[],
            &activities,
            &stats,
            None,
            &[],
            None,
            &mut win_state,
            None,
            &[],
            &[],
            &[],
            &[],
        );
    })
    .join("\n");
    assert!(paused_text.contains("PAUSED"), "{paused_text}");
    assert!(paused_text.contains("Resume"), "{paused_text}");
    assert!(
        paused_text.contains("Watched tab was closed."),
        "{paused_text}"
    );

    win_state.browser.active_watcher_owner = Some("Scout".into());
    let inactive_text = frame_texts(&ctx, |ctx| {
        let _ = show_agent_window(
            ctx,
            &agent,
            &labs,
            &AgentStatus::Idle,
            &[],
            &activities,
            &stats,
            None,
            &[],
            None,
            &mut win_state,
            None,
            &[],
            &[],
            &[],
            &[],
        );
    })
    .join("\n");
    assert!(
        inactive_text.contains("Live watch is active in Scout's Browser tab"),
        "{inactive_text}"
    );
    assert!(
        inactive_text.contains("Switch live watch here"),
        "{inactive_text}"
    );
    assert!(
        inactive_text.contains("navigate_page -> BROWSER"),
        "{inactive_text}"
    );
}

fn make_test_avatar_image(rgba: [u8; 4]) -> agent_lab::model::AvatarImage {
    use image::codecs::png::PngEncoder;
    use image::{ExtendedColorType, ImageEncoder, Rgba, RgbaImage};
    let img = RgbaImage::from_pixel(16, 16, Rgba(rgba));
    let mut bytes = Vec::new();
    PngEncoder::new(&mut bytes)
        .write_image(img.as_raw(), 16, 16, ExtendedColorType::Rgba8)
        .unwrap();
    agent_lab::model::AvatarImage::import(&bytes).unwrap()
}

#[test]
fn config_tab_and_add_agent_dialog_render_custom_color_and_image_controls() {
    let _theme = theme_guard();
    let lab = Lab::new("Avatar Lab", PathBuf::from("/tmp/avatar-lab"), [0.0, 0.0]);
    let labs = vec![lab.clone()];
    let mut agent = AgentConfig::new(lab.id, "Pixel", "Engineer", Provider::Agy);
    agent.avatar_color = [12, 34, 56];

    let ctx = egui::Context::default();
    let mut win_state = AgentWindowState {
        active_tab: AgentTab::Config,
        ..Default::default()
    };
    let stats = AgentUsageStats::empty(agent.id);

    let no_img_text = frame_texts(&ctx, |ctx| {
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
            &mut win_state,
            None,
            &[],
            &[],
            &[],
            &[],
        );
    })
    .join("\n");
    assert!(no_img_text.contains("Custom"), "{no_img_text}");
    assert!(no_img_text.contains("Upload Image"), "{no_img_text}");
    assert!(!no_img_text.contains("Remove Image"), "{no_img_text}");

    let img = make_test_avatar_image([80, 190, 240, 255]);
    let mut agent_with_img = agent.clone();
    agent_with_img.avatar_image = Some(img.clone());
    assert!(agent_lab::ui::agent_window::is_config_dirty(
        &agent,
        &agent_with_img
    ));
    assert!(!agent_lab::ui::agent_window::is_config_dirty(
        &agent_with_img,
        &agent_with_img
    ));

    let merged =
        agent_lab::app::merge_saved_agent(&agent, agent_with_img.clone(), Some(&agent), &labs);
    assert_eq!(merged.avatar_image, Some(img.clone()));

    let mut win_state_img = AgentWindowState {
        active_tab: AgentTab::Config,
        ..Default::default()
    };
    let with_img_text = frame_texts(&ctx, |ctx| {
        let _ = show_agent_window(
            ctx,
            &agent_with_img,
            &labs,
            &AgentStatus::Idle,
            &[],
            &[],
            &stats,
            None,
            &[],
            None,
            &mut win_state_img,
            None,
            &[],
            &[],
            &[],
            &[],
        );
    })
    .join("\n");
    assert!(with_img_text.contains("Upload Image"), "{with_img_text}");
    assert!(with_img_text.contains("Remove Image"), "{with_img_text}");
    assert!(
        with_img_text.contains("Image overrides shape and color"),
        "{with_img_text}"
    );

    let mut add_state = agent_lab::ui::lab_dialog::AddAgentDialogState::new(lab.id);
    add_state.agent.avatar_color = [99, 44, 188];
    let add_text = frame_texts(&ctx, |ctx| {
        let _ = agent_lab::ui::lab_dialog::show_add_agent_dialog(
            ctx,
            &mut add_state,
            &labs,
            &[],
            &[],
            &[],
        );
    })
    .join("\n");
    assert!(add_text.contains("Custom"), "{add_text}");
    assert!(add_text.contains("Upload Image"), "{add_text}");
}

#[test]
fn add_agent_provider_switch_preserves_custom_avatar_and_updates_untouched_defaults() {
    let lab_id = uuid::Uuid::new_v4();
    let mut untouched = AgentConfig::new(lab_id, "Default", "Engineer", Provider::Agy);
    untouched.model = Some("some-model".to_string());
    agent_lab::ui::lab_dialog::apply_provider_switch(
        &mut untouched,
        Provider::Agy,
        Provider::Claude,
    );
    assert_eq!(untouched.provider, Provider::Claude);
    assert_eq!(untouched.model, None);
    assert_eq!(untouched.avatar_color, Provider::Claude.default_avatar().0);
    assert_eq!(untouched.avatar_shape, Provider::Claude.default_avatar().1);

    let img = make_test_avatar_image([200, 100, 50, 255]);
    let mut custom = AgentConfig::new(lab_id, "Custom", "Engineer", Provider::Agy);
    custom.avatar_color = [10, 20, 30];
    custom.avatar_shape = agent_lab::model::AvatarShape::Diamond;
    custom.avatar_image = Some(img.clone());
    agent_lab::ui::lab_dialog::apply_provider_switch(&mut custom, Provider::Agy, Provider::Claude);
    assert_eq!(custom.provider, Provider::Claude);
    assert_eq!(custom.avatar_color, [10, 20, 30]);
    assert_eq!(custom.avatar_shape, agent_lab::model::AvatarShape::Diamond);
    assert_eq!(custom.avatar_image, Some(img));
}

#[test]
fn canvas_and_window_render_image_overseer_and_corrupt_avatar_across_zooms() {
    let _theme = theme_guard();
    let lab = Lab::new("Visual Lab", PathBuf::from("/tmp/vis-lab"), [0.0, 0.0]);
    let img = make_test_avatar_image([60, 210, 140, 255]);

    let mut overseer = AgentConfig::new_lab_overseer(lab.id, Provider::Claude);
    overseer.avatar_image = Some(img.clone());

    let mut corrupt = AgentConfig::new(lab.id, "Corrupt", "Worker", Provider::Agy);
    corrupt.avatar_image = Some(agent_lab::model::AvatarImage::from_png(vec![1, 2, 3, 4]));

    let mut dark_agent = AgentConfig::new(lab.id, "Dark", "Worker", Provider::Agy);
    dark_agent.avatar_color = [0, 0, 0];

    let mut labs = vec![lab.clone()];
    let agents = vec![overseer.clone(), corrupt.clone(), dark_agent];
    let statuses = HashMap::new();
    let mut sim = WorldSim::default();
    sim.step(0.05, &labs, &agents, &statuses);

    let ctx = egui::Context::default();
    let mut interaction = CanvasInteraction::default();
    let stats = AgentUsageStats::empty(overseer.id);
    let mut win_state = AgentWindowState {
        active_tab: AgentTab::Chat,
        ..Default::default()
    };
    let mut corrupt_cfg_state = AgentWindowState {
        active_tab: AgentTab::Config,
        ..Default::default()
    };
    let msgs = vec![agent_lab::model::ChatMessage::new(
        overseer.id,
        agent_lab::model::MessageRole::Assistant,
        "Hello from image avatar",
    )];

    for zoom in [0.35_f32, 1.0_f32, 2.0_f32] {
        let mut camera = CanvasCamera {
            pan: egui::Vec2::ZERO,
            zoom,
        };
        let out = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1400.0, 900.0),
                )),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        let _ = show_world_canvas(
                            ui,
                            &mut camera,
                            &mut interaction,
                            &mut labs,
                            &agents,
                            &statuses,
                            &[],
                            &[],
                            &[],
                            &sim,
                            &[],
                            CanvasTelemetry::default(),
                        );
                    });
                let _ = show_agent_window(
                    ctx,
                    &overseer,
                    &labs,
                    &AgentStatus::Idle,
                    &msgs,
                    &[],
                    &stats,
                    None,
                    &[],
                    None,
                    &mut win_state,
                    None,
                    &[],
                    &[],
                    &[],
                    &[],
                );
                let _ = show_agent_window(
                    ctx,
                    &corrupt,
                    &labs,
                    &AgentStatus::Idle,
                    &[],
                    &[],
                    &stats,
                    None,
                    &[],
                    None,
                    &mut corrupt_cfg_state,
                    None,
                    &[],
                    &[],
                    &[],
                    &[],
                );
            },
        );
        for prim in ctx.tessellate(out.shapes.clone(), out.pixels_per_point) {
            assert!(prim.clip_rect.is_finite());
        }

        if (zoom - 1.0).abs() < 1e-4 {
            let mut has_textured_rect = false;
            let mut has_amber_crown = false;
            let mut has_amber_ring = false;
            let amber = theme::rgb(agent_lab::model::COMMAND_LAB_ACCENT);
            fn inspect(
                shape: &egui::Shape,
                amber: egui::Color32,
                has_tex: &mut bool,
                has_crown: &mut bool,
                has_ring: &mut bool,
            ) {
                match shape {
                    egui::Shape::Rect(r) if r.fill_texture_id() != egui::TextureId::default() => {
                        *has_tex = true;
                    }
                    egui::Shape::Path(p)
                        if p.closed
                            && p.stroke.color == eframe::epaint::ColorMode::Solid(amber) =>
                    {
                        *has_crown = true;
                    }
                    egui::Shape::Circle(c) if c.stroke.color == amber => {
                        *has_ring = true;
                    }
                    egui::Shape::Vec(v) => {
                        for s in v {
                            inspect(s, amber, has_tex, has_crown, has_ring);
                        }
                    }
                    _ => {}
                }
            }
            for cs in &out.shapes {
                inspect(
                    &cs.shape,
                    amber,
                    &mut has_textured_rect,
                    &mut has_amber_crown,
                    &mut has_amber_ring,
                );
            }
            assert!(has_textured_rect, "expected textured avatar rect");
            assert!(has_amber_crown, "expected overseer crown over image avatar");
            assert!(
                has_amber_ring,
                "expected overseer amber ring over image avatar"
            );
            let texts = rendered_texts(&out.shapes).join("\n");
            assert!(texts.contains('C'), "expected Claude provider badge");
            assert!(
                texts.contains("Stored image could not be decoded"),
                "expected decode warning for corrupt blob: {texts}"
            );
        }
    }
}

#[test]
fn image_picker_window_width_stays_constant_across_frames_and_densities() {
    let _theme = theme_guard();
    use agent_lab::ui::image_picker::{show_image_picker, ImagePickerState};
    use uuid::Uuid;

    let root = std::env::temp_dir().join(format!("agent-lab-picker-width-{}", Uuid::new_v4()));
    let long_dir = root
        .join("a_very_long_directory_segment_to_exceed_default_window_width_one")
        .join("another_very_long_directory_segment_to_exceed_default_window_width_two")
        .join("third_very_long_directory_segment_for_deep_path_truncation_check");
    std::fs::create_dir_all(&long_dir).unwrap();
    let long_subdir = long_dir.join(format!("subdir_{}", "d".repeat(120)));
    std::fs::create_dir_all(&long_subdir).unwrap();
    let long_file = long_dir.join(format!("avatar_{}.png", "f".repeat(120)));
    std::fs::write(&long_file, b"not-opened").unwrap();

    for (case_name, dir) in [
        ("short_dir", root.clone()),
        ("long_dir_and_names", long_dir.clone()),
    ] {
        for density in UiDensity::all() {
            let ctx = egui::Context::default();
            let settings = AppSettings {
                density,
                ..Default::default()
            };
            theme::apply_all(&ctx, &ThemeConfig::default(), &settings);

            let win_id = egui::Id::new(("test_image_picker", density.label(), case_name));
            let mut state = ImagePickerState::in_dir(dir.clone());
            if case_name == "long_dir_and_names" {
                state.path_input = long_file.display().to_string();
                state.error = Some(format!("Could not open file: {}", long_file.display()));
            }
            let mut picker = Some(state);
            let mut widths = Vec::new();

            for frame in 0..20 {
                let raw_input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1400.0, 900.0),
                    )),
                    time: Some(frame as f64 * 0.016),
                    ..Default::default()
                };
                let _ = ctx.run(raw_input, |ctx| {
                    let _ = show_image_picker(ctx, win_id, &mut picker);
                });
                let rect = ctx
                    .memory(|m| m.area_rect(win_id))
                    .expect("image picker window should have an area rect");
                widths.push(rect.width());
            }

            let settled = widths[2];
            assert!(
                settled <= 600.0,
                "density={density:?} case={case_name}: window width inflated to {settled:.1} (widths={widths:?})"
            );
            for (i, &w) in widths.iter().enumerate().skip(2) {
                assert!(
                    (w - settled).abs() < 1.0,
                    "density={density:?} case={case_name}: width drifted on frame {i} from {settled:.1} to {w:.1} (widths={widths:?})"
                );
            }

            let before_rect = ctx.memory(|m| m.area_rect(win_id)).unwrap();
            let corner = before_rect.right_bottom() - egui::vec2(4.0, 4.0);
            let drag_to = corner + egui::vec2(140.0, 0.0);
            let resize_events: [Vec<egui::Event>; 5] = [
                vec![egui::Event::PointerMoved(corner)],
                vec![egui::Event::PointerButton {
                    pos: corner,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                }],
                vec![egui::Event::PointerMoved(drag_to)],
                vec![egui::Event::PointerButton {
                    pos: drag_to,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                vec![],
            ];
            for (step, events) in resize_events.into_iter().enumerate() {
                let raw_input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1400.0, 900.0),
                    )),
                    time: Some((20 + step) as f64 * 0.016),
                    events,
                    ..Default::default()
                };
                let _ = ctx.run(raw_input, |ctx| {
                    let _ = show_image_picker(ctx, win_id, &mut picker);
                });
            }
            let resized_w = ctx.memory(|m| m.area_rect(win_id)).unwrap().width();
            assert!(
                resized_w > settled + 80.0,
                "density={density:?} case={case_name}: expected manual resize to widen window from {settled:.1}, got {resized_w:.1}"
            );
            for frame in 25..35 {
                let raw_input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1400.0, 900.0),
                    )),
                    time: Some(frame as f64 * 0.016),
                    ..Default::default()
                };
                let _ = ctx.run(raw_input, |ctx| {
                    let _ = show_image_picker(ctx, win_id, &mut picker);
                });
                let w = ctx.memory(|m| m.area_rect(win_id)).unwrap().width();
                assert!(
                    (w - resized_w).abs() < 1.0,
                    "density={density:?} case={case_name}: width drifted after manual resize on frame {frame} from {resized_w:.1} to {w:.1}"
                );
            }
        }
    }

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn image_picker_window_resizes_vertically_from_top_and_bottom_edges_without_drift() {
    let _theme = theme_guard();
    use agent_lab::ui::image_picker::{show_image_picker, ImagePickerState};
    use uuid::Uuid;

    let root = std::env::temp_dir().join(format!("agent-lab-picker-vres-{}", Uuid::new_v4()));
    let empty_dir = root.join("empty");
    let long_dir = root.join("long");
    std::fs::create_dir_all(&empty_dir).unwrap();
    std::fs::create_dir_all(&long_dir).unwrap();
    for i in 0..30 {
        std::fs::write(long_dir.join(format!("avatar_{i:02}.png")), b"x").unwrap();
    }

    let step_frame = |ctx: &egui::Context,
                      win_id: egui::Id,
                      picker: &mut Option<ImagePickerState>,
                      time: &mut f64,
                      events: Vec<egui::Event>|
     -> egui::Rect {
        *time += 0.016;
        let raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1400.0, 900.0),
            )),
            time: Some(*time),
            events,
            ..Default::default()
        };
        let _ = ctx.run(raw_input, |ctx| {
            let _ = show_image_picker(ctx, win_id, picker);
        });
        ctx.memory(|m| m.area_rect(win_id))
            .expect("image picker window should have an area rect")
    };

    let drag = |ctx: &egui::Context,
                win_id: egui::Id,
                picker: &mut Option<ImagePickerState>,
                time: &mut f64,
                from: egui::Pos2,
                to: egui::Pos2|
     -> egui::Rect {
        let seq = [
            vec![egui::Event::PointerMoved(from)],
            vec![egui::Event::PointerButton {
                pos: from,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
            vec![egui::Event::PointerMoved(to)],
            vec![egui::Event::PointerButton {
                pos: to,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            vec![],
        ];
        let mut last = egui::Rect::NOTHING;
        for ev in seq {
            last = step_frame(ctx, win_id, picker, time, ev);
        }
        last
    };

    for density in UiDensity::all() {
        for (list_name, dir) in [("empty", &empty_dir), ("long_listing", &long_dir)] {
            for has_error in [false, true] {
                let ctx = egui::Context::default();
                let settings = AppSettings {
                    density,
                    ..Default::default()
                };
                theme::apply_all(&ctx, &ThemeConfig::default(), &settings);

                let win_id =
                    egui::Id::new(("test_picker_vres", density.label(), list_name, has_error));
                let mut state = ImagePickerState::in_dir(dir.clone());
                if has_error {
                    state.error = Some(
                        "Could not open file: permission denied reading avatar image.".to_string(),
                    );
                }
                let mut picker = Some(state);
                let mut time = 0.0_f64;

                let mut rects = Vec::new();
                for _ in 0..10 {
                    rects.push(step_frame(&ctx, win_id, &mut picker, &mut time, vec![]));
                }
                let settled = rects[2];
                for (i, r) in rects.iter().enumerate().skip(2) {
                    assert!(
                        (r.width() - settled.width()).abs() < 1.0
                            && (r.height() - settled.height()).abs() < 1.0,
                        "density={density:?} list={list_name} err={has_error}: idle drift on frame {i}: settled={settled:?} cur={r:?}"
                    );
                }

                let bottom_mid = egui::pos2(settled.center().x, settled.bottom());
                let taller = drag(
                    &ctx,
                    win_id,
                    &mut picker,
                    &mut time,
                    bottom_mid,
                    bottom_mid + egui::vec2(0.0, 120.0),
                );
                assert!(
                    taller.height() > settled.height() + 60.0,
                    "density={density:?} list={list_name} err={has_error}: dragging bottom edge down did not grow height: before={:.1}, after={:.1}",
                    settled.height(),
                    taller.height()
                );

                let top_mid = egui::pos2(taller.center().x, taller.top());
                let top_shrunk = drag(
                    &ctx,
                    win_id,
                    &mut picker,
                    &mut time,
                    top_mid,
                    top_mid + egui::vec2(0.0, 80.0),
                );
                assert!(
                    top_shrunk.height() < taller.height() - 40.0,
                    "density={density:?} list={list_name} err={has_error}: dragging top edge down did not shrink height (likely moved window instead): before={taller:?}, after={top_shrunk:?}"
                );
                assert!(
                    (top_shrunk.bottom() - taller.bottom()).abs() < 4.0,
                    "density={density:?} list={list_name} err={has_error}: dragging top edge moved bottom edge: before={taller:?}, after={top_shrunk:?}"
                );

                let top_mid2 = egui::pos2(top_shrunk.center().x, top_shrunk.top());
                let top_grown = drag(
                    &ctx,
                    win_id,
                    &mut picker,
                    &mut time,
                    top_mid2,
                    top_mid2 - egui::vec2(0.0, 70.0),
                );
                assert!(
                    top_grown.height() > top_shrunk.height() + 40.0,
                    "density={density:?} list={list_name} err={has_error}: dragging top edge up did not grow height: before={top_shrunk:?}, after={top_grown:?}"
                );
                assert!(
                    (top_grown.bottom() - top_shrunk.bottom()).abs() < 4.0,
                    "density={density:?} list={list_name} err={has_error}: dragging top edge up moved bottom edge: before={top_shrunk:?}, after={top_grown:?}"
                );

                let bottom_mid2 = egui::pos2(top_grown.center().x, top_grown.bottom());
                let bottom_shrunk = drag(
                    &ctx,
                    win_id,
                    &mut picker,
                    &mut time,
                    bottom_mid2,
                    bottom_mid2 - egui::vec2(0.0, 140.0),
                );
                assert!(
                    bottom_shrunk.height() < top_grown.height() - 80.0,
                    "density={density:?} list={list_name} err={has_error}: dragging bottom edge up did not shrink height: before={:.1}, after={:.1}",
                    top_grown.height(),
                    bottom_shrunk.height()
                );

                for frame in 0..10 {
                    let r = step_frame(&ctx, win_id, &mut picker, &mut time, vec![]);
                    assert!(
                        (r.width() - bottom_shrunk.width()).abs() < 1.0
                            && (r.height() - bottom_shrunk.height()).abs() < 1.0,
                        "density={density:?} list={list_name} err={has_error}: post-resize drift on frame {frame}: base={bottom_shrunk:?} cur={r:?}"
                    );
                }
            }
        }
    }

    let _ = std::fs::remove_dir_all(&root);
}

fn remote_tab_texts(status: RemoteStatus, app_cfg: &mut AppSettings) -> String {
    let panel_state = SettingsPanelState {
        remote_status: status,
        ..Default::default()
    };
    remote_panel_texts(panel_state, app_cfg)
}

fn remote_panel_texts(mut panel_state: SettingsPanelState, app_cfg: &mut AppSettings) -> String {
    let ctx = egui::Context::default();
    let mut theme_cfg = ThemeConfig::default();
    theme::apply_all(&ctx, &theme_cfg, app_cfg);
    panel_state.tab = SettingsTab::Remote;
    let output = ctx.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 900.0),
            )),
            ..Default::default()
        },
        |ctx| {
            let actions =
                show_settings_panel(ctx, &mut panel_state, &mut theme_cfg, app_cfg, false, false);
            assert!(actions.is_empty(), "got: {actions:?}");
        },
    );
    rendered_texts(&output.shapes).join("\n")
}

#[test]
fn remote_settings_tab_shows_switch_port_and_server_status() {
    let _theme = theme_guard();
    let mut app_cfg = AppSettings::default();

    let off = remote_tab_texts(RemoteStatus::Off, &mut app_cfg);
    assert!(off.contains("REMOTE ACCESS"), "got: {off}");
    assert!(off.contains("47600"), "got: {off}");
    assert!(off.contains("Apply"), "got: {off}");
    assert!(off.contains("Off. No port is open."), "got: {off}");

    app_cfg.remote_enabled = true;
    let running = remote_tab_texts(RemoteStatus::Running(47600), &mut app_cfg);
    assert!(
        running.contains("Running on http://127.0.0.1:47600"),
        "got: {running}"
    );

    let failed = remote_tab_texts(
        RemoteStatus::Failed("Port 47600 is already in use".to_string()),
        &mut app_cfg,
    );
    assert!(
        failed.contains("Port 47600 is already in use"),
        "got: {failed}"
    );
}

#[test]
fn unapplied_remote_port_is_forgotten_on_reset_and_close() {
    let _theme = theme_guard();
    for button in ["Reset All Defaults", "Done"] {
        let ctx = egui::Context::default();
        let mut theme_cfg = ThemeConfig::default();
        let mut app_cfg = AppSettings::default();
        theme::apply_all(&ctx, &theme_cfg, &app_cfg);
        let mut panel_state = SettingsPanelState {
            tab: SettingsTab::Remote,
            remote_port_draft: Some(50_000),
            ..Default::default()
        };
        let mut frame = |events: Vec<egui::Event>| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280.0, 900.0),
                )),
                events,
                ..Default::default()
            };
            ctx.run(input, |ctx| {
                let _ = show_settings_panel(
                    ctx,
                    &mut panel_state,
                    &mut theme_cfg,
                    &mut app_cfg,
                    false,
                    false,
                );
            })
        };
        let _ = frame(Vec::new());
        let output = frame(Vec::new());
        let pos = output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.text() == button => {
                    Some(text.visual_bounding_rect().center())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("no {button} button"));
        let press = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        let _ = frame(vec![egui::Event::PointerMoved(pos)]);
        let _ = frame(vec![press(true)]);
        let _ = frame(vec![press(false)]);
        assert_eq!(panel_state.remote_port_draft, None, "after {button}");
    }
}

#[test]
fn remote_settings_tab_shows_the_pairing_code_and_paired_devices() {
    let _theme = theme_guard();
    let mut app_cfg = AppSettings::default();
    let now = chrono::Utc::now();
    let pairing = PairingCode::generate(now);
    let running = |remote_pairing| SettingsPanelState {
        remote_status: RemoteStatus::Running(47600),
        remote_pairing,
        ..Default::default()
    };

    let idle = remote_panel_texts(running(None), &mut app_cfg);
    assert!(idle.contains("Create pairing code"), "got: {idle}");
    assert!(idle.contains("No paired devices"), "got: {idle}");

    let ready = remote_panel_texts(running(Some(pairing.status(now))), &mut app_cfg);
    assert!(ready.contains(pairing.code().expose()), "got: {ready}");

    let locked = remote_panel_texts(running(Some(PairingStatus::Locked)), &mut app_cfg);
    assert!(locked.contains("Too many wrong codes"), "got: {locked}");
    let expired = remote_panel_texts(running(Some(PairingStatus::Expired)), &mut app_cfg);
    assert!(expired.contains("expired"), "got: {expired}");

    let devices = ["Phone", "Laptop"].map(|name| PairedDevice::pair(name, now).0);
    let listed = remote_panel_texts(
        SettingsPanelState {
            remote_devices: devices.to_vec(),
            remote_device_error: Some("Not saved".to_string()),
            ..Default::default()
        },
        &mut app_cfg,
    );
    assert!(listed.contains("Phone") && listed.contains("Laptop"));
    assert_eq!(listed.matches("Remove").count(), 2, "got: {listed}");
    assert!(listed.contains("Not saved"), "got: {listed}");
    assert!(!listed.contains(&devices[0].token_hash));
}

fn capability_names(prefix: &str, count: usize) -> std::collections::BTreeSet<String> {
    (0..count).map(|i| format!("{prefix}-{i:03}")).collect()
}

fn large_capability_catalog() -> agent_lab::model::CapabilityCatalog {
    let mut skills = capability_names("skill", 200);
    skills.insert("ecc:plan".to_string());
    agent_lab::model::CapabilityCatalog {
        skills,
        plugins: ["ecc@ecc".to_string()].into(),
        subagents: capability_names("agent", 200),
        mcp_servers: capability_names("server", 200),
        rule_referenced: ["skill-000".to_string(), "agent-000".to_string()].into(),
    }
}

fn placed_texts(
    ctx: &egui::Context,
    events: Vec<egui::Event>,
    ui: impl FnMut(&egui::Context),
) -> Vec<(String, egui::Pos2)> {
    fn collect(shape: &egui::Shape, out: &mut Vec<(String, egui::Pos2)>) {
        match shape {
            egui::Shape::Text(t) => {
                let rect = t.galley.rect.translate(t.pos.to_vec2());
                out.push((t.galley.text().to_string(), rect.center()));
            }
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| collect(s, out)),
            _ => {}
        }
    }
    let raw_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1400.0, 1100.0),
        )),
        events,
        ..Default::default()
    };
    let out = ctx.run(raw_input, ui);
    let mut texts = Vec::new();
    for clipped in &out.shapes {
        collect(&clipped.shape, &mut texts);
    }
    for prim in ctx.tessellate(out.shapes, out.pixels_per_point) {
        assert!(prim.clip_rect.is_finite());
        if let egui::epaint::Primitive::Mesh(mesh) = prim.primitive {
            assert!(mesh.vertices.iter().all(|v| v.pos.is_finite()));
        }
    }
    texts
}

fn click_text(ctx: &egui::Context, label: &str, mut ui: impl FnMut(&egui::Context)) {
    placed_texts(ctx, Vec::new(), &mut ui);
    let texts = placed_texts(ctx, Vec::new(), &mut ui);
    let pos = texts
        .iter()
        .find(|(text, _)| text == label)
        .unwrap_or_else(|| panic!("no {label:?} in {texts:?}"))
        .1;
    let button = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::default(),
    };
    placed_texts(ctx, vec![egui::Event::PointerMoved(pos)], &mut ui);
    placed_texts(ctx, vec![button(true)], &mut ui);
    placed_texts(ctx, vec![button(false)], &mut ui);
}

fn joined(texts: &[(String, egui::Pos2)]) -> String {
    let texts: Vec<&str> = texts.iter().map(|(text, _)| text.as_str()).collect();
    texts.join("\n")
}

#[test]
fn profile_manager_and_add_agent_dialog_render_with_many_items_and_with_none() {
    use agent_lab::model::{CapabilityCatalog, CapabilityProfile, CapabilityState};
    use agent_lab::ui::lab_dialog::{show_add_agent_dialog, AddAgentDialogState};
    use agent_lab::ui::profile_dialog::{show_profile_dialog, ProfileDialogState};

    let _theme = theme_guard();
    let lab = Lab::new("Main", PathBuf::from("/tmp"), [0.0, 0.0]);
    for catalog in [large_capability_catalog(), CapabilityCatalog::default()] {
        let ctx = egui::Context::default();
        let state = CapabilityState {
            profiles: vec![CapabilityProfile::new_lean("Lean", &catalog)],
            catalog,
            ..CapabilityState::default()
        };
        let mut agent = AgentConfig::new(lab.id, "A", "Eng", Provider::Claude);
        agent.capability_profile_id = Some(state.profiles[0].id.clone());
        let mut dialog = ProfileDialogState::default();
        let mut add_dialog = AddAgentDialogState::new(lab.id);
        add_dialog.agent.provider = Provider::Claude;
        for step in 0..4 {
            if step == 2 {
                dialog.start_new(&state.catalog);
            }
            let texts = placed_texts(&ctx, Vec::new(), |ctx| {
                let _ = show_profile_dialog(ctx, &mut dialog, &state, std::slice::from_ref(&agent));
                let _ = show_add_agent_dialog(
                    ctx,
                    &mut add_dialog,
                    std::slice::from_ref(&lab),
                    &[],
                    &[],
                    &state.profiles,
                );
            });
            if step == 0 {
                continue;
            }
            let text = joined(&texts);
            assert!(text.contains("Lean (1)"), "{text}");
            assert!(text.contains("Capabilities:"), "{text}");
        }
    }
}

#[test]
fn profile_editor_marks_rule_items_and_lists_skills_under_their_plugin() {
    use agent_lab::model::{CapabilityState, Selection};
    use agent_lab::ui::profile_dialog::{show_profile_dialog, ProfileDialogState};

    let _theme = theme_guard();
    let state = CapabilityState {
        catalog: large_capability_catalog(),
        ..CapabilityState::default()
    };
    let ctx = egui::Context::default();
    let mut dialog = ProfileDialogState::default();
    dialog.start_new(&state.catalog);
    if let Some(draft) = dialog.editing.as_mut() {
        draft.plugins = Selection::Only(state.catalog.plugins.clone());
        draft.subagents = Selection::All;
        draft.mcp_servers = Selection::All;
    }
    let mut show = |ctx: &egui::Context| {
        let _ = show_profile_dialog(ctx, &mut dialog, &state, &[]);
    };
    placed_texts(&ctx, Vec::new(), &mut show);
    let text = joined(&placed_texts(&ctx, Vec::new(), &mut show));
    assert!(text.contains("skill-000 (used by your rules)"), "{text}");
    assert!(text.contains("skill-001"), "{text}");
    assert!(!text.contains("skill-150"), "rows are virtual: {text}");
    assert!(text.contains("1 of 200"), "{text}");
    assert!(text.contains("Skills: ecc:plan"), "{text}");
}

#[test]
fn deleting_a_profile_first_shows_how_many_agents_use_it() {
    use agent_lab::model::{CapabilityProfile, CapabilityState};
    use agent_lab::ui::profile_dialog::{
        show_profile_dialog, ProfileDialogAction, ProfileDialogState,
    };

    let _theme = theme_guard();
    let profile = CapabilityProfile::new("Lean");
    let state = CapabilityState {
        profiles: vec![profile.clone()],
        ..CapabilityState::default()
    };
    let mut agent = AgentConfig::new(uuid::Uuid::new_v4(), "A", "Eng", Provider::Claude);
    agent.capability_profile_id = Some(profile.id.clone());
    let ctx = egui::Context::default();
    let mut dialog = ProfileDialogState::default();
    let mut deleted = Vec::new();
    let mut show = |ctx: &egui::Context| {
        let action = show_profile_dialog(ctx, &mut dialog, &state, std::slice::from_ref(&agent));
        if let Some(ProfileDialogAction::DeleteProfile(id)) = action {
            deleted.push(id);
        }
    };
    click_text(&ctx, "Delete", &mut show);
    let text = joined(&placed_texts(&ctx, Vec::new(), &mut show));
    assert!(text.contains("1 agent uses this profile"), "{text}");
    click_text(&ctx, "Delete profile", &mut show);
    assert_eq!(deleted, [profile.id]);
}

#[test]
fn saving_a_profile_needs_a_unique_name() {
    use agent_lab::model::{CapabilityProfile, CapabilityState};
    use agent_lab::ui::profile_dialog::{
        show_profile_dialog, ProfileDialogAction, ProfileDialogState,
    };

    let _theme = theme_guard();
    let state = CapabilityState {
        profiles: vec![CapabilityProfile::new("Lean")],
        ..CapabilityState::default()
    };
    for (name, error) in [
        ("  ", Some("Name cannot be empty.")),
        ("lean", Some("A profile named \"lean\" already exists.")),
        (" Other ", None),
    ] {
        let ctx = egui::Context::default();
        let mut dialog = ProfileDialogState::default();
        dialog.start_new(&state.catalog);
        dialog.editing.as_mut().unwrap().name = name.to_string();
        let mut saved = Vec::new();
        click_text(&ctx, "Save", |ctx| {
            let action = show_profile_dialog(ctx, &mut dialog, &state, &[]);
            if let Some(ProfileDialogAction::SaveProfile(profile)) = action {
                saved.push(profile.name.clone());
            }
        });
        assert_eq!(dialog.error.as_deref(), error);
        let expected: &[&str] = if error.is_none() { &["Other"] } else { &[] };
        assert_eq!(saved, expected);
    }
}

#[test]
fn the_profile_picker_works_for_both_claude_and_agy() {
    use agent_lab::model::CapabilityProfile;
    use agent_lab::ui::profile_dialog::show_profile_picker;

    let _theme = theme_guard();
    let profiles = [CapabilityProfile::new("Lean")];
    for provider in [Provider::Claude, Provider::Agy] {
        let ctx = egui::Context::default();
        let mut selected = Some(profiles[0].id.clone());
        let mut manage_clicks = 0;
        let mut show = |ctx: &egui::Context| {
            egui::CentralPanel::default().show(ctx, |ui| {
                if show_profile_picker(ui, "picker", provider, &mut selected, &profiles) {
                    manage_clicks += 1;
                }
            });
        };
        let text = joined(&placed_texts(&ctx, Vec::new(), &mut show));
        assert!(!text.contains("Claude only for now"), "{text}");
        assert!(text.contains("Lean"), "{text}");
        assert_eq!(
            text.contains("Checked with agy 1.6.4"),
            provider == Provider::Agy,
            "{text}"
        );
        click_text(&ctx, "Manage", &mut show);
        assert_eq!(manage_clicks, 1);
        assert_eq!(selected, Some(profiles[0].id.clone()));
    }
}

#[test]
fn profile_editor_agy_tab_shows_honest_notes_plugin_warnings_and_mcp_attribution() {
    use agent_lab::model::{
        AgyCapabilityCatalog, AgyPluginInfo, AgySelections, CapabilityProfile, CapabilityState,
        Selection,
    };
    use agent_lab::ui::profile_dialog::{show_profile_dialog, ProfileDialogState};
    use std::collections::{BTreeMap, BTreeSet};

    let _theme = theme_guard();
    let mut plugins = BTreeMap::new();
    plugins.insert(
        "agy-fast".to_string(),
        AgyPluginInfo {
            rules: ["AGENTS.md".to_string()].into(),
            hooks: ["agy-fast-snapshot".to_string()].into(),
            mcp_servers: ["fast".to_string()].into(),
            ..AgyPluginInfo::default()
        },
    );
    let agy_catalog = AgyCapabilityCatalog {
        skills: ["icm-architect".to_string()].into(),
        plugins,
        mcp_servers: ["context7".to_string()].into(),
    };
    let profile = CapabilityProfile {
        agy: AgySelections {
            skills: Selection::Only(BTreeSet::new()),
            excluded_plugins: ["agy-fast".to_string()].into(),
            mcp_servers: Selection::Only(BTreeSet::new()),
        },
        ..CapabilityProfile::new("Lean")
    };
    let state = CapabilityState {
        profiles: vec![profile],
        agy_catalog,
        ..CapabilityState::default()
    };
    let ctx = egui::Context::default();
    let mut dialog = ProfileDialogState::default();
    dialog.active_provider = Provider::Agy;
    let mut show = |ctx: &egui::Context| {
        show_profile_dialog(ctx, &mut dialog, &state, &[]);
    };
    let _ = placed_texts(&ctx, Vec::new(), &mut show);
    let text = joined(&placed_texts(&ctx, Vec::new(), &mut show));
    for expected in [
        "Checked with agy 1.6.4",
        "Not limited for agy agents.",
        "A skill that is left out does not run, not even when you type its /name.",
        "Blocks calls. Does not save tokens. To save tokens, leave out the whole plugin.",
        "agy-fast_fast (plugin: agy-fast)",
        "agy-fast (hooks, rules)",
        "Unticking plugins with hooks or rules stops them too: agy-fast",
    ] {
        assert!(text.contains(expected), "missing {expected:?} in:\n{text}");
    }
}

#[test]
fn config_tab_does_not_ask_for_fresh_session_on_agy() {
    use agent_lab::model::{
        AgyCapabilityCatalog, AgySelections, CapabilityProfile, CapabilityState, Selection,
    };
    use std::collections::BTreeSet;

    let _theme = theme_guard();
    let agy_catalog = AgyCapabilityCatalog {
        skills: ["icm-architect".to_string()].into(),
        ..AgyCapabilityCatalog::default()
    };
    let lean = CapabilityProfile {
        agy: AgySelections {
            skills: Selection::Only(BTreeSet::new()),
            ..AgySelections::default()
        },
        ..CapabilityProfile::new("Lean")
    };
    let lab = Lab::new("Lab", PathBuf::from("/tmp"), [0.0, 0.0]);
    let mut agent = AgentConfig::new(lab.id, "Nova", "Engineer", Provider::Agy);
    agent.system_prompt = "Use `icm-architect`.".to_string();
    agent.capability_profile_id = Some(lean.id.clone());
    agent.session_id = Some("conv-1".to_string());
    let stats = AgentUsageStats::empty(agent.id);
    let capabilities = std::sync::Arc::new(CapabilityState {
        profiles: vec![lean],
        agy_catalog,
        ..CapabilityState::default()
    });
    let mut win_state = AgentWindowState {
        active_tab: AgentTab::Config,
        capabilities,
        ..AgentWindowState::default()
    };
    let ctx = egui::Context::default();
    let mut show = |ctx: &egui::Context| {
        let _ = show_agent_window(
            ctx,
            &agent,
            std::slice::from_ref(&lab),
            &AgentStatus::Idle,
            &[],
            &[],
            &stats,
            None,
            &[],
            None,
            &mut win_state,
            None,
            &[],
            &[],
            &[],
            &[],
        );
    };
    let _ = placed_texts(&ctx, Vec::new(), &mut show);
    let text = joined(&placed_texts(&ctx, Vec::new(), &mut show));
    assert!(!text.contains("Start fresh session"), "{text}");
    assert!(text.contains("icm-architect"), "{text}");
}

#[test]
fn config_tab_explains_a_profile_during_a_session() {
    use agent_lab::model::{CapabilityCatalog, CapabilityProfile, CapabilityState};
    use agent_lab::ui::agent_window::AgentWindowAction;

    let _theme = theme_guard();
    let catalog = CapabilityCatalog {
        skills: ["caveman".to_string(), "vue-review".to_string()].into(),
        ..CapabilityCatalog::default()
    };
    let lean = CapabilityProfile::new_lean("Lean", &catalog);
    let lab = Lab::new("Lab", PathBuf::from("/tmp"), [0.0, 0.0]);
    let mut agent = AgentConfig::new(lab.id, "Atlas", "Engineer", Provider::Claude);
    agent.system_prompt = "Always use `caveman`.".to_string();
    agent.capability_profile_id = Some(lean.id.clone());
    agent.session_id = Some("sess-1".to_string());
    let stats = AgentUsageStats::empty(agent.id);
    let unsaved = AgentConfig {
        capability_profile_id: None,
        ..agent.clone()
    };

    for (saved, status, fresh_sessions) in [
        (&agent, AgentStatus::Idle, 1),
        (&agent, AgentStatus::Thinking, 0),
        (
            &agent,
            AgentStatus::NeedsApproval {
                reason: "needs shell".to_string(),
                pending_prompt: "run it".to_string(),
            },
            0,
        ),
        (&unsaved, AgentStatus::Idle, 0),
    ] {
        let ctx = egui::Context::default();
        let mut window = AgentWindowState {
            active_tab: AgentTab::Config,
            capabilities: std::sync::Arc::new(CapabilityState {
                profiles: vec![lean.clone()],
                catalog: catalog.clone(),
                ..CapabilityState::default()
            }),
            config_draft: Some(agent.clone()),
            config_baseline: Some(saved.clone()),
            ..AgentWindowState::default()
        };
        let mut started = Vec::new();
        let mut show = |ctx: &egui::Context| {
            let actions = show_agent_window(
                ctx,
                saved,
                std::slice::from_ref(&lab),
                &status,
                &[],
                &[],
                &stats,
                None,
                &[],
                None,
                &mut window,
                None,
                &[],
                &[],
                &[],
                &[],
            );
            for action in actions {
                if let AgentWindowAction::StartFreshSession(id) = action {
                    started.push(id);
                }
            }
        };
        placed_texts(&ctx, Vec::new(), &mut show);
        let tab = placed_texts(&ctx, Vec::new(), &mut show);
        let pos = tab.iter().find(|(t, _)| t == "IDENTITY").unwrap().1;
        let scroll = egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -300.0),
            modifiers: egui::Modifiers::default(),
        };
        placed_texts(&ctx, vec![egui::Event::PointerMoved(pos)], &mut show);
        placed_texts(&ctx, vec![scroll], &mut show);
        for _ in 0..30 {
            placed_texts(&ctx, Vec::new(), &mut show);
        }
        let text = joined(&placed_texts(&ctx, Vec::new(), &mut show));
        assert!(
            text.contains("context that is already loaded stays"),
            "{text}"
        );
        assert!(text.contains("leaves out: caveman"), "{text}");
        click_text(&ctx, "Start fresh session", &mut show);
        assert_eq!(started.len(), fresh_sessions, "{status:?}");
    }
}

#[test]
fn a_fresh_session_is_not_offered_for_a_session_of_the_other_cli() {
    use agent_lab::model::{CapabilityProfile, CapabilityState};

    let _theme = theme_guard();
    let lean = CapabilityProfile::new("Lean");
    let lab = Lab::new("Lab", PathBuf::from("/tmp"), [0.0, 0.0]);
    let mut saved = AgentConfig::new(lab.id, "Atlas", "Engineer", Provider::Agy);
    saved.capability_profile_id = Some(lean.id.clone());
    saved.session_id = Some("agy-session".to_string());
    let stats = AgentUsageStats::empty(saved.id);
    for (saved_provider, offered) in [(Provider::Agy, false), (Provider::Claude, true)] {
        saved.provider = saved_provider;
        let mut draft = saved.clone();
        draft.provider = Provider::Claude;
        let ctx = egui::Context::default();
        let mut window = AgentWindowState {
            active_tab: AgentTab::Config,
            capabilities: std::sync::Arc::new(CapabilityState {
                profiles: vec![lean.clone()],
                ..CapabilityState::default()
            }),
            config_draft: Some(draft),
            config_baseline: Some(saved.clone()),
            ..AgentWindowState::default()
        };
        let mut show = |ctx: &egui::Context| {
            show_agent_window(
                ctx,
                &saved,
                std::slice::from_ref(&lab),
                &AgentStatus::Idle,
                &[],
                &[],
                &stats,
                None,
                &[],
                None,
                &mut window,
                None,
                &[],
                &[],
                &[],
                &[],
            );
        };
        placed_texts(&ctx, Vec::new(), &mut show);
        let tab = placed_texts(&ctx, Vec::new(), &mut show);
        let pos = tab.iter().find(|(t, _)| t == "IDENTITY").unwrap().1;
        let scroll = egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -300.0),
            modifiers: egui::Modifiers::default(),
        };
        placed_texts(&ctx, vec![egui::Event::PointerMoved(pos)], &mut show);
        placed_texts(&ctx, vec![scroll], &mut show);
        for _ in 0..30 {
            placed_texts(&ctx, Vec::new(), &mut show);
        }
        let text = joined(&placed_texts(&ctx, Vec::new(), &mut show));
        assert!(text.contains("Capabilities:"), "{text}");
        assert_eq!(text.contains("Start fresh session"), offered, "{text}");
    }
}

#[test]
fn an_unreadable_profile_is_saved_only_after_replacing_its_data_on_purpose() {
    use agent_lab::model::{CapabilityProfile, CapabilityState};
    use agent_lab::ui::profile_dialog::{
        show_profile_dialog, ProfileDialogAction, ProfileDialogState,
    };

    let _theme = theme_guard();
    let broken = CapabilityProfile {
        unreadable: true,
        ..CapabilityProfile::new("Broken")
    };
    let state = CapabilityState {
        profiles: vec![broken.clone()],
        ..CapabilityState::default()
    };
    let ctx = egui::Context::default();
    let mut dialog = ProfileDialogState::default();
    let mut saved = Vec::new();
    let mut show = |ctx: &egui::Context| {
        let action = show_profile_dialog(ctx, &mut dialog, &state, &[]);
        if let Some(ProfileDialogAction::SaveProfile(profile)) = action {
            saved.push(*profile);
        }
    };
    placed_texts(&ctx, Vec::new(), &mut show);
    let text = joined(&placed_texts(&ctx, Vec::new(), &mut show));
    assert!(text.contains("Broken (unreadable)"), "{text}");
    assert!(text.contains("cannot be read"), "{text}");
    click_text(&ctx, "Save", &mut show);
    click_text(&ctx, "Duplicate", &mut show);
    click_text(&ctx, "Replace stored data", &mut show);
    click_text(&ctx, "Cancel", &mut show);
    click_text(&ctx, "Save", &mut show);
    click_text(&ctx, "Replace stored data", &mut show);
    let text = joined(&placed_texts(&ctx, Vec::new(), &mut show));
    assert!(text.contains("Save replaces the stored data"), "{text}");
    click_text(&ctx, "Save", &mut show);
    assert_eq!(
        saved,
        [CapabilityProfile {
            unreadable: false,
            ..broken
        }]
    );
}

#[test]
fn the_profile_picker_warns_about_an_unreadable_profile() {
    use agent_lab::model::CapabilityProfile;
    use agent_lab::ui::profile_dialog::show_profile_picker;

    let _theme = theme_guard();
    let mut profile = CapabilityProfile::new("Lean");
    for unreadable in [false, true] {
        profile.unreadable = unreadable;
        let profiles = [profile.clone()];
        let ctx = egui::Context::default();
        let mut selected = Some(profile.id.clone());
        let text = joined(&placed_texts(&ctx, Vec::new(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                show_profile_picker(ui, "picker", Provider::Claude, &mut selected, &profiles);
            });
        }));
        assert_eq!(text.contains("Lean (unreadable)"), unreadable, "{text}");
        assert_eq!(text.contains("the agent loads everything"), unreadable);
    }
}

#[test]
fn the_profile_manager_shows_load_and_save_problems() {
    use agent_lab::model::CapabilityState;
    use agent_lab::ui::profile_dialog::{show_profile_dialog, ProfileDialogState};

    let _theme = theme_guard();
    let state = CapabilityState {
        load_problems: vec!["profiles are broken".to_string()],
        save_problem: Some("disk full".to_string()),
        ..CapabilityState::default()
    };
    let ctx = egui::Context::default();
    let mut dialog = ProfileDialogState::default();
    let mut show = |ctx: &egui::Context| {
        let _ = show_profile_dialog(ctx, &mut dialog, &state, &[]);
    };
    placed_texts(&ctx, Vec::new(), &mut show);
    let text = joined(&placed_texts(&ctx, Vec::new(), &mut show));
    assert!(text.contains("profiles are broken"), "{text}");
    assert!(text.contains("disk full"), "{text}");
}

#[test]
fn changing_the_profile_makes_the_config_dirty() {
    let live = AgentConfig::new(uuid::Uuid::new_v4(), "A", "Eng", Provider::Claude);
    let mut draft = live.clone();
    assert!(!agent_lab::ui::agent_window::is_config_dirty(&live, &draft));
    draft.capability_profile_id = Some("profile:x".to_string());
    assert!(agent_lab::ui::agent_window::is_config_dirty(&live, &draft));
}

#[test]
fn agy_read_only_warning_shows_only_for_agy_plan_and_sandbox_across_pickers() {
    use agent_lab::model::{PermissionMode, Workflow, WorkflowStep, AGY_READ_ONLY_WARNING};
    use agent_lab::ui::lab_dialog::{show_add_agent_dialog, AddAgentDialogState};
    use agent_lab::ui::workflow_panel::{show_workflow_panel, WorkflowPanelState};

    let _theme = theme_guard();
    let lab = Lab::new("Warn Lab", PathBuf::from("/tmp"), [40.0, 40.0]);
    let labs = vec![lab.clone()];
    let render_text = |mut ui_fn: Box<dyn FnMut(&egui::Context)>| {
        let ctx = egui::Context::default();
        placed_texts(&ctx, Vec::new(), &mut ui_fn);
        joined(&placed_texts(&ctx, Vec::new(), &mut ui_fn))
    };

    for provider in [Provider::Agy, Provider::Claude] {
        for mode in PermissionMode::ALL {
            let expected = provider == Provider::Agy
                && matches!(mode, PermissionMode::Plan | PermissionMode::Sandbox);

            let mut agent = AgentConfig::new(lab.id, "Worker", "Eng", provider);
            agent.permission_mode = mode;
            let stats = AgentUsageStats::empty(agent.id);
            let mut win_state = AgentWindowState {
                active_tab: AgentTab::Config,
                ..Default::default()
            };
            let ctx = egui::Context::default();
            let mut show_cfg = |ctx: &egui::Context| {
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
                    &mut win_state,
                    None,
                    &[],
                    &[],
                    &[],
                    &[],
                );
            };
            placed_texts(&ctx, Vec::new(), &mut show_cfg);
            let frame2 = placed_texts(&ctx, Vec::new(), &mut show_cfg);
            let perm_pos = frame2
                .iter()
                .find(|(t, _)| t == "PERMISSIONS & GUARDRAILS")
                .expect("PERMISSIONS & GUARDRAILS header should be rendered")
                .1;
            let scroll_events = vec![
                egui::Event::PointerMoved(perm_pos),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0.0, -400.0),
                    modifiers: egui::Modifiers::default(),
                },
            ];
            placed_texts(&ctx, scroll_events, &mut show_cfg);
            let config_text = joined(&placed_texts(&ctx, Vec::new(), &mut show_cfg));
            assert_eq!(
                config_text.contains(AGY_READ_ONLY_WARNING),
                expected,
                "config tab mismatch for {provider:?} + {mode:?}: {config_text}"
            );

            let mut add_state = AddAgentDialogState::new(lab.id);
            add_state.agent.provider = provider;
            add_state.agent.permission_mode = mode;
            let labs_a = labs.clone();
            let add_text = render_text(Box::new(move |ctx| {
                let _ = show_add_agent_dialog(ctx, &mut add_state, &labs_a, &[], &[], &[]);
            }));
            assert_eq!(
                add_text.contains(AGY_READ_ONLY_WARNING),
                expected,
                "add agent dialog mismatch for {provider:?} + {mode:?}: {add_text}"
            );

            let mut wf_agent = AgentConfig::new(lab.id, "WF Worker", "Eng", provider);
            wf_agent.permission_mode = PermissionMode::AcceptEdits;
            let mut wf = Workflow::new("Test WF");
            wf.lab_id = Some(lab.id);
            let mut step = WorkflowStep::new(1, wf_agent.id, "{{input}}");
            step.permission_override = Some(mode);
            wf.steps.push(step);
            let mut wf_state = WorkflowPanelState {
                selected_id: Some(wf.id),
                draft: Some(wf.clone()),
                ..Default::default()
            };
            let workflows = [wf];
            let agents = [wf_agent];
            let labs_w = labs.clone();
            let wf_text = render_text(Box::new(move |ctx| {
                let _ = show_workflow_panel(ctx, &mut wf_state, &workflows, &[], &labs_w, &agents);
            }));
            assert_eq!(
                wf_text.contains(AGY_READ_ONLY_WARNING),
                expected,
                "workflow panel mismatch for {provider:?} + {mode:?}: {wf_text}"
            );
        }
    }
}

fn step_window_frame(
    ctx: &egui::Context,
    win_id: egui::Id,
    time: &mut f64,
    events: Vec<egui::Event>,
    render: &mut dyn FnMut(&egui::Context),
) -> egui::Rect {
    *time += 0.016;
    let raw_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1800.0, 1200.0),
        )),
        time: Some(*time),
        events,
        ..Default::default()
    };
    let _ = ctx.run(raw_input, |ctx| render(ctx));
    ctx.memory(|m| m.area_rect(win_id))
        .expect("window should have an area rect")
}

fn drag_window_pointer(
    ctx: &egui::Context,
    win_id: egui::Id,
    time: &mut f64,
    from: egui::Pos2,
    to: egui::Pos2,
    steps: usize,
    render: &mut dyn FnMut(&egui::Context),
) -> egui::Rect {
    let _ = step_window_frame(
        ctx,
        win_id,
        time,
        vec![egui::Event::PointerMoved(from)],
        render,
    );
    let _ = step_window_frame(
        ctx,
        win_id,
        time,
        vec![egui::Event::PointerButton {
            pos: from,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }],
        render,
    );
    for i in 1..=steps {
        let t = i as f32 / steps as f32;
        let p = egui::pos2(from.x + (to.x - from.x) * t, from.y + (to.y - from.y) * t);
        let _ = step_window_frame(
            ctx,
            win_id,
            time,
            vec![egui::Event::PointerMoved(p)],
            render,
        );
    }
    let _ = step_window_frame(
        ctx,
        win_id,
        time,
        vec![egui::Event::PointerButton {
            pos: to,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }],
        render,
    );
    step_window_frame(ctx, win_id, time, vec![], render)
}

fn assert_window_resizes_cleanly(
    label: &str,
    ctx: &egui::Context,
    win_id: egui::Id,
    render: &mut dyn FnMut(&egui::Context),
) {
    let mut time = 0.0_f64;
    let mut settled = egui::Rect::NOTHING;
    for i in 0..8 {
        let r = step_window_frame(ctx, win_id, &mut time, vec![], render);
        if i == 3 {
            settled = r;
        } else if i > 3 {
            assert!(
                (r.width() - settled.width()).abs() < 1.0
                    && (r.height() - settled.height()).abs() < 1.0,
                "{label}: idle drift on frame {i}: settled={settled:?} cur={r:?}"
            );
        }
    }

    if settled.left() < 200.0
        || settled.top() < 160.0
        || settled.right() > 1500.0
        || settled.bottom() > 950.0
    {
        let title_pt = egui::pos2(settled.center().x, settled.top() + 12.0);
        let desired_top_left = egui::pos2(360.0, 220.0);
        let target = title_pt + (desired_top_left - settled.min);
        settled = drag_window_pointer(ctx, win_id, &mut time, title_pt, target, 4, render);
    }

    type ResizeDragCase = (
        &'static str,
        fn(egui::Rect) -> egui::Pos2,
        egui::Vec2,
        [bool; 4],
    );
    let cases: [ResizeDragCase; 12] = [
        (
            "left_edge_widen",
            |r| egui::pos2(r.left(), r.center().y),
            egui::vec2(-80.0, 0.0),
            [true, false, false, false],
        ),
        (
            "left_edge_narrow",
            |r| egui::pos2(r.left(), r.center().y),
            egui::vec2(50.0, 0.0),
            [true, false, false, false],
        ),
        (
            "right_edge_widen",
            |r| egui::pos2(r.right(), r.center().y),
            egui::vec2(80.0, 0.0),
            [false, true, false, false],
        ),
        (
            "right_edge_narrow",
            |r| egui::pos2(r.right(), r.center().y),
            egui::vec2(-50.0, 0.0),
            [false, true, false, false],
        ),
        (
            "top_edge_grow",
            |r| egui::pos2(r.center().x, r.top()),
            egui::vec2(0.0, -70.0),
            [false, false, true, false],
        ),
        (
            "top_edge_shrink",
            |r| egui::pos2(r.center().x, r.top()),
            egui::vec2(0.0, 45.0),
            [false, false, true, false],
        ),
        (
            "bottom_edge_grow",
            |r| egui::pos2(r.center().x, r.bottom()),
            egui::vec2(0.0, 70.0),
            [false, false, false, true],
        ),
        (
            "bottom_edge_shrink",
            |r| egui::pos2(r.center().x, r.bottom()),
            egui::vec2(0.0, -45.0),
            [false, false, false, true],
        ),
        (
            "nw_corner",
            |r| egui::pos2(r.left(), r.top()),
            egui::vec2(-50.0, -50.0),
            [true, false, true, false],
        ),
        (
            "ne_corner",
            |r| egui::pos2(r.right(), r.top()),
            egui::vec2(50.0, -50.0),
            [false, true, true, false],
        ),
        (
            "sw_corner",
            |r| egui::pos2(r.left(), r.bottom()),
            egui::vec2(-50.0, 50.0),
            [true, false, false, true],
        ),
        (
            "se_corner",
            |r| egui::pos2(r.right(), r.bottom()),
            egui::vec2(50.0, 50.0),
            [false, true, false, true],
        ),
    ];

    let mut cur = settled;
    for (name, anchor_fn, delta, expected_moved) in cases {
        let before = cur;
        let from = anchor_fn(before);
        let to = from + delta;
        let after = drag_window_pointer(ctx, win_id, &mut time, from, to, 6, render);

        let dl = after.left() - before.left();
        let dr = after.right() - before.right();
        let dt = after.top() - before.top();
        let db = after.bottom() - before.bottom();
        let edges = [
            ("left", dl, delta.x, expected_moved[0]),
            ("right", dr, delta.x, expected_moved[1]),
            ("top", dt, delta.y, expected_moved[2]),
            ("bottom", db, delta.y, expected_moved[3]),
        ];
        for (edge_name, actual, expected_delta, should_move) in edges {
            if should_move {
                assert!(
                    actual * expected_delta > 0.0 && actual.abs() > expected_delta.abs() * 0.4,
                    "{label} [{name}]: {edge_name} edge should move toward {expected_delta:.1}, got {actual:.1} (before={before:?}, after={after:?})"
                );
            } else {
                assert!(
                    actual.abs() <= 2.5,
                    "{label} [{name}]: {edge_name} edge should stay put, moved by {actual:.1} (before={before:?}, after={after:?})"
                );
            }
        }

        for frame in 0..6 {
            let idle = step_window_frame(ctx, win_id, &mut time, vec![], render);
            assert!(
                (idle.left() - after.left()).abs() < 1.0
                    && (idle.right() - after.right()).abs() < 1.0
                    && (idle.top() - after.top()).abs() < 1.0
                    && (idle.bottom() - after.bottom()).abs() < 1.0,
                "{label} [{name}]: post-drag drift on idle frame {frame}: after={after:?} idle={idle:?}"
            );
        }
        cur = after;
    }
}

#[test]
fn agent_window_resizes_all_edges_and_corners_on_every_tab() {
    let _theme = theme_guard();
    use agent_lab::model::{
        ActivityEntry, AgentKind, BrowserAccess, ChatMessage, MemoryEntry, MemorySource,
        MessageRole, StationKind, ToolCallRecord, ToolCallStatus,
    };

    let lab = Lab::new("Resize Lab", PathBuf::from("/tmp/resize-lab"), [40.0, 40.0]);
    let mut agent = AgentConfig::new(lab.id, "Nova", "Engineer", Provider::Claude);
    agent.kind = AgentKind::LabOverseer;
    agent.browser_access = BrowserAccess::Attach;
    agent.model = Some("claude-sonnet-4-6".to_string());
    let labs = vec![lab];
    let stats = AgentUsageStats::empty(agent.id);

    let mut msg = ChatMessage::new(
        agent.id,
        MessageRole::Assistant,
        "## Long Report\nThis is a long paragraph that wraps differently when the window widens or narrows, testing whether height changes unexpectedly during a horizontal resize drag.\n\n```rust\nfn main() {\n    println!(\"hello world\");\n}\n```",
    );
    msg.tool_calls = vec![ToolCallRecord {
        id: "tc1".to_string(),
        name: "read_file".to_string(),
        summary: "read_file: src/ui/agent_window/chat.rs".to_string(),
        station: StationKind::ToolCode,
        status: ToolCallStatus::Completed,
        started_at: Utc::now() - Duration::seconds(2),
        finished_at: Some(Utc::now()),
    }];
    let messages = vec![
        ChatMessage::new(
            agent.id,
            MessageRole::User,
            "Please audit the resize logic.",
        ),
        msg,
    ];
    let activities = vec![ActivityEntry {
        timestamp: Utc::now(),
        kind: "ToolCode".to_string(),
        detail: "Checked window bounds".to_string(),
        station: Some(StationKind::ToolCode),
    }];
    let memories = vec![MemoryEntry {
        id: 1,
        agent_id: agent.id,
        note: "Remember resize invariants.".to_string(),
        source: MemorySource::User,
        locked: true,
        created_at: Utc::now(),
        updated_at: Utc::now(),
    }];

    let all_tabs = [
        ("Chat(populated)", AgentTab::Chat, true),
        ("Chat(empty)", AgentTab::Chat, false),
        ("Terminal", AgentTab::Terminal, false),
        ("Browser", AgentTab::Browser, false),
        ("Status", AgentTab::Status, true),
        ("Usage", AgentTab::Usage, false),
        ("Config", AgentTab::Config, false),
        ("Actions", AgentTab::Actions, false),
        ("Memory(populated)", AgentTab::Memory, true),
        ("Memory(empty)", AgentTab::Memory, false),
    ];

    for (case_name, tab, populated) in all_tabs {
        let ctx = egui::Context::default();
        theme::apply_all(&ctx, &ThemeConfig::default(), &AppSettings::default());
        let win_id = egui::Id::new(("agent_win", agent.id));
        let mut win_state = AgentWindowState {
            active_tab: tab,
            ..Default::default()
        };
        let msgs: &[ChatMessage] = if populated { &messages } else { &[] };
        let acts: &[ActivityEntry] = if populated { &activities } else { &[] };
        let mems: &[MemoryEntry] = if populated { &memories } else { &[] };

        assert_window_resizes_cleanly(case_name, &ctx, win_id, &mut |ctx| {
            let _ = show_agent_window(
                ctx,
                &agent,
                &labs,
                &AgentStatus::Idle,
                msgs,
                acts,
                &stats,
                None,
                &[],
                None,
                &mut win_state,
                None,
                &[],
                &[],
                &[],
                mems,
            );
        });
    }
}

#[test]
fn other_resizable_windows_and_canvas_lab_cards_resize_cleanly() {
    let _theme = theme_guard();
    use agent_lab::model::{CapabilityState, PresetKind, Workflow};
    use agent_lab::ui::image_picker::{show_image_picker, ImagePickerState};
    use agent_lab::ui::lab_dialog::{
        show_add_agent_dialog, show_connect_labs_dialog, show_lab_dialog, AddAgentDialogState,
        ConnectLabsDialogState, FolderPickerState, FolderPickerTarget, LabDialogState,
    };
    use agent_lab::ui::persona_dialog::{show_persona_dialog, PersonaDialogState};
    use agent_lab::ui::profile_dialog::{show_profile_dialog, ProfileDialogState};
    use agent_lab::ui::workflow_panel::{
        show_workflow_panel, WorkflowPanelState, WorkflowPanelTab,
    };

    let lab1 = Lab::new("Alpha", PathBuf::from("/tmp/alpha"), [220.0, 180.0]);
    let lab2 = Lab::new("Beta", PathBuf::from("/tmp/beta"), [760.0, 180.0]);
    let agent = AgentConfig::new(lab1.id, "Nova", "Engineer", Provider::Claude);
    let labs = vec![lab1.clone(), lab2];
    let agents = vec![agent];

    {
        let ctx = egui::Context::default();
        theme::apply_all(&ctx, &ThemeConfig::default(), &AppSettings::default());
        let mut wf = Workflow::new("Nightly");
        wf.lab_id = Some(lab1.id);
        let workflows = vec![wf.clone()];
        let mut state = WorkflowPanelState {
            tab: WorkflowPanelTab::Editor,
            selected_id: Some(wf.id),
            draft: Some(wf),
            ..Default::default()
        };
        assert_window_resizes_cleanly(
            "Workflows(Editor)",
            &ctx,
            egui::Id::new("workflow_panel_win"),
            &mut |ctx| {
                let _ = show_workflow_panel(ctx, &mut state, &workflows, &[], &labs, &agents);
            },
        );
    }

    {
        let ctx = egui::Context::default();
        theme::apply_all(&ctx, &ThemeConfig::default(), &AppSettings::default());
        let mut state = WorkflowPanelState {
            tab: WorkflowPanelTab::History,
            ..Default::default()
        };
        assert_window_resizes_cleanly(
            "Workflows(History)",
            &ctx,
            egui::Id::new("workflow_panel_win"),
            &mut |ctx| {
                let _ = show_workflow_panel(ctx, &mut state, &[], &[], &labs, &agents);
            },
        );
    }

    {
        let ctx = egui::Context::default();
        theme::apply_all(&ctx, &ThemeConfig::default(), &AppSettings::default());
        let mut state = PersonaDialogState::open(PresetKind::Role);
        assert_window_resizes_cleanly(
            "Personas",
            &ctx,
            egui::Id::new("persona_manager_dialog"),
            &mut |ctx| {
                let _ = show_persona_dialog(ctx, &mut state, &[], &agents);
            },
        );
    }

    {
        let ctx = egui::Context::default();
        theme::apply_all(&ctx, &ThemeConfig::default(), &AppSettings::default());
        let mut state = ProfileDialogState::default();
        let caps = CapabilityState::default();
        assert_window_resizes_cleanly(
            "Profiles",
            &ctx,
            egui::Id::new("capability_profile_dialog"),
            &mut |ctx| {
                let _ = show_profile_dialog(ctx, &mut state, &caps, &agents);
            },
        );
    }

    {
        let ctx = egui::Context::default();
        theme::apply_all(&ctx, &ThemeConfig::default(), &AppSettings::default());
        let win_id = egui::Id::new("resize_test_img_picker");
        let mut picker = Some(ImagePickerState::in_dir(PathBuf::from("/tmp")));
        assert_window_resizes_cleanly("ImagePicker", &ctx, win_id, &mut |ctx| {
            let _ = show_image_picker(ctx, win_id, &mut picker);
        });
    }

    {
        let ctx = egui::Context::default();
        theme::apply_all(&ctx, &ThemeConfig::default(), &AppSettings::default());
        let mut state = LabDialogState::edit_lab(lab1.clone());
        assert_window_resizes_cleanly(
            "LabDialog",
            &ctx,
            egui::Id::new("lab_dialog_win"),
            &mut |ctx| {
                let _ = show_lab_dialog(ctx, &mut state, &[], true, &[]);
            },
        );
    }

    {
        let ctx = egui::Context::default();
        theme::apply_all(&ctx, &ThemeConfig::default(), &AppSettings::default());
        let mut state = LabDialogState::edit_lab(lab1.clone());
        state.folder_picker = Some(FolderPickerState::new(
            PathBuf::from("/tmp"),
            FolderPickerTarget::LabRoot,
        ));
        assert_window_resizes_cleanly(
            "FolderPicker",
            &ctx,
            egui::Id::new("folder_picker_modal"),
            &mut |ctx| {
                let _ = show_lab_dialog(ctx, &mut state, &[], true, &[]);
            },
        );
    }

    {
        let ctx = egui::Context::default();
        theme::apply_all(&ctx, &ThemeConfig::default(), &AppSettings::default());
        let mut state = AddAgentDialogState::new(lab1.id);
        assert_window_resizes_cleanly(
            "AddAgentDialog",
            &ctx,
            egui::Id::new("add_agent_dialog"),
            &mut |ctx| {
                let _ = show_add_agent_dialog(ctx, &mut state, &labs, &[], &[], &[]);
            },
        );
    }

    {
        let ctx = egui::Context::default();
        theme::apply_all(&ctx, &ThemeConfig::default(), &AppSettings::default());
        let mut state = ConnectLabsDialogState::new(&labs);
        assert_window_resizes_cleanly(
            "ConnectLabsDialog",
            &ctx,
            egui::Id::new("connect_labs_dialog"),
            &mut |ctx| {
                let _ = show_connect_labs_dialog(ctx, &mut state, &labs, &[], &[], &[]);
            },
        );
    }

    {
        let ctx = egui::Context::default();
        theme::apply_all(&ctx, &ThemeConfig::default(), &AppSettings::default());
        let mut canvas_labs = vec![Lab::new(
            "CanvasLab",
            PathBuf::from("/tmp/c"),
            [240.0, 200.0],
        )];
        canvas_labs[0].canvas_size = [520.0, 420.0];
        let mut camera = CanvasCamera {
            pan: egui::Vec2::ZERO,
            zoom: 1.0,
        };
        let mut interaction = CanvasInteraction::default();
        let sim = WorldSim::default();
        let statuses = HashMap::new();
        let mut time = 0.0_f64;

        let mut step_canvas = |events: Vec<egui::Event>| -> egui::Rect {
            time += 0.016;
            let raw_input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1600.0, 1000.0),
                )),
                time: Some(time),
                events,
                ..Default::default()
            };
            let _ = ctx.run(raw_input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let _ = show_world_canvas(
                        ui,
                        &mut camera,
                        &mut interaction,
                        &mut canvas_labs,
                        &[],
                        &statuses,
                        &[],
                        &[],
                        &[],
                        &sim,
                        &[],
                        CanvasTelemetry::default(),
                    );
                });
            });
            let viewport = interaction.last_viewport.expect("viewport");
            let l = &canvas_labs[0];
            let min =
                camera.world_to_screen(viewport, egui::pos2(l.canvas_pos[0], l.canvas_pos[1]));
            let max = camera.world_to_screen(
                viewport,
                egui::pos2(
                    l.canvas_pos[0] + l.canvas_size[0],
                    l.canvas_pos[1] + l.canvas_size[1],
                ),
            );
            egui::Rect::from_min_max(min, max)
        };

        let mut cur = step_canvas(vec![]);

        type CanvasResizeCase = (
            &'static str,
            fn(egui::Rect) -> egui::Pos2,
            egui::Vec2,
            [bool; 4],
        );
        let canvas_cases: [CanvasResizeCase; 8] = [
            (
                "W",
                |r| egui::pos2(r.left() + 2.0, r.center().y),
                egui::vec2(-60.0, 0.0),
                [true, false, false, false],
            ),
            (
                "E",
                |r| egui::pos2(r.right() - 2.0, r.center().y),
                egui::vec2(60.0, 0.0),
                [false, true, false, false],
            ),
            (
                "N",
                |r| egui::pos2(r.center().x, r.top() + 2.0),
                egui::vec2(0.0, -50.0),
                [false, false, true, false],
            ),
            (
                "S",
                |r| egui::pos2(r.center().x, r.bottom() - 2.0),
                egui::vec2(0.0, 50.0),
                [false, false, false, true],
            ),
            (
                "NW",
                |r| egui::pos2(r.left() + 2.0, r.top() + 2.0),
                egui::vec2(-40.0, -40.0),
                [true, false, true, false],
            ),
            (
                "NE",
                |r| egui::pos2(r.right() - 2.0, r.top() + 2.0),
                egui::vec2(40.0, -40.0),
                [false, true, true, false],
            ),
            (
                "SW",
                |r| egui::pos2(r.left() + 2.0, r.bottom() - 2.0),
                egui::vec2(-40.0, 40.0),
                [true, false, false, true],
            ),
            (
                "SE",
                |r| egui::pos2(r.right() - 2.0, r.bottom() - 2.0),
                egui::vec2(40.0, 40.0),
                [false, true, false, true],
            ),
        ];

        for (name, anchor_fn, delta, expected) in canvas_cases {
            let before = cur;
            let from = anchor_fn(before);
            let to = from + delta;
            let _ = step_canvas(vec![egui::Event::PointerMoved(from)]);
            let _ = step_canvas(vec![egui::Event::PointerButton {
                pos: from,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }]);
            let _ = step_canvas(vec![egui::Event::PointerMoved(to)]);
            let _ = step_canvas(vec![egui::Event::PointerButton {
                pos: to,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }]);
            let after = step_canvas(vec![]);
            cur = after;
            let edges = [
                ("left", after.left() - before.left(), delta.x, expected[0]),
                (
                    "right",
                    after.right() - before.right(),
                    delta.x,
                    expected[1],
                ),
                ("top", after.top() - before.top(), delta.y, expected[2]),
                (
                    "bottom",
                    after.bottom() - before.bottom(),
                    delta.y,
                    expected[3],
                ),
            ];
            for (ename, actual, exp_d, should_move) in edges {
                if should_move {
                    assert!(
                        (actual - exp_d).abs() < 4.0,
                        "Canvas Lab [{name}]: {ename} expected ~{exp_d:.1}, got {actual:.1}"
                    );
                } else {
                    assert!(
                        actual.abs() < 1.5,
                        "Canvas Lab [{name}]: {ename} should stay put, moved {actual:.1}"
                    );
                }
            }
        }
    }
}

#[test]
fn sidebar_sections_and_labs_fold_reorder_and_persist() {
    let _theme = theme_guard();
    use agent_lab::model::{RunStatus, Workflow, WorkflowRun};

    let lab_a = Lab::new("AlphaLab", PathBuf::from("/tmp/alpha"), [100.0, 200.0]);
    let lab_b = Lab::new("BetaLab", PathBuf::from("/tmp/beta"), [600.0, 200.0]);
    let lab_c = Lab::new("GammaLab", PathBuf::from("/tmp/gamma"), [1100.0, 200.0]);
    let orig_pos_a = lab_a.canvas_pos;
    let orig_pos_b = lab_b.canvas_pos;

    let agent_a = AgentConfig::new(lab_a.id, "AlphaWorker", "Engineer", Provider::Claude);
    let agent_b = AgentConfig::new(lab_b.id, "BetaWorker", "Researcher", Provider::Agy);
    let mut statuses = HashMap::new();
    statuses.insert(agent_a.id, AgentStatus::Error("build failed".to_string()));
    statuses.insert(agent_b.id, AgentStatus::Idle);

    let mut wf_a = Workflow::new("AlphaFlow");
    wf_a.lab_id = Some(lab_a.id);
    let wf_unassigned = Workflow::new("GlobalFlow");

    let run = WorkflowRun {
        id: uuid::Uuid::new_v4(),
        workflow_id: wf_a.id,
        workflow_name: "AlphaFlow".to_string(),
        trigger_source: "Manual".to_string(),
        initial_input: String::new(),
        status: RunStatus::Succeeded,
        step_runs: Vec::new(),
        started_at: Utc::now(),
        finished_at: Some(Utc::now()),
    };

    let labs = vec![lab_a.clone(), lab_b.clone()];
    let agents = vec![agent_a.clone(), agent_b.clone()];
    let workflows = vec![wf_a.clone(), wf_unassigned.clone()];
    let runs = vec![run];

    let render_sidebar_texts =
        |labs: &[Lab], runs: &[WorkflowRun], state: &SidebarState| -> Vec<(String, egui::Pos2)> {
            let ctx = egui::Context::default();
            theme::apply_all(&ctx, &ThemeConfig::default(), &AppSettings::default());
            let mut show = |ctx: &egui::Context| {
                let _ = show_sidebar(ctx, labs, &agents, &statuses, &workflows, runs, state);
            };
            placed_texts(&ctx, Vec::new(), &mut show);
            placed_texts(&ctx, Vec::new(), &mut show)
        };

    let mut state = SidebarState::default();
    assert_eq!(
        state.section_order,
        vec![
            SidebarSection::RecentRuns,
            SidebarSection::Workflows,
            SidebarSection::LabsAndAgents,
        ]
    );

    let with_runs = render_sidebar_texts(&labs, &runs, &state);
    let y_of = |items: &[(String, egui::Pos2)], needle: &str| -> Option<f32> {
        items.iter().find(|(t, _)| t == needle).map(|(_, p)| p.y)
    };
    let y_runs = y_of(&with_runs, "RECENT RUNS").expect("RECENT RUNS shown");
    let y_wfs = y_of(&with_runs, "WORKFLOWS").expect("WORKFLOWS shown");
    let y_labs = y_of(&with_runs, "LABS & AGENTS").expect("LABS & AGENTS shown");
    assert!(y_runs < y_wfs && y_wfs < y_labs);

    let without_runs = render_sidebar_texts(&labs, &[], &state);
    assert!(y_of(&without_runs, "RECENT RUNS").is_none());
    assert!(
        y_of(&without_runs, "WORKFLOWS").unwrap() < y_of(&without_runs, "LABS & AGENTS").unwrap()
    );

    assert!(state.move_section(SidebarSection::LabsAndAgents, -1, false));
    let moved_no_runs = render_sidebar_texts(&labs, &[], &state);
    assert!(
        y_of(&moved_no_runs, "LABS & AGENTS").unwrap() < y_of(&moved_no_runs, "WORKFLOWS").unwrap()
    );

    assert!(state.move_lab(&labs, lab_b.id, -1));
    let reordered = render_sidebar_texts(&labs, &[], &state);
    assert!(y_of(&reordered, "BetaLab").unwrap() < y_of(&reordered, "AlphaLab").unwrap());
    assert_eq!(labs[0].canvas_pos, orig_pos_a);
    assert_eq!(labs[1].canvas_pos, orig_pos_b);

    state.toggle_lab_folded(lab_a.id);
    let folded = render_sidebar_texts(&labs, &[], &state);
    assert!(y_of(&folded, "AlphaLab").is_some());
    assert!(y_of(&folded, "AlphaWorker").is_none());
    assert!(y_of(&folded, "AlphaFlow").is_none());
    assert!(y_of(&folded, "!1").is_some());
    assert!(y_of(&folded, "BetaWorker").is_some());

    let labs_with_new = vec![lab_a.clone(), lab_b.clone(), lab_c.clone()];
    let ordered_ids: Vec<uuid::Uuid> = state
        .ordered_labs(&labs_with_new)
        .iter()
        .map(|l| l.id)
        .collect();
    assert_eq!(ordered_ids, vec![lab_b.id, lab_a.id, lab_c.id]);

    let store = Store::open_in_memory().unwrap();
    let json = state.to_stored_json().unwrap();
    store.set_setting(SIDEBAR_STATE_KEY, &json).unwrap();
    let loaded =
        SidebarState::from_stored_json(store.get_setting(SIDEBAR_STATE_KEY).unwrap().as_deref());
    assert_eq!(loaded, state);

    let mut pruned = loaded;
    assert!(pruned.forget_lab(lab_a.id));
    assert!(!pruned.is_lab_folded(lab_a.id));
    let remaining = vec![lab_b.clone(), lab_c.clone()];
    let remaining_ids: Vec<uuid::Uuid> = pruned
        .ordered_labs(&remaining)
        .iter()
        .map(|l| l.id)
        .collect();
    assert_eq!(remaining_ids, vec![lab_b.id, lab_c.id]);

    for bad in [
        "",
        "not json",
        "{}",
        r#"{"section_order":["bogus"]}"#,
        r#"{"section_order":["workflows","workflows"]}"#,
        r#"{"old_key":123}"#,
    ] {
        let fallback = SidebarState::from_stored_json(Some(bad));
        assert_eq!(fallback.section_order.len(), 3, "bad={bad}");
        assert!(fallback.section_order.contains(&SidebarSection::RecentRuns));
        assert!(fallback.section_order.contains(&SidebarSection::Workflows));
        assert!(fallback
            .section_order
            .contains(&SidebarSection::LabsAndAgents));
    }
}

fn assert_window_clamps_without_pushing_opposite_edge(
    label: &str,
    ctx: &egui::Context,
    win_id: egui::Id,
    render: &mut dyn FnMut(&egui::Context),
) {
    let mut time = 0.0_f64;
    let mut settled = egui::Rect::NOTHING;
    for i in 0..6 {
        let r = step_window_frame(ctx, win_id, &mut time, vec![], render);
        if i == 3 {
            settled = r;
        }
    }
    if settled.left() < 200.0
        || settled.top() < 160.0
        || settled.right() > 1400.0
        || settled.bottom() > 900.0
    {
        let title_pt = egui::pos2(settled.center().x, settled.top() + 12.0);
        let desired_top_left = egui::pos2(300.0, 180.0);
        let target = title_pt + (desired_top_left - settled.min);
        let _ = drag_window_pointer(ctx, win_id, &mut time, title_pt, target, 4, render);
    }

    type ClampCase = (
        &'static str,
        fn(egui::Rect) -> egui::Pos2,
        egui::Vec2,
        bool,
        bool,
    );
    let cases: [ClampCase; 5] = [
        (
            "left_past_min",
            |r| egui::pos2(r.left(), r.center().y),
            egui::vec2(500.0, 0.0),
            true,
            false,
        ),
        (
            "top_past_min",
            |r| egui::pos2(r.center().x, r.top()),
            egui::vec2(0.0, 500.0),
            false,
            true,
        ),
        (
            "nw_past_min",
            |r| egui::pos2(r.left(), r.top()),
            egui::vec2(500.0, 500.0),
            true,
            true,
        ),
        (
            "ne_past_min",
            |r| egui::pos2(r.right(), r.top()),
            egui::vec2(-500.0, 500.0),
            false,
            true,
        ),
        (
            "sw_past_min",
            |r| egui::pos2(r.left(), r.bottom()),
            egui::vec2(500.0, -500.0),
            true,
            false,
        ),
    ];

    for (name, anchor_fn, delta, check_right, check_bottom) in cases {
        let before = step_window_frame(ctx, win_id, &mut time, vec![], render);
        let from = anchor_fn(before);
        let to = from + delta;
        let _ = step_window_frame(
            ctx,
            win_id,
            &mut time,
            vec![egui::Event::PointerMoved(from)],
            render,
        );
        let _ = step_window_frame(
            ctx,
            win_id,
            &mut time,
            vec![egui::Event::PointerButton {
                pos: from,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
            render,
        );
        let steps = 8usize;
        for step in 1..=steps {
            let t = step as f32 / steps as f32;
            let p = egui::pos2(from.x + (to.x - from.x) * t, from.y + (to.y - from.y) * t);
            let mid = step_window_frame(
                ctx,
                win_id,
                &mut time,
                vec![egui::Event::PointerMoved(p)],
                render,
            );
            if check_right {
                let dr = (mid.right() - before.right()).abs();
                assert!(
                    dr <= 2.5,
                    "{label} [{name}] mid-drag step {step}: right edge drifted by {dr:.1} (before={before:?}, mid={mid:?})"
                );
            }
            if check_bottom {
                let db = (mid.bottom() - before.bottom()).abs();
                assert!(
                    db <= 2.5,
                    "{label} [{name}] mid-drag step {step}: bottom edge drifted by {db:.1} (before={before:?}, mid={mid:?})"
                );
            }
        }
        let after = step_window_frame(
            ctx,
            win_id,
            &mut time,
            vec![egui::Event::PointerButton {
                pos: to,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            render,
        );
        let settled_after = step_window_frame(ctx, win_id, &mut time, vec![], render);
        if check_right {
            let dr = (settled_after.right() - before.right()).abs();
            assert!(
                dr <= 2.5,
                "{label} [{name}]: right edge drifted by {dr:.1} after release (before={before:?}, after={after:?}, settled={settled_after:?})"
            );
        }
        if check_bottom {
            let db = (settled_after.bottom() - before.bottom()).abs();
            assert!(
                db <= 2.5,
                "{label} [{name}]: bottom edge drifted by {db:.1} after release (before={before:?}, after={after:?}, settled={settled_after:?})"
            );
        }
    }

    let before_move = step_window_frame(ctx, win_id, &mut time, vec![], render);
    let title_grab = egui::pos2(before_move.center().x, before_move.top() + 5.5);
    let move_delta = egui::vec2(60.0, 55.0);
    let after_move = drag_window_pointer(
        ctx,
        win_id,
        &mut time,
        title_grab,
        title_grab + move_delta,
        5,
        render,
    );
    assert!(
        (after_move.left() - (before_move.left() + move_delta.x)).abs() <= 4.0
            && (after_move.top() - (before_move.top() + move_delta.y)).abs() <= 4.0,
        "{label} [title_bar_drag_at_5_5px]: expected window to move by {move_delta:?}, moved by ({:.1}, {:.1}) (before={before_move:?}, after={after_move:?})",
        after_move.left() - before_move.left(),
        after_move.top() - before_move.top(),
    );
}

#[test]
fn resizable_windows_anchor_opposite_edge_when_dragged_past_minimum() {
    let _theme = theme_guard();
    use agent_lab::model::{CapabilityState, PresetKind, Workflow};
    use agent_lab::ui::image_picker::{show_image_picker, ImagePickerState};
    use agent_lab::ui::lab_dialog::{
        show_add_agent_dialog, show_connect_labs_dialog, show_lab_dialog, AddAgentDialogState,
        ConnectLabsDialogState, FolderPickerState, FolderPickerTarget, LabDialogState,
    };
    use agent_lab::ui::persona_dialog::{show_persona_dialog, PersonaDialogState};
    use agent_lab::ui::profile_dialog::{show_profile_dialog, ProfileDialogState};
    use agent_lab::ui::workflow_panel::{
        show_workflow_panel, WorkflowPanelState, WorkflowPanelTab,
    };

    let lab1 = Lab::new("Alpha", PathBuf::from("/tmp/alpha"), [220.0, 180.0]);
    let lab2 = Lab::new("Beta", PathBuf::from("/tmp/beta"), [760.0, 180.0]);
    let agent = AgentConfig::new(lab1.id, "Nova", "Engineer", Provider::Claude);
    let labs = vec![lab1.clone(), lab2];
    let agents = vec![agent.clone()];
    let stats = AgentUsageStats::empty(agent.id);

    {
        let ctx = egui::Context::default();
        theme::apply_all(&ctx, &ThemeConfig::default(), &AppSettings::default());
        let mut ws = AgentWindowState::default();
        assert_window_clamps_without_pushing_opposite_edge(
            "AgentWindow(Chat)",
            &ctx,
            egui::Id::new(("agent_win", agent.id)),
            &mut |ctx| {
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
                    &mut ws,
                    None,
                    &[],
                    &[],
                    &[],
                    &[],
                );
            },
        );
    }

    {
        let ctx = egui::Context::default();
        theme::apply_all(&ctx, &ThemeConfig::default(), &AppSettings::default());
        let mut state = AddAgentDialogState::new(lab1.id);
        assert_window_clamps_without_pushing_opposite_edge(
            "AddAgentDialog",
            &ctx,
            egui::Id::new("add_agent_dialog"),
            &mut |ctx| {
                let _ = show_add_agent_dialog(ctx, &mut state, &labs, &[], &[], &[]);
            },
        );
    }

    {
        let ctx = egui::Context::default();
        theme::apply_all(&ctx, &ThemeConfig::default(), &AppSettings::default());
        let wf = Workflow::new("Nightly");
        let workflows = vec![wf.clone()];
        let mut state = WorkflowPanelState {
            tab: WorkflowPanelTab::Editor,
            selected_id: Some(wf.id),
            draft: Some(wf),
            ..Default::default()
        };
        assert_window_clamps_without_pushing_opposite_edge(
            "Workflows",
            &ctx,
            egui::Id::new("workflow_panel_win"),
            &mut |ctx| {
                let _ = show_workflow_panel(ctx, &mut state, &workflows, &[], &labs, &agents);
            },
        );
    }

    {
        let ctx = egui::Context::default();
        theme::apply_all(&ctx, &ThemeConfig::default(), &AppSettings::default());
        let mut state = PersonaDialogState::open(PresetKind::Role);
        assert_window_clamps_without_pushing_opposite_edge(
            "Personas",
            &ctx,
            egui::Id::new("persona_manager_dialog"),
            &mut |ctx| {
                let _ = show_persona_dialog(ctx, &mut state, &[], &agents);
            },
        );
    }

    {
        let ctx = egui::Context::default();
        theme::apply_all(&ctx, &ThemeConfig::default(), &AppSettings::default());
        let mut state = ProfileDialogState::default();
        let caps = CapabilityState::default();
        assert_window_clamps_without_pushing_opposite_edge(
            "Profiles",
            &ctx,
            egui::Id::new("capability_profile_dialog"),
            &mut |ctx| {
                let _ = show_profile_dialog(ctx, &mut state, &caps, &agents);
            },
        );
    }

    {
        let ctx = egui::Context::default();
        theme::apply_all(&ctx, &ThemeConfig::default(), &AppSettings::default());
        let win_id = egui::Id::new("clamp_test_img_picker");
        let mut picker = Some(ImagePickerState::in_dir(PathBuf::from("/tmp")));
        assert_window_clamps_without_pushing_opposite_edge(
            "ImagePicker",
            &ctx,
            win_id,
            &mut |ctx| {
                let _ = show_image_picker(ctx, win_id, &mut picker);
            },
        );
    }

    {
        let ctx = egui::Context::default();
        theme::apply_all(&ctx, &ThemeConfig::default(), &AppSettings::default());
        let mut state = LabDialogState::edit_lab(lab1.clone());
        assert_window_clamps_without_pushing_opposite_edge(
            "LabDialog",
            &ctx,
            egui::Id::new("lab_dialog_win"),
            &mut |ctx| {
                let _ = show_lab_dialog(ctx, &mut state, &[], true, &[]);
            },
        );
    }

    {
        let ctx = egui::Context::default();
        theme::apply_all(&ctx, &ThemeConfig::default(), &AppSettings::default());
        let mut state = LabDialogState::edit_lab(lab1.clone());
        state.folder_picker = Some(FolderPickerState::new(
            PathBuf::from("/tmp"),
            FolderPickerTarget::LabRoot,
        ));
        assert_window_clamps_without_pushing_opposite_edge(
            "FolderPicker",
            &ctx,
            egui::Id::new("folder_picker_modal"),
            &mut |ctx| {
                let _ = show_lab_dialog(ctx, &mut state, &[], true, &[]);
            },
        );
    }

    {
        let ctx = egui::Context::default();
        theme::apply_all(&ctx, &ThemeConfig::default(), &AppSettings::default());
        let mut state = ConnectLabsDialogState::new(&labs);
        assert_window_clamps_without_pushing_opposite_edge(
            "ConnectLabsDialog",
            &ctx,
            egui::Id::new("connect_labs_dialog"),
            &mut |ctx| {
                let _ = show_connect_labs_dialog(ctx, &mut state, &labs, &[], &[], &[]);
            },
        );
    }
}

#[test]
fn resizable_windows_fit_800x500_viewport() {
    let _theme = theme_guard();
    use agent_lab::model::{AgentKind, BrowserAccess, CapabilityState, PresetKind, Workflow};
    use agent_lab::ui::image_picker::{show_image_picker, ImagePickerState};
    use agent_lab::ui::lab_dialog::{
        show_add_agent_dialog, show_connect_labs_dialog, show_lab_dialog, AddAgentDialogState,
        ConnectLabsDialogState, FolderPickerState, FolderPickerTarget, LabDialogState,
    };
    use agent_lab::ui::persona_dialog::{show_persona_dialog, PersonaDialogState};
    use agent_lab::ui::profile_dialog::{show_profile_dialog, ProfileDialogState};
    use agent_lab::ui::workflow_panel::{
        show_workflow_panel, WorkflowPanelState, WorkflowPanelTab,
    };

    let lab1 = Lab::new("Alpha", PathBuf::from("/tmp/alpha"), [40.0, 40.0]);
    let lab2 = Lab::new("Beta", PathBuf::from("/tmp/beta"), [400.0, 40.0]);
    let mut agent = AgentConfig::new(lab1.id, "Nova", "Engineer", Provider::Claude);
    agent.kind = AgentKind::LabOverseer;
    agent.browser_access = BrowserAccess::Attach;
    let labs = vec![lab1.clone(), lab2];
    let agents = vec![agent.clone()];
    let stats = AgentUsageStats::empty(agent.id);

    let check_fit = |name: &str, win_id: egui::Id, render: &mut dyn FnMut(&egui::Context)| {
        let ctx = egui::Context::default();
        theme::apply_all(&ctx, &ThemeConfig::default(), &AppSettings::default());
        for frame in 0..4 {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 500.0),
                )),
                time: Some(frame as f64 * 0.016),
                ..Default::default()
            };
            let _ = ctx.run(raw, |ctx| render(ctx));
        }
        let rect = ctx
            .memory(|m| m.area_rect(win_id))
            .expect("window rect should exist");
        assert!(
            rect.width() <= 800.0 + 1.0 && rect.height() <= 500.0 + 1.0,
            "{name} overflowed 800x500 viewport: rect={rect:?} (size={:?})",
            rect.size()
        );
    };

    for tab in [
        AgentTab::Chat,
        AgentTab::Terminal,
        AgentTab::Browser,
        AgentTab::Status,
        AgentTab::Usage,
        AgentTab::Config,
        AgentTab::Actions,
        AgentTab::Memory,
    ] {
        let mut ws = AgentWindowState {
            active_tab: tab,
            ..Default::default()
        };
        check_fit(
            &format!("AgentWindow({tab:?})"),
            egui::Id::new(("agent_win", agent.id)),
            &mut |ctx| {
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
                    &mut ws,
                    None,
                    &[],
                    &[],
                    &[],
                    &[],
                );
            },
        );
    }

    let mut wf_state = WorkflowPanelState {
        tab: WorkflowPanelTab::History,
        ..Default::default()
    };
    check_fit(
        "Workflows(History)",
        egui::Id::new("workflow_panel_win"),
        &mut |ctx| {
            let _ = show_workflow_panel(ctx, &mut wf_state, &[], &[], &labs, &agents);
        },
    );

    let wf = Workflow::new("Nightly");
    let workflows = vec![wf.clone()];
    let mut wf_ed = WorkflowPanelState {
        tab: WorkflowPanelTab::Editor,
        selected_id: Some(wf.id),
        draft: Some(wf),
        ..Default::default()
    };
    check_fit(
        "Workflows(Editor)",
        egui::Id::new("workflow_panel_win"),
        &mut |ctx| {
            let _ = show_workflow_panel(ctx, &mut wf_ed, &workflows, &[], &labs, &agents);
        },
    );

    let mut p_state = PersonaDialogState::open(PresetKind::Role);
    check_fit(
        "Personas",
        egui::Id::new("persona_manager_dialog"),
        &mut |ctx| {
            let _ = show_persona_dialog(ctx, &mut p_state, &[], &agents);
        },
    );

    let mut prof_state = ProfileDialogState::default();
    let caps = CapabilityState::default();
    check_fit(
        "Profiles",
        egui::Id::new("capability_profile_dialog"),
        &mut |ctx| {
            let _ = show_profile_dialog(ctx, &mut prof_state, &caps, &agents);
        },
    );

    let img_id = egui::Id::new("fit_img_picker");
    let mut picker = Some(ImagePickerState::in_dir(PathBuf::from("/tmp")));
    check_fit("ImagePicker", img_id, &mut |ctx| {
        let _ = show_image_picker(ctx, img_id, &mut picker);
    });

    let mut lab_state = LabDialogState::edit_lab(lab1.clone());
    check_fit("LabDialog", egui::Id::new("lab_dialog_win"), &mut |ctx| {
        let _ = show_lab_dialog(ctx, &mut lab_state, &[], true, &[]);
    });

    let mut fp_state = LabDialogState::edit_lab(lab1.clone());
    fp_state.folder_picker = Some(FolderPickerState::new(
        PathBuf::from("/tmp"),
        FolderPickerTarget::LabRoot,
    ));
    check_fit(
        "FolderPicker",
        egui::Id::new("folder_picker_modal"),
        &mut |ctx| {
            let _ = show_lab_dialog(ctx, &mut fp_state, &[], true, &[]);
        },
    );

    let mut add_state = AddAgentDialogState::new(lab1.id);
    check_fit(
        "AddAgentDialog",
        egui::Id::new("add_agent_dialog"),
        &mut |ctx| {
            let _ = show_add_agent_dialog(ctx, &mut add_state, &labs, &[], &[], &[]);
        },
    );

    let mut conn_state = ConnectLabsDialogState::new(&labs);
    check_fit(
        "ConnectLabsDialog",
        egui::Id::new("connect_labs_dialog"),
        &mut |ctx| {
            let _ = show_connect_labs_dialog(ctx, &mut conn_state, &labs, &[], &[], &[]);
        },
    );
}

#[test]
fn sidebar_uses_only_available_font_glyphs_and_never_overlaps_long_lab_names() {
    let _theme = theme_guard();
    use agent_lab::model::{RunStatus, Workflow, WorkflowRun};

    let lab_long = Lab::new(
        "Agent Lab Project — Very Long Workspace Name",
        PathBuf::from("/tmp/long-lab"),
        [100.0, 100.0],
    );
    let lab_other = Lab::new("Beta", PathBuf::from("/tmp/beta"), [500.0, 100.0]);
    let agent = AgentConfig::new(lab_long.id, "Worker", "Engineer", Provider::Claude);
    let mut statuses = HashMap::new();
    statuses.insert(agent.id, AgentStatus::Error("err".into()));
    let wf = Workflow::new("Flow");
    let run = WorkflowRun {
        id: uuid::Uuid::new_v4(),
        workflow_id: wf.id,
        workflow_name: "Flow".to_string(),
        trigger_source: "Manual".to_string(),
        initial_input: String::new(),
        status: RunStatus::Succeeded,
        step_runs: Vec::new(),
        started_at: Utc::now(),
        finished_at: Some(Utc::now()),
    };

    let labs = vec![lab_long.clone(), lab_other];
    let agents = vec![agent];
    let workflows = vec![wf];
    let runs = vec![run];

    let mut state = SidebarState::default();
    state.toggle_lab_folded(lab_long.id);

    for width in [235.0_f32, 190.0_f32] {
        let ctx = egui::Context::default();
        theme::apply_all(&ctx, &ThemeConfig::default(), &AppSettings::default());
        let mut last_shapes = Vec::new();
        for frame in 0..3 {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width + 400.0, 700.0),
                )),
                time: Some(frame as f64 * 0.016),
                ..Default::default()
            };
            let out = ctx.run(raw, |ctx| {
                let _ = show_sidebar(ctx, &labs, &agents, &statuses, &workflows, &runs, &state);
            });
            last_shapes = out.shapes;
            if frame == 0 {
                if let Some(mut panel_state) =
                    egui::panel::PanelState::load(&ctx, egui::Id::new("agent_lab_sidebar"))
                {
                    panel_state.rect.max.x = panel_state.rect.min.x + width;
                    ctx.data_mut(|d| {
                        d.insert_persisted(egui::Id::new("agent_lab_sidebar"), panel_state)
                    });
                }
            }
        }

        let mut text_rects: Vec<(String, egui::Rect)> = Vec::new();
        let mut visible_icon_strokes: usize = 0;
        fn visit(
            shape: &egui::Shape,
            ctx: &egui::Context,
            out: &mut Vec<(String, egui::Rect)>,
            icon_strokes: &mut usize,
        ) {
            match shape {
                egui::Shape::Text(ts) => {
                    let text = ts.galley.text().to_string();
                    for section in &ts.galley.job.sections {
                        let font_id = &section.format.font_id;
                        for ch in text[section.byte_range.clone()].chars() {
                            if ch.is_whitespace() {
                                continue;
                            }
                            let has = ctx.fonts(|f| {
                                let mut lock = f.lock();
                                lock.fonts.font(font_id).has_glyph(ch)
                            });
                            assert!(
                                has,
                                "sidebar rendered glyph {ch:?} (U+{:04X}) missing from font {font_id:?} in text {text:?}",
                                ch as u32
                            );
                        }
                    }
                    let rect = ts.galley.rect.translate(ts.pos.to_vec2());
                    out.push((text, rect));
                }
                egui::Shape::LineSegment { points, stroke } => {
                    if stroke.width > 0.0
                        && stroke.color.a() > 0
                        && points[0].distance(points[1]) > 1.0
                    {
                        *icon_strokes += 1;
                    }
                }
                egui::Shape::Vec(v) => {
                    for s in v {
                        visit(s, ctx, out, icon_strokes);
                    }
                }
                _ => {}
            }
        }
        for cs in &last_shapes {
            visit(&cs.shape, &ctx, &mut text_rects, &mut visible_icon_strokes);
        }
        assert!(
            visible_icon_strokes >= 24,
            "width={width}: expected at least 24 visible painted chevron strokes in sidebar, got {visible_icon_strokes}"
        );

        let name_rect = text_rects
            .iter()
            .find(|(t, _)| t.starts_with("Agent Lab"))
            .expect("long lab name rendered")
            .1;
        let badge_rect = text_rects
            .iter()
            .find(|(t, _)| t == "!1")
            .expect("error badge rendered")
            .1;
        let plus_rect = text_rects
            .iter()
            .find(|(t, _)| t == "+")
            .expect("+ button rendered")
            .1;
        assert!(
            name_rect.right() <= badge_rect.left() + 1.0,
            "width={width}: lab name {name_rect:?} overlapped badge {badge_rect:?}"
        );
        assert!(
            name_rect.right() <= plus_rect.left() + 1.0,
            "width={width}: lab name {name_rect:?} overlapped + button {plus_rect:?}"
        );
    }
}

fn agent_tab_text(agent: &AgentConfig, lab: &Lab, active_tab: AgentTab) -> String {
    let mut win_state = AgentWindowState {
        active_tab,
        ..Default::default()
    };
    agent_window_text(agent, lab, &mut win_state)
}

fn agent_window_text(agent: &AgentConfig, lab: &Lab, win_state: &mut AgentWindowState) -> String {
    agent_window_text_with(agent, lab, &AgentStatus::Idle, win_state)
}

fn agent_window_text_with(
    agent: &AgentConfig,
    lab: &Lab,
    status: &AgentStatus,
    win_state: &mut AgentWindowState,
) -> String {
    let ctx = egui::Context::default();
    let stats = AgentUsageStats::empty(agent.id);
    let labs = [lab.clone()];
    let mut show = |ctx: &egui::Context| {
        let _ = show_agent_window(
            ctx,
            agent,
            &labs,
            status,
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
            &[],
            &[],
        );
    };
    let mut texts = frame_texts(&ctx, &mut show);
    let window = egui::Id::new(("agent_win", agent.id));
    let center = ctx.memory(|m| m.area_rect(window)).unwrap().center();
    for _ in 0..12 {
        let events = vec![
            egui::Event::PointerMoved(center),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -200.0),
                modifiers: egui::Modifiers::default(),
            },
        ];
        let raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1400.0, 900.0),
            )),
            events,
            ..Default::default()
        };
        let out = ctx.run(raw_input, &mut show);
        texts.extend(rendered_texts(&out.shapes));
    }
    texts.join("\n")
}

#[test]
fn unsupported_agents_are_shown_with_the_reason_they_cannot_run() {
    let _theme = theme_guard();
    let lab = Lab::new("Main", PathBuf::from("/tmp"), [0.0, 0.0]);
    let provider = Provider::Unsupported;
    let agent = AgentConfig::new(lab.id, "Hera", "Engineer", provider);
    let reason = provider.run_blocker().unwrap();

    let chat = agent_tab_text(&agent, &lab, AgentTab::Chat);
    assert!(chat.contains(provider.short_badge()), "{chat}");
    assert!(chat.contains(reason), "{chat}");
    assert!(!chat.contains("subscription"), "{chat}");

    let config = agent_tab_text(&agent, &lab, AgentTab::Config);
    assert!(config.contains(provider.label()), "{config}");
    assert!(config.contains(reason), "{config}");

    assert_no_terminal_and_no_quota(&agent, &lab);
}

fn assert_no_terminal_and_no_quota(agent: &AgentConfig, lab: &Lab) {
    let terminal = agent_tab_text(agent, lab, AgentTab::Terminal);
    let note = agent.provider.terminal_blocker().unwrap();
    assert!(terminal.contains(note), "{terminal}");
    assert!(!terminal.contains("Start Terminal"), "{terminal}");

    let usage = agent_tab_text(agent, lab, AgentTab::Usage);
    assert!(usage.contains("No subscription quota"), "{usage}");
    assert!(!usage.contains("ANTIGRAVITY"), "{usage}");
    assert!(!usage.contains("CLAUDE CODE"), "{usage}");
}

#[test]
fn hermes_agents_are_described_by_what_hermes_really_does() {
    let _theme = theme_guard();
    let lab = Lab::new("Main", PathBuf::from("/tmp"), [0.0, 0.0]);
    let mut agent = AgentConfig::new(lab.id, "Hera", "Engineer", Provider::Hermes);

    let chat = agent_tab_text(&agent, &lab, AgentTab::Chat);
    assert!(chat.contains("HERMES"), "{chat}");
    assert!(chat.contains("your own model server"), "{chat}");
    assert!(!chat.contains("subscription"), "{chat}");

    let config = agent_tab_text(&agent, &lab, AgentTab::Config);
    for expected in [
        "\nHermes\n",
        "qwen4",
        "Low",
        "--yolo",
        "share one Hermes profile",
        "Browser Access is not available",
        "does not keep an agent inside its folders",
    ] {
        assert!(config.contains(expected), "{expected}: {config}");
    }
    for absent in [
        "CLI Default",
        "Capabilities:",
        "Browser Access:",
        "Start fresh session",
    ] {
        assert!(!config.contains(absent), "{absent}: {config}");
    }

    agent.session_id = Some("local-1".to_string());
    let config = agent_tab_text(&agent, &lab, AgentTab::Config);
    assert!(config.contains("Start fresh session"), "{config}");
    assert!(!config.contains("starts a fresh session"), "{config}");

    let usage = agent_tab_text(&agent, &lab, AgentTab::Usage);
    assert!(usage.contains("Not reported"), "{usage}");
    assert!(usage.contains("Unknown"), "{usage}");
    assert_no_terminal_and_no_quota(&agent, &lab);
}

#[test]
fn a_hermes_change_that_ends_the_session_is_announced_before_saving() {
    let _theme = theme_guard();
    let lab = Lab::new("Main", PathBuf::from("/tmp"), [0.0, 0.0]);
    let mut agent = AgentConfig::new(lab.id, "Hera", "Engineer", Provider::Hermes);
    agent.session_id = Some("local-1".to_string());
    type Change = (bool, fn(&mut AgentConfig));
    let changes: [Change; 5] = [
        (true, |a| a.model = Some("glimmer".into())),
        (true, |a| a.effort = Some(EffortLevel::High)),
        (true, |a| a.permission_mode = PermissionMode::Auto),
        (false, |a| a.model = None),
        (false, |a| a.name = "Rhea".into()),
    ];
    for (is_announced, change) in changes {
        let mut draft = agent.clone();
        change(&mut draft);
        let mut win_state = AgentWindowState {
            active_tab: AgentTab::Config,
            config_baseline: Some(agent.clone()),
            config_draft: Some(draft),
            ..Default::default()
        };
        let text = agent_window_text(&agent, &lab, &mut win_state);
        assert_eq!(
            text.contains("starts a fresh session with the next message"),
            is_announced,
            "{text}"
        );
    }
}

#[test]
fn hermes_is_offered_for_new_workers_but_not_for_overseers_or_other_agents() {
    use agent_lab::ui::lab_dialog::{
        show_add_agent_dialog, show_lab_dialog, AddAgentDialogState, LabDialogState,
    };

    let _theme = theme_guard();
    let lab = Lab::new("Main", PathBuf::from("/tmp"), [0.0, 0.0]);
    let ctx = egui::Context::default();
    let mut add = AddAgentDialogState::new(lab.id);
    let add_texts = frame_texts(&ctx, |ctx| {
        let _ = show_add_agent_dialog(ctx, &mut add, std::slice::from_ref(&lab), &[], &[], &[]);
    })
    .join("\n");
    assert!(add_texts.contains("Claude Code"), "{add_texts}");
    assert!(add_texts.contains("Hermes Agent (hermes)"), "{add_texts}");
    assert!(!add_texts.contains("Hermes profile"), "{add_texts}");

    let ctx = egui::Context::default();
    let mut new_lab = LabDialogState::new_lab([0.0, 0.0], PathBuf::from("/tmp"));
    let lab_texts = frame_texts(&ctx, |ctx| {
        let _ = show_lab_dialog(ctx, &mut new_lab, &[], true, &[]);
    })
    .join("\n");
    assert!(lab_texts.contains("Claude Code"), "{lab_texts}");
    assert!(!lab_texts.contains("Hermes"), "{lab_texts}");

    let worker = AgentConfig::new(lab.id, "Atlas", "Engineer", Provider::Claude);
    let overseer = AgentConfig::new_lab_overseer(lab.id, Provider::Claude);
    for (agent, is_offered) in [(worker, true), (overseer, false)] {
        let config = agent_tab_text(&agent, &lab, AgentTab::Config);
        assert!(config.contains("Antigravity (agy)"), "{config}");
        assert_eq!(config.contains("Hermes"), is_offered, "{config}");
    }
}

struct WindowBench {
    ctx: egui::Context,
    agent: AgentConfig,
    lab: Lab,
    status: AgentStatus,
    win_state: AgentWindowState,
    actions: Vec<AgentWindowAction>,
}

impl WindowBench {
    fn new(agent: AgentConfig, lab: Lab, status: AgentStatus, active_tab: AgentTab) -> Self {
        Self {
            ctx: egui::Context::default(),
            agent,
            lab,
            status,
            win_state: AgentWindowState {
                active_tab,
                ..Default::default()
            },
            actions: Vec::new(),
        }
    }

    fn frame(&mut self, events: Vec<egui::Event>) -> egui::FullOutput {
        let raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1400.0, 900.0),
            )),
            events,
            ..Default::default()
        };
        let stats = AgentUsageStats::empty(self.agent.id);
        let ctx = self.ctx.clone();
        ctx.run(raw_input, |ctx| {
            self.actions.extend(show_agent_window(
                ctx,
                &self.agent,
                std::slice::from_ref(&self.lab),
                &self.status,
                &[],
                &[],
                &stats,
                None,
                &[],
                None,
                &mut self.win_state,
                None,
                &[],
                &[],
                &[],
                &[],
            ));
        })
    }

    fn click(&mut self, label: &str) -> String {
        for _ in 0..3 {
            self.frame(Vec::new());
        }
        let out = self.frame(Vec::new());
        let pos = text_position(&out.shapes, label);
        let pos = pos.unwrap_or_else(|| panic!("{label} is not visible"));
        for pressed in [true, false] {
            self.frame(vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]);
        }
        rendered_texts(&self.frame(Vec::new()).shapes).join("\n")
    }
}

#[test]
fn switching_a_saved_agent_to_hermes_proposes_bypass_and_says_so_before_saving() {
    let _theme = theme_guard();
    let lab = Lab::new("Main", PathBuf::from("/tmp"), [0.0, 0.0]);
    let mut agent = AgentConfig::new(lab.id, "Atlas", "Engineer", Provider::Claude);
    agent.model = Some("opus".to_string());
    agent.effort = Some(EffortLevel::High);
    agent.permission_mode = PermissionMode::Plan;
    agent.capability_profile_id = Some("lean".to_string());
    agent.browser_access = agent_lab::model::BrowserAccess::Attach;
    let labs = [lab.clone()];
    let mut window = WindowBench::new(agent.clone(), lab, AgentStatus::Idle, AgentTab::Config);

    let text = window.click("Hermes");
    let draft = window.win_state.config_draft.clone().unwrap();
    assert_eq!(draft.provider, Provider::Hermes);
    assert_eq!(draft.model.as_deref(), Some("qwen4"));
    assert_eq!(draft.effort, Some(EffortLevel::Low));
    assert_eq!(draft.permission_mode, PermissionMode::Bypass);
    assert_eq!(window.win_state.custom_model_input, "qwen4");
    let note = "Saving switches this agent to Hermes and changes its permission mode from Plan";
    assert!(text.contains(note), "{text}");
    assert!(text.contains("without asking"), "{text}");
    let saved = agent_lab::app::merge_saved_agent(&agent, draft, Some(&agent), &labs);
    assert_eq!(saved.permission_mode, PermissionMode::Bypass);
    assert_eq!(saved.capability_profile_id, None);
    assert_eq!(saved.browser_access, agent_lab::model::BrowserAccess::Off);

    let text = window.click("Claude Code");
    assert!(!text.contains("Saving switches this agent"), "{text}");
    let draft = window.win_state.config_draft.clone().unwrap();
    assert!(!is_config_dirty(&agent, &draft), "{draft:?}");
    assert_eq!(window.win_state.custom_model_input, "opus");

    window.click("Hermes");
    window.click("Antigravity (agy)");
    let draft = window.win_state.config_draft.clone().unwrap();
    assert_eq!(draft.provider, Provider::Agy);
    assert_eq!(draft.permission_mode, PermissionMode::Plan);
}

#[test]
fn both_hermes_model_pickers_offer_the_uncensored_qwen4() {
    use agent_lab::ui::lab_dialog::{
        apply_provider_switch, show_add_agent_dialog, AddAgentDialogState,
    };

    const NEW_MODEL: &str = "qwen4-uncensored";
    let _theme = theme_guard();
    let lab = Lab::new("Main", PathBuf::from("/tmp"), [0.0, 0.0]);

    let agent = AgentConfig::new(lab.id, "Hera", "Engineer", Provider::Hermes);
    let mut window = WindowBench::new(agent, lab.clone(), AgentStatus::Idle, AgentTab::Config);
    window.frame(Vec::new());
    window.win_state.custom_model_input.clear();
    window.click("qwen4");
    window.click(NEW_MODEL);
    let draft = window.win_state.config_draft.clone().unwrap();
    assert_eq!(draft.model.as_deref(), Some(NEW_MODEL));
    assert_eq!(window.win_state.custom_model_input, NEW_MODEL);

    let ctx = egui::Context::default();
    let mut add = AddAgentDialogState::new(lab.id);
    apply_provider_switch(&mut add.agent, Provider::Agy, Provider::Hermes);
    assert_eq!(add.agent.model.as_deref(), Some("qwen4"));
    for label in ["qwen4", NEW_MODEL] {
        click_text(&ctx, label, |ctx| {
            let labs = std::slice::from_ref(&lab);
            let _ = show_add_agent_dialog(ctx, &mut add, labs, &[], &[], &[]);
        });
    }
    assert_eq!(add.agent.model.as_deref(), Some(NEW_MODEL));
}

#[test]
fn a_saved_hermes_agent_does_not_keep_its_bypass_when_it_is_switched_away() {
    let _theme = theme_guard();
    let lab = Lab::new("Main", PathBuf::from("/tmp"), [0.0, 0.0]);
    let agent = AgentConfig::new(lab.id, "Hera", "Engineer", Provider::Hermes);
    let mut window = WindowBench::new(agent.clone(), lab, AgentStatus::Idle, AgentTab::Config);
    window.click("Claude Code");
    let draft = window.win_state.config_draft.clone().unwrap();
    assert_eq!(draft.permission_mode, PermissionMode::AcceptEdits);
    assert_eq!((draft.model.clone(), draft.effort), (None, None));
    window.click("Hermes");
    let draft = window.win_state.config_draft.clone().unwrap();
    assert!(!is_config_dirty(&agent, &draft), "{draft:?}");
}

#[test]
fn a_held_queue_can_be_released_from_the_chat_of_a_waiting_agent() {
    let _theme = theme_guard();
    let lab = Lab::new("Main", PathBuf::from("/tmp"), [0.0, 0.0]);
    let agent = AgentConfig::new(lab.id, "Hera", "Engineer", Provider::Hermes);
    let held = AgentStatus::Waiting {
        model: "qwen4".to_string(),
        place: 1,
        held_until: Some(Utc::now() + chrono::Duration::minutes(12)),
    };
    let mut window = WindowBench::new(agent, lab, held, AgentTab::Chat);
    let text = window.click("Start now anyway");
    assert!(text.contains("at most 12 minutes"), "{text}");
    assert!(text.contains("may still change files"), "{text}");
    let released = |a: &AgentWindowAction| matches!(a, AgentWindowAction::ReleaseHermesQueue);
    assert_eq!(window.actions.iter().filter(|a| released(a)).count(), 1);

    window.status = AgentStatus::Waiting {
        model: "qwen4".to_string(),
        place: 1,
        held_until: None,
    };
    let text = rendered_texts(&window.frame(Vec::new()).shapes).join("\n");
    assert!(!text.contains("Start now anyway"), "{text}");
}

#[test]
fn switching_a_new_agent_to_hermes_sets_its_defaults_and_switching_back_drops_them() {
    use agent_lab::ui::lab_dialog::apply_provider_switch;

    let mut agent = AgentConfig::new(uuid::Uuid::new_v4(), "New", "Engineer", Provider::Claude);
    agent.model = Some("opus".to_string());
    agent.permission_mode = PermissionMode::Plan;
    agent.capability_profile_id = Some("lean".to_string());
    apply_provider_switch(&mut agent, Provider::Claude, Provider::Hermes);
    assert_eq!(agent.model.as_deref(), Some("qwen4"));
    assert_eq!(agent.effort, Some(EffortLevel::Low));
    assert_eq!(agent.permission_mode, PermissionMode::Bypass);
    assert_eq!(agent.capability_profile_id, None);

    apply_provider_switch(&mut agent, Provider::Hermes, Provider::Agy);
    assert_eq!(agent.model, None);
    assert_eq!(agent.effort, None);
    assert_eq!(agent.permission_mode, PermissionMode::AcceptEdits);

    agent.permission_mode = PermissionMode::Plan;
    apply_provider_switch(&mut agent, Provider::Agy, Provider::Claude);
    assert_eq!(agent.permission_mode, PermissionMode::Plan);
}

#[test]
fn a_new_hermes_agent_shows_its_defaults_and_asks_for_a_missing_provider_name() {
    use agent_lab::runtime::hermes::HERMES_PROVIDER_MISSING;
    use agent_lab::ui::lab_dialog::{
        apply_provider_switch, show_add_agent_dialog, AddAgentAction, AddAgentDialogState,
    };

    let _theme = theme_guard();
    let lab = Lab::new("Main", PathBuf::from("/tmp"), [0.0, 0.0]);
    for is_ready in [false, true] {
        let ctx = egui::Context::default();
        let mut add = AddAgentDialogState::new(lab.id);
        add.is_hermes_ready = is_ready;
        apply_provider_switch(&mut add.agent, Provider::Agy, Provider::Hermes);
        add.agent.model = Some(" my-model ".to_string());
        let mut action = None;
        let mut events: Vec<egui::Event> = Vec::new();
        let mut frame = |events: &mut Vec<egui::Event>| {
            let raw_input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1400.0, 1000.0),
                )),
                events: std::mem::take(events),
                ..Default::default()
            };
            ctx.run(raw_input, |ctx| {
                let labs = std::slice::from_ref(&lab);
                let shown = show_add_agent_dialog(ctx, &mut add, labs, &[], &[], &[]);
                action = action.take().or(shown);
            })
        };
        let mut texts = Vec::new();
        let mut create_at = None;
        for _ in 0..12 {
            let out = frame(&mut events);
            texts.extend(rendered_texts(&out.shapes));
            create_at = text_position(&out.shapes, "Create Agent").or(create_at);
            let window = ctx.memory(|m| m.area_rect(egui::Id::new("add_agent_dialog")));
            events = vec![
                egui::Event::PointerMoved(window.unwrap().center()),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0.0, -200.0),
                    modifiers: egui::Modifiers::default(),
                },
            ];
        }
        let texts = texts.join("\n");
        for expected in [
            "Custom Model ID:",
            "my-model",
            "Low",
            "Bypass",
            "--yolo",
            "share one Hermes profile",
        ] {
            assert!(texts.contains(expected), "{expected}: {texts}");
        }
        assert!(!texts.contains("Capabilities:"), "{texts}");
        assert_eq!(texts.contains(HERMES_PROVIDER_MISSING), !is_ready);

        let pos = create_at.expect("the Create Agent button was never shown");
        for pressed in [true, false] {
            events = vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ];
            frame(&mut events);
        }
        let Some(AddAgentAction::Create(created)) = action else {
            panic!("no agent was created");
        };
        assert_eq!(created.provider, Provider::Hermes);
        assert_eq!(created.model.as_deref(), Some("my-model"));
    }
}

fn text_position(shapes: &[egui::epaint::ClippedShape], wanted: &str) -> Option<egui::Pos2> {
    fn find(shape: &egui::Shape, wanted: &str) -> Option<egui::Pos2> {
        match shape {
            egui::Shape::Text(t) if t.galley.text() == wanted => {
                Some(t.pos + t.galley.size() / 2.0)
            }
            egui::Shape::Vec(shapes) => shapes.iter().find_map(|s| find(s, wanted)),
            _ => None,
        }
    }
    shapes
        .iter()
        .filter_map(|s| find(&s.shape, wanted).filter(|pos| s.clip_rect.contains(*pos)))
        .next_back()
}

#[test]
fn the_chat_of_a_waiting_agent_says_what_it_waits_for() {
    let _theme = theme_guard();
    let lab = Lab::new("Main", PathBuf::from("/tmp"), [0.0, 0.0]);
    let agent = AgentConfig::new(lab.id, "Hera", "Engineer", Provider::Hermes);
    let waiting = AgentStatus::Waiting {
        model: "qwen4".to_string(),
        place: 2,
        held_until: None,
    };
    let loading = AgentStatus::Loading {
        model: "qwen4".to_string(),
    };
    for (status, note) in [
        (waiting, "Waiting for qwen4, number 2 in the queue."),
        (loading, "Loading qwen4, can take up to 3 minutes."),
    ] {
        let mut win_state = AgentWindowState::default();
        let text = agent_window_text_with(&agent, &lab, &status, &mut win_state);
        assert!(text.contains(note), "{text}");
    }
}

#[test]
fn the_hermes_server_address_is_optional_and_a_bad_one_is_named() {
    let _theme = theme_guard();
    const PROBLEM: &str = "Not saved.";
    for (address, is_bad) in [
        ("", false),
        ("http://192.168.1.10:8080/v1", false),
        ("https://models.home", true),
        ("http://models.home/v1?api_key=sk-5150", true),
        ("models.home:port", true),
    ] {
        let settings = AppSettings {
            hermes_server: address.to_string(),
            ..AppSettings::default()
        };
        let raw = serde_json::to_string(&settings).unwrap();
        let stored: AppSettings = serde_json::from_str(&raw).unwrap();
        assert_eq!(stored.hermes_server, if is_bad { "" } else { address });
        assert!(!raw.contains("5150"), "{raw}");

        let mut app_cfg = AppSettings {
            hermes_server: address.to_string(),
            ..AppSettings::default()
        };
        let mut theme_cfg = ThemeConfig::default();
        let mut panel_state = SettingsPanelState {
            tab: SettingsTab::Workspace,
            ..Default::default()
        };
        let raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 4000.0),
            )),
            ..Default::default()
        };
        let out = egui::Context::default().run(raw_input, |ctx| {
            let _ = show_settings_panel(
                ctx,
                &mut panel_state,
                &mut theme_cfg,
                &mut app_cfg,
                true,
                true,
            );
        });
        let text = rendered_texts(&out.shapes).join("\n");
        assert!(text.contains("Server Address"), "{text}");
        assert_eq!(text.contains(PROBLEM), is_bad, "{address}: {text}");
    }
}

#[test]
fn the_workflow_editor_explains_a_mode_that_hermes_refuses() {
    let _theme = theme_guard();
    let lab = Lab::new("Main", PathBuf::from("/tmp"), [0.0, 0.0]);
    let refused = PermissionMode::Plan.description_for(Provider::Hermes);
    for (provider, mode, is_explained) in [
        (Provider::Hermes, Some(PermissionMode::Plan), true),
        (Provider::Hermes, Some(PermissionMode::Sandbox), true),
        (Provider::Hermes, Some(PermissionMode::Auto), false),
        (Provider::Hermes, None, false),
        (Provider::Claude, Some(PermissionMode::Plan), false),
    ] {
        let agent = AgentConfig::new(lab.id, "Hera", "Engineer", provider);
        let mut workflow = agent_lab::model::Workflow::new("Nightly");
        let mut step = agent_lab::model::WorkflowStep::new(0, agent.id, "go");
        step.permission_override = mode;
        workflow.steps.push(step);
        let mut state = agent_lab::ui::workflow_panel::WorkflowPanelState {
            selected_id: Some(workflow.id),
            draft: Some(workflow.clone()),
            ..Default::default()
        };
        let (labs, agents, workflows) = ([lab.clone()], [agent], [workflow]);
        let text = frame_texts(&egui::Context::default(), |ctx| {
            let _ = agent_lab::ui::workflow_panel::show_workflow_panel(
                ctx,
                &mut state,
                &workflows,
                &[],
                &labs,
                &agents,
            );
        })
        .join("\n");
        assert_eq!(
            text.contains(refused),
            is_explained,
            "{provider:?} {mode:?}: {text}"
        );
    }
}
