use eframe::egui::{
    self, text::LayoutJob, text_selection::LabelSelectionState, Color32, CornerRadius, FontFamily,
    FontId, RichText, Stroke, TextFormat, TextStyle, TextWrapMode, WidgetText,
};

use crate::ui::theme;

const LINES_PER_CHUNK: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MdBlock {
    Heading {
        level: u8,
        text: String,
    },
    CodeBlock {
        lang: String,
        code: String,
    },
    ListItem {
        indent: usize,
        marker: ListMarker,
        text: String,
    },
    Blockquote {
        text: String,
    },
    Rule,
    Paragraph {
        text: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListMarker {
    Bullet,
    Number(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InlineSpan {
    Text(String),
    Strong(String),
    Emphasis(String),
    StrongEmphasis(String),
    Code(String),
    Link { label: String, url: String },
}

/// Parse a markdown string into block elements. Handles partial/unclosed fences
/// gracefully so streaming assistant messages never flicker or panic.
pub fn parse_blocks(input: &str) -> Vec<MdBlock> {
    let mut blocks = Vec::new();
    let lines: Vec<&str> = input.lines().collect();
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();

        if trimmed.is_empty() {
            i += 1;
            continue;
        }

        // Fenced code block (3+ backticks or tildes)
        if let Some((fence_ch, fence_len)) = fence_prefix(trimmed) {
            let lang = trimmed[fence_len..].trim().to_string();
            i += 1;
            let mut code_lines = Vec::new();
            while i < lines.len() {
                let l_trim = lines[i].trim();
                if let Some((close_ch, close_len)) = fence_prefix(l_trim) {
                    if close_ch == fence_ch
                        && close_len >= fence_len
                        && l_trim[close_len..].trim().is_empty()
                    {
                        i += 1;
                        break;
                    }
                }
                code_lines.push(lines[i]);
                i += 1;
            }
            blocks.push(MdBlock::CodeBlock {
                lang,
                code: code_lines.join("\n"),
            });
            continue;
        }

        // Horizontal rule
        if is_horizontal_rule(trimmed) {
            blocks.push(MdBlock::Rule);
            i += 1;
            continue;
        }

        // ATX Heading (# .. ####)
        if let Some((level, text)) = parse_heading(trimmed) {
            blocks.push(MdBlock::Heading {
                level,
                text: text.to_string(),
            });
            i += 1;
            continue;
        }

        // Blockquote (> ...)
        if trimmed.starts_with('>') {
            let mut quote_lines = Vec::new();
            while i < lines.len() {
                let qt = lines[i].trim();
                if let Some(rest) = qt.strip_prefix('>') {
                    quote_lines.push(rest.trim_start());
                    i += 1;
                } else {
                    break;
                }
            }
            blocks.push(MdBlock::Blockquote {
                text: quote_lines.join("\n"),
            });
            continue;
        }

        // List item (- , * , + , or 1. / 1) )
        if let Some((indent, marker, text)) = parse_list_item(line) {
            blocks.push(MdBlock::ListItem {
                indent,
                marker,
                text: text.to_string(),
            });
            i += 1;
            continue;
        }

        // Paragraph: collect contiguous plain lines
        let mut para = Vec::new();
        while i < lines.len() {
            let cur = lines[i];
            let ct = cur.trim();
            if ct.is_empty()
                || fence_prefix(ct).is_some()
                || is_horizontal_rule(ct)
                || parse_heading(ct).is_some()
                || ct.starts_with('>')
                || parse_list_item(cur).is_some()
            {
                break;
            }
            para.push(cur);
            i += 1;
        }
        if !para.is_empty() {
            blocks.push(MdBlock::Paragraph {
                text: para.join("\n"),
            });
        }
    }

    blocks
}

fn fence_prefix(trimmed: &str) -> Option<(u8, usize)> {
    let first = *trimmed.as_bytes().first()?;
    if first != b'`' && first != b'~' {
        return None;
    }
    let count = trimmed.bytes().take_while(|&b| b == first).count();
    if count >= 3 {
        Some((first, count))
    } else {
        None
    }
}

fn is_horizontal_rule(trimmed: &str) -> bool {
    if trimmed.len() < 3 {
        return false;
    }
    let mut chars = trimmed.chars().filter(|c| !c.is_whitespace());
    let Some(first) = chars.next() else {
        return false;
    };
    if !matches!(first, '-' | '*' | '_') {
        return false;
    }
    let mut count = 1usize;
    for ch in chars {
        if ch != first {
            return false;
        }
        count += 1;
    }
    count >= 3
}

fn parse_heading(trimmed: &str) -> Option<(u8, &str)> {
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes) {
        let rest = &trimmed[hashes..];
        if rest.starts_with(' ') || rest.starts_with('\t') {
            return Some((hashes as u8, rest.trim()));
        }
    }
    None
}

fn parse_list_item(line: &str) -> Option<(usize, ListMarker, &str)> {
    let leading_spaces = line.bytes().take_while(|&b| b == b' ' || b == b'\t').count();
    let indent = leading_spaces / 2;
    let rest = &line[leading_spaces..];

    for prefix in ["- ", "* ", "+ "] {
        if let Some(after) = rest.strip_prefix(prefix) {
            return Some((indent, ListMarker::Bullet, after));
        }
    }

    // Numbered list: digits followed by ". " or ") "
    let digits = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits > 0 && digits <= 4 {
        let after_digits = &rest[digits..];
        if let Some(after) = after_digits
            .strip_prefix(". ")
            .or_else(|| after_digits.strip_prefix(") "))
        {
            return Some((
                indent,
                ListMarker::Number(format!("{}.", &rest[..digits])),
                after,
            ));
        }
    }

    None
}

/// Parse inline markdown spans (`code`, **bold**, *italic*, [label](url)).
pub fn parse_inline(input: &str) -> Vec<InlineSpan> {
    let mut spans = Vec::new();
    let bytes = input.as_bytes();
    let mut i = 0;
    let mut plain_start = 0;

    let flush_plain = |spans: &mut Vec<InlineSpan>, start: usize, end: usize| {
        if end > start {
            spans.push(InlineSpan::Text(input[start..end].to_string()));
        }
    };

    while i < bytes.len() {
        // Inline code: `...` or ``...`` (match exact opening run length)
        if bytes[i] == b'`' {
            let run = bytes[i..].iter().take_while(|&&b| b == b'`').count();
            let content_start = i + run;
            if let Some(close_pos) = find_exact_backtick_run(bytes, content_start, run) {
                let raw_code = &input[content_start..close_pos];
                let code = if run > 1 { raw_code.trim() } else { raw_code };
                if !code.is_empty() {
                    flush_plain(&mut spans, plain_start, i);
                    spans.push(InlineSpan::Code(code.to_string()));
                    i = close_pos + run;
                    plain_start = i;
                    continue;
                }
            }
            // No matching closing run; advance past the entire run as plain text
            i += run;
            continue;
        }

        // Bold + Italic: ***...***
        if bytes[i] == b'*' && i + 2 < bytes.len() && bytes[i + 1] == b'*' && bytes[i + 2] == b'*' {
            if let Some(rel_end) = input[i + 3..].find("***") {
                if rel_end > 0 {
                    let end = i + 3 + rel_end;
                    flush_plain(&mut spans, plain_start, i);
                    spans.push(InlineSpan::StrongEmphasis(input[i + 3..end].to_string()));
                    i = end + 3;
                    plain_start = i;
                    continue;
                }
            }
        }

        // Bold: **...**
        if bytes[i] == b'*' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            if let Some(rel_end) = input[i + 2..].find("**") {
                if rel_end > 0 {
                    let end = i + 2 + rel_end;
                    flush_plain(&mut spans, plain_start, i);
                    spans.push(InlineSpan::Strong(input[i + 2..end].to_string()));
                    i = end + 2;
                    plain_start = i;
                    continue;
                }
            }
        }

        // Italic: *...* (not followed by space)
        if bytes[i] == b'*'
            && i + 1 < bytes.len()
            && bytes[i + 1] != b'*'
            && bytes[i + 1] != b' '
        {
            if let Some(rel_end) = input[i + 1..].find('*') {
                if rel_end > 0 && !input[i + 1..i + 1 + rel_end].ends_with(' ') {
                    let end = i + 1 + rel_end;
                    flush_plain(&mut spans, plain_start, i);
                    spans.push(InlineSpan::Emphasis(input[i + 1..end].to_string()));
                    i = end + 1;
                    plain_start = i;
                    continue;
                }
            }
        }

        // Markdown link: [label](url) (reject nested brackets/newlines in label)
        if bytes[i] == b'[' {
            if let Some(close_br) = input[i + 1..].find("](") {
                let mid = i + 1 + close_br;
                let label = &input[i + 1..mid];
                if !label.is_empty() && !label.contains('[') && !label.contains(']') && !label.contains('\n') {
                    if let Some(close_par) = input[mid + 2..].find(')') {
                        let end = mid + 2 + close_par;
                        let url = &input[mid + 2..end];
                        if !url.is_empty() && !url.contains('\n') && !url.contains(' ') {
                            flush_plain(&mut spans, plain_start, i);
                            spans.push(InlineSpan::Link {
                                label: label.to_string(),
                                url: url.to_string(),
                            });
                            i = end + 1;
                            plain_start = i;
                            continue;
                        }
                    }
                }
            }
        }

        // Advance by one UTF-8 character safely
        let ch_len = input[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
        i += ch_len;
    }

    flush_plain(&mut spans, plain_start, bytes.len());
    spans
}

fn find_exact_backtick_run(bytes: &[u8], start: usize, target_len: usize) -> Option<usize> {
    let mut i = start;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let run = bytes[i..].iter().take_while(|&&b| b == b'`').count();
            if run == target_len {
                return Some(i);
            }
            i += run;
        } else {
            i += 1;
        }
    }
    None
}

