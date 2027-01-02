use agent_lab::db::Store;
use agent_lab::model::*;
use agent_lab::remote::view::messages_version;
use agent_lab::runtime::folders::{EntryKind, FolderEntry, FolderListing};
use agent_lab::runtime::terminal::{GridSize, TerminalSession};
use agent_lab::sim::WorldSim;
use agent_lab::ui::agent_window::{show_agent_window, AgentTab, AgentWindowState};
use agent_lab::ui::canvas::{show_world_canvas, CanvasCamera, CanvasInteraction, CanvasTelemetry};
use agent_lab::ui::folder_tree::{show_folder_panel, FolderTree};
use agent_lab::ui::markdown::{parse_blocks, parse_inline, MdBlock};
use agent_lab::ui::terminal_view::show_terminal;
use agent_lab::ui::theme::{self, AppSettings, ThemeConfig};
use eframe::egui;
use std::collections::HashMap;
use std::hint::black_box;
use std::path::PathBuf;
use std::time::Instant;

fn input(t: f64) -> egui::RawInput {
    egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1440.0, 900.0),
        )),
        time: Some(t),
        ..Default::default()
    }
}

fn md(v: usize) -> String {
    let mut s = String::new();
    s.push_str(&format!("## Result {v}\n\n"));
    for p in 0..4 {
        s.push_str(&format!("Paragraph {p} of message {v} explains the **change** in `src/app.rs` and why the *frame loop* matters. It links to [the card](map/AGENTS.md) and keeps going long enough to wrap over several lines in a chat window of normal width, which is what real replies do.\n\n"));
    }
    for i in 0..8 {
        s.push_str(&format!(
            "- item {i}: edit `file_{v}_{i}.rs` and run **cargo test** to confirm\n"
        ));
    }
    s.push_str("\n```rust\n");
    for i in 0..30 {
        s.push_str(&format!(
            "    let value_{v}_{i} = compute_something(input, {i}).unwrap_or_default();\n"
        ));
    }
    s.push_str("```\n\n> Note: verify before merging.\n\n---\n\nDone.\n");
    s
}

fn messages(agent: uuid::Uuid, n: usize) -> Vec<ChatMessage> {
    (0..n)
        .map(|i| {
            if i % 2 == 0 {
                ChatMessage::new(
                    agent,
                    MessageRole::User,
                    format!("Please do step {i} of the plan."),
                )
            } else {
                ChatMessage::new(agent, MessageRole::Assistant, md(i))
            }
        })
        .collect()
}

fn stats(mut v: Vec<f64>) -> String {
    v.sort_by(|a, b| a.total_cmp(b));
    let p = |q: f64| v[((v.len() - 1) as f64 * q) as usize];
    format!(
        "median {:7.3} ms  p95 {:7.3} ms  max {:7.3} ms",
        p(0.5),
        p(0.95),
        p(1.0)
    )
}

fn time(label: &str, frames: usize, mut f: impl FnMut(&egui::Context, usize)) {
    let ctx = egui::Context::default();
    theme::apply_all(&ctx, &ThemeConfig::default(), &AppSettings::default());
    let mut t = 0.0;
    for i in 0..10 {
        t += 1.0 / 60.0;
        let out = ctx.run(input(t), |c| f(c, i));
        black_box(ctx.tessellate(out.shapes, out.pixels_per_point));
    }
    let (mut run, mut tess, mut total) = (Vec::new(), Vec::new(), Vec::new());
    let mut verts = 0;
    for i in 0..frames {
        t += 1.0 / 60.0;
        let a = Instant::now();
        let out = ctx.run(input(t), |c| f(c, 10 + i));
        let b = Instant::now();
        let prims = ctx.tessellate(out.shapes, out.pixels_per_point);
        let c = Instant::now();
        verts = prims
            .iter()
            .map(|p| match &p.primitive {
                egui::epaint::Primitive::Mesh(m) => m.vertices.len(),
                _ => 0,
            })
            .sum();
        run.push((b - a).as_secs_f64() * 1e3);
        tess.push((c - b).as_secs_f64() * 1e3);
        total.push((c - a).as_secs_f64() * 1e3);
    }
    println!("{label:<52} total {}", stats(total));
    println!("{:<52}   run {}", "", stats(run));
    println!("{:<52}  tess {}   verts {verts}", "", stats(tess));
}

