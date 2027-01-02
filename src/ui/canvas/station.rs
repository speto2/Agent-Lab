use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, Stroke, Vec2};

use crate::model::StationKind;
use crate::sim::StationLayout;
use crate::ui::theme;

pub(super) fn station_matches(a: &StationKind, b: &StationKind) -> bool {
    if a == b {
        return true;
    }
    if let (StationKind::Mcp(x), StationKind::Mcp(y)) = (a, b) {
        let xl = x.to_lowercase();
        let yl = y.to_lowercase();
        return xl == yl || xl.contains(&yl) || yl.contains(&xl);
    }
    if let (StationKind::Skill(x), StationKind::Skill(y)) = (a, b) {
        return x.eq_ignore_ascii_case(y);
    }
    false
}

pub(super) fn station_tooltip(st: &StationLayout) -> String {
    match &st.kind {
        StationKind::Folder(p) => format!(
            "Connected Folder ({})\n{}\nClick to open in your file manager",
            st.sublabel,
            p.display()
        ),
        StationKind::Mcp(name) => {
            let status_s = st.status_dot.map(|s| s.label()).unwrap_or("Configured");
            format!(
                "MCP / Service: {}\nProvider: {} · {}",
                name, st.sublabel, status_s
            )
        }
        StationKind::Skill(name) => format!("Active Skill: {}\nInvoked by agent in this Lab", name),
        StationKind::ToolCode => "Code & File Editing Workbench".to_string(),
        StationKind::ToolTerminal => "Terminal / Shell Command Workbench".to_string(),
        StationKind::ToolWeb => "Web Search & Network Workbench".to_string(),
        StationKind::ToolBrowser => "Live Browser (Chrome CDP)".to_string(),
        StationKind::ToolGit => "Git / Version Control Bay".to_string(),
        // Kept for stored tool calls; these are no longer laid out in a Lab.
        StationKind::ThinkingDesk | StationKind::IdleLounge | StationKind::Command => {
            st.kind.short_label()
        }
    }
}

