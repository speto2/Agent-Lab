use agent_lab::db::Store;
use agent_lab::model::{
    AgentConfig, AgentStatus, AgentUsageStats, AgyQuotaSnapshot, ClaudeDailyActivity,
    ClaudeRateLimitWindow, ClaudeUsageSnapshot, Lab, Provider, QuotaBucket, QuotaGroup,
};
use agent_lab::sim::WorldSim;
use agent_lab::ui::agent_window::{show_agent_window, AgentTab, AgentWindowState};
use agent_lab::ui::canvas::{show_world_canvas, CanvasCamera, CanvasInteraction};
use agent_lab::ui::sidebar::show_sidebar;
use agent_lab::ui::theme::{self, ThemeConfig, THEME_SETTINGS_KEY};
use agent_lab::ui::theme_dialog::show_theme_dialog;
use agent_lab::ui::top_bar::show_top_bar;
use chrono::{Duration, Utc};
use eframe::egui;
use std::collections::HashMap;
use std::path::PathBuf;

#[test]
fn agent_usage_tab_and_top_bar_render_finite_geometry_without_panicking() {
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
            AgentTab::Status,
            AgentTab::Usage,
            AgentTab::Config,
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
                        true,
                        &statuses,
                        Some(&agy_quota),
                        Some(&claude_stats),
                        &[],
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
    let store = Store::open_in_memory().expect("in-memory sqlite store");
    let custom = ThemeConfig::phosphor_crt();
    let raw = serde_json::to_string(&custom).unwrap();
    store.set_setting(THEME_SETTINGS_KEY, &raw).unwrap();
    let loaded_raw = store.get_setting(THEME_SETTINGS_KEY).unwrap().unwrap();
    let loaded: ThemeConfig = serde_json::from_str(&loaded_raw).unwrap();
    assert_eq!(loaded, custom);

    let ctx = egui::Context::default();
    let mut theme_cfg = ThemeConfig::default();
    theme::apply_theme(&ctx, &theme_cfg);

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

    let raw_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1400.0, 860.0),
        )),
        ..Default::default()
    };
    let full_output = ctx.run(raw_input, |ctx| {
        let _ = show_top_bar(ctx, true, false, true, &statuses, None, None, &[]);
        let _ = show_sidebar(ctx, &labs, &agents, &statuses, &[], &[]);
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
                );
            });
        let _ = show_theme_dialog(ctx, &mut theme_cfg);
    });

    let clipped = ctx.tessellate(full_output.shapes, full_output.pixels_per_point);
    assert!(
        !clipped.is_empty(),
        "redesigned workspace should emit render primitives"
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
