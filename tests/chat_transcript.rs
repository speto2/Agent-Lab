use agent_lab::model::{
    AgentConfig, AgentStatus, AgentUsageStats, ChatMessage, Lab, MessageRole, Provider,
    StationKind, ToolCallRecord, ToolCallStatus,
};
use agent_lab::ui::agent_window::{show_agent_window, AgentTab, AgentWindowState};
use agent_lab::ui::theme::{self, AppSettings, ThemeConfig, UiDensity};
use eframe::egui::{self, pos2, vec2, Event, Modifiers, PointerButton, Pos2, Rect};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

static THEME_LOCK: Mutex<()> = Mutex::new(());

fn theme_guard() -> MutexGuard<'static, ()> {
    let guard = THEME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    apply_settings(&AppSettings::default());
    guard
}

fn apply_settings(settings: &AppSettings) {
    theme::apply_all(&egui::Context::default(), &ThemeConfig::default(), settings);
}

#[derive(Clone)]
struct PaintedText {
    text: String,
    rect: Rect,
    clip: Rect,
    origin: Pos2,
    galley_height: f32,
}

struct Frame {
    texts: Vec<PaintedText>,
    copied: Vec<String>,
    repaint_now: bool,
}

impl Frame {
    fn visible(&self, needle: &str) -> Option<&PaintedText> {
        self.texts
            .iter()
            .find(|t| t.text.contains(needle) && t.clip.shrink(1.0).intersects(t.rect))
    }

    fn rect_of(&self, needle: &str) -> Rect {
        self.visible(needle)
            .unwrap_or_else(|| panic!("{needle:?} is not visible"))
            .rect
    }

    fn first_visible_message(&self) -> &PaintedText {
        self.texts
            .iter()
            .filter(|t| t.text.contains("MSG-") && t.clip.shrink(1.0).intersects(t.rect))
            .min_by(|a, b| a.rect.top().total_cmp(&b.rect.top()))
            .expect("no message visible")
    }

    fn chat_clip(&self) -> Rect {
        self.first_visible_message().clip
    }
}

struct ChatView {
    ctx: egui::Context,
    agent: AgentConfig,
    labs: Vec<Lab>,
    usage: AgentUsageStats,
    win: AgentWindowState,
    messages: Vec<ChatMessage>,
    time: f64,
}

impl ChatView {
    fn new(messages: Vec<ChatMessage>) -> Self {
        let lab = Lab::new("Test Lab", PathBuf::from("/tmp"), [40.0, 40.0]);
        let agent = AgentConfig::new(lab.id, "Nova", "Engineer", Provider::Claude);
        let ctx = egui::Context::default();
        theme::apply_all(&ctx, &ThemeConfig::default(), &AppSettings::default());
        Self {
            ctx,
            usage: AgentUsageStats::empty(agent.id),
            agent,
            labs: vec![lab],
            win: AgentWindowState::default(),
            messages,
            time: 0.0,
        }
    }

