use chrono::{Local, Utc};
use eframe::egui::{self, Color32, CornerRadius, Pos2, Rect, RichText, Stroke, Vec2};

use super::widgets::{format_num, paint_hairline};
use crate::model::{AgentConfig, AgentUsageStats, AgyQuotaSnapshot, ClaudeUsageSnapshot, Provider};
use crate::ui::theme;

pub(super) fn show_usage_tab(
    ui: &mut egui::Ui,
    agent: &AgentConfig,
    stats: &AgentUsageStats,
    agy_quota: Option<&AgyQuotaSnapshot>,
    claude_stats: Option<&ClaudeUsageSnapshot>,
) {
    let pal = theme::palette();
    let typo = theme::typography();
    let is_hermes = agent.provider == Provider::Hermes;

    let scroll_inner_w = (ui.available_width() - 16.0).max(180.0);
    egui::ScrollArea::vertical()
        .id_salt(("usage_scroll", agent.id))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_max_width(scroll_inner_w);
            ui.label(
                RichText::new("AGENT TRACKED USAGE")
                    .monospace()
                    .size(typo.scaled_mono(10.5))
                    .strong()
                    .color(pal.text_muted),
            );
            ui.add_space(6.0);

            // Responsive KPI strip: 4-up on standard widths, 2x2 on narrow or large-font views
            let total_tok = stats.input_tokens + stats.output_tokens;
            let kpis = [
                ("TURNS", stats.total_turns.to_string(), pal.text_primary),
                (
                    "TOOLS",
                    stats.total_tool_calls.to_string(),
                    pal.color_thinking,
                ),
                ("TOKENS", format_num(total_tok), pal.accent_brand),
                (
                    "ACTIVE",
                    format!("{:.1}s", stats.total_duration_secs),
                    pal.text_primary,
                ),
            ];
            let cols = if scroll_inner_w < 380.0 || typo.mono_font_size > 13.5 {
                2usize
            } else {
                4usize
            };
            let gap = 6.0;
            let tile_w = ((scroll_inner_w - gap * (cols as f32 - 1.0) - 4.0) / cols as f32).max(72.0);
            for row in kpis.chunks(cols) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    for (label, val, val_col) in row {
                        egui::Frame::NONE
                            .fill(pal.bg_lab)
                            .stroke(Stroke::new(1.0_f32, pal.border_subtle))
                            .corner_radius(CornerRadius::same(4))
                            .inner_margin(egui::Margin::symmetric(8, 6))
                            .show(ui, |ui| {
                                let inner_tile_w = (tile_w - 18.0).max(40.0);
                                ui.set_min_width(inner_tile_w);
                                ui.set_max_width(inner_tile_w);
                                ui.vertical(|ui| {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(*label)
                                                .monospace()
                                                .size(typo.scaled_mono(9.2))
                                                .color(pal.text_muted),
                                        )
                                        .truncate(),
                                    );
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(val)
                                                .monospace()
                                                .size(typo.scaled_mono(13.0))
                                                .strong()
                                                .color(*val_col),
                                        )
                                        .truncate(),
                                    );
                                });
                            });
                    }
                });
                if cols == 2 {
                    ui.add_space(4.0);
                }
            }

            ui.add_space(8.0);

            // Detailed token breakdown table
            egui::Frame::NONE
                .fill(pal.bg_lab)
                .stroke(Stroke::new(1.0_f32, pal.border_subtle))
                .corner_radius(CornerRadius::same(4))
                .inner_margin(egui::Margin::symmetric(10, 7))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    egui::Grid::new(("agent_stats_grid", agent.id))
                        .num_columns(2)
                        .spacing([20.0, 4.0])
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new("Input Tokens")
                                    .size(typo.scaled_ui(11.5))
                                    .color(pal.text_secondary),
                            );
                            ui.label(
                                RichText::new(format_num(stats.input_tokens))
                                    .monospace()
                                    .strong()
                                    .color(pal.text_primary),
                            );
                            ui.end_row();

                            ui.label(
                                RichText::new("Output Tokens")
                                    .size(typo.scaled_ui(11.5))
                                    .color(pal.text_secondary),
                            );
                            ui.label(
                                RichText::new(format_num(stats.output_tokens))
                                    .monospace()
                                    .strong()
                                    .color(pal.text_primary),
                            );
                            ui.end_row();

                            ui.label(
                                RichText::new("Thinking Tokens")
                                    .size(typo.scaled_ui(11.5))
                                    .color(pal.text_secondary),
                            );
                            ui.label(
                                RichText::new(if is_hermes {
                                    "Not reported".to_string()
                                } else {
                                    format_num(stats.thinking_tokens)
                                })
                                    .monospace()
                                    .strong()
                                    .color(pal.text_primary),
                            );
                            ui.end_row();

                            ui.label(
                                RichText::new("Cache Read Tokens")
                                    .size(typo.scaled_ui(11.5))
                                    .color(pal.text_secondary),
                            );
                            ui.label(
                                RichText::new(format_num(stats.cache_read_tokens))
                                    .monospace()
                                    .strong()
                                    .color(pal.text_primary),
                            );
                            ui.end_row();

                            if is_hermes {
                                ui.label(
                                    RichText::new("Context Size")
                                        .size(typo.scaled_ui(11.5))
                                        .color(pal.text_secondary),
                                );
                                ui.label(
                                    RichText::new("Unknown")
                                        .monospace()
                                        .strong()
                                        .color(pal.text_primary),
                                );
                                ui.end_row();
                            }

                            ui.label(
                                RichText::new("Last Active")
                                    .size(typo.scaled_ui(11.5))
                                    .color(pal.text_secondary),
                            );
                            let last = stats
                                .last_active
                                .map(|dt| dt.with_timezone(&Local).format("%Y-%m-%d %H:%M").to_string())
                                .unwrap_or_else(|| "Never".to_string());
                            ui.label(
                                RichText::new(last)
                                    .monospace()
                                    .size(typo.scaled_mono(10.5))
                                    .color(pal.text_muted),
                            );
                            ui.end_row();
                        });
                });

            ui.add_space(12.0);
            paint_hairline(ui, pal.border_subtle);
            ui.add_space(10.0);

            match agent.provider {
                Provider::Agy => {
                    ui.label(
                        RichText::new("GOOGLE AI / ANTIGRAVITY SUBSCRIPTION QUOTA")
                            .monospace()
                            .size(typo.scaled_mono(10.5))
                            .strong()
                            .color(pal.color_agy),
                    );
                    ui.add_space(6.0);
                    if let Some(q) = agy_quota {
                        for g in &q.groups {
                            egui::Frame::NONE
                                .fill(pal.bg_lab)
                                .stroke(Stroke::new(1.0_f32, pal.border_subtle))
                                .corner_radius(CornerRadius::same(4))
                                .inner_margin(egui::Margin::symmetric(10, 7))
                                .show(ui, |ui| {
                                    ui.set_min_width(ui.available_width());
                                    ui.label(
                                        RichText::new(&g.name)
                                            .strong()
                                            .size(typo.scaled_ui(12.0))
                                            .color(pal.text_primary),
                                    );
                                    ui.add_space(5.0);
                                    for b in &g.buckets {
                                        let rem_pct = b.remaining_percent();
                                        let used_pct = b.used_percent();
                                        let frac = (used_pct / 100.0).clamp(0.0, 1.0);
                                        let bar_col = theme::quota_bar_color(rem_pct, &pal);
                                        ui.label(
                                            RichText::new(format!(
                                                "{} — {:.0}% used ({:.0}% remaining)",
                                                b.name, used_pct, rem_pct
                                            ))
                                            .size(typo.scaled_ui(11.5))
                                            .color(pal.text_secondary),
                                        );
                                        paint_quota_bar(ui, frac, bar_col);
                                        if let Some(ref desc) = b.description {
                                            ui.label(
                                                RichText::new(desc)
                                                    .size(typo.scaled_ui(10.5))
                                                    .color(pal.text_muted),
                                            );
                                        }
                                        ui.add_space(5.0);
                                    }
                                });
                            ui.add_space(6.0);
                        }
                        let updated = q
                            .fetched_at
                            .with_timezone(&Local)
                            .format("%H:%M:%S")
                            .to_string();
                        ui.label(
                            RichText::new(format!("Updated {updated} via `agy usage --json`"))
                                .monospace()
                                .size(typo.scaled_mono(10.0))
                                .color(pal.text_muted),
                        );
                    } else {
                        ui.label(
                            RichText::new("Fetching `agy usage --json`...")
                                .monospace()
                                .size(typo.scaled_mono(10.5))
                                .color(pal.text_muted),
                        );
                    }
                }
                Provider::Claude => {
                    ui.label(
                        RichText::new("CLAUDE CODE SUBSCRIPTION ACTIVITY")
                            .monospace()
                            .size(typo.scaled_mono(10.5))
                            .strong()
                            .color(pal.color_claude),
                    );
                    ui.add_space(6.0);
                    if let Some(cs) = claude_stats {
                        let now = Utc::now();
                        let active_rls = cs.active_rate_limits(now);
                        if !active_rls.is_empty() {
                            egui::Frame::NONE
                                .fill(pal.bg_lab)
                                .stroke(Stroke::new(1.0_f32, pal.border_subtle))
                                .corner_radius(CornerRadius::same(4))
                                .inner_margin(egui::Margin::symmetric(10, 7))
                                .show(ui, |ui| {
                                    ui.set_min_width(ui.available_width());
                                    ui.label(
                                        RichText::new("LIVE RATE-LIMIT WINDOWS")
                                            .monospace()
                                            .size(typo.scaled_mono(10.0))
                                            .strong()
                                            .color(pal.text_secondary),
                                    );
                                    ui.add_space(5.0);
                                    for rl in &active_rls {
                                        let rem = rl.remaining_percent();
                                        let used = rl.used_percent();
                                        let frac = (used / 100.0).clamp(0.0, 1.0);
                                        let bar_col = theme::quota_bar_color(rem, &pal);
                                        ui.label(
                                            RichText::new(format!(
                                                "{} — {:.0}% used ({:.0}% remaining)",
                                                rl.window, used, rem
                                            ))
                                            .size(typo.scaled_ui(11.5))
                                            .color(pal.text_primary),
                                        );
                                        paint_quota_bar(ui, frac, bar_col);
                                        if let Some(resets) = rl.resets_at {
                                            ui.label(
                                                RichText::new(format!(
                                                    "Resets at {}",
                                                    resets
                                                        .with_timezone(&Local)
                                                        .format("%Y-%m-%d %H:%M")
                                                ))
                                                .monospace()
                                                .size(typo.scaled_mono(9.8))
                                                .color(pal.text_muted),
                                            );
                                        }
                                        ui.add_space(5.0);
                                    }
                                });
                            ui.add_space(6.0);
                        } else {
                            ui.label(
                                RichText::new(
                                    "Live 5h/7d rate-limit bars appear automatically after running a Claude turn.",
                                )
                                .size(typo.scaled_ui(11.0))
                                .color(pal.text_muted),
                            );
                            ui.add_space(6.0);
                        }

                        egui::Frame::NONE
                            .fill(pal.bg_lab)
                            .stroke(Stroke::new(1.0_f32, pal.border_subtle))
                            .corner_radius(CornerRadius::same(4))
                            .inner_margin(egui::Margin::symmetric(10, 7))
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(format!(
                                            "Today: {} prompts · {} sessions",
                                            format_num(cs.prompts_today),
                                            cs.sessions_today
                                        ))
                                        .size(typo.scaled_ui(11.5))
                                        .color(pal.text_primary),
                                    );
                                });
                                ui.label(
                                    RichText::new(format!(
                                        "Last 7 Days: {} prompts · {} sessions",
                                        format_num(cs.prompts_7d),
                                        cs.sessions_7d
                                    ))
                                    .size(typo.scaled_ui(11.5))
                                    .color(pal.text_secondary),
                                );
                                if !cs.recent_days.is_empty() {
                                    ui.add_space(6.0);
                                    paint_hairline(ui, pal.border_subtle);
                                    ui.add_space(5.0);
                                    let max_msgs = cs
                                        .recent_days
                                        .iter()
                                        .map(|d| d.message_count)
                                        .max()
                                        .unwrap_or(1)
                                        .max(1) as f32;
                                    for day in cs.recent_days.iter().rev() {
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new(&day.date)
                                                    .monospace()
                                                    .size(typo.scaled_mono(10.5))
                                                    .color(pal.text_muted),
                                            );
                                            let bar_frac = (day.message_count as f32 / max_msgs)
                                                .clamp(0.05, 1.0);
                                            let (bar_r, _) = ui.allocate_exact_size(
                                                egui::vec2(48.0, 8.0),
                                                egui::Sense::hover(),
                                            );
                                            ui.painter().rect_filled(
                                                bar_r,
                                                CornerRadius::same(2),
                                                pal.bg_input,
                                            );
                                            let fill_r = Rect::from_min_size(
                                                bar_r.min,
                                                Vec2::new(bar_r.width() * bar_frac, bar_r.height()),
                                            );
                                            ui.painter().rect_filled(
                                                fill_r,
                                                CornerRadius::same(2),
                                                pal.color_claude.linear_multiply(0.8),
                                            );
                                            let tools_str = if day.tool_call_count > 0 {
                                                format!(" · {} tools", day.tool_call_count)
                                            } else {
                                                String::new()
                                            };
                                            ui.label(
                                                RichText::new(format!(
                                                    "{} prompts · {} sess{}",
                                                    day.message_count, day.session_count, tools_str
                                                ))
                                                .size(typo.scaled_ui(11.0))
                                                .color(pal.text_secondary),
                                            );
                                        });
                                    }
                                }
                            });
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(format!("Source: ~/.claude/{}", cs.source))
                                .monospace()
                                .size(typo.scaled_mono(10.0))
                                .color(pal.text_muted),
                        );
                    } else {
                        ui.label(
                            RichText::new(
                                "No ~/.claude/history.jsonl or stats-cache.json found yet.",
                            )
                            .color(pal.text_muted),
                        );
                    }
                }
                Provider::Hermes | Provider::Unsupported => {
                    ui.label(RichText::new("No subscription quota").color(pal.text_muted));
                }
            }
        });
}