fn lift_emphasis_color(base: Color32) -> Color32 {
    // Proportional lift preserving active theme hue & text_brightness while staying < 220/ch.
    let lift = |v: u8| -> u8 { ((v as f32 * 1.14).round().min(218.0)) as u8 };
    Color32::from_rgb(lift(base.r()), lift(base.g()), lift(base.b()))
}

fn build_inline_job(text: &str, font_size: f32, base_color: Color32, pal: &theme::ThemePalette) -> LayoutJob {
    let mut job = LayoutJob::default();
    let spans = parse_inline(text);

    let strong_color = lift_emphasis_color(pal.text_primary);
    let code_bg = pal.bg_widget_inactive;
    let code_fg = theme::blend(pal.accent_brand, pal.text_primary, 0.35);

    for span in spans {
        match span {
            InlineSpan::Text(t) => {
                job.append(
                    &t,
                    0.0,
                    TextFormat {
                        font_id: FontId::new(font_size, FontFamily::Proportional),
                        color: base_color,
                        ..Default::default()
                    },
                );
            }
            InlineSpan::Strong(t) => {
                job.append(
                    &t,
                    0.0,
                    TextFormat {
                        font_id: FontId::new((font_size + 0.3).min(24.0), FontFamily::Proportional),
                        color: strong_color,
                        ..Default::default()
                    },
                );
            }
            InlineSpan::Emphasis(t) => {
                job.append(
                    &t,
                    0.0,
                    TextFormat {
                        font_id: FontId::new(font_size, FontFamily::Proportional),
                        color: pal.text_secondary,
                        italics: true,
                        ..Default::default()
                    },
                );
            }
            InlineSpan::StrongEmphasis(t) => {
                job.append(
                    &t,
                    0.0,
                    TextFormat {
                        font_id: FontId::new((font_size + 0.3).min(24.0), FontFamily::Proportional),
                        color: strong_color,
                        italics: true,
                        ..Default::default()
                    },
                );
            }
            InlineSpan::Code(t) => {
                job.append(
                    &format!(" {t} "),
                    0.0,
                    TextFormat {
                        font_id: FontId::new((font_size * 0.90).clamp(9.0, 20.0), FontFamily::Monospace),
                        color: code_fg,
                        background: code_bg,
                        ..Default::default()
                    },
                );
            }
            InlineSpan::Link { label, url } => {
                job.append(
                    &label,
                    0.0,
                    TextFormat {
                        font_id: FontId::new(font_size, FontFamily::Proportional),
                        color: pal.color_thinking,
                        underline: Stroke::new(1.0_f32, pal.color_thinking.linear_multiply(0.7)),
                        ..Default::default()
                    },
                );
                if label != url {
                    job.append(
                        &format!(" ({url})"),
                        0.0,
                        TextFormat {
                            font_id: FontId::new((font_size * 0.85).clamp(9.0, 18.0), FontFamily::Monospace),
                            color: pal.text_muted,
                            ..Default::default()
                        },
                    );
                }
            }
        }
    }

    job
}

