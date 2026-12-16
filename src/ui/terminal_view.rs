//! egui widget that draws a [`TerminalSession`] grid and forwards keyboard,
//! paste and scroll input to the PTY.

use alacritty_terminal::grid::Scroll;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::TermMode;
use alacritty_terminal::vte::ansi::{Color as AnsiColor, NamedColor, Rgb};
use eframe::egui::{self, Color32, FontId, Pos2, Rect, Sense, Stroke, Vec2};

use crate::runtime::terminal::{GridSize, TerminalSession};
use crate::ui::theme;

/// Draws the terminal into all remaining space of `ui` and handles its input.
pub fn show_terminal(
    ui: &mut egui::Ui,
    session: &mut TerminalSession,
    id_salt: impl std::hash::Hash,
) {
    let pal = theme::palette();
    let font_size = theme::typography().terminal_font_size.clamp(9.0, 22.0);
    let font = FontId::monospace(font_size);
    let cell_w = ui.fonts(|f| f.glyph_width(&font, 'M')).max(1.0);
    let cell_h = ui.fonts(|f| f.row_height(&font)).max(1.0);

    let (_, rect) = ui.allocate_space(ui.available_size());
    let id = ui.make_persistent_id(id_salt);
    let resp = ui.interact(rect, id, Sense::click());
    if resp.clicked() || ui.memory(|m| m.focused().is_none()) {
        resp.request_focus();
    }
    let focused = resp.has_focus();
    if focused {
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                id,
                egui::EventFilter {
                    tab: true,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                },
            )
        });
    }

    // Resize grid and PTY to the widget.
    let inner = rect.shrink(4.0);
    let cols = (inner.width() / cell_w).floor().max(2.0) as usize;
    let rows = (inner.height() / cell_h).floor().max(2.0) as usize;
    session.resize(
        GridSize { cols, rows },
        (cell_w.round() as u16, cell_h.round() as u16),
    );

    // Input.
    let mode = *session.term().lock().mode();
    if focused {
        let (events, shift, alt) = ui.input(|i| {
            (
                i.events.clone(),
                i.modifiers.shift,
                i.modifiers.alt && !i.modifiers.ctrl,
            )
        });
        let mut out: Vec<u8> = Vec::new();
        for ev in events {
            match ev {
                egui::Event::Text(t) => out.extend(text_bytes(&t, alt)),
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => {
                    if let Some(b) =
                        key_to_bytes(key, modifiers, mode.contains(TermMode::APP_CURSOR))
                    {
                        out.extend(b);
                    }
                }
                // egui turns Ctrl+C / Ctrl+X into clipboard events with no key
                // event, so map them back to their control bytes.
                egui::Event::Copy if !shift => out.push(0x03),
                egui::Event::Cut => out.push(0x18),
                egui::Event::Paste(text) => {
                    out.extend(paste_bytes(&text, mode.contains(TermMode::BRACKETED_PASTE)))
                }
                _ => {}
            }
        }
        if !out.is_empty() {
            session.term().lock().scroll_display(Scroll::Bottom);
            session.write(out);
        }
    }
    if resp.hovered() && !mode.contains(TermMode::ALT_SCREEN) {
        let dy = ui.input(|i| i.raw_scroll_delta.y);
        let lines = (dy / cell_h).round() as i32;
        if lines != 0 {
            session.term().lock().scroll_display(Scroll::Delta(lines));
        }
    }

    // Paint.
    let painter = ui.painter_at(rect);
    let term_bg = pal.bg_canvas;
    let default_fg = pal.text_primary;
    painter.rect_filled(rect, 4.0, term_bg);
    painter.rect_stroke(
        rect,
        4.0,
        Stroke::new(
            1.0_f32,
            if focused {
                pal.accent_brand
            } else {
                pal.border_subtle
            },
        ),
        egui::StrokeKind::Inside,
    );

    let term = session.term().lock();
    let content = term.renderable_content();
    let offset = content.display_offset as i32;
    let colors = content.colors;
    let cell_pos = |line: i32, col: usize| {
        Pos2::new(
            inner.min.x + col as f32 * cell_w,
            inner.min.y + (line + offset) as f32 * cell_h,
        )
    };

    // Text is drawn in runs of same-colored ASCII cells; other glyphs are drawn
    // one by one at their own cell so wide or fallback glyphs stay aligned.
    let mut run = String::new();
    let mut run_start: Option<(i32, usize, Color32)> = None;
    let flush = |run: &mut String, start: &mut Option<(i32, usize, Color32)>| {
        if let Some((line, col, color)) = start.take() {
            if !run.trim().is_empty() {
                painter.text(
                    cell_pos(line, col),
                    egui::Align2::LEFT_TOP,
                    run.as_str(),
                    font.clone(),
                    color,
                );
            }
        }
        run.clear();
    };

    for indexed in content.display_iter {
        let cell = &indexed.cell;
        let line = indexed.point.line.0;
        let col = indexed.point.column.0;
        if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
            continue;
        }
        let mut fg = resolve_color(cell.fg, colors, default_fg, term_bg);
        let mut bg = resolve_color(cell.bg, colors, default_fg, term_bg);
        if cell.flags.contains(Flags::INVERSE) {
            std::mem::swap(&mut fg, &mut bg);
        }
        if cell.flags.contains(Flags::DIM) {
            fg = fg.linear_multiply(0.6);
        }
        let width = if cell.flags.contains(Flags::WIDE_CHAR) {
            2.0
        } else {
            1.0
        };
        if bg != term_bg {
            let p = cell_pos(line, col);
            painter.rect_filled(
                Rect::from_min_size(p, Vec2::new(cell_w * width, cell_h)),
                0.0,
                bg,
            );
        }
        let ch = if cell.flags.contains(Flags::HIDDEN) {
            ' '
        } else {
            cell.c
        };

        let continues = matches!(run_start, Some((l, c, color)) if l == line && c + run.chars().count() == col && color == fg);
        if ch.is_ascii() && width == 1.0 {
            if !continues {
                flush(&mut run, &mut run_start);
                run_start = Some((line, col, fg));
            }
            run.push(ch);
        } else {
            flush(&mut run, &mut run_start);
            painter.text(
                cell_pos(line, col),
                egui::Align2::LEFT_TOP,
                ch,
                font.clone(),
                fg,
            );
        }
    }
    flush(&mut run, &mut run_start);

    if content.mode.contains(TermMode::SHOW_CURSOR) {
        let cp = content.cursor.point;
        let r = Rect::from_min_size(cell_pos(cp.line.0, cp.column.0), Vec2::new(cell_w, cell_h));
        if rect.contains_rect(r) {
            if focused {
                painter.rect_filled(r, 0.0, default_fg.linear_multiply(0.45));
            } else {
                painter.rect_stroke(
                    r,
                    0.0,
                    Stroke::new(1.0_f32, default_fg),
                    egui::StrokeKind::Inside,
                );
            }
        }
    }
}

