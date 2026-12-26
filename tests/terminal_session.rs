//! Interactive terminal tests: a real PTY running small shell commands, the
//! key/paste byte mapping, and drawing the Terminal tab with a live session.

use agent_lab::model::{AgentConfig, AgentStatus, AgentUsageStats, Lab, Provider};
use agent_lab::runtime::terminal::{GridSize, TerminalSession};
use agent_lab::ui::agent_window::{show_agent_window, AgentTab, AgentWindowState};
use agent_lab::ui::terminal_view::{key_to_bytes, paste_bytes, xterm_256};
use eframe::egui::{self, Color32, Key, Modifiers};
use std::ffi::OsString;
use std::path::Path;
use std::time::{Duration, Instant};

fn screen_text(session: &TerminalSession) -> String {
    let term = session.term().lock();
    let content = term.renderable_content();
    let mut out = String::new();
    let mut last_line = None;
    for cell in content.display_iter {
        if last_line.is_some_and(|l| l != cell.point.line) {
            out.push('\n');
        }
        last_line = Some(cell.point.line);
        out.push(cell.c);
    }
    out
}

fn wait_for(session: &TerminalSession, needle: &str) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if screen_text(session).contains(needle) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

fn spawn_sh(script: &str) -> TerminalSession {
    let args = vec![OsString::from("-c"), OsString::from(script)];
    TerminalSession::spawn(
        "sh",
        &args,
        Path::new("/tmp"),
        GridSize { cols: 80, rows: 24 },
        egui::Context::default(),
    )
    .expect("spawn sh in pty")
}