fn chat(
    label: &str,
    mut msgs: Vec<ChatMessage>,
    agent: &AgentConfig,
    labs: &[Lab],
    stream: bool,
    extra_tools: usize,
) {
    let mut win = AgentWindowState {
        active_tab: AgentTab::Chat,
        ..Default::default()
    };
    let status = if stream {
        AgentStatus::Thinking
    } else {
        AgentStatus::Idle
    };
    if stream {
        let mut m = ChatMessage::new(agent.id, MessageRole::Assistant, md(9999));
        m.streaming = true;
        msgs.push(m);
    }
    if extra_tools > 0 {
        for m in msgs.iter_mut().filter(|m| m.role == MessageRole::Assistant) {
            for k in 0..extra_tools {
                m.tool_calls.push(ToolCallRecord {
                    id: format!("c{k}"),
                    name: "Read".into(),
                    summary: format!("Read src/file_{k}.rs"),
                    station: StationKind::IdleLounge,
                    status: ToolCallStatus::Completed,
                    started_at: chrono::Utc::now(),
                    finished_at: Some(chrono::Utc::now()),
                });
            }
        }
    }
    let usage = AgentUsageStats::empty(agent.id);
    time(label, 300, |ctx, _| {
        if stream {
            msgs.last_mut().unwrap().content.push_str("more words ");
        }
        black_box(show_agent_window(
            ctx,
            agent,
            labs,
            &status,
            &msgs,
            &[],
            &usage,
            None,
            &[],
            None,
            &mut win,
            None,
            &[],
            &[],
            &[],
            &[],
        ));
    });
}

fn canvas(label: &str, nlabs: usize, per_lab: usize, busy: bool) {
    let mut labs = Vec::new();
    let mut agents = Vec::new();
    let mut statuses = HashMap::new();
    for l in 0..nlabs {
        let lab = Lab::new(
            format!("Lab {l}"),
            PathBuf::from(format!("/tmp/p{l}")),
            [(l % 3) as f32 * 640.0, (l / 3) as f32 * 480.0],
        );
        for a in 0..per_lab {
            let ag = AgentConfig::new(
                lab.id,
                format!("Agent {l}-{a}"),
                "Engineer",
                Provider::Claude,
            );
            statuses.insert(
                ag.id,
                if busy {
                    AgentStatus::Thinking
                } else {
                    AgentStatus::Idle
                },
            );
            agents.push(ag);
        }
        labs.push(lab);
    }
    let mut camera = CanvasCamera {
        pan: egui::vec2(20.0, 20.0),
        zoom: 0.7,
    };
    let mut inter = CanvasInteraction::default();
    let mut sim = WorldSim::default();
    time(label, 300, |ctx, _| {
        sim.step(1.0 / 60.0, &labs, &agents, &statuses);
        egui::CentralPanel::default().show(ctx, |ui| {
            black_box(show_world_canvas(
                ui,
                &mut camera,
                &mut inter,
                &mut labs,
                &agents,
                &statuses,
                &[],
                &[],
                &[],
                &sim,
                &[],
                CanvasTelemetry::default(),
            ));
        });
    });
}

fn canvas_panel(label: &str, nlabs: usize, per_lab: usize, entries: usize, kind: EntryKind) {
    let mut labs = Vec::new();
    let mut agents = Vec::new();
    let mut statuses = HashMap::new();
    for l in 0..nlabs {
        let lab = Lab::new(
            format!("Lab {l}"),
            PathBuf::from(format!("/tmp/p{l}")),
            [(l % 3) as f32 * 640.0, (l / 3) as f32 * 480.0],
        );
        for a in 0..per_lab {
            let ag = AgentConfig::new(
                lab.id,
                format!("Agent {l}-{a}"),
                "Engineer",
                Provider::Claude,
            );
            statuses.insert(ag.id, AgentStatus::Thinking);
            agents.push(ag);
        }
        labs.push(lab);
    }
    let root = labs[0].root_path.clone();
    let mut tree = FolderTree::new(labs[0].id, root.clone());
    let listing = FolderListing {
        entries: (0..entries)
            .map(|i| FolderEntry {
                name: format!("entry_{i}"),
                path: root.join(format!("entry_{i}")),
                kind: kind.clone(),
            })
            .collect(),
        read: entries,
        more_than_read: false,
    };
    tree.apply_listing(labs[0].id, &root, Ok(listing));
    let panel_id = egui::Id::new("perf-folder-panel");
    let panel_pos = egui::pos2(40.0, 40.0);
    for open in [false, true] {
        let mut camera = CanvasCamera {
            pan: egui::vec2(20.0, 20.0),
            zoom: 0.7,
        };
        let mut inter = CanvasInteraction::default();
        let mut sim = WorldSim::default();
        let name = if open {
            format!("{label} panel open")
        } else {
            format!("{label} panel closed")
        };
        time(&name, 300, |ctx, _| {
            sim.step(1.0 / 60.0, &labs, &agents, &statuses);
            egui::CentralPanel::default().show(ctx, |ui| {
                black_box(show_world_canvas(
                    ui,
                    &mut camera,
                    &mut inter,
                    &mut labs,
                    &agents,
                    &statuses,
                    &[],
                    &[],
                    &[],
                    &sim,
                    &[],
                    CanvasTelemetry::default(),
                ));
            });
            if open {
                black_box(show_folder_panel(ctx, &tree, panel_id, panel_pos));
            }
        });
    }
}