/// Bytes for typed text. egui reports Alt+letter as plain text without the
/// modifier, but terminals expect it as ESC followed by the character (readline
/// Alt+B / Alt+F, Alt+Backspace, ...).
pub fn text_bytes(text: &str, alt: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() + 1);
    if alt && !text.is_empty() {
        out.push(0x1b);
    }
    out.extend_from_slice(text.as_bytes());
    out
}

/// Bytes for a paste: newlines become CR, wrapped in bracketed-paste markers
/// when the application asked for them.
pub fn paste_bytes(text: &str, bracketed: bool) -> Vec<u8> {
    let body = text.replace("\r\n", "\r").replace('\n', "\r");
    if bracketed {
        let clean = body.replace("\x1b[201~", "");
        format!("\x1b[200~{clean}\x1b[201~").into_bytes()
    } else {
        body.into_bytes()
    }
}

/// Maps a non-text key press to the bytes an xterm-compatible terminal sends.
/// Printable characters arrive separately as `Event::Text` and are not handled here.
pub fn key_to_bytes(key: egui::Key, mods: egui::Modifiers, app_cursor: bool) -> Option<Vec<u8>> {
    use egui::Key;

    // xterm modifier parameter: 1 + shift + 2*alt + 4*ctrl.
    let m = 1 + u8::from(mods.shift) + 2 * u8::from(mods.alt) + 4 * u8::from(mods.ctrl);
    let csi_letter = |c: char| -> Vec<u8> {
        if m > 1 {
            format!("\x1b[1;{m}{c}").into_bytes()
        } else if app_cursor {
            format!("\x1bO{c}").into_bytes()
        } else {
            format!("\x1b[{c}").into_bytes()
        }
    };
    let csi_tilde = |n: u8| -> Vec<u8> {
        if m > 1 {
            format!("\x1b[{n};{m}~").into_bytes()
        } else {
            format!("\x1b[{n}~").into_bytes()
        }
    };

    let bytes = match key {
        Key::Enter => {
            if mods.shift || mods.alt {
                b"\x1b\r".to_vec()
            } else {
                b"\r".to_vec()
            }
        }
        Key::Tab => {
            if mods.shift {
                b"\x1b[Z".to_vec()
            } else {
                b"\t".to_vec()
            }
        }
        Key::Backspace => {
            if mods.alt {
                b"\x1b\x7f".to_vec()
            } else if mods.ctrl {
                vec![0x08]
            } else {
                vec![0x7f]
            }
        }
        Key::Escape => vec![0x1b],
        Key::ArrowUp => csi_letter('A'),
        Key::ArrowDown => csi_letter('B'),
        Key::ArrowRight => csi_letter('C'),
        Key::ArrowLeft => csi_letter('D'),
        Key::Home => csi_letter('H'),
        Key::End => csi_letter('F'),
        Key::Insert => csi_tilde(2),
        Key::Delete => csi_tilde(3),
        Key::PageUp => csi_tilde(5),
        Key::PageDown => csi_tilde(6),
        Key::F1 => b"\x1bOP".to_vec(),
        Key::F2 => b"\x1bOQ".to_vec(),
        Key::F3 => b"\x1bOR".to_vec(),
        Key::F4 => b"\x1bOS".to_vec(),
        Key::F5 => csi_tilde(15),
        Key::F6 => csi_tilde(17),
        Key::F7 => csi_tilde(18),
        Key::F8 => csi_tilde(19),
        Key::F9 => csi_tilde(20),
        Key::F10 => csi_tilde(21),
        Key::F11 => csi_tilde(23),
        Key::F12 => csi_tilde(24),
        _ if mods.ctrl => ctrl_byte(key)?,
        _ => return None,
    };
    Some(bytes)
}

