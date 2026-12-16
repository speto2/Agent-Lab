use chrono::{Local, Utc};
use eframe::egui::{self, RichText};
use std::collections::HashMap;
use uuid::Uuid;

use crate::model::{AgentStatus, AgyQuotaSnapshot, ClaudeUsageSnapshot, WorkflowRun};
use crate::ui::theme;

#[derive(Debug, Clone)]
pub enum TopBarAction {
    NewLab,
    ConnectLabs,
    ToggleWorkflows,
    FitView,
    RefreshDiscovery,
    ToggleSidebar,
    ToggleSettings,
    TogglePersonaManager,
    SetSchedulerEnabled(bool),
    /// Open the Environment Overseer's Actions tab (pending approvals).
    OpenApprovals,
}

#[allow(clippy::too_many_arguments)]
pub fn show_top_bar(
    ctx: &egui::Context,
    sidebar_open: bool,
    workflows_open: bool,
    persona_open: bool,
    settings_open: bool,
    scheduler_enabled: bool,
    statuses: &HashMap<Uuid, AgentStatus>,
    agy_quota: Option<&AgyQuotaSnapshot>,
    claude_stats: Option<&ClaudeUsageSnapshot>,
    runs: &[WorkflowRun],
    pending_approvals: usize,
) -> Vec<TopBarAction> {
    let mut actions = Vec::new();
    let pal = theme::palette();
    let typo = theme::typography();
    let bar_height = 42.0_f32.max(typo.ui_font_size * 2.5 + 9.0);
    let busy_agents = statuses.values().filter(|s| s.is_busy()).count();
    let attention_agents = statuses
        .values()
        .filter(|s| matches!(s, AgentStatus::NeedsApproval { .. } | AgentStatus::Error(_)))
        .count();
    let running_wfs = runs
        .iter()
        .filter(|r| r.status == crate::model::RunStatus::Running)
        .count();

    egui::TopBottomPanel::top("agent_lab_top_bar")
        .exact_height(bar_height)
        .frame(
            egui::Frame::NONE
                .fill(pal.bg_panel)
                .inner_margin(egui::Margin::symmetric(10, 6))
                .stroke(egui::Stroke::new(1.0_f32, pal.border_subtle)),
        )
        .show(ctx, |ui| {
            ui.horizontal_centered(|ui| {
                if ui
                    .selectable_label(sidebar_open, RichText::new("Labs").strong())
                    .on_hover_text("Toggle Labs & Agents Navigator")
                    .clicked()
                {
                    actions.push(TopBarAction::ToggleSidebar);
                }

                ui.separator();
                ui.label(
                    RichText::new("AGENT LAB")
                        .monospace()
                        .strong()
                        .size(typo.scaled_mono(13.5))
                        .color(pal.accent_brand),
                );
                ui.separator();

                if pending_approvals > 0
                    && ui
                        .button(
                            RichText::new(format!("{pending_approvals} to approve"))
                                .strong()
                                .color(pal.color_warn),
                        )
                        .on_hover_text("Overseer actions waiting for your approval")
                        .clicked()
                {
                    actions.push(TopBarAction::OpenApprovals);
                }
                if ui.button("+ New Lab").clicked() {
                    actions.push(TopBarAction::NewLab);
                }
                if ui.button("Connect Labs").clicked() {
                    actions.push(TopBarAction::ConnectLabs);
                }
                let wf_label = if running_wfs > 0 {
                    format!("Workflows ({} active)", running_wfs)
                } else {
                    "Workflows".to_string()
                };
                if ui.selectable_label(workflows_open, wf_label).clicked() {
                    actions.push(TopBarAction::ToggleWorkflows);
                }
                if ui
                    .selectable_label(persona_open, "Roles & Traits")
                    .on_hover_text("Create and manage agent Roles & Personalities")
                    .clicked()
                {
                    actions.push(TopBarAction::TogglePersonaManager);
                }
                if ui.button("Fit View").clicked() {
                    actions.push(TopBarAction::FitView);
                }

                ui.separator();

                // Night Shift / Scheduler master toggle
                let mut sched = scheduler_enabled;
                let sched_color = if sched {
                    pal.color_running
                } else {
                    pal.text_muted
                };
                if ui
                    .checkbox(
                        &mut sched,
                        RichText::new("Night Shift Scheduler").color(sched_color).strong(),
                    )
                    .on_hover_text("Enable automatic interval & cron workflow execution")
                    .changed()
                {
                    actions.push(TopBarAction::SetSchedulerEnabled(sched));
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .selectable_label(settings_open, RichText::new("Settings").strong())
                        .on_hover_text("Open Agent Lab settings (theme, colors, font sizes, workspace)")
                        .clicked()
                    {
                        actions.push(TopBarAction::ToggleSettings);
                    }

                    if ui
                        .button("Refresh")
                        .on_hover_text("Refresh agy quota, models, MCPs, and Claude stats")
                        .clicked()
                    {
                        actions.push(TopBarAction::RefreshDiscovery);
                    }

                    // Active agents badge
                    if attention_agents > 0 {
                        theme::pill(
                            ui,
                            &format!("{} Attention", attention_agents),
                            pal.color_warn,
                        );
                    }
                    if busy_agents > 0 {
                        theme::pill(
                            ui,
                            &format!("{} Running", busy_agents),
                            pal.color_running,
                        );
                    }

                    // Claude usage pill
                    if let Some(cs) = claude_stats {
                        let now = Utc::now();
                        let active_rls = cs.active_rate_limits(now);
                        let claude_label = if !active_rls.is_empty() {
                            let mut parts: Vec<String> = active_rls
                                .iter()
                                .map(|rl| {
                                    format!(
                                        "{}:{:.0}%",
                                        rl.short_window_label(),
                                        rl.remaining_percent()
                                    )
                                })
                                .collect();
                            parts.sort();
                            format!("CLAUDE left: {}", parts.join(" "))
                        } else {
                            format!(
                                "CLAUDE {} today · {}/7d",
                                cs.prompts_today, cs.prompts_7d
                            )
                        };
                        let resp = ui.label(
                            RichText::new(claude_label)
                                .monospace()
                                .size(typo.scaled_mono(11.0))
                                .color(pal.color_claude),
                        );
                        resp.on_hover_ui(|ui| {
                            ui.strong("Claude Code Subscription Activity");
                            if !active_rls.is_empty() {
                                ui.add_space(4.0);
                                ui.label(
                                    RichText::new("Live Rate-Limit Windows (Remaining)")
                                        .strong()
                                        .size(11.0),
                                );
                                for rl in &active_rls {
                                    let rem = rl.remaining_percent();
                                    let used = rl.used_percent();
                                    let col = if rem > 35.0 {
                                        pal.color_running
                                    } else if rem > 15.0 {
                                        pal.color_warn
                                    } else {
                                        pal.color_error
                                    };
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(format!("{:.0}% left", rem))
                                                .color(col)
                                                .strong(),
                                        );
                                        ui.label(format!(
                                            "({:.0}% used) — {}",
                                            used, rl.window
                                        ));
                                    });
                                }
                            } else {
                                ui.label(
                                    RichText::new(
                                        "Live 5h/7d rate-limit % updates automatically after a Claude turn.",
                                    )
                                    .size(10.5)
                                    .color(pal.text_muted),
                                );
                            }
                            ui.add_space(4.0);
                            ui.label(format!(
                                "Today: {} prompts · {} sessions",
                                cs.prompts_today, cs.sessions_today
                            ));
                            ui.label(format!(
                                "Last 7 days: {} prompts · {} sessions",
                                cs.prompts_7d, cs.sessions_7d
                            ));
                            if cs.total_tool_calls_7d > 0 {
                                ui.label(format!(
                                    "Cached tool calls (7d): {}",
                                    cs.total_tool_calls_7d
                                ));
                            }
                            let updated = cs
                                .fetched_at
                                .with_timezone(&Local)
                                .format("%H:%M:%S")
                                .to_string();
                            ui.label(
                                RichText::new(format!(
                                    "Source: ~/.claude/{} · Updated {}",
                                    cs.source, updated
                                ))
                                .size(10.0)
                                .color(pal.text_muted),
                            );
                        });
                    }

                    // AGY quota pill
                    if let Some(q) = agy_quota {
                        let summary = format_agy_quota_pill(q);
                        let resp = ui.label(
                            RichText::new(summary)
                                .monospace()
                                .size(typo.scaled_mono(11.0))
                                .color(pal.color_agy)
                                .strong(),
                        );
                        resp.on_hover_ui(|ui| {
                            ui.strong("Antigravity Subscription Quota (Remaining)");
                            for g in &q.groups {
                                ui.add_space(4.0);
                                ui.label(RichText::new(&g.name).strong().color(pal.text_primary));
                                for b in &g.buckets {
                                    let pct = b.remaining_percent();
                                    let used = b.used_percent();
                                    let col = if pct > 35.0 {
                                        pal.color_running
                                    } else if pct > 15.0 {
                                        pal.color_warn
                                    } else {
                                        pal.color_error
                                    };
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(format!("{:.0}% left", pct))
                                                .color(col)
                                                .strong(),
                                        );
                                        ui.label(format!("({:.0}% used) — {}", used, b.name));
                                    });
                                    if let Some(ref desc) = b.description {
                                        ui.label(
                                            RichText::new(desc).size(10.5).color(pal.text_muted),
                                        );
                                    }
                                }
                            }
                            ui.add_space(4.0);
                            let updated = q
                                .fetched_at
                                .with_timezone(&Local)
                                .format("%H:%M:%S")
                                .to_string();
                            ui.label(
                                RichText::new(format!(
                                    "Source: `agy usage --json` · Updated {}",
                                    updated
                                ))
                                .size(10.0)
                                .color(pal.text_muted),
                            );
                        });
                    } else {
                        ui.label(
                            RichText::new("AGY quota: loading...")
                                .monospace()
                                .size(typo.scaled_mono(10.5))
                                .color(pal.text_muted),
                        );
                    }
                });
            });
        });

    actions
}

fn format_agy_quota_pill(q: &AgyQuotaSnapshot) -> String {
    let mut parts = Vec::new();
    for g in &q.groups {
        let short = if g.name.to_lowercase().contains("gemini") {
            "Gemini"
        } else if g.name.to_lowercase().contains("claude") {
            "3P"
        } else {
            &g.name
        };
        // Display shorter window (5h) before weekly (Wk) for quick readability
        let mut sorted_buckets: Vec<_> = g.buckets.iter().collect();
        sorted_buckets.sort_by_key(|b| match b.window.as_str() {
            "5h" => 0,
            "weekly" => 1,
            _ => 2,
        });
        let mut bparts = Vec::new();
        for b in sorted_buckets {
            let tag = match b.window.as_str() {
                "5h" => "5h",
                "weekly" => "Wk",
                other => other,
            };
            bparts.push(format!("{}:{:.0}%", tag, b.remaining_percent()));
        }
        if !bparts.is_empty() {
            parts.push(format!("{} {}", short, bparts.join("/")));
        }
    }
    if parts.is_empty() {
        "AGY: Ready".to_string()
    } else {
        format!("AGY left: {}", parts.join(" · "))
    }
}
