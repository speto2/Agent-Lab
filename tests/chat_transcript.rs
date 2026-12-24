use agent_lab::model::{
    AgentConfig, AgentStatus, AgentUsageStats, ChatMessage, Lab, MessageRole, Provider,
    StationKind, ToolCallRecord, ToolCallStatus,
};
use agent_lab::ui::agent_window::{show_agent_window, AgentWindowState};
use agent_lab::ui::theme::{self, AppSettings, ThemeConfig};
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
}

struct Frame {
    texts: Vec<PaintedText>,
    copied: Vec<String>,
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
        Frame { texts, copied }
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
        }),
        egui::Shape::Vec(v) => v.iter().for_each(|s| collect_texts(s, clip, out)),
        _ => {}
    }
}

fn body(i: usize) -> String {
    if i % 2 == 0 {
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
