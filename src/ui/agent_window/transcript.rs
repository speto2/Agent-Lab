use std::collections::{HashMap, HashSet};

use eframe::egui::scroll_area::ScrollAreaOutput;
use eframe::egui::text_edit::TextEditState;
use eframe::egui::{self, vec2, Id, Key, Pos2, Rect, Sense, UiBuilder, WidgetRect};
use uuid::Uuid;

use crate::model::{ChatMessage, ToolCallStatus};
use crate::ui::theme::{self, UiDensity};

const OVERSCAN: f32 = 200.0;
const HEADER_HEIGHT: f32 = 30.0;
const MESSAGE_COST: usize = 512;
const TAIL_MESSAGES: usize = 2;
const TAIL_COST: usize = 16 * 1024;
const BACKGROUND_COST: usize = 32 * 1024;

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
struct FocusStop {
    id: Id,
    rect: Rect,
    sense: Sense,
}

#[derive(Debug, Clone)]
struct Measured {
    key: ContentKey,
    pass: u64,
    height: f32,
    first_id: Option<Id>,
    focus_stops: Vec<FocusStop>,
}

#[derive(Debug, Clone, Copy)]
struct Slot {
    height: f32,
    exact: bool,
    due: bool,
}

#[derive(Debug, Clone, Copy)]
struct FocusInput {
    focused: Option<Id>,
    tab: bool,
    arrow: bool,
}

impl FocusInput {
    fn current(ctx: &egui::Context) -> Self {
        let focused = ctx.memory(|m| m.focused());
        let editing = focused.is_some_and(|id| TextEditState::load(ctx, id).is_some());
        let arrows = [
            Key::ArrowUp,
            Key::ArrowDown,
            Key::ArrowLeft,
            Key::ArrowRight,
        ];
        ctx.input(|i| Self {
            focused,
            tab: i.key_pressed(Key::Tab),
            arrow: focused.is_some() && !editing && arrows.iter().any(|key| i.key_pressed(*key)),
        })
    }
}

#[derive(Debug, Clone, Default)]
pub struct TranscriptLayout {
    style: Option<LayoutStyle>,
    style_pass: u64,
    measured: HashMap<Uuid, Measured>,
    shift_above: f32,
    last_offset: Option<f32>,
    jumping: bool,
    settling: bool,
}

impl TranscriptLayout {
    pub(super) fn follow_jump(&mut self, ui: &egui::Ui, requested: bool) -> bool {
        let interrupted = ui.input(|i| {
            i.pointer.any_pressed() || i.raw_scroll_delta.y != 0.0 || i.smooth_scroll_delta.y != 0.0
        });
        self.jumping = requested || (self.jumping && self.settling && !interrupted);
        self.jumping
    }

    pub(super) fn finish<R>(&mut self, ctx: &egui::Context, out: &ScrollAreaOutput<R>) {
        let mut state = out.state;
        let max_offset = out.content_size.y - out.inner_rect.height();
        if max_offset - state.offset.y < 1.0 {
            self.jumping = false;
        }
        let shift = std::mem::take(&mut self.shift_above);
        if shift != 0.0 {
            state.offset.y = (state.offset.y + shift).max(0.0);
            state.store(ctx, out.id);
        }
        self.last_offset = Some(state.offset.y);
    }

    fn sync(&mut self, ui: &egui::Ui, messages: &[ChatMessage]) {
        let style = LayoutStyle::current(ui);
        if self.style.as_ref() != Some(&style) {
            self.style_pass += 1;
            self.style = Some(style);
        }
        if self.measured.len() > messages.len() {
            let live: HashSet<Uuid> = messages.iter().map(|m| m.id).collect();
            self.measured.retain(|id, _| live.contains(id));
        }
    }

    fn slot(&mut self, msg: &ChatMessage, width: f32) -> Slot {
        let key = ContentKey::of(msg);
        let known = self.measured.entry(msg.id).or_insert_with(|| Measured {
            key,
            pass: 0,
            height: estimated_height(msg, width),
            first_id: None,
            focus_stops: Vec::new(),
        });
        Slot {
            height: known.height,
            exact: known.key == key && known.pass == self.style_pass,
            due: msg.streaming,
        }
    }