    fn frame(&mut self, events: Vec<Event>) -> Frame {
        self.time += 1.0 / 60.0;
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1400.0, 900.0))),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let out = self.ctx.clone().run(raw, |ctx| {
            show_agent_window(
                ctx,
                &self.agent,
                &self.labs,
                &AgentStatus::Idle,
                &self.messages,
                &[],
                &self.usage,
                None,
                &[],
                None,
                &mut self.win,
                None,
                &[],
                &[],
                &[],
                &[],
            );
        });
        let mut texts = Vec::new();
        for clipped in &out.shapes {
            collect_texts(&clipped.shape, clipped.clip_rect, &mut texts);
        }
        let copied = out
            .platform_output
            .commands
            .iter()
            .filter_map(|c| match c {
                egui::OutputCommand::CopyText(t) => Some(t.clone()),
                _ => None,
            })
            .collect();
        let repaint_now = out
            .viewport_output
            .values()
            .any(|v| v.repaint_delay.is_zero());
        Frame {
            texts,
            copied,
            repaint_now,
        }
    }

    fn settle(&mut self) -> Frame {
        for _ in 0..60 {
            self.frame(vec![]);
        }
        self.frame(vec![])
    }

    fn wheel(&mut self, dy: f32) -> Frame {
        let clip = self.frame(vec![]).chat_clip();
        self.frame(vec![
            Event::PointerMoved(clip.center()),
            Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, dy),
                modifiers: Modifiers::NONE,
            },
        ]);
        self.settle()
    }

    fn wheel_now(&mut self, dy: f32) {
        let area = self.window_rect();
        self.frame(vec![
            Event::PointerMoved(area.center()),
            Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, dy),
                modifiers: Modifiers::NONE,
            },
        ]);
    }

    fn window_rect(&self) -> Rect {
        self.ctx
            .memory(|m| m.area_rect(egui::Id::new(("agent_win", self.agent.id))))
            .expect("the agent window is open")
    }

    fn set_chat_font_size(&mut self, size: f32) {
        let mut settings = AppSettings::default();
        settings.typography.chat_font_size = size;
        theme::apply_all(&self.ctx, &ThemeConfig::default(), &settings);
    }

    fn assert_reading_position_holds(&mut self, frames: usize) -> usize {
        let start = self.frame(vec![]);
        let anchor = start.first_visible_message().clone();
        let mut measuring = 0;
        for _ in 0..frames {
            let frame = self.frame(vec![]);
            measuring += usize::from(frame.repaint_now);
            let top = frame.rect_of(&anchor.text).top();
            assert!(
                (top - anchor.rect.top()).abs() <= 2.0,
                "{:?} moved from {} to {top}",
                &anchor.text[..7],
                anchor.rect.top()
            );
        }
        assert!(!self.frame(vec![]).repaint_now, "still measuring");
        measuring
    }

    fn click(&mut self, pos: Pos2) -> Frame {
        self.frame(vec![Event::PointerMoved(pos)]);
        self.frame(vec![pointer(pos, true)]);
        self.frame(vec![pointer(pos, false)])
    }

    fn drag_and_copy(&mut self, from: Pos2, to: Pos2) -> Vec<String> {
        self.frame(vec![Event::PointerMoved(from)]);
        self.frame(vec![pointer(from, true)]);
        for step in 1..=10 {
            let at = from + (to - from) * (step as f32 / 10.0);
            self.frame(vec![Event::PointerMoved(at)]);
        }
        self.frame(vec![pointer(to, false)]);
        self.frame(vec![Event::Copy]).copied
    }
}