/// Ctrl+key control bytes (Ctrl+A = 0x01 … Ctrl+Z = 0x1a, plus a few symbols).
/// Ctrl+C / Ctrl+X / Ctrl+V never reach here: egui reports them as clipboard events.
fn ctrl_byte(key: egui::Key) -> Option<Vec<u8>> {
    use egui::Key;
    let name = key.name();
    let b = if name.len() == 1 && name.as_bytes()[0].is_ascii_uppercase() {
        name.as_bytes()[0] - b'A' + 1
    } else {
        match key {
            Key::Space => 0x00,
            Key::OpenBracket => 0x1b,
            Key::Backslash => 0x1c,
            Key::CloseBracket => 0x1d,
            Key::Slash | Key::Minus => 0x1f,
            _ => return None,
        }
    };
    Some(vec![b])
}

fn rgb(c: Rgb) -> Color32 {
    Color32::from_rgb(c.r, c.g, c.b)
}

/// Standard xterm colors for indexes 0–15 when the application has not set them.
const ANSI_16: [(u8, u8, u8); 16] = [
    (0x1d, 0x1f, 0x21),
    (0xcc, 0x66, 0x66),
    (0xb5, 0xbd, 0x68),
    (0xf0, 0xc6, 0x74),
    (0x81, 0xa2, 0xbe),
    (0xb2, 0x94, 0xbb),
    (0x8a, 0xbe, 0xb7),
    (0xc5, 0xc8, 0xc6),
    (0x66, 0x66, 0x66),
    (0xd5, 0x4e, 0x53),
    (0xb9, 0xca, 0x4a),
    (0xe7, 0xc5, 0x47),
    (0x7a, 0xa6, 0xda),
    (0xc3, 0x97, 0xd8),
    (0x70, 0xc0, 0xb1),
    (0xea, 0xea, 0xea),
];

/// Default color for a 256-color index: 16 base colors, 6×6×6 cube, then grays.
pub fn xterm_256(i: u8) -> Color32 {
    match i {
        0..=15 => {
            let (r, g, b) = ANSI_16[i as usize];
            Color32::from_rgb(r, g, b)
        }
        16..=231 => {
            let i = i - 16;
            let level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
            Color32::from_rgb(level(i / 36), level((i / 6) % 6), level(i % 6))
        }
        232..=255 => {
            let v = 8 + (i - 232) * 10;
            Color32::from_rgb(v, v, v)
        }
    }
}

fn resolve_color(
    c: AnsiColor,
    colors: &alacritty_terminal::term::color::Colors,
    default_fg: Color32,
    default_bg: Color32,
) -> Color32 {
    match c {
        AnsiColor::Spec(v) => rgb(v),
        AnsiColor::Indexed(i) => colors[i as usize].map(rgb).unwrap_or_else(|| xterm_256(i)),
        AnsiColor::Named(n) => {
            if let Some(v) = colors[n] {
                return rgb(v);
            }
            let idx = n as usize;
            if idx < 16 {
                return xterm_256(idx as u8);
            }
            match n {
                NamedColor::Background => default_bg,
                NamedColor::DimForeground => default_fg.linear_multiply(0.6),
                NamedColor::DimBlack
                | NamedColor::DimRed
                | NamedColor::DimGreen
                | NamedColor::DimYellow
                | NamedColor::DimBlue
                | NamedColor::DimMagenta
                | NamedColor::DimCyan
                | NamedColor::DimWhite => {
                    let base = idx - NamedColor::DimBlack as usize;
                    xterm_256(base as u8).linear_multiply(0.7)
                }
                _ => default_fg,
            }
        }
    }
}