    fn plan(&mut self, messages: &[ChatMessage], width: f32, in_background: bool) -> Vec<Slot> {
        let mut slots: Vec<Slot> = messages.iter().map(|m| self.slot(m, width)).collect();
        let mut tail_cost = 0;
        let mut spent = 0;
        for (age, (slot, msg)) in slots.iter_mut().zip(messages).rev().enumerate() {
            let cost = msg.content.len() + MESSAGE_COST;
            tail_cost += cost;
            let in_tail = age < TAIL_MESSAGES || tail_cost <= TAIL_COST;
            if slot.exact || in_tail {
                slot.due |= !slot.exact;
                continue;
            }
            if !in_background || (spent > 0 && spent + cost > BACKGROUND_COST) {
                break;
            }
            spent += cost;
            slot.due = true;
        }
        slots
    }

    fn holds(&self, msg: &ChatMessage, widget: Option<Id>) -> bool {
        let stops = self.measured.get(&msg.id).map(|known| &known.focus_stops);
        stops.is_some_and(|stops| stops.iter().any(|stop| Some(stop.id) == widget))
    }

    fn ids_are_stale(&self, msg: &ChatMessage, first_id: Id) -> bool {
        let known = self.measured.get(&msg.id);
        known.is_none_or(|known| known.first_id != Some(first_id))
    }

    fn tab_targets(&self, messages: &[ChatMessage], focused: Option<Id>) -> HashSet<Uuid> {
        let holder = messages.iter().position(|msg| self.holds(msg, focused));
        let mut targets = HashSet::new();
        let mut add_until_copy_button = |candidates: &mut dyn Iterator<Item = &ChatMessage>| {
            for msg in candidates {
                targets.insert(msg.id);
                if !msg.content.is_empty() {
                    break;
                }
            }
        };
        add_until_copy_button(&mut messages.iter());
        add_until_copy_button(&mut messages.iter().rev());
        if let Some(holder) = holder {
            add_until_copy_button(&mut messages[..holder].iter().rev());
            add_until_copy_button(&mut messages[holder + 1..].iter());
        }
        targets
    }