fn paint_quota_bar(ui: &mut egui::Ui, used_frac: f32, fill_col: Color32) {
    let pal = theme::palette();
    let w = (ui.available_width() - 2.0).clamp(80.0, 1200.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, 10.0), egui::Sense::hover());
    let p = ui.painter();

    p.rect_filled(rect, CornerRadius::same(2), pal.bg_input);
    let frac = used_frac.clamp(0.0, 1.0);
    if frac > 0.001 {
        let fill_rect =
            Rect::from_min_size(rect.min, Vec2::new(rect.width() * frac, rect.height()));
        p.rect_filled(fill_rect, CornerRadius::same(2), fill_col);
    }

    // Calibrated quarter tick marks (25%, 50%, 75%)
    for tick in [0.25_f32, 0.50, 0.75] {
        let x = rect.left() + rect.width() * tick;
        p.line_segment(
            [
                Pos2::new(x, rect.top() + 1.0),
                Pos2::new(x, rect.bottom() - 1.0),
            ],
            Stroke::new(1.0_f32, pal.bg_panel.linear_multiply(0.85)),
        );
    }

    p.rect_stroke(
        rect,
        CornerRadius::same(2),
        Stroke::new(1.0_f32, pal.border_subtle),
        egui::StrokeKind::Inside,
    );
}