fn big(v: usize, lines: usize) -> String {
    let mut s = String::from("Here is the file.\n\n```rust\n");
    for i in 0..lines {
        s.push_str(&format!(
            "    let value_{v}_{i} = compute_something(input, {i}).unwrap_or_default();\n"
        ));
    }
    s
}

fn cold(label: &str, msgs: Vec<ChatMessage>, agent: &AgentConfig, labs: &[Lab], keep_state: bool) {
    let usage = AgentUsageStats::empty(agent.id);
    let ctx = egui::Context::default();
    theme::apply_all(&ctx, &ThemeConfig::default(), &AppSettings::default());
    let mut win = AgentWindowState::default();
    let mut t = 0.0;
    let mut v = Vec::new();
    for round in 0..40 {
        for (tab, timed) in [
            (AgentTab::Status, false),
            (AgentTab::Status, false),
            (AgentTab::Chat, true),
            (AgentTab::Chat, false),
        ] {
            if !keep_state && !timed && tab == AgentTab::Status {
                win = AgentWindowState::default();
            }
            win.active_tab = tab;
            t += 1.0 / 60.0;
            let a = Instant::now();
            let out = ctx.run(input(t), |c| {
                black_box(show_agent_window(
                    c,
                    agent,
                    labs,
                    &AgentStatus::Idle,
                    &msgs,
                    &[],
                    &usage,
                    None,
                    &[],
                    None,
                    &mut win,
                    None,
                    &[],
                    &[],
                    &[],
                    &[],
                ));
            });
            black_box(ctx.tessellate(out.shapes, out.pixels_per_point));
            if timed && round > 2 {
                v.push(a.elapsed().as_secs_f64() * 1e3);
            }
        }
    }
    println!("{label:<52} {}", stats(v));
}

fn reflow(label: &str, msgs: Vec<ChatMessage>, agent: &AgentConfig, labs: &[Lab]) {
    let usage = AgentUsageStats::empty(agent.id);
    let mut win = AgentWindowState::default();
    time(label, 40, |ctx, i| {
        let mut settings = AppSettings::default();
        settings.typography.chat_font_size += (i % 2) as f32 * 0.5;
        theme::apply_all(ctx, &ThemeConfig::default(), &settings);
        black_box(show_agent_window(
            ctx,
            agent,
            labs,
            &AgentStatus::Idle,
            &msgs,
            &[],
            &usage,
            None,
            &[],
            None,
            &mut win,
            None,
            &[],
            &[],
            &[],
            &[],
        ));
    });
    theme::apply_all(
        &egui::Context::default(),
        &ThemeConfig::default(),
        &AppSettings::default(),
    );
}

fn multi_chat(label: &str, windows: usize, n: usize, labs: &[Lab]) {
    let mut set: Vec<(AgentConfig, Vec<ChatMessage>, AgentWindowState)> = (0..windows)
        .map(|i| {
            let a = AgentConfig::new(labs[0].id, format!("A{i}"), "Engineer", Provider::Claude);
            let m = messages(a.id, n);
            (a, m, AgentWindowState::default())
        })
        .collect();
    time(label, 200, |ctx, _| {
        for (a, m, w) in set.iter_mut() {
            let usage = AgentUsageStats::empty(a.id);
            black_box(show_agent_window(
                ctx,
                a,
                labs,
                &AgentStatus::Idle,
                m,
                &[],
                &usage,
                None,
                &[],
                None,
                w,
                None,
                &[],
                &[],
                &[],
                &[],
            ));
        }
    });
}