fn pointer(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

fn collect_texts(shape: &egui::Shape, clip: Rect, out: &mut Vec<PaintedText>) {
    match shape {
        egui::Shape::Text(t) => out.push(PaintedText {
            text: t.galley.text().to_string(),
            rect: t.visual_bounding_rect(),
            clip,
            origin: t.pos,
            galley_height: t.galley.size().y,
        }),
        egui::Shape::Vec(v) => v.iter().for_each(|s| collect_texts(s, clip, out)),
        _ => {}
    }
}

fn body(i: usize) -> String {
    if i.is_multiple_of(2) {
        format!(
            "MSG-{i:03} question {}",
            "with some more words ".repeat(i % 7)
        )
    } else {
        format!(
            "MSG-{i:03} answer {}\n\n- first item\n- second item\n\n```rust\nlet a = {i};\nlet b = a;\n```\n\nEND-{i:03}",
            "that wraps over a few lines in a window of normal width ".repeat(1 + i % 5)
        )
    }
}

fn transcript(n: usize) -> Vec<ChatMessage> {
    let agent = uuid::Uuid::new_v4();
    (0..n)
        .map(|i| {
            let role = if i % 2 == 0 {
                MessageRole::User
            } else {
                MessageRole::Assistant
            };
            ChatMessage::new(agent, role, body(i))
        })
        .collect()
}

fn finished_tool(k: usize) -> ToolCallRecord {
    ToolCallRecord {
        id: format!("call-{k}"),
        name: "Read".into(),
        summary: format!("Read src/file_{k}.rs"),
        station: StationKind::IdleLounge,
        status: ToolCallStatus::Completed,
        started_at: chrono::Utc::now(),
        finished_at: Some(chrono::Utc::now()),
    }
}

fn cached_galleys(view: &ChatView) -> usize {
    view.ctx.fonts(|f| f.num_galleys_in_cache())
}

#[test]
fn off_screen_messages_are_not_laid_out() {
    let _theme = theme_guard();
    let mut short = ChatView::new(transcript(40));
    let mut long = ChatView::new(transcript(400));
    short.settle();
    long.settle();
    let (few, many) = (cached_galleys(&short), cached_galleys(&long));
    assert!(
        many < few + 40,
        "400 messages keep {many} text layouts alive, 40 messages keep {few}"
    );
}

#[test]
fn only_messages_in_view_are_painted_after_scrolling_to_the_top() {
    let _theme = theme_guard();
    let mut view = ChatView::new(transcript(60));
    let bottom = view.settle();
    assert!(bottom.visible("END-059").is_some());
    assert!(bottom.visible("MSG-000").is_none());

    let top = view.wheel(1.0e6);
    assert!(top.visible("MSG-000").is_some());
    assert!(!top.texts.iter().any(|t| t.text.contains("END-059")));
}

#[test]
fn scrolling_moves_the_content_by_exactly_the_wheel_distance() {
    let _theme = theme_guard();
    let mut messages = transcript(60);
    for msg in messages
        .iter_mut()
        .filter(|m| m.role == MessageRole::Assistant)
    {
        msg.tool_calls = vec![finished_tool(1), finished_tool(2)];
    }
    let mut view = ChatView::new(messages);
    let mut before = view.settle();
    for _ in 0..40 {
        let after = view.wheel(100.0);
        for old in before.texts.iter().filter(|t| t.text.contains("MSG-")) {
            if let Some(new) = after.texts.iter().find(|t| t.text == old.text) {
                let moved = new.rect.top() - old.rect.top();
                assert!((moved - 100.0).abs() < 1.0, "content moved by {moved}");
            }
        }
        before = after;
    }
}

#[test]
fn view_stays_at_the_bottom_while_messages_arrive_and_stream() {
    let _theme = theme_guard();
    let mut view = ChatView::new(transcript(60));
    view.settle();

    let agent = view.messages[0].agent_id;
    view.messages
        .push(ChatMessage::new(agent, MessageRole::User, "APPENDED"));
    assert!(view.settle().visible("APPENDED").is_some());

    let mut reply = ChatMessage::new(agent, MessageRole::Assistant, "");
    reply.streaming = true;
    view.messages.push(reply);
    for line in 0..60 {
        view.messages
            .last_mut()
            .unwrap()
            .content
            .push_str(&format!("STREAM-{line:03}\n\n"));
        view.frame(vec![]);
        let frame = view.frame(vec![]);
        assert!(
            frame.visible(&format!("STREAM-{line:03}")).is_some(),
            "line {line} is below the view"
        );
    }
    view.messages.last_mut().unwrap().streaming = false;
    assert!(view.settle().visible("STREAM-059").is_some());
}

#[test]
fn jump_to_latest_appears_when_scrolled_up_and_returns_to_the_bottom() {
    let _theme = theme_guard();
    let mut view = ChatView::new(transcript(60));
    assert!(view.settle().visible("Jump to latest").is_none());

    let up = view.wheel(4000.0);
    assert!(up.visible("END-059").is_none());
    let button = up.rect_of("Jump to latest").center();
    view.click(button);
    let back = view.settle();
    assert!(back.visible("END-059").is_some());
    assert!(back.visible("Jump to latest").is_none());
}

#[test]
fn copy_buttons_copy_the_whole_message_and_the_whole_code_block() {
    let _theme = theme_guard();
    let mut view = ChatView::new(transcript(60));
    view.settle();
    let up = view.wheel(3000.0);

    let clip = up.chat_clip();
    let message = up
        .texts
        .iter()
        .filter(|t| t.text.starts_with("MSG-") && t.text.contains("answer"))
        .find(|t| clip.y_range().shrink(20.0).contains(t.rect.top()))
        .expect("an assistant message is in view");
    let index: usize = message.text[4..7].parse().unwrap();
    let nearest_copy = |below: f32| {
        up.texts
            .iter()
            .filter(|t| t.text == "Copy" && t.rect.top() > below)
            .min_by(|a, b| a.rect.top().total_cmp(&b.rect.top()))
            .expect("a Copy button is in view")
            .rect
            .center()
    };
    let message_copy = nearest_copy(message.rect.top() - 30.0);
    let code_copy = nearest_copy(message.rect.bottom());

    assert_eq!(view.click(message_copy).copied, vec![body(index)]);
    assert_eq!(
        view.click(code_copy).copied,
        vec![format!("let a = {index};\nlet b = a;")]
    );
}

#[test]
fn tool_trace_opened_by_the_user_stays_open_after_scrolling_away() {
    let _theme = theme_guard();
    let mut messages = transcript(80);
    messages[79].tool_calls = vec![finished_tool(1), finished_tool(2)];
    let mut view = ChatView::new(messages);
    let closed = view.settle();
    assert!(closed.visible("Read src/file_1.rs").is_none());

    view.click(closed.rect_of("TRACE ·").center());
    assert!(view.settle().visible("Read src/file_1.rs").is_some());

    let away = view.wheel(8000.0);
    assert!(away.visible("TRACE ·").is_none());
    assert!(view.wheel(-1.0e6).visible("Read src/file_1.rs").is_some());
}

#[test]
fn drag_selection_across_two_messages_copies_everything_between() {
    let _theme = theme_guard();
    let mut view = ChatView::new(transcript(60));
    view.settle();
    let up = view.wheel(2000.0);

    let clip = up.chat_clip();
    let question = up
        .texts
        .iter()
        .find(|t| t.text.contains("question") && clip.y_range().shrink(20.0).contains(t.rect.top()))
        .expect("a user message is in view");
    let index: usize = question.text[4..7].parse().unwrap();
    let answer = up.rect_of(&format!("MSG-{:03} answer", index + 1));

    let copied = view.drag_and_copy(
        question.rect.left_top() + vec2(0.5, 4.0),
        pos2(answer.right() + 5.0, answer.bottom() - 4.0),
    );
    assert_eq!(copied.len(), 1);
    assert!(copied[0].starts_with(body(index).trim_end()));
    assert!(copied[0].contains(&format!("MSG-{:03} answer that wraps", index + 1)));
    assert!(!copied[0].contains("first item"));
}

#[test]
fn opening_a_long_chat_spreads_the_layout_and_then_stops_repainting() {
    let _theme = theme_guard();
    let mut view = ChatView::new(transcript(400));
    let mut most_new_layouts = 0;
    let mut last_repaint = 0;
    for i in 1..=300 {
        let frame = view.frame(vec![]);
        most_new_layouts = most_new_layouts.max(cached_galleys(&view));
        if frame.repaint_now {
            last_repaint = i;
        }
    }
    assert!(
        most_new_layouts < 500,
        "one frame laid out {most_new_layouts} texts"
    );
    assert!(
        (5..200).contains(&last_repaint),
        "last repaint request came in frame {last_repaint}"
    );
    assert!(view.frame(vec![]).visible("END-399").is_some());
}

#[test]
fn reading_position_holds_while_the_history_is_measured() {
    let _theme = theme_guard();
    let mut view = ChatView::new(transcript(3000));
    for _ in 0..3 {
        view.frame(vec![]);
    }
    view.wheel_now(2500.0);
    for _ in 0..30 {
        view.frame(vec![]);
    }
    assert!(view.assert_reading_position_holds(200) > 3);
}

#[test]
fn reading_position_holds_after_a_font_size_change() {
    let _theme = theme_guard();
    let mut view = ChatView::new(transcript(400));
    for _ in 0..200 {
        view.frame(vec![]);
    }
    view.wheel(9000.0);
    view.set_chat_font_size(17.0);
    assert!(view.assert_reading_position_holds(200) > 3);
}

#[test]
fn view_stays_at_the_bottom_when_the_window_is_resized() {
    let _theme = theme_guard();
    let mut view = ChatView::new(transcript(400));
    assert!(view.settle().visible("END-399").is_some());

    let before = view.window_rect();
    let edge = pos2(before.right(), before.center().y);
    view.frame(vec![Event::PointerMoved(edge)]);
    view.frame(vec![pointer(edge, true)]);
    for step in 1..=20 {
        let at = edge + vec2(step as f32 * 10.0, 0.0);
        view.frame(vec![Event::PointerMoved(at)]);
        assert!(view.frame(vec![]).visible("END-399").is_some());
    }
    view.frame(vec![pointer(edge + vec2(200.0, 0.0), false)]);
    assert!(view.window_rect().width() > before.width() + 150.0);
    assert!(view.settle().visible("END-399").is_some());

    view.set_chat_font_size(17.0);
    for _ in 0..200 {
        view.frame(vec![]);
    }
    let end = view.frame(vec![]);
    assert!(end.visible("END-399").is_some());
    assert!(!end.repaint_now);
}

#[test]
fn jump_to_latest_reaches_the_bottom_while_the_history_is_measured() {
    let _theme = theme_guard();
    for density in UiDensity::all() {
        let mut settings = AppSettings {
            density,
            ..Default::default()
        };
        let mut view = ChatView::new(transcript(3000));
        theme::apply_all(&view.ctx, &ThemeConfig::default(), &settings);
        view.settle();
        view.wheel_now(6000.0);
        for _ in 0..20 {
            view.frame(vec![]);
        }
        settings.typography.chat_font_size = 15.0;
        theme::apply_all(&view.ctx, &ThemeConfig::default(), &settings);
        let up = view.frame(vec![]);
        assert!(up.repaint_now && up.visible("END-2999").is_none());

        view.click(up.rect_of("Jump to latest").center());
        let back = view.settle();
        assert!(back.visible("END-2999").is_some(), "{density:?}");
        assert!(back.visible("Jump to latest").is_none(), "{density:?}");
        for _ in 0..200 {
            view.frame(vec![]);
        }
        let end = view.frame(vec![]);
        assert!(end.visible("END-2999").is_some(), "{density:?}");
        assert!(!end.repaint_now, "{density:?} never stops repainting");
    }
}

#[test]
fn selection_made_while_the_history_is_measured_survives_until_copied() {
    let _theme = theme_guard();
    let mut view = ChatView::new(transcript(3000));
    for _ in 0..3 {
        view.frame(vec![]);
    }
    view.wheel_now(2500.0);
    for _ in 0..30 {
        view.frame(vec![]);
    }
    let start = view.frame(vec![]);
    assert!(start.repaint_now, "the history is already measured");
    let clip = start.chat_clip();
    let answer = start
        .texts
        .iter()
        .find(|t| t.text.contains(" answer ") && clip.contains_rect(t.rect))
        .expect("an assistant message is in view")
        .clone();
    let from = answer.rect.left_top() + vec2(0.5, 4.0);
    let to = answer.rect.right_bottom() + vec2(5.0, -4.0);
    assert_eq!(view.drag_and_copy(from, to), vec![answer.text.clone()]);
    for _ in 0..200 {
        view.frame(vec![]);
    }
    assert!(!view.frame(vec![]).repaint_now, "still measuring");
    assert_eq!(view.frame(vec![Event::Copy]).copied, vec![answer.text]);
}

fn code_lines(range: std::ops::Range<usize>) -> String {
    range
        .map(|i| match i % 7 {
            0 => String::from("\n"),
            _ => format!("CODE-{i:04} = compute(input)\n"),
        })
        .collect()
}

fn streaming_code(lines: usize) -> ChatView {
    let mut messages = transcript(20);
    let agent = messages[0].agent_id;
    let content = format!("Here it is.\n\n```rust\n{}", code_lines(0..lines));
    let mut reply = ChatMessage::new(agent, MessageRole::Assistant, content);
    reply.streaming = true;
    messages.push(reply);
    ChatView::new(messages)
}

fn code_line_position(frame: &Frame, line: usize) -> Pos2 {
    let needle = format!("CODE-{line:04}");
    let text = frame
        .texts
        .iter()
        .find(|t| t.text.contains(&needle))
        .unwrap_or_else(|| panic!("{needle} is not painted"));
    let row = text.text.lines().position(|l| l.contains(&needle)).unwrap();
    let rows = text.text.split('\n').count();
    let row_height = text.galley_height / rows as f32;
    text.origin + vec2(0.5, (row as f32 + 0.5) * row_height)
}

#[test]
fn streaming_code_is_laid_out_in_small_pieces() {
    let _theme = theme_guard();
    let mut view = streaming_code(1000);
    let frame = view.settle();
    let longest = |frame: &Frame| {
        frame
            .texts
            .iter()
            .map(|t| t.text.split('\n').count())
            .max()
            .unwrap()
    };
    assert!(longest(&frame) <= 100);
    assert!(frame.visible("CODE-0999").is_some());

    view.messages.last_mut().unwrap().streaming = false;
    assert!(longest(&view.settle()) >= 1000);
}

#[test]
fn selection_in_streaming_code_survives_new_lines_and_the_end_of_the_turn() {
    let _theme = theme_guard();
    for move_and_press_together in [false, true] {
        let mut view = streaming_code(305);
        let frame = view.settle();
        let from = code_line_position(&frame, 296);
        let to = code_line_position(&frame, 303);
        let expected = code_lines(296..303);

        if move_and_press_together {
            view.frame(vec![Event::PointerMoved(from), pointer(from, true)]);
        } else {
            view.frame(vec![Event::PointerMoved(from)]);
            view.frame(vec![pointer(from, true)]);
        }
        for step in 1..=10 {
            let at = from + (to - from) * (step as f32 / 10.0);
            view.frame(vec![Event::PointerMoved(at)]);
        }
        view.frame(vec![pointer(to, false)]);
        assert_eq!(view.frame(vec![Event::Copy]).copied, vec![expected.clone()]);

        for line in 305..420 {
            view.messages
                .last_mut()
                .unwrap()
                .content
                .push_str(&code_lines(line..line + 1));
            view.frame(vec![]);
        }
        assert_eq!(view.frame(vec![Event::Copy]).copied, vec![expected.clone()]);

        view.messages.last_mut().unwrap().streaming = false;
        view.settle();
        assert_eq!(view.frame(vec![Event::Copy]).copied, vec![expected]);
    }
}

#[test]
fn copy_button_of_streaming_code_copies_the_whole_block() {
    let _theme = theme_guard();
    let mut view = streaming_code(250);
    let code = code_lines(0..250);
    view.messages
        .last_mut()
        .unwrap()
        .content
        .push_str("```\n\nAFTER");
    view.settle();
    let mut frame = view.frame(vec![]);
    while frame.visible("RUST").is_none() {
        view.wheel_now(400.0);
        frame = view.settle();
    }
    let header = frame
        .texts
        .iter()
        .filter(|t| t.text == "RUST")
        .max_by(|a, b| a.rect.top().total_cmp(&b.rect.top()))
        .unwrap()
        .rect;
    let copy = frame
        .texts
        .iter()
        .filter(|t| t.text == "Copy")
        .min_by_key(|t| (t.rect.center().y - header.center().y).abs() as i32)
        .unwrap()
        .rect
        .center();
    assert_eq!(view.click(copy).copied, vec![code.trim_end_matches('\n')]);
}

fn key(key: egui::Key, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

const TAB: Modifiers = Modifiers::NONE;
const SHIFT_TAB: Modifiers = Modifiers::SHIFT;

impl ChatView {
    fn focus_composer(&mut self) {
        let hint = self.frame(vec![]).rect_of("Message Nova");
        self.click(hint.center());
        assert!(self.focused().is_some());
    }

    fn focused(&self) -> Option<egui::Id> {
        self.ctx.memory(|m| m.focused())
    }

    fn focused_rect(&self) -> Option<Rect> {
        let id = self.focused()?;
        self.ctx.read_response(id).map(|r| r.rect)
    }

    fn press_tab(&mut self, modifiers: Modifiers) {
        self.frame(vec![key(egui::Key::Tab, modifiers)]);
        self.frame(vec![]);
    }

    fn press_enter(&mut self) -> Vec<String> {
        self.frame(vec![key(egui::Key::Enter, Modifiers::NONE)])
            .copied
    }

    fn copies_while_tabbing(&mut self, modifiers: Modifiers, count: usize) -> Vec<String> {
        let mut copies = Vec::new();
        for _ in 0..count * 2 + 10 {
            self.press_tab(modifiers);
            copies.extend(self.press_enter());
            if copies.len() == count {
                break;
            }
        }
        copies
    }
}

fn copies_in_order(messages: &[ChatMessage]) -> Vec<String> {
    let mut copies = Vec::new();
    for (i, msg) in messages.iter().enumerate() {
        copies.push(msg.content.clone());
        if msg.role == MessageRole::Assistant {
            copies.push(format!("let a = {i};\nlet b = a;"));
        }
    }
    copies
}

#[test]
fn tab_and_shift_tab_reach_every_copy_button_in_order() {
    let _theme = theme_guard();
    let mut messages = transcript(40);
    messages[21].tool_calls = vec![finished_tool(1)];
    messages[39].tool_calls = vec![finished_tool(1)];
    let forward = copies_in_order(&messages);
    let backward: Vec<String> = forward.iter().rev().cloned().collect();

    let mut view = ChatView::new(messages);
    view.settle();
    view.focus_composer();
    assert_eq!(
        view.copies_while_tabbing(SHIFT_TAB, backward.len()),
        backward
    );
    assert_eq!(
        view.copies_while_tabbing(TAB, forward.len() - 1),
        forward[1..]
    );
}

#[test]
fn tab_reaches_the_oldest_message_before_the_history_is_measured() {
    let _theme = theme_guard();
    let mut view = ChatView::new(transcript(400));
    for _ in 0..3 {
        view.frame(vec![]);
    }
    for _ in 0..40 {
        view.press_tab(TAB);
        if view.focused_rect().is_some_and(|r| r.bottom() < 0.0) {
            break;
        }
    }
    assert_eq!(view.press_enter(), vec![body(0)]);
}

#[test]
fn focused_widget_keeps_focus_far_outside_the_view() {
    let _theme = theme_guard();
    let mut view = ChatView::new(transcript(60));
    view.settle();
    view.focus_composer();
    let copies = view.copies_while_tabbing(SHIFT_TAB, 40);
    let expected = vec![copies.last().unwrap().clone()];
    let focused = view.focused();

    view.settle();
    assert_eq!(view.focused(), focused);
    assert_eq!(view.press_enter(), expected);

    let agent = view.messages[0].agent_id;
    let added = ChatMessage::new(agent, MessageRole::User, "APPENDED");
    view.messages.push(added);
    view.wheel(1.0e6);
    view.wheel(-1.0e6);
    view.set_chat_font_size(15.0);
    view.settle();
    assert_eq!(view.focused(), focused);
    assert_eq!(view.press_enter(), expected);
}

#[test]
fn arrow_keys_move_focus_to_copy_buttons_outside_the_view() {
    let _theme = theme_guard();
    let agent = uuid::Uuid::new_v4();
    let tall = |i: usize| format!("MSG-{i:03} {}", "tall message words ".repeat(400));
    let messages = (0..12)
        .map(|i| ChatMessage::new(agent, MessageRole::User, tall(i)))
        .collect();
    let mut view = ChatView::new(messages);
    view.settle();
    view.focus_composer();
    assert_eq!(view.copies_while_tabbing(SHIFT_TAB, 1), vec![tall(11)]);
    for i in (4..11).rev() {
        view.frame(vec![key(egui::Key::ArrowUp, Modifiers::NONE)]);
        view.frame(vec![]);
        assert_eq!(view.press_enter(), vec![tall(i)]);
    }
    view.frame(vec![key(egui::Key::ArrowDown, Modifiers::NONE)]);
    view.frame(vec![]);
    assert_eq!(view.press_enter(), vec![tall(5)]);
}

#[test]
fn press_on_a_copy_button_survives_scrolling_away_and_back() {
    let _theme = theme_guard();
    let mut view = ChatView::new(transcript(60));
    let frame = view.settle();
    let button = frame.rect_of("Copy").center();
    let expected = view.click(button).copied;
    assert_eq!(expected.len(), 1);

    view.settle();
    view.frame(vec![pointer(button, true)]);
    for dy in [3000.0, -1.0e6] {
        view.frame(vec![Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, dy),
            modifiers: Modifiers::NONE,
        }]);
        for _ in 0..15 {
            view.frame(vec![]);
        }
    }
    assert_eq!(view.frame(vec![pointer(button, false)]).copied, expected);
}

