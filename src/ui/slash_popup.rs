//! Suggestion list for slash commands and skills above the chat composer.
//!
//! Opens while the draft is `/` plus a partial name. Arrow keys move the
//! selection, Tab or Enter fills in `/name `, Escape closes it until the draft
//! changes. Enter on a name that is already typed in full is left alone, so it
//! sends the message.

use eframe::egui::{self, Align2, Color32, CornerRadius, Key, Modifiers, Pos2, RichText, Stroke};

use crate::runtime::slash::{composer_query, filter_commands, SlashCommandInfo};
use crate::ui::theme;

/// Most rows shown at once.
const MAX_ROWS: usize = 8;
/// Longest description shown on a row (characters).
const MAX_ROW_DESCRIPTION_CHARS: usize = 72;

#[derive(Debug, Clone, Default)]
pub struct SlashPopupState {
    selected: usize,
    /// Query the selection belongs to; a new query resets the selection.
    query: String,
    /// Draft the user closed the list on with Escape.
    dismissed_for: Option<String>,
}

/// The rows to show for `draft`, or an empty list when the popup is closed.
pub fn visible_matches<'a>(
    commands: &'a [SlashCommandInfo],
    draft: &str,
    state: &SlashPopupState,
) -> Vec<&'a SlashCommandInfo> {
    if state.dismissed_for.as_deref() == Some(draft) {
        return Vec::new();
    }
    composer_query(draft)
        .map(|q| filter_commands(commands, q, MAX_ROWS))
        .unwrap_or_default()
}

/// Handles the popup's keys before the text field sees them. Returns the
/// name to fill in when the user accepted a row.
pub fn handle_keys(
    ui: &egui::Ui,
    matches: &[&SlashCommandInfo],
    draft: &str,
    state: &mut SlashPopupState,
) -> Option<String> {
    let query = composer_query(draft).unwrap_or_default();
    if state.query != query {
        state.query = query.to_string();
        state.selected = 0;
    }
    state.selected = state.selected.min(matches.len().saturating_sub(1));
    let selected = matches.get(state.selected)?;
    let typed_in_full = selected.name == query;

    ui.input_mut(|i| {
        if i.consume_key(Modifiers::NONE, Key::ArrowDown) {
            state.selected = (state.selected + 1) % matches.len();
        }
        if i.consume_key(Modifiers::NONE, Key::ArrowUp) {
            state.selected = (state.selected + matches.len() - 1) % matches.len();
        }
        if i.consume_key(Modifiers::NONE, Key::Escape) {
            state.dismissed_for = Some(draft.to_string());
            return None;
        }
        let accept = i.consume_key(Modifiers::NONE, Key::Tab)
            || (!typed_in_full && i.consume_key(Modifiers::NONE, Key::Enter));
        accept.then(|| matches[state.selected].name.clone())
    })
}

