use chrono::Utc;
use eframe::egui::{self, CornerRadius, RichText, Stroke};

use super::{AgentWindowAction, AgentWindowState};
use crate::model::{AgentConfig, MemoryEntry, Provider};
use crate::overseer::memory::{
    HARD_NOTES, LOCKED_WARN_BYTES, MAX_USER_NOTE_CHARS, MEMORY_TTL_DAYS, SOFT_NOTES,
    UNLOCKED_BUDGET_BYTES,
};
use crate::ui::theme;

pub(super) fn show_memory_tab(
    ui: &mut egui::Ui,
    agent: &AgentConfig,
    memories: &[MemoryEntry],
    win_state: &mut AgentWindowState,
    actions: &mut Vec<AgentWindowAction>,
) {
    let pal = theme::palette();
    let typo = theme::typography();

    // Clear stale editor/delete state if the note disappeared (e.g. auto-pruned).
    if let Some((edit_id, _)) = win_state.memory_edit.as_ref() {
        if !memories.iter().any(|m| m.id == *edit_id) {
            win_state.memory_edit = None;
        }
    }
    if let Some(arm_id) = win_state.memory_delete_armed {
        if !memories.iter().any(|m| m.id == arm_id) {
            win_state.memory_delete_armed = None;
        }
    }

    let total_bytes: usize = memories.iter().map(|m| m.note.len()).sum();
    let unlocked_count = memories.iter().filter(|m| !m.locked).count();
    let unlocked_bytes: usize = memories
        .iter()
        .filter(|m| !m.locked)
        .map(|m| m.note.len())
        .sum();
    let locked_bytes = total_bytes.saturating_sub(unlocked_bytes);
    let est_tokens = total_bytes.div_ceil(4);
    let warn = locked_bytes > LOCKED_WARN_BYTES
        || (agent.is_overseer()
            && (unlocked_count >= SOFT_NOTES || unlocked_bytes * 5 >= UNLOCKED_BUDGET_BYTES * 4));

    let meter = if agent.is_overseer() {
        let ttl = if agent.memory_auto_prune {
            format!("auto-remove {MEMORY_TTL_DAYS}d")
        } else {
            "auto-remove off".to_string()
        };
        format!(
            "{} notes, {:.1} KB (~{} tokens) · {unlocked_count}/{HARD_NOTES} unlocked ({:.1}/{:.1} KB) · {ttl}",
            memories.len(),
            total_bytes as f64 / 1024.0,
            est_tokens,
            unlocked_bytes as f64 / 1024.0,
            UNLOCKED_BUDGET_BYTES as f64 / 1024.0,
        )
    } else {
        format!(
            "{} notes, {:.1} KB (~{} tokens)",
            memories.len(),
            total_bytes as f64 / 1024.0,
            est_tokens,
        )
    };

    ui.label(
        RichText::new(meter)
            .monospace()
            .size(typo.scaled_mono(10.0))
            .color(if warn {
                pal.color_warn
            } else {
                pal.text_secondary
            }),
    );
    if locked_bytes > LOCKED_WARN_BYTES {
        ui.label(
            RichText::new(format!(
                "Locked notes total {:.1} KB (> {:.1} KB) and are included on every turn.",
                locked_bytes as f64 / 1024.0,
                LOCKED_WARN_BYTES as f64 / 1024.0
            ))
            .size(typo.scaled_ui(10.5))
            .color(pal.color_warn),
        );
    }
    if !agent.is_overseer() && matches!(agent.provider, Provider::Agy | Provider::Hermes) {
        ui.label(
            RichText::new(format!(
                "Note: {} reads the system prompt on a conversation's first turn. Reset the session after changing notes.",
                agent.provider.as_str()
            ))
            .size(typo.scaled_ui(10.5))
            .color(pal.text_muted),
        );
    }

    ui.add_space(6.0);
    // Add note form (user adds are automatically locked).
    egui::Frame::NONE
        .fill(pal.bg_lab)
        .stroke(Stroke::new(1.0_f32, pal.border_subtle))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(egui::Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(
                RichText::new("Add note (locked automatically)")
                    .monospace()
                    .size(typo.scaled_mono(10.0))
                    .color(pal.text_muted),
            );
            ui.add_space(3.0);
            ui.add(
                egui::TextEdit::multiline(&mut win_state.memory_new)
                    .id(egui::Id::new(("memory_new", agent.id)))
                    .desired_rows(2)
                    .desired_width(f32::INFINITY)
                    .hint_text("Save a preference, decision, or convention..."),
            );
            ui.horizontal(|ui| {
                let chars = win_state.memory_new.trim().chars().count();
                let over_cap = chars > MAX_USER_NOTE_CHARS;
                let can_add = chars > 0 && !over_cap;
                if ui.add_enabled(can_add, egui::Button::new("Add")).clicked() {
                    let note = win_state.memory_new.trim().to_string();
                    win_state.memory_new.clear();
                    actions.push(AgentWindowAction::MemoryAdd {
                        agent_id: agent.id,
                        note,
                    });
                }
                ui.label(
                    RichText::new(format!("{chars}/{MAX_USER_NOTE_CHARS}"))
                        .monospace()
                        .size(typo.scaled_mono(9.5))
                        .color(if over_cap {
                            pal.color_error
                        } else {
                            pal.text_muted
                        }),
                );
            });
        });

    ui.add_space(6.0);

    if memories.is_empty() {
        let msg = if agent.is_overseer() {
            "No notes yet. This overseer saves durable facts here."
        } else {
            "Workers do not write memories yet. Notes you add here are sent to this agent with each task."
        };
        ui.add_space(12.0);
        ui.label(RichText::new(msg).color(pal.text_muted));
        return;
    }

    let now = Utc::now();
    egui::ScrollArea::vertical()
        .id_salt(("memory_scroll", agent.id))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for entry in memories {
                let age = format_memory_age(now, entry.updated_at);
                let is_editing = win_state
                    .memory_edit
                    .as_ref()
                    .is_some_and(|(id, _)| *id == entry.id);
                let delete_armed = win_state.memory_delete_armed == Some(entry.id);

                egui::Frame::NONE
                    .fill(pal.bg_lab)
                    .stroke(Stroke::new(
                        1.0_f32,
                        if entry.locked {
                            pal.color_warn.linear_multiply(0.55)
                        } else {
                            pal.border_subtle
                        },
                    ))
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(egui::Margin::symmetric(8, 6))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            ui.label(
                                RichText::new(format!("#{}", entry.id))
                                    .monospace()
                                    .size(typo.scaled_mono(9.8))
                                    .color(pal.text_muted),
                            );
                            if entry.locked {
                                ui.label(
                                    RichText::new("LOCKED")
                                        .monospace()
                                        .size(typo.scaled_mono(9.5))
                                        .strong()
                                        .color(pal.color_warn),
                                );
                            }
                            ui.label(
                                RichText::new(entry.source.ui_label())
                                    .monospace()
                                    .size(typo.scaled_mono(9.5))
                                    .color(pal.text_secondary),
                            );
                            ui.label(
                                RichText::new(age)
                                    .monospace()
                                    .size(typo.scaled_mono(9.5))
                                    .color(pal.text_muted),
                            );
                        });

                        ui.add_space(3.0);
                        if is_editing {
                            let mut clear_edit = false;
                            if let Some((_, ref mut draft)) = win_state.memory_edit {
                                ui.add(
                                    egui::TextEdit::multiline(draft)
                                        .id(egui::Id::new(("memory_edit", entry.id)))
                                        .desired_rows(2)
                                        .desired_width(f32::INFINITY),
                                );
                                ui.horizontal(|ui| {
                                    let chars = draft.trim().chars().count();
                                    let can_save = chars > 0 && chars <= MAX_USER_NOTE_CHARS;
                                    if ui
                                        .add_enabled(can_save, egui::Button::new("Save"))
                                        .clicked()
                                    {
                                        let note = draft.trim().to_string();
                                        clear_edit = true;
                                        actions.push(AgentWindowAction::MemoryEdit {
                                            id: entry.id,
                                            note,
                                        });
                                    }
                                    if ui.button("Cancel").clicked() {
                                        clear_edit = true;
                                    }
                                    ui.label(
                                        RichText::new(format!("{chars}/{MAX_USER_NOTE_CHARS}"))
                                            .monospace()
                                            .size(typo.scaled_mono(9.5))
                                            .color(if chars > MAX_USER_NOTE_CHARS {
                                                pal.color_error
                                            } else {
                                                pal.text_muted
                                            }),
                                    );
                                });
                            }
                            if clear_edit {
                                win_state.memory_edit = None;
                            }
                        } else {
                            ui.label(
                                RichText::new(&entry.note)
                                    .size(typo.scaled_ui(11.5))
                                    .color(pal.text_primary),
                            );
                            ui.add_space(3.0);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                let lock_label = if entry.locked { "Unlock" } else { "Lock" };
                                if ui.small_button(lock_label).clicked() {
                                    win_state.memory_delete_armed = None;
                                    actions.push(AgentWindowAction::MemorySetLocked {
                                        id: entry.id,
                                        locked: !entry.locked,
                                    });
                                }
                                if ui.small_button("Edit").clicked() {
                                    win_state.memory_delete_armed = None;
                                    win_state.memory_edit = Some((entry.id, entry.note.clone()));
                                }
                                if delete_armed {
                                    if ui
                                        .small_button(
                                            RichText::new("Confirm").color(pal.color_error),
                                        )
                                        .clicked()
                                    {
                                        win_state.memory_delete_armed = None;
                                        actions.push(AgentWindowAction::MemoryDelete(entry.id));
                                    }
                                    if ui.small_button("Cancel").clicked() {
                                        win_state.memory_delete_armed = None;
                                    }
                                } else if ui.small_button("Delete").clicked() {
                                    win_state.memory_delete_armed = Some(entry.id);
                                }
                            });
                        }
                    });
                ui.add_space(4.0);
            }
        });
}

fn format_memory_age(now: chrono::DateTime<Utc>, ts: chrono::DateTime<Utc>) -> String {
    let secs = (now - ts).num_seconds().max(0);
    let days = secs / 86_400;
    if days == 0 {
        "today".to_string()
    } else if days == 1 {
        "1d ago".to_string()
    } else if days < 14 {
        format!("{days}d ago")
    } else {
        format!("{}w ago", days / 7)
    }
}