#[test]
fn clearing_the_chat_forgets_the_cached_layout_on_every_tab() {
    let _theme = theme_guard();
    for tab in [AgentTab::Chat, AgentTab::Status] {
        let mut view = ChatView::new(transcript(30));
        view.settle();
        let cached =
            |view: &ChatView| !format!("{:?}", view.win.transcript).contains("measured: {}");
        assert!(cached(&view));

        view.win.active_tab = tab;
        view.frame(vec![]);
        assert!(cached(&view));

        view.messages.clear();
        view.frame(vec![]);
        assert!(!cached(&view), "{tab:?} keeps the layout of a cleared chat");
    }
}

#[test]
fn tab_before_the_history_is_measured_lays_out_only_a_few_messages() {
    let _theme = theme_guard();
    for modifiers in [TAB, SHIFT_TAB] {
        let mut view = ChatView::new(transcript(400));
        view.frame(vec![]);
        view.focus_composer();
        for _ in 0..12 {
            view.frame(vec![key(egui::Key::Tab, modifiers)]);
            let layouts = cached_galleys(&view);
            assert!(layouts < 500, "one Tab press laid out {layouts} texts");
        }
    }
}

#[test]
fn tab_order_is_exact_while_the_history_is_measured_again() {
    let _theme = theme_guard();
    let mut messages = transcript(60);
    for (i, tools) in [(20, 1), (21, 0), (40, 0), (41, 0), (42, 2)] {
        messages[i].content.clear();
        messages[i].tool_calls = (0..tools).map(finished_tool).collect();
    }
    let forward: Vec<String> = messages
        .iter()
        .enumerate()
        .filter(|(_, msg)| !msg.content.is_empty())
        .flat_map(|(i, msg)| {
            let code = format!("let a = {i};\nlet b = a;");
            let has_code = msg.role == MessageRole::Assistant;
            std::iter::once(msg.content.clone()).chain(has_code.then_some(code))
        })
        .collect();
    let backward: Vec<String> = forward.iter().rev().cloned().collect();

    let mut view = ChatView::new(messages);
    view.settle();
    view.focus_composer();
    for (modifiers, expected) in [(SHIFT_TAB, &backward[..]), (TAB, &forward[1..])] {
        let mut copies = Vec::new();
        for press in 0..expected.len() * 2 {
            view.set_chat_font_size([12.0, 15.0][press % 2]);
            view.press_tab(modifiers);
            copies.extend(view.press_enter());
            if copies.len() == expected.len() {
                break;
            }
        }
        assert_eq!(copies, expected);
    }
}