/// Draws the list with its bottom-left corner at `anchor`. Returns the name
/// of a row the user pressed.
pub fn show(
    ctx: &egui::Context,
    id: egui::Id,
    anchor: Pos2,
    width: f32,
    matches: &[&SlashCommandInfo],
    state: &SlashPopupState,
) -> Option<String> {
    let pal = theme::palette();
    let typo = theme::typography();
    let mut clicked = None;
    egui::Area::new(id)
        .order(egui::Order::Foreground)
        .fixed_pos(anchor)
        .pivot(Align2::LEFT_BOTTOM)
        .show(ctx, |ui| {
            egui::Frame::NONE
                .fill(pal.bg_panel)
                .stroke(Stroke::new(1.0_f32, pal.border_strong))
                .corner_radius(CornerRadius::same(5))
                .inner_margin(egui::Margin::same(4))
                .show(ui, |ui| {
                    ui.set_width(width);
                    for (i, cmd) in matches.iter().enumerate() {
                        let is_selected = i == state.selected;
                        let row = egui::Frame::NONE
                            .fill(if is_selected {
                                pal.bg_widget_active
                            } else {
                                Color32::TRANSPARENT
                            })
                            .corner_radius(CornerRadius::same(3))
                            .inner_margin(egui::Margin::symmetric(6, 3))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(format!("/{}", cmd.name))
                                            .monospace()
                                            .size(typo.scaled_mono(10.5))
                                            .color(pal.accent_brand),
                                    );
                                    ui.label(
                                        RichText::new(if cmd.is_skill { "skill" } else { "cmd" })
                                            .monospace()
                                            .size(typo.scaled_mono(9.0))
                                            .color(pal.text_muted),
                                    );
                                    if let Some(desc) = &cmd.description {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(short(desc))
                                                    .size(typo.scaled_ui(10.5))
                                                    .color(pal.text_secondary),
                                            )
                                            .truncate(),
                                        );
                                    }
                                });
                            });
                        let resp = ui.interact(
                            row.response.rect,
                            id.with(("row", i)),
                            egui::Sense::click(),
                        );
                        // Act on press: the press itself takes focus from the
                        // text field, and the list closes before a release.
                        if resp.hovered() && ui.input(|i| i.pointer.primary_pressed()) {
                            clicked = Some(cmd.name.clone());
                        }
                    }
                    ui.label(
                        RichText::new("Tab/Enter insert · ↑↓ move · Esc close")
                            .monospace()
                            .size(typo.scaled_mono(9.0))
                            .color(pal.text_muted),
                    );
                });
        });
    clicked
}

fn short(desc: &str) -> String {
    let first_line = desc.lines().next().unwrap_or_default();
    if first_line.chars().count() <= MAX_ROW_DESCRIPTION_CHARS {
        return first_line.to_string();
    }
    let cut: String = first_line
        .chars()
        .take(MAX_ROW_DESCRIPTION_CHARS - 1)
        .collect();
    format!("{cut}…")
}

/// While the list is open, Tab, arrows and Escape must stay with the text
/// field: egui otherwise moves focus on them (Escape drops it) at the start
/// of the next frame, before `handle_keys` can consume them. Call after the
/// field was added, which resets its own filter.
pub fn keep_keys_in_field(ctx: &egui::Context, text_edit_id: egui::Id) {
    let filter = egui::EventFilter {
        tab: true,
        horizontal_arrows: true,
        vertical_arrows: true,
        escape: true,
    };
    ctx.memory_mut(|m| m.set_focus_lock_filter(text_edit_id, filter));
}

/// Puts the text cursor at the end of the field's text and keeps focus there.
pub fn move_cursor_to_end(ctx: &egui::Context, text_edit_id: egui::Id, text: &str) {
    let mut state = egui::text_edit::TextEditState::load(ctx, text_edit_id).unwrap_or_default();
    let end = egui::text::CCursor::new(text.chars().count());
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::one(end)));
    state.store(ctx, text_edit_id);
    ctx.memory_mut(|m| m.request_focus(text_edit_id));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmds(names: &[&str]) -> Vec<SlashCommandInfo> {
        names
            .iter()
            .map(|n| SlashCommandInfo::new(*n, true))
            .collect()
    }

    #[test]
    fn opens_only_while_typing_a_command_name() {
        let all = cmds(&["review", "plan"]);
        let state = SlashPopupState::default();
        assert_eq!(visible_matches(&all, "/re", &state).len(), 1);
        assert_eq!(visible_matches(&all, "/", &state).len(), 2);
        assert!(visible_matches(&all, "/review now", &state).is_empty());
        assert!(visible_matches(&all, "hello", &state).is_empty());
    }

    #[test]
    fn escape_dismissal_lasts_until_the_draft_changes() {
        let all = cmds(&["review"]);
        let state = SlashPopupState {
            dismissed_for: Some("/re".into()),
            ..Default::default()
        };
        assert!(visible_matches(&all, "/re", &state).is_empty());
        assert_eq!(visible_matches(&all, "/rev", &state).len(), 1);
    }

    #[test]
    fn long_descriptions_are_cut_to_one_short_line() {
        assert_eq!(short("one\ntwo"), "one");
        let long = "x".repeat(200);
        assert_eq!(short(&long).chars().count(), MAX_ROW_DESCRIPTION_CHARS);
    }
}