    fn register_focus_stops(&self, ui: &egui::Ui, msg: &ChatMessage, origin: Pos2) {
        let stops = self.measured.get(&msg.id).map(|known| &known.focus_stops);
        for stop in stops.into_iter().flatten() {
            ui.interact(stop.rect.translate(origin.to_vec2()), stop.id, stop.sense);
        }
    }

    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        offset: f32,
        messages: &[ChatMessage],
        mut show_separator: impl FnMut(&mut egui::Ui),
        mut show_message: impl FnMut(&mut egui::Ui, &ChatMessage),
    ) {
        self.sync(ui, messages);
        let width = ui.available_width();
        let view = ui.clip_rect().y_range();
        let near_view = view.expand(OVERSCAN);
        let scrolling = self
            .last_offset
            .is_some_and(|last| (last - offset).abs() > 0.5);
        let pointer_down = ui.input(|i| i.pointer.any_down());
        let slots = self.plan(
            messages,
            width,
            !pointer_down && !scrolling && !self.jumping,
        );

        self.settling = slots.iter().any(|slot| !slot.exact);

        let focus = FocusInput::current(ui.ctx());
        let tab_targets = if focus.tab {
            self.tab_targets(messages, focus.focused)
        } else {
            HashSet::new()
        };
        let mut above_view = Vec::new();
        let mut unmeasured = false;
        for (idx, (msg, slot)) in messages.iter().zip(slots).enumerate() {
            if idx > 0 {
                show_separator(ui);
            }
            let planned = Rect::from_min_size(ui.cursor().min, vec2(width, slot.height));
            let first_id = ui.next_auto_id();
            let due = slot.due
                || near_view.intersects(planned.y_range())
                || self.holds(msg, focus.focused)
                || tab_targets.contains(&msg.id)
                || (focus.arrow && (!slot.exact || self.ids_are_stale(msg, first_id)));
            let above = planned.bottom() < view.min;
            if above && focus.arrow {
                above_view.push((msg, planned.min + vec2(0.0, self.shift_above)));
            }
            if !due {
                unmeasured |= !slot.exact;
                if focus.arrow || pointer_down {
                    self.register_focus_stops(ui, msg, planned.min);
                }
                ui.skip_ahead_auto_ids(1);
                ui.allocate_space(planned.size());
                continue;
            }
            let widgets_before = layer_widget_count(ui);
            let shown = if above {
                let builder = UiBuilder::new().id_salt(msg.id);
                let mut hidden = ui.new_child(builder);
                hidden.set_clip_rect(Rect::NOTHING);
                show_message(&mut hidden, msg);
                ui.allocate_space(planned.size());
                self.shift_above += hidden.min_rect().height() - slot.height;
                hidden.min_rect()
            } else {
                let shown = ui.push_id(msg.id, |ui| show_message(ui, msg));
                ui.skip_ahead_auto_ids(1);
                shown.response.rect
            };
            self.measured.insert(
                msg.id,
                Measured {
                    key: ContentKey::of(msg),
                    pass: self.style_pass,
                    height: shown.height(),
                    first_id: Some(first_id),
                    focus_stops: focus_stops_since(ui, widgets_before, planned.min),
                },
            );
        }
        self.correct_focus_rects(ui.ctx(), &above_view);
        if unmeasured && !pointer_down {
            ui.ctx().request_repaint();
        }
    }

    fn correct_focus_rects(&self, ctx: &egui::Context, above_view: &[(&ChatMessage, Pos2)]) {
        if above_view.is_empty() {
            return;
        }
        let warn = ctx.options_mut(|o| std::mem::replace(&mut o.warn_on_id_clash, false));
        for (msg, origin) in above_view {
            let origin = *origin - vec2(0.0, self.shift_above);
            let stops = self.measured.get(&msg.id).map(|known| &known.focus_stops);
            for stop in stops.into_iter().flatten() {
                let rect = stop.rect.translate(origin.to_vec2());
                ctx.check_for_id_clash(stop.id, rect, "chat focus stop");
            }
        }
        ctx.options_mut(|o| o.warn_on_id_clash = warn);
    }
}

fn layer_widget_count(ui: &egui::Ui) -> usize {
    with_layer_widgets(ui, |widgets| widgets.len())
}

fn focus_stops_since(ui: &egui::Ui, first: usize, origin: Pos2) -> Vec<FocusStop> {
    with_layer_widgets(ui, |widgets| {
        widgets[first..]
            .iter()
            .filter(|w| w.enabled && w.sense.is_focusable())
            .map(|w| FocusStop {
                id: w.id,
                rect: w.rect.translate(-origin.to_vec2()),
                sense: w.sense,
            })
            .collect()
    })
}

fn with_layer_widgets<R>(ui: &egui::Ui, read: impl FnOnce(&[WidgetRect]) -> R) -> R {
    let layer = ui.layer_id();
    ui.ctx().viewport(|viewport| {
        let mut layers = viewport.this_pass.widgets.layers();
        read(layers.find(|(id, _)| **id == layer).map_or(&[], |(_, w)| w))
    })
}

fn estimated_height(msg: &ChatMessage, width: f32) -> f32 {
    let font_size = theme::typography().chat_font_size;
    let columns = (width / (font_size * 0.5)).max(1.0) as usize;
    let rows: usize = msg
        .content
        .lines()
        .map(|line| 1 + line.len() / columns)
        .sum();
    HEADER_HEIGHT + rows as f32 * font_size * 1.4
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
        mut contents: impl FnMut(&mut egui::Ui, f32),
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
                    .show_viewport(ui, |ui, viewport| contents(ui, viewport.top()))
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
            height = content_height(&ctx, width, |ui, _| {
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
                height = content_height(&ctx, width, |ui, offset| {
                    layout.show(ui, offset, &messages, separator, message);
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
            content_height(&ctx, 800.0, |ui, offset| {
                layout.show(ui, offset, messages, separator, message)
            });
            layout.measured.len()
        };
        frame(&messages);
        assert_eq!(frame(&messages), 30);
        messages.drain(..20);
        assert_eq!(frame(&messages), 10);
    }
}