#[test]
fn pty_output_reaches_grid_and_exit_is_reported() {
    let session = spawn_sh("printf 'hello from pty'; exit 3");
    assert!(
        wait_for(&session, "hello from pty"),
        "{}",
        screen_text(&session)
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while !session.has_exited() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(session.has_exited());
    assert_eq!(session.exit_code(), Some(3));
}

#[test]
fn output_of_a_process_that_exits_while_the_screen_is_being_drawn_is_kept() {
    let dir = std::env::temp_dir().join(format!("agent-lab-pty-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let printed = dir.join("printed");
    let session = spawn_sh(&format!(
        "cd '{}'; while [ ! -e go ]; do sleep 0.02; done; \
         printf 'last words'; : > printed; exit 3",
        dir.display()
    ));

    let drawing = session.term().lock();
    std::fs::write(dir.join("go"), "").unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !printed.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(printed.exists(), "nothing was printed");
    std::thread::sleep(Duration::from_millis(300));
    drop(drawing);
    std::fs::remove_dir_all(&dir).unwrap();

    let deadline = Instant::now() + Duration::from_secs(5);
    while !session.has_exited() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(session.has_exited());
    assert_eq!(session.exit_code(), Some(3));
    assert!(
        wait_for(&session, "last words"),
        "output was lost: {:?}",
        screen_text(&session).trim()
    );
}

#[test]
fn typed_bytes_reach_the_process_and_kill_marks_exited() {
    let session = spawn_sh("read line; echo \"got:$line\"; sleep 30");
    session.write(b"abc\r".to_vec());
    assert!(wait_for(&session, "got:abc"), "{}", screen_text(&session));
    assert!(!session.has_exited());
    session.kill();
    assert!(session.has_exited());
}

fn process_runs(pid: &str) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .is_ok_and(|stat| !stat.rsplit(')').next().unwrap().starts_with(" Z"))
}

#[test]
fn killing_a_session_ends_the_processes_the_cli_started() {
    let session = spawn_sh("sleep 30 & echo \"pid:$!:\"; wait");
    assert!(wait_for(&session, "pid:"), "{}", screen_text(&session));
    let screen = screen_text(&session);
    let pid = screen.split(':').nth(1).unwrap();
    assert!(process_runs(pid), "no process {pid}");

    session.kill();

    let deadline = Instant::now() + Duration::from_secs(5);
    while process_runs(pid) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!process_runs(pid), "process {pid} is still running");
}

#[test]
fn resize_reflows_terminal_columns() {
    let mut session = spawn_sh("sleep 30");
    session.resize(GridSize { cols: 40, rows: 10 }, (8, 16));
    assert_eq!(session.size(), GridSize { cols: 40, rows: 10 });
    let term = session.term().lock();
    use alacritty_terminal::grid::Dimensions;
    assert_eq!(term.columns(), 40);
    assert_eq!(term.screen_lines(), 10);
}

#[test]
fn key_mapping_matches_xterm() {
    let none = Modifiers::NONE;
    let ctrl = Modifiers::CTRL;
    let shift = Modifiers::SHIFT;
    assert_eq!(key_to_bytes(Key::Enter, none, false), Some(b"\r".to_vec()));
    assert_eq!(
        key_to_bytes(Key::Enter, shift, false),
        Some(b"\x1b\r".to_vec())
    );
    assert_eq!(
        key_to_bytes(Key::Tab, shift, false),
        Some(b"\x1b[Z".to_vec())
    );
    assert_eq!(key_to_bytes(Key::Backspace, none, false), Some(vec![0x7f]));
    assert_eq!(key_to_bytes(Key::Escape, none, false), Some(vec![0x1b]));
    assert_eq!(
        key_to_bytes(Key::ArrowUp, none, false),
        Some(b"\x1b[A".to_vec())
    );
    assert_eq!(
        key_to_bytes(Key::ArrowUp, none, true),
        Some(b"\x1bOA".to_vec())
    );
    assert_eq!(
        key_to_bytes(Key::ArrowLeft, ctrl, false),
        Some(b"\x1b[1;5D".to_vec())
    );
    assert_eq!(
        key_to_bytes(Key::Delete, none, false),
        Some(b"\x1b[3~".to_vec())
    );
    assert_eq!(key_to_bytes(Key::D, ctrl, false), Some(vec![0x04]));
    assert_eq!(key_to_bytes(Key::R, ctrl, false), Some(vec![0x12]));
    assert_eq!(
        key_to_bytes(Key::A, none, false),
        None,
        "letters come as Text events"
    );
}

#[test]
fn paste_uses_cr_and_bracketed_markers() {
    assert_eq!(paste_bytes("a\nb", false), b"a\rb".to_vec());
    assert_eq!(
        paste_bytes("a\r\nb", true),
        b"\x1b[200~a\rb\x1b[201~".to_vec()
    );
    assert_eq!(
        paste_bytes("x\x1b[201~y", true),
        b"\x1b[200~xy\x1b[201~".to_vec(),
        "an embedded end marker cannot escape the paste"
    );
}

#[test]
fn xterm_256_palette_corners() {
    assert_eq!(xterm_256(16), Color32::from_rgb(0, 0, 0));
    assert_eq!(xterm_256(231), Color32::from_rgb(255, 255, 255));
    assert_eq!(xterm_256(232), Color32::from_rgb(8, 8, 8));
    assert_eq!(xterm_256(255), Color32::from_rgb(238, 238, 238));
}

#[test]
fn terminal_tab_draws_live_session() {
    let lab = Lab::new("Lab", "/tmp".into(), [0.0, 0.0]);
    let agent = AgentConfig::new(lab.id, "Tester", "Worker", Provider::Claude);
    let labs = vec![lab];
    let stats = AgentUsageStats::empty(agent.id);
    let mut session = spawn_sh("printf 'colors \\033[31mred\\033[0m'; sleep 30");
    assert!(wait_for(&session, "colors red"));
    let mut win_state = AgentWindowState {
        active_tab: AgentTab::Terminal,
        ..Default::default()
    };
    let ctx = egui::Context::default();
    for _ in 0..3 {
        let raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 800.0),
            )),
            ..Default::default()
        };
        let out = ctx.run(raw_input, |ctx| {
            let _ = show_agent_window(
                ctx,
                &agent,
                &labs,
                &AgentStatus::Idle,
                &[],
                &[],
                &stats,
                None,
                &[],
                None,
                &mut win_state,
                Some(&mut session),
                &[],
                &[],
                &[],
                &[],
            );
        });
        for prim in ctx.tessellate(out.shapes, out.pixels_per_point) {
            assert!(prim.clip_rect.is_finite());
        }
    }
    // The widget resized the PTY to its own area (default window ~520 px wide).
    let size = session.size();
    assert!(
        size.cols >= 2 && size.cols != 80,
        "grid resized to widget: {size:?}"
    );
}

#[test]
fn pty_sets_git_optional_locks_zero() {
    let session = spawn_sh("printf 'git_locks=%s' \"${GIT_OPTIONAL_LOCKS:-UNSET}\"");
    assert!(
        wait_for(&session, "git_locks=0"),
        "expected GIT_OPTIONAL_LOCKS=0 in PTY, got: {:?}",
        screen_text(&session).trim()
    );
}