fn show_code_text(ui: &mut egui::Ui, code: &str, size: f32, color: Color32, streaming: bool) {
    let styled = |text: &str| RichText::new(text).monospace().size(size).color(color);
    let lines: Vec<&str> = if streaming {
        code.split('\n').collect()
    } else {
        Vec::new()
    };
    if lines.len() <= LINES_PER_CHUNK || selection_needs_label(ui) {
        ui.add(egui::Label::new(styled(code)).wrap().selectable(true));
        return;
    }

    let width = ui.available_width();
    let galleys: Vec<_> = lines
        .chunks(LINES_PER_CHUNK)
        .map(|chunk| {
            WidgetText::from(styled(&chunk.join("\n"))).into_galley(
                ui,
                Some(TextWrapMode::Wrap),
                width,
                TextStyle::Body,
            )
        })
        .collect();
    let total = galleys.iter().fold(egui::Vec2::ZERO, |sum, galley| {
        egui::vec2(sum.x.max(galley.size().x), sum.y + galley.size().y)
    });
    let sense = if ui.input(|i| i.has_touch_screen()) {
        egui::Sense::click()
    } else {
        egui::Sense::click_and_drag()
    };
    let (rect, response) = ui.allocate_exact_size(total, sense - egui::Sense::FOCUSABLE);
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
    }
    let mut pos = rect.min;
    for galley in galleys {
        let height = galley.size().y;
        if ui.is_rect_visible(egui::Rect::from_min_size(pos, galley.size())) {
            ui.painter().galley(pos, galley, color);
        }
        pos.y += height;
    }
}