pub(super) fn chevron_rect(rect: Rect, zoom: f32) -> Rect {
    let w = 16.0 * zoom;
    Rect::from_min_max(Pos2::new(rect.max.x - w, rect.min.y), rect.max)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_station(
    painter: &egui::Painter,
    rect: Rect,
    station: &StationLayout,
    is_active: bool,
    heat: Option<(u32, f32)>,
    lab_accent: Color32,
    zoom: f32,
    pal: &theme::ThemePalette,
) {
    let is_skill = matches!(station.kind, StationKind::Skill(_));
    let glow_col = if is_skill {
        pal.color_handoff
    } else {
        pal.color_running
    };
    let glow = heat.map(|(_, g)| g).unwrap_or(0.0);
    let hits = heat.map(|(h, _)| h).unwrap_or(0);

    let fill = if is_active {
        Color32::from_rgba_unmultiplied(glow_col.r(), glow_col.g(), glow_col.b(), 28)
    } else {
        pal.bg_station
    };
    let border = if is_active {
        Stroke::new(1.4_f32, glow_col)
    } else if glow > 0.02 {
        Stroke::new(
            1.0_f32,
            theme::blend(pal.border_subtle, glow_col, glow * 0.65),
        )
    } else if is_skill {
        Stroke::new(1.0_f32, pal.color_handoff.linear_multiply(0.55))
    } else if matches!(station.kind, StationKind::Folder(_)) && station.sublabel == "root" {
        Stroke::new(1.0_f32, lab_accent.linear_multiply(0.65))
    } else {
        Stroke::new(1.0_f32, pal.border_subtle)
    };

    let rad = (3.5 * zoom).clamp(2.0, 5.0) as u8;
    painter.rect_filled(rect, CornerRadius::same(rad), fill);
    if !is_active && glow > 0.02 {
        let alpha = (glow * 24.0).clamp(0.0, 24.0) as u8;
        painter.rect_filled(
            rect,
            CornerRadius::same(rad),
            Color32::from_rgba_unmultiplied(glow_col.r(), glow_col.g(), glow_col.b(), alpha),
        );
    }
    painter.rect_stroke(
        rect,
        CornerRadius::same(rad),
        border,
        egui::StrokeKind::Inside,
    );

    if zoom < 0.48 {
        return;
    }

    let typo = theme::typography();
    let font = FontId::monospace(typo.scaled_canvas(9.5, zoom, 7.0, 12.0));
    let small_font = FontId::monospace(typo.scaled_canvas(8.0, zoom, 6.0, 10.0));
    let show_hits = hits > 0 && zoom >= 0.6;
    let hits_text = if show_hits {
        Some(format!("· {}", hits))
    } else {
        None
    };
    let content_right = if matches!(station.kind, StationKind::Folder(_)) {
        chevron_rect(rect, zoom).min.x - 2.0 * zoom
    } else {
        rect.max.x
    };

    let draw_label = |inset: f32, text_col: Color32| {
        let left = rect.min.x + inset * zoom;
        let mut label_right = (rect.max.x - 4.0 * zoom).min(content_right);
        if let Some(ref ht) = hits_text {
            let hits_col = glow_col.linear_multiply(0.85);
            let hg = painter.layout_no_wrap(ht.clone(), small_font.clone(), hits_col);
            let hx = (rect.max.x - 5.0 * zoom - hg.size().x).min(content_right - hg.size().x);
            let hy = rect.center().y - hg.size().y * 0.5;
            painter.galley(Pos2::new(hx, hy), hg, hits_col);
            label_right = (hx - 3.0 * zoom).max(left);
        }
        let clip = Rect::from_min_max(
            Pos2::new(left, rect.min.y),
            Pos2::new(label_right, rect.max.y),
        );
        painter.with_clip_rect(clip).text(
            Pos2::new(left, rect.center().y),
            Align2::LEFT_CENTER,
            crate::runtime::protocol::truncate_str(&station.label, 14),
            font.clone(),
            text_col,
        );
    };

    match &station.kind {
        StationKind::Folder(_) => {
            // Simple crisp folder glyph
            let gx = rect.min.x + 8.0 * zoom;
            let gy = rect.center().y;
            let icon_rect = Rect::from_center_size(
                Pos2::new(gx + 3.0 * zoom, gy + 1.0 * zoom),
                Vec2::new(9.0 * zoom, 7.0 * zoom),
            );
            painter.rect_filled(
                icon_rect,
                CornerRadius::same(1),
                lab_accent.linear_multiply(0.8),
            );
            draw_label(19.0, pal.text_primary);
            let cr = chevron_rect(rect, zoom);
            painter.text(
                cr.center(),
                Align2::CENTER_CENTER,
                "›",
                font.clone(),
                pal.text_muted,
            );
        }
        StationKind::Mcp(_) => {
            let dot_color = station
                .status_dot
                .map(theme::mcp_status_color)
                .unwrap_or(pal.color_thinking);
            painter.circle_filled(
                Pos2::new(rect.min.x + 9.0 * zoom, rect.center().y),
                3.2 * zoom,
                dot_color,
            );
            draw_label(17.0, pal.text_primary);
        }
        StationKind::Skill(_) => {
            painter.text(
                Pos2::new(rect.min.x + 8.0 * zoom, rect.center().y),
                Align2::LEFT_CENTER,
                "✦",
                font.clone(),
                pal.color_handoff,
            );
            let text_col = if is_active {
                pal.color_handoff
            } else {
                pal.text_primary
            };
            draw_label(19.0, text_col);
        }
        _ => {
            // Tool workbenches
            let title_text = if let Some(ref ht) = hits_text {
                format!("{} {}", station.label, ht)
            } else {
                station.label.clone()
            };
            let tp = painter.with_clip_rect(rect.shrink2(Vec2::new(3.0 * zoom, 0.0)));
            tp.text(
                Pos2::new(rect.center().x, rect.center().y - 4.0 * zoom),
                Align2::CENTER_CENTER,
                title_text,
                font,
                if is_active {
                    pal.color_running
                } else {
                    pal.text_primary
                },
            );
            tp.text(
                Pos2::new(rect.center().x, rect.center().y + 6.5 * zoom),
                Align2::CENTER_CENTER,
                &station.sublabel,
                small_font,
                pal.text_muted,
            );
        }
    }
}