fn terminal(label: &str, script: &str, w: f32, h: f32) {
    let ctx = egui::Context::default();
    let mut s = match TerminalSession::spawn(
        "sh",
        &["-c".into(), script.into()],
        std::path::Path::new("/tmp"),
        GridSize { cols: 80, rows: 24 },
        ctx.clone(),
    ) {
        Ok(s) => s,
        Err(e) => {
            println!("{label}: not measured, spawn failed: {e}");
            return;
        }
    };
    let mut first = true;
    time(label, 200, |ctx, _| {
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.set_max_size(egui::vec2(w, h));
            show_terminal(ui, &mut s, "t");
        });
        if first {
            first = false;
            std::thread::sleep(std::time::Duration::from_millis(1500));
        }
    });
    s.kill();
}

fn extra_cases(agent: &AgentConfig, labs: &[Lab]) {
    println!("\n== spikes");
    for n in [10, 100, 400] {
        cold(
            &format!("first open, {n} msgs"),
            messages(agent.id, n),
            agent,
            labs,
            false,
        );
        cold(
            &format!("tab switch back to chat, {n} msgs"),
            messages(agent.id, n),
            agent,
            labs,
            true,
        );
        reflow(
            &format!("reflow every frame (resize drag), {n} msgs"),
            messages(agent.id, n),
            agent,
            labs,
        );
    }
    let mut heavy = messages(agent.id, 100);
    for (i, m) in heavy.iter_mut().enumerate() {
        if m.role == MessageRole::Assistant {
            m.content = (0..5).map(|k| md(i * 10 + k)).collect();
        }
    }
    println!(
        "heavy transcript bytes: {}",
        heavy.iter().map(|m| m.content.len()).sum::<usize>()
    );
    chat(
        "chat 100 msgs, ~18 KB replies, warm",
        heavy.clone(),
        agent,
        labs,
        false,
        0,
    );
    cold(
        "chat 100 msgs, ~18 KB replies, first open",
        heavy.clone(),
        agent,
        labs,
        false,
    );
    reflow("chat 100 msgs, ~18 KB replies, reflow", heavy, agent, labs);
    for lines in [100, 500, 2000] {
        let mut msgs = messages(agent.id, 10);
        let mut m = ChatMessage::new(agent.id, MessageRole::Assistant, big(1, lines));
        m.streaming = true;
        msgs.push(m);
        let mut win = AgentWindowState::default();
        let usage = AgentUsageStats::empty(agent.id);
        time(
            &format!("streaming into open code fence, {lines} lines"),
            100,
            |ctx, _| {
                msgs.last_mut().unwrap().content.push_str("x ");
                black_box(show_agent_window(
                    ctx,
                    agent,
                    labs,
                    &AgentStatus::Thinking,
                    &msgs,
                    &[],
                    &usage,
                    None,
                    &[],
                    None,
                    &mut win,
                    None,
                    &[],
                    &[],
                    &[],
                    &[],
                ));
            },
        );
    }
    for n in [50, 200] {
        let mut msgs = messages(agent.id, 10);
        let mut m = ChatMessage::new(agent.id, MessageRole::Assistant, md(5));
        m.streaming = true;
        for k in 0..n {
            m.tool_calls.push(ToolCallRecord {
                id: format!("c{k}"),
                name: "Bash".into(),
                summary: format!("cargo test --test ui_rendering case_{k}"),
                station: StationKind::IdleLounge,
                status: ToolCallStatus::Completed,
                started_at: chrono::Utc::now(),
                finished_at: Some(chrono::Utc::now()),
            });
        }
        msgs.push(m);
        chat(
            &format!("live turn with {n} tool rows open"),
            msgs,
            agent,
            labs,
            false,
            0,
        );
    }
    multi_chat("3 chat windows x 100 msgs", 3, 100, labs);
    println!("\n== terminal tab");
    let fill = "i=0; while [ $i -lt 80 ]; do j=0; while [ $j -lt 20 ]; do printf '\\033[3%dmword%02d \\033[0m' $((j%7+1)) $j; j=$((j+1)); done; printf '\\n'; i=$((i+1)); done; sleep 30";
    terminal("terminal, colored full grid, 560x500", fill, 560.0, 500.0);
    terminal("terminal, colored full grid, 1400x860", fill, 1400.0, 860.0);
}

fn micro(label: &str, iters: usize, mut f: impl FnMut()) {
    let mut v = Vec::new();
    for _ in 0..iters {
        let a = Instant::now();
        f();
        v.push(a.elapsed().as_secs_f64() * 1e3);
    }
    println!("{label:<52} {}", stats(v));
}