fn selection_needs_label(ui: &egui::Ui) -> bool {
    let pressed = ui.input(|i| i.pointer.any_down() || i.pointer.any_pressed());
    LabelSelectionState::load(ui.ctx()).has_selection()
        || pressed
            && ui
                .ctx()
                .read_response(ui.next_auto_id())
                .is_some_and(|r| r.contains_pointer() || r.is_pointer_button_down_on())
}

/// Render markdown content inside an `egui::Ui` using Observatory Star-Chart tokens.
pub fn show_markdown(
    ui: &mut egui::Ui,
    id_prefix: impl std::hash::Hash,
    content: &str,
    base_size: f32,
    streaming: bool,
) {
    let pal = theme::palette();
    let blocks = parse_blocks(content);
    let base_size = base_size.clamp(10.0, 22.0);
    let mono_size = (base_size * 0.88).clamp(9.5, 19.0);
    let prefix_id = ui.make_persistent_id(id_prefix);

    for (idx, block) in blocks.iter().enumerate() {
        match block {
            MdBlock::Heading { level, text } => {
                if idx > 0 {
                    ui.add_space(7.0);
                }
                let scale = match level {
                    1 => 1.24,
                    2 => 1.15,
                    3 => 1.08,
                    _ => 1.02,
                };
                let sz = (base_size * scale).clamp(11.0, 26.0);
                let col = if *level == 1 {
                    theme::blend(pal.text_primary, pal.accent_brand, 0.25)
                } else {
                    pal.text_primary
                };
                let job = build_inline_job(text, sz, col, &pal);
                ui.add(egui::Label::new(job).wrap().selectable(true));
                ui.add_space(2.0);
            }
            MdBlock::CodeBlock { lang, code } => {
                if idx > 0 {
                    ui.add_space(5.0);
                }
                let copy_id = prefix_id.with(("md_copy_ts", idx));
                let now = ui.input(|i| i.time);
                let copied_at: Option<f64> = ui.ctx().data(|d| d.get_temp(copy_id));
                let just_copied = copied_at.is_some_and(|t| now - t < 1.5);
                if just_copied {
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
                }

                egui::Frame::NONE
                    .fill(pal.bg_input)
                    .stroke(Stroke::new(1.0_f32, pal.border_subtle))
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(egui::Margin::same(0))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        // Header strip with language tag + Copy button
                        egui::Frame::NONE
                            .fill(pal.bg_lab_header)
                            .inner_margin(egui::Margin::symmetric(8, 3))
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    let lang_label = if lang.is_empty() {
                                        "CODE".to_string()
                                    } else {
                                        lang.to_ascii_uppercase()
                                    };
                                    ui.label(
                                        RichText::new(lang_label)
                                            .monospace()
                                            .size((mono_size * 0.88).clamp(8.5, 14.0))
                                            .color(pal.text_muted),
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            let btn_text = if just_copied { "Copied" } else { "Copy" };
                                            let btn_col = if just_copied {
                                                pal.color_running
                                            } else {
                                                pal.text_secondary
                                            };
                                            let resp = ui.add(
                                                egui::Button::new(
                                                    RichText::new(btn_text)
                                                        .monospace()
                                                        .size((mono_size * 0.88).clamp(8.5, 14.0))
                                                        .color(btn_col),
                                                )
                                                .frame(false),
                                            );
                                            if resp.clicked() {
                                                ui.ctx().copy_text(code.clone());
                                                ui.ctx().data_mut(|d| d.insert_temp(copy_id, now));
                                            }
                                        },
                                    );
                                });
                            });

                        // Hairline divider between header and code body
                        let rule_w = ui.available_width().clamp(0.0, 2000.0);
                        let (rule_rect, _) = ui.allocate_exact_size(
                            egui::vec2(rule_w, 1.0),
                            egui::Sense::hover(),
                        );
                        ui.painter().line_segment(
                            [rule_rect.left_center(), rule_rect.right_center()],
                            Stroke::new(1.0_f32, pal.border_subtle),
                        );

                        egui::Frame::NONE
                            .inner_margin(egui::Margin::symmetric(9, 7))
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                show_code_text(ui, code, mono_size, pal.text_primary, streaming);
                            });
                    });
                ui.add_space(5.0);
            }
            MdBlock::ListItem { indent, marker, text } => {
                let left_pad = (*indent as f32 * 14.0).min(42.0);
                ui.horizontal_top(|ui| {
                    ui.add_space(4.0 + left_pad);
                    match marker {
                        ListMarker::Bullet => {
                            let (dot_rect, _) = ui.allocate_exact_size(
                                egui::vec2(10.0, base_size * 1.25),
                                egui::Sense::hover(),
                            );
                            ui.painter().circle_filled(
                                egui::pos2(dot_rect.center().x, dot_rect.center().y),
                                2.1,
                                pal.accent_brand.linear_multiply(0.85),
                            );
                        }
                        ListMarker::Number(num) => {
                            ui.label(
                                RichText::new(num)
                                    .monospace()
                                    .size((base_size * 0.90).clamp(9.5, 18.0))
                                    .color(pal.text_muted),
                            );
                        }
                    }
                    let job = build_inline_job(text, base_size, pal.text_primary, &pal);
                    ui.add(egui::Label::new(job).wrap().selectable(true));
                });
                ui.add_space(2.0);
            }
            MdBlock::Blockquote { text } => {
                if idx > 0 {
                    ui.add_space(4.0);
                }
                egui::Frame::NONE
                    .fill(pal.bg_lab)
                    .stroke(Stroke::new(1.0_f32, pal.border_subtle))
                    .corner_radius(CornerRadius::same(3))
                    .inner_margin(egui::Margin::symmetric(9, 6))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        let job = build_inline_job(text, base_size, pal.text_secondary, &pal);
                        ui.add(egui::Label::new(job).wrap().selectable(true));
                    });
                ui.add_space(4.0);
            }
            MdBlock::Rule => {
                ui.add_space(5.0);
                let rule_w = ui.available_width().clamp(0.0, 2000.0);
                let (rect, _) = ui.allocate_exact_size(
                    egui::vec2(rule_w, 1.0),
                    egui::Sense::hover(),
                );
                ui.painter().line_segment(
                    [rect.left_center(), rect.right_center()],
                    Stroke::new(1.0_f32, pal.border_subtle),
                );
                ui.add_space(5.0);
            }
            MdBlock::Paragraph { text } => {
                if idx > 0 {
                    ui.add_space(4.0);
                }
                let job = build_inline_job(text, base_size, pal.text_primary, &pal);
                ui.add(egui::Label::new(job).wrap().selectable(true));
                ui.add_space(2.0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code_height(code: &str, streaming: bool) -> f32 {
        let ctx = egui::Context::default();
        let mut height = 0.0;
        for _ in 0..2 {
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.set_max_width(500.0);
                    let shown = ui.scope(|ui| {
                        show_code_text(ui, code, 11.0, Color32::WHITE, streaming);
                    });
                    height = shown.response.rect.height();
                });
            });
        }
        height
    }

    #[test]
    fn code_in_chunks_is_as_tall_as_one_label() {
        let numbered: Vec<String> = (0..350)
            .map(|i| format!("{i} {}", "word ".repeat(i % 40)))
            .collect();
        let mut gaps = numbered.clone();
        for line in [98, 99, 100, 101, 199, 200, 349] {
            gaps[line].clear();
        }
        let blank = vec![String::new(); 301];
        for lines in [numbered, gaps, blank] {
            for count in [99, 100, 101, 201, lines.len()] {
                let code = lines[..count].join("\n");
                let (chunked, single) = (code_height(&code, true), code_height(&code, false));
                assert!(
                    (chunked - single).abs() <= 1.0,
                    "{count} lines: {chunked} in chunks, {single} as one label"
                );
            }
        }
    }
}
