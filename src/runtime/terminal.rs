//! Interactive CLI session (`claude` / `agy` TUI) running in a pseudo-terminal,
//! shown in the agent window's Terminal tab.
//!
//! `alacritty_terminal` owns the PTY, the reader thread and the VT parser; this
//! module wraps it so the UI only deals with bytes in, a cell grid out, and an
//! exit flag.

use std::collections::HashMap;
use std::ffi::OsString;
use std::os::fd::OwnedFd;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, EventLoopSender, Msg};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::{Config, Term};
use alacritty_terminal::tty;
use rustix_openpty::rustix::termios::Winsize;

use crate::runtime::protocol::{host_hook_env_keys, CLI_ENV_OVERRIDES};

/// Rows of scrollback kept above the visible screen.
const SCROLLBACK_LINES: usize = 5_000;

/// Grid size for `Term::new` / `Term::resize`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GridSize {
    pub cols: usize,
    pub rows: usize,
}

impl Dimensions for GridSize {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

/// State the PTY thread reports back to the UI.
#[derive(Default)]
struct Shared {
    exited: AtomicBool,
    child_exited: AtomicBool,
    exit_code: Mutex<Option<i32>>,
    title: Mutex<Option<String>>,
    /// Set once the event loop exists, so terminal replies (`PtyWrite`) can be
    /// sent back into the PTY.
    sender: Mutex<Option<EventLoopSender>>,
}

/// Receives terminal events on the PTY thread.
#[derive(Clone)]
pub struct EventProxy {
    shared: Arc<Shared>,
    repaint: eframe::egui::Context,
}

impl EventListener for EventProxy {
    fn send_event(&self, event: Event) {
        match event {
            Event::Wakeup | Event::Bell | Event::MouseCursorDirty => {}
            Event::Title(t) => {
                if let Ok(mut g) = self.shared.title.lock() {
                    *g = Some(t);
                }
            }
            Event::ResetTitle => {
                if let Ok(mut g) = self.shared.title.lock() {
                    *g = None;
                }
            }
            Event::PtyWrite(text) => {
                if let Ok(g) = self.shared.sender.lock() {
                    if let Some(ref s) = *g {
                        let _ = s.send(Msg::Input(text.into_bytes().into()));
                    }
                }
            }
            Event::ChildExit(status) => {
                if let Ok(mut g) = self.shared.exit_code.lock() {
                    *g = status.code();
                }
                self.shared.child_exited.store(true, Ordering::SeqCst);
                self.shared.exited.store(true, Ordering::SeqCst);
            }
            Event::Exit => {
                self.shared.child_exited.store(true, Ordering::SeqCst);
                self.shared.exited.store(true, Ordering::SeqCst);
            }
            // Clipboard, color and size queries are not supported; the CLIs
            // work without them.
            _ => {}
        }
        self.repaint.request_repaint();
    }
}

/// One live interactive CLI process and its terminal grid.
pub struct TerminalSession {
    term: Arc<FairMutex<Term<EventProxy>>>,
    sender: EventLoopSender,
    shared: Arc<Shared>,
    child_pid: u32,
    size: GridSize,
    cell_px: (u16, u16),
    _pty_user_side: OwnedFd,
    /// Command line shown in the UI (program and arguments).
    pub command_line: String,
}

impl TerminalSession {
    /// Starts `program args` in `cwd` inside a new PTY of `size` cells.
    ///
    /// Host-IDE hook variables are removed through `env -u`, because the PTY
    /// options can only add variables, not remove inherited ones.
    pub fn spawn(
        program: &str,
        args: &[OsString],
        cwd: &Path,
        size: GridSize,
        repaint: eframe::egui::Context,
    ) -> Result<Self, String> {
        let (shell_program, shell_args) = env_wrapped_command(program, args, &host_hook_env_keys());

        let mut env = HashMap::new();
        env.insert("TERM".to_string(), "xterm-256color".to_string());
        env.insert("COLORTERM".to_string(), "truecolor".to_string());
        for &(key, val) in CLI_ENV_OVERRIDES {
            env.insert(key.to_string(), val.to_string());
        }

        let options = tty::Options {
            shell: Some(tty::Shell::new(shell_program, shell_args)),
            working_directory: Some(cwd.to_path_buf()),
            drain_on_exit: true,
            env,
        };

        let size = GridSize {
            cols: size.cols.max(2),
            rows: size.rows.max(2),
        };
        let cell_px = (8, 16);
        let (pty, pty_user_side) = open_pty(&options, window_size(size, cell_px))
            .map_err(|e| format!("Failed to open terminal for `{program}`: {e}"))?;
        let child_pid = pty.child().id();

        let shared = Arc::new(Shared::default());
        let proxy = EventProxy {
            shared: shared.clone(),
            repaint,
        };
        let config = Config {
            scrolling_history: SCROLLBACK_LINES,
            ..Config::default()
        };
        let term = Arc::new(FairMutex::new(Term::new(config, &size, proxy.clone())));

        let event_loop = EventLoop::new(term.clone(), proxy, pty, true, false)
            .map_err(|e| format!("Failed to start terminal event loop: {e}"))?;
        let sender = event_loop.channel();
        if let Ok(mut g) = shared.sender.lock() {
            *g = Some(sender.clone());
        }
        event_loop.spawn();

        let command_line = std::iter::once(program.to_string())
            .chain(args.iter().map(|a| shell_quote(&a.to_string_lossy())))
            .collect::<Vec<_>>()
            .join(" ");

        Ok(Self {
            term,
            sender,
            shared,
            child_pid,
            size,
            cell_px,
            _pty_user_side: pty_user_side,
            command_line,
        })
    }

