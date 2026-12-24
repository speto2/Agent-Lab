use std::collections::{HashMap, HashSet};

use eframe::egui::{self, vec2};
use uuid::Uuid;

use crate::model::{ChatMessage, ToolCallStatus};
use crate::ui::theme::{self, UiDensity};

const OVERSCAN: f32 = 200.0;

#[derive(Debug, Clone, PartialEq)]
struct LayoutStyle {
    width: f32,
    ui_font_size: f32,
    mono_font_size: f32,
    chat_font_size: f32,
    density: UiDensity,
    pixels_per_point: f32,
    sizing_pass: bool,
}

impl LayoutStyle {
    fn current(ui: &egui::Ui) -> Self {
        let settings = theme::app_settings();
        Self {
            width: ui.available_width().round(),
            ui_font_size: settings.typography.ui_font_size,
            mono_font_size: settings.typography.mono_font_size,
            chat_font_size: settings.typography.chat_font_size,
            density: settings.density,
            pixels_per_point: ui.ctx().pixels_per_point(),
            sizing_pass: ui.is_sizing_pass(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ContentKey {
    content_len: usize,
    streaming: bool,
    tool_count: usize,
    tool_digest: usize,
}

impl ContentKey {
    fn of(msg: &ChatMessage) -> Self {
        Self {
            content_len: msg.content.len(),
            streaming: msg.streaming,
            tool_count: msg.tool_calls.len(),
            tool_digest: msg.tool_calls.iter().fold(0, |digest: usize, call| {
                let status = match call.status {
                    ToolCallStatus::Running => 0,
                    ToolCallStatus::Completed => 1,
                    ToolCallStatus::Failed => 2,
                    ToolCallStatus::Blocked => 3,
                };
                digest
                    .wrapping_mul(31)
                    .wrapping_add(call.summary.len() * 4 + status)
            }),
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Measured {
    key: ContentKey,
    height: f32,
}

#[derive(Debug, Clone, Default)]
pub struct TranscriptLayout {
    style: Option<LayoutStyle>,
    measured: HashMap<Uuid, Measured>,
}

impl TranscriptLayout {
    fn sync(&mut self, ui: &egui::Ui, messages: &[ChatMessage]) {
        let style = LayoutStyle::current(ui);
        if self.style.as_ref() != Some(&style) {
            self.measured.clear();
            self.style = Some(style);
        }
        if self.measured.len() > messages.len() {
            let live: HashSet<Uuid> = messages.iter().map(|m| m.id).collect();
            self.measured.retain(|id, _| live.contains(id));
        }
    }

    fn known_height(&self, msg: &ChatMessage) -> Option<f32> {
        self.measured
            .get(&msg.id)
            .filter(|m| m.key == ContentKey::of(msg))
            .map(|m| m.height)
    }

    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        messages: &[ChatMessage],
        mut show_separator: impl FnMut(&mut egui::Ui),
        mut show_message: impl FnMut(&mut egui::Ui, &ChatMessage),
    ) {
        self.sync(ui, messages);
        let width = ui.available_width();
        let keep = ui.clip_rect().expand(OVERSCAN).y_range();
        for (idx, msg) in messages.iter().enumerate() {
            if idx > 0 {
                show_separator(ui);
            }
            let top = ui.cursor().top();
            let skipped = self.known_height(msg).filter(|height| {
                !msg.streaming && !keep.intersects(egui::Rangef::new(top, top + height))
            });
            if let Some(height) = skipped {
                ui.allocate_space(vec2(width, height));
                continue;
            }
            let shown = ui.push_id(msg.id, |ui| show_message(ui, msg));
            self.measured.insert(
                msg.id,
                Measured {
                    key: ContentKey::of(msg),
                    height: shown.response.rect.height(),
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::MessageRole;

    fn messages(n: usize) -> Vec<ChatMessage> {
        let agent = Uuid::new_v4();
        (0..n)
            .map(|i| ChatMessage::new(agent, MessageRole::User, "word ".repeat(1 + i * 7 % 200)))
            .collect()
    }

    fn separator(ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.separator();
    }

    fn message(ui: &mut egui::Ui, msg: &ChatMessage) {
        egui::Frame::NONE
            .inner_margin(5)
            .show(ui, |ui| ui.label(&msg.content));
    }

    fn content_height(
        ctx: &egui::Context,
        width: f32,
        mut contents: impl FnMut(&mut egui::Ui),
    ) -> f32 {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(width, 600.0),
            )),
            ..Default::default()
        };
        let mut height = 0.0;
        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                height = egui::ScrollArea::vertical()
                    .stick_to_bottom(true)
                    .show(ui, &mut contents)
                    .content_size
                    .y;
            });
        });
        height
    }

    fn full_height(messages: &[ChatMessage], width: f32) -> f32 {
        let ctx = egui::Context::default();
        let mut height = 0.0;
        for _ in 0..3 {
            height = content_height(&ctx, width, |ui| {
                for (idx, msg) in messages.iter().enumerate() {
                    if idx > 0 {
                        separator(ui);
                    }
                    message(ui, msg);
                }
            });
        }
        height
    }

    #[test]
    fn skipping_messages_keeps_the_total_height() {
        let messages = messages(300);
        let ctx = egui::Context::default();
        let mut layout = TranscriptLayout::default();
        for width in [800.0, 500.0] {
            let mut height = 0.0;
            for _ in 0..40 {
                height = content_height(&ctx, width, |ui| {
                    layout.show(ui, &messages, separator, message);
                });
            }
            let full = full_height(&messages, width);
            assert!((height - full).abs() <= 1.0, "{height} instead of {full}");
        }
    }

    #[test]
    fn heights_of_removed_messages_are_forgotten() {
        let mut messages = messages(30);
        let ctx = egui::Context::default();
        let mut layout = TranscriptLayout::default();
        let mut frame = |messages: &[ChatMessage]| {
            content_height(&ctx, 800.0, |ui| {
                layout.show(ui, messages, separator, message)
            });
            layout.measured.len()
        };
        frame(&messages);
        assert_eq!(frame(&messages), 30);
        messages.drain(..20);
        assert_eq!(frame(&messages), 10);
    }
}