fn main() {
    let lab = Lab::new("Bench", PathBuf::from("/tmp"), [40.0, 40.0]);
    let labs = vec![lab.clone()];
    let agent = AgentConfig::new(lab.id, "Nova", "Engineer", Provider::Claude);
    println!("sample message bytes: {}", md(1).len());

    println!("\n== chat window, idle, by message count");
    for n in [0, 10, 25, 50, 100, 200, 400] {
        chat(
            &format!("chat {n} msgs"),
            messages(agent.id, n),
            &agent,
            &labs,
            false,
            0,
        );
    }
    println!("\n== chat variants (100 msgs)");
    chat(
        "chat 100 msgs + streaming reply",
        messages(agent.id, 100),
        &agent,
        &labs,
        true,
        0,
    );
    chat(
        "chat 100 msgs, 10 tool calls each (collapsed)",
        messages(agent.id, 100),
        &agent,
        &labs,
        false,
        10,
    );
    chat(
        "chat 100 plain user msgs",
        (0..100)
            .map(|i| ChatMessage::new(agent.id, MessageRole::User, md(i)))
            .collect(),
        &agent,
        &labs,
        false,
        0,
    );

    extra_cases(&agent, &labs);
    println!("\n== canvas");
    canvas("canvas 3 labs x 3 agents idle", 3, 3, false);
    canvas("canvas 3 labs x 3 agents busy", 3, 3, true);
    canvas("canvas 9 labs x 6 agents busy", 9, 6, true);
    canvas_panel(
        "canvas 9 labs x 6 agents busy, 500 files",
        9,
        6,
        500,
        EntryKind::File,
    );
    canvas_panel(
        "canvas 9 labs x 6 agents busy, 500 subfolders",
        9,
        6,
        500,
        EntryKind::Dir,
    );

    println!("\n== micro");
    let msgs = messages(agent.id, 100);
    micro("parse_blocks over 100 msgs", 500, || {
        for m in &msgs {
            black_box(parse_blocks(&m.content));
        }
    });
    micro("parse_blocks + parse_inline over 100 msgs", 500, || {
        for m in &msgs {
            for b in parse_blocks(&m.content) {
                match b {
                    MdBlock::Paragraph { text }
                    | MdBlock::Blockquote { text }
                    | MdBlock::Heading { text, .. }
                    | MdBlock::ListItem { text, .. } => {
                        black_box(parse_inline(&text));
                    }
                    _ => {}
                }
            }
        }
    });
    micro("theme::typography() x1000", 500, || {
        for _ in 0..1000 {
            black_box(theme::typography());
        }
    });
    micro("theme::palette() x1000", 500, || {
        for _ in 0..1000 {
            black_box(theme::palette());
        }
    });
    {
        let ctx = egui::Context::default();
        micro("theme::apply_all", 500, || {
            theme::apply_all(&ctx, &ThemeConfig::default(), &AppSettings::default())
        });
    }
    micro("remote messages_version (100 msgs)", 500, || {
        black_box(messages_version(&msgs));
    });

    println!("\n== sqlite on disk (same calls the UI thread makes)");
    let dir = std::env::args()
        .nth(1)
        .map_or_else(std::env::temp_dir, PathBuf::from);
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join(format!("bench-{}.db", uuid::Uuid::new_v4()));
    let store = Store::open(&db).unwrap();
    store.upsert_lab(&lab).unwrap();
    store.upsert_agent(&agent).unwrap();
    let reply = ChatMessage::new(agent.id, MessageRole::Assistant, md(1));
    micro("upsert_message (new row)", 200, || {
        let mut m = reply.clone();
        m.id = uuid::Uuid::new_v4();
        store.upsert_message(&m).unwrap();
    });
    micro("set_setting", 200, || store.set_setting("k", "v").unwrap());
    let mut ids = Vec::new();
    for _ in 0..20 {
        let a = AgentConfig::new(lab.id, "x", "y", Provider::Claude);
        store.upsert_agent(&a).unwrap();
        for m in messages(a.id, 100) {
            store.upsert_message(&m).unwrap();
        }
        ids.push(a.id);
    }
    micro("startup load_messages(100) x 20 agents", 20, || {
        for id in &ids {
            black_box(store.load_messages(*id, 100).unwrap());
        }
    });
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", db.display()));
    }
}