    pub fn term(&self) -> &Arc<FairMutex<Term<EventProxy>>> {
        &self.term
    }

    pub fn size(&self) -> GridSize {
        self.size
    }

    /// Sends raw bytes (keystrokes, paste) to the CLI.
    pub fn write(&self, bytes: Vec<u8>) {
        if !bytes.is_empty() {
            let _ = self.sender.send(Msg::Input(bytes.into()));
        }
    }

    /// Resizes the grid and the PTY when the widget's cell area changes.
    pub fn resize(&mut self, size: GridSize, cell_px: (u16, u16)) {
        let size = GridSize {
            cols: size.cols.max(2),
            rows: size.rows.max(2),
        };
        if size == self.size && cell_px == self.cell_px {
            return;
        }
        self.size = size;
        self.cell_px = cell_px;
        self.term.lock().resize(size);
        let _ = self.sender.send(Msg::Resize(window_size(size, cell_px)));
    }

    pub fn has_exited(&self) -> bool {
        self.shared.exited.load(Ordering::SeqCst)
    }

    pub fn child_exited(&self) -> bool {
        self.shared.child_exited.load(Ordering::SeqCst)
    }

    pub fn child_pid(&self) -> u32 {
        self.child_pid
    }

    pub fn exit_code(&self) -> Option<i32> {
        self.shared.exit_code.lock().ok().and_then(|g| *g)
    }

    pub fn title(&self) -> Option<String> {
        self.shared.title.lock().ok().and_then(|g| g.clone())
    }

    /// Stops the event loop; dropping the PTY then sends SIGHUP to the CLI.
    /// A shutdown emits no `ChildExit`, so the session is marked exited here.
    pub fn kill(&self) {
        let _ = self.sender.send(Msg::Shutdown);
        self.shared.exited.store(true, Ordering::SeqCst);
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        self.kill();
    }
}

fn open_pty(options: &tty::Options, window: WindowSize) -> std::io::Result<(tty::Pty, OwnedFd)> {
    let winsize = Winsize {
        ws_row: window.num_lines,
        ws_col: window.num_cols,
        ws_xpixel: window.num_cols.saturating_mul(window.cell_width),
        ws_ypixel: window.num_lines.saturating_mul(window.cell_height),
    };
    let ends = rustix_openpty::openpty(None, Some(&winsize))?;
    let kept_user_side = ends.user.try_clone()?;
    let pty = tty::from_fd(options, 0, ends.controller, ends.user)?;
    Ok((pty, kept_user_side))
}

fn window_size(size: GridSize, cell_px: (u16, u16)) -> WindowSize {
    WindowSize {
        num_lines: size.rows.min(u16::MAX as usize) as u16,
        num_cols: size.cols.min(u16::MAX as usize) as u16,
        cell_width: cell_px.0,
        cell_height: cell_px.1,
    }
}

/// Wraps `program args` in `env -u KEY …` so the listed variables are not
/// inherited. Returns the command unchanged when there is nothing to remove.
pub fn env_wrapped_command(
    program: &str,
    args: &[OsString],
    remove_keys: &[OsString],
) -> (String, Vec<String>) {
    let args: Vec<String> = args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    if remove_keys.is_empty() {
        return (program.to_string(), args);
    }
    let mut out = Vec::with_capacity(remove_keys.len() * 2 + 1 + args.len());
    for key in remove_keys {
        out.push("-u".to_string());
        out.push(key.to_string_lossy().into_owned());
    }
    out.push(program.to_string());
    out.extend(args);
    ("env".to_string(), out)
}

/// Quotes one argument for display in the command preview.
pub fn shell_quote(s: &str) -> String {
    if !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./=:@,+".contains(c))
    {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}