#[test]
fn arrow_keys_pick_the_nearest_button_while_the_history_is_measured_again() {
    let _theme = theme_guard();
    let agent = uuid::Uuid::new_v4();
    let text = |i: usize| {
        let words = "wide words here ".repeat(120);
        format!("MSG-{i:03} {words}\n\n```text\ncode {i}\n```")
    };
    let messages = (0..60)
        .map(|i| ChatMessage::new(agent, MessageRole::Assistant, text(i)))
        .collect();
    let mut view = ChatView::new(messages);
    view.settle();
    view.focus_composer();
    view.copies_while_tabbing(SHIFT_TAB, 90);
    for (i, frames) in (6..15).rev().zip([1, 2, 3, 4, 5].into_iter().cycle()) {
        for expected in [format!("code {i}"), text(i)] {
            view.set_chat_font_size(11.0);
            view.settle();
            view.set_chat_font_size(20.0);
            for _ in 0..frames {
                view.frame(vec![]);
            }
            view.frame(vec![key(egui::Key::ArrowUp, Modifiers::NONE)]);
            view.frame(vec![]);
            assert_eq!(view.press_enter(), vec![expected]);
        }
    }
}

#[test]
fn arrow_keys_pick_the_nearest_button_when_height_changes_cancel_out() {
    let _theme = theme_guard();
    let agent = uuid::Uuid::new_v4();
    let text = |i: usize, words: usize| {
        let words = "wide words here ".repeat(words);
        format!("MSG-{i:03} {words}\n\n```text\ncode {i}\n```")
    };
    let messages = (0..30)
        .map(|i| {
            let words = if i == 20 { 1 } else { 120 };
            ChatMessage::new(agent, MessageRole::Assistant, text(i, words))
        })
        .collect();
    let mut view = ChatView::new(messages);
    view.settle();
    view.focus_composer();
    let copies = view.copies_while_tabbing(SHIFT_TAB, 18);
    assert_eq!(copies.last(), Some(&text(21, 120)));
    view.settle();

    view.messages[10].content = text(10, 1);
    view.messages[20].content = text(20, 120);
    view.frame(vec![key(egui::Key::ArrowUp, Modifiers::NONE)]);
    view.frame(vec![]);
    assert_eq!(view.press_enter(), vec!["code 20".to_string()]);
}
