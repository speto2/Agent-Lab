use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::process::Command;
use tokio::sync::oneshot::error::TryRecvError;
use tokio::sync::{mpsc, oneshot};

use crate::model::{
    AgentConfig, BrowserAccess, EffortLevel, Lab, PermissionMode, Provider, TurnUsage,
    HERMES_DEFAULT_EFFORT, HERMES_DEFAULT_MODEL,
};
use crate::runtime::agy::prompt_with_headers;
use crate::runtime::protocol::{
    run_discovery_command, truncate_str, ParsedStreamItem, RuntimeEvent, TurnOutcome, TurnRequest,
    TURN_CANCELLED,
};
use crate::runtime::turn::run_cli_turn;

pub const HERMES_TESTED_VERSION: &str = "1.1.2";
pub const HERMES_PROVIDER_MISSING: &str = "Hermes needs a provider name before it can run. Enter the name of your model server from the Hermes settings under Settings > Workspace > Hermes.";
pub const HERMES_READ_ONLY_UNAVAILABLE: &str = "Hermes cannot enforce Plan or Sandbox, so this turn was not started. Choose Accept Edits, Auto or Bypass All, or use a claude agent for read-only work.";
pub const HERMES_STOP_UNCERTAIN: &str = "Hermes may have missed this stop, because it had not reported any work yet. It may still finish the message in the background and change files. Check the folder before you send it again.";

pub const HERMES_TURN_LOST: &str = "Hermes ended before it could confirm this turn. The turn may still be running, so other Hermes agents wait up to 30 minutes before they start. To go on sooner, choose \"Start now anyway\" in the chat of a waiting agent.";

pub const HERMES_SETTLE_TIME: Duration = Duration::from_secs(1);
const VERSION_CHECK_LIMIT: Duration = Duration::from_secs(5);
const RESULT_SUMMARY_CHARS: usize = 200;
const FRESH_SESSION_HINT: &str = "Use \"Start fresh session\" in the agent's Config tab.";
const APPROVAL_ENV: [&str; 2] = ["HERMES_YOLO_MODE", "HERMES_ACCEPT_HOOKS"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HermesLaunch {
    pub provider: String,
    pub model: String,
    pub effort: EffortLevel,
    pub approvals_off: bool,
    pub folder: PathBuf,
    #[serde(skip, default = "default_settle_time")]
    pub settle_time: Duration,
}

fn default_settle_time() -> Duration {
    HERMES_SETTLE_TIME
}

impl HermesLaunch {
    pub fn new(provider: &str, agent: &AgentConfig, mode: PermissionMode, lab: &Lab) -> Self {
        let model = agent.model.as_deref().map(str::trim);
        Self {
            provider: provider.to_string(),
            model: model
                .filter(|m| !m.is_empty())
                .unwrap_or(HERMES_DEFAULT_MODEL)
                .to_string(),
            effort: agent.effort.unwrap_or(HERMES_DEFAULT_EFFORT),
            approvals_off: mode == PermissionMode::Bypass,
            folder: lab.root_path.clone(),
            settle_time: HERMES_SETTLE_TIME,
        }
    }
}

pub fn is_hermes_provider_name(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('-') && !name.contains(char::is_whitespace)
}

pub fn build_hermes_args(req: &TurnRequest, launch: &HermesLaunch) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec!["chat".into()];
    if let Some(sid) = req.agent.session_id.as_deref().filter(|s| !s.is_empty()) {
        args.extend(["--resume".into(), sid.into()]);
    }
    args.extend(["--provider".into(), OsString::from(&launch.provider)]);
    args.extend(["-m".into(), OsString::from(&launch.model)]);
    args.extend(["--reasoning".into(), launch.effort.as_cli_arg().into()]);
    if launch.approvals_off {
        args.push("--yolo".into());
    }
    args.extend(["--format".into(), "stream-json".into()]);
    args.extend(["--in".into(), launch.folder.clone().into()]);
    args.extend(["--query-file".into(), "-".into()]);
    args
}

pub fn hermes_prompt(req: &TurnRequest) -> String {
    let folders = req.extra_dirs_dedup();
    let note = (!folders.is_empty()).then(|| {
        let list: Vec<String> = folders
            .iter()
            .map(|f| format!("- {}", f.display()))
            .collect();
        format!(
            "[Folders]\nBesides the current folder, this task may use:\n{}",
            list.join("\n")
        )
    });
    prompt_with_headers(req, note)
}

fn text_of<'a>(event: &'a Value, key: &str) -> Option<&'a str> {
    event
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}

pub fn parse_hermes_stream_line(line: &str) -> Vec<ParsedStreamItem> {
    let Ok(event) = serde_json::from_str::<Value>(line.trim()) else {
        return Vec::new();
    };
    let call_id = || {
        text_of(&event, "tool_call_id")
            .unwrap_or("call")
            .to_string()
    };
    match text_of(&event, "type") {
        Some("text") => text_of(&event, "text")
            .map(|t| ParsedStreamItem::TextDelta(t.to_string()))
            .into_iter()
            .collect(),
        Some("tool_use") => text_of(&event, "name")
            .map(|name| ParsedStreamItem::ToolUse {
                id: call_id(),
                name: name.to_string(),
                args: event.get("input").cloned(),
            })
            .into_iter()
            .collect(),
        Some("tool_result") => vec![parse_tool_result(&event, call_id())],
        Some("result") => parse_result(&event),
        _ => Vec::new(),
    }
}

fn parse_tool_result(event: &Value, id: String) -> ParsedStreamItem {
    let raw = text_of(event, "output").unwrap_or_default();
    let output = serde_json::from_str::<Value>(raw).unwrap_or_default();
    let summary = text_of(&output, "error")
        .or_else(|| text_of(&output, "output"))
        .map(str::to_string)
        .or_else(|| written_file(&output))
        .unwrap_or_else(|| raw.to_string());
    if text_of(&output, "status") == Some("blocked") {
        return ParsedStreamItem::ToolDenied {
            id,
            reason: summary,
        };
    }
    ParsedStreamItem::ToolResult {
        id,
        ok: event.get("is_error").and_then(Value::as_bool) != Some(true),
        summary: truncate_str(summary.trim(), RESULT_SUMMARY_CHARS),
    }
}

fn written_file(output: &Value) -> Option<String> {
    let bytes = output.get("bytes_written")?.as_u64()?;
    let unit = if bytes == 1 { "byte" } else { "bytes" };
    Some(match text_of(output, "resolved_path") {
        Some(path) => format!("Wrote {bytes} {unit} to {path}"),
        None => format!("Wrote {bytes} {unit}"),
    })
}

fn parse_result(event: &Value) -> Vec<ParsedStreamItem> {
    let text = text_of(event, "text").map(str::to_string);
    let exit_code = event.get("exit_code").and_then(Value::as_i64).unwrap_or(0);
    let error = text_of(event, "error")
        .map(str::to_string)
        .or_else(|| (exit_code != 0).then(|| describe_exit(exit_code)));
    let tokens = |key: &str| {
        event
            .pointer(&format!("/tokens/{key}"))
            .and_then(Value::as_u64)
            .unwrap_or(0)
    };
    let missed = event
        .get("replay_gap")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        .then(|| text.clone())
        .flatten()
        .map(ParsedStreamItem::MissedText);
    let result = ParsedStreamItem::FinalResult {
        text,
        session_id: text_of(event, "session_id").map(str::to_string),
        usage: TurnUsage {
            input_tokens: tokens("input"),
            output_tokens: tokens("output"),
            total_tokens: tokens("total"),
            cache_read_tokens: tokens("cache_read"),
            cache_creation_tokens: tokens("cache_write"),
            ..TurnUsage::default()
        },
        duration_secs: event
            .get("duration_ms")
            .and_then(Value::as_f64)
            .unwrap_or(0.0)
            / 1000.0,
        is_error: error.is_some(),
        error_msg: error,
    };
    missed.into_iter().chain([result]).collect()
}

fn describe_exit(code: i64) -> String {
    match code {
        130 => "The Hermes turn was interrupted before it finished.".to_string(),
        code => format!("Hermes failed (exit code {code})."),
    }
}

pub(crate) fn announced_session(stderr_line: &str) -> Option<&str> {
    let sid = stderr_line.trim().strip_prefix("Session: ")?.trim();
    (!sid.is_empty() && !sid.contains(char::is_whitespace)).then_some(sid)
}

pub(crate) fn missing_text(streamed: &str, after_last_tool: usize, full: &str) -> String {
    let tail = streamed.get(after_last_tool..).unwrap_or_default();
    match full.strip_prefix(tail.trim_start()) {
        Some(rest) if streamed.is_empty() || !tail.trim().is_empty() => rest.to_string(),
        _ => format!("\n\n{full}"),
    }
}

pub(crate) fn turn_failure(
    reported: Option<String>,
    has_result: bool,
    exit: ExitStatus,
    stderr: &str,
) -> Option<String> {
    if let Some(error) = reported {
        let needs_fresh_session = error.contains("unsupported on resume")
            || error.starts_with("No session found matching");
        return Some(if needs_fresh_session {
            format!("{error} {FRESH_SESSION_HINT}")
        } else {
            error
        });
    }
    if has_result && exit.success() {
        return None;
    }
    let details: Vec<&str> = stderr
        .lines()
        .filter(|l| !l.starts_with("Session: ") && !l.starts_with("session_id:"))
        .collect();
    let details = details.join("\n").trim().to_string();
    Some(match exit.code() {
        _ if !details.is_empty() => details,
        Some(0) => "Hermes ended without a result, so its answer may be incomplete.".to_string(),
        Some(code) => describe_exit(code.into()),
        None => format!("Hermes ended unexpectedly ({exit})."),
    })
}

fn version_warning(banner: Option<&str>) -> Option<String> {
    let version = banner
        .and_then(|b| b.lines().next())
        .and_then(|l| l.split_whitespace().find_map(|w| w.strip_prefix('v')));
    match version {
        Some(HERMES_TESTED_VERSION) => None,
        Some(other) => Some(format!(
            "Hermes {other} has not been tested with this version of Agent Lab. The tested version is {HERMES_TESTED_VERSION}."
        )),
        None => Some(format!(
            "The Hermes version could not be read. The tested version is {HERMES_TESTED_VERSION}."
        )),
    }
}

async fn check_version(program: &Path) -> Option<String> {
    let program = program.to_string_lossy();
    let output = run_discovery_command(&program, &["--version"], VERSION_CHECK_LIMIT).await;
    let banner = output.map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
    version_warning(banner.as_deref())
}

fn accept_interrupts(cmd: &mut Command) {
    unsafe {
        cmd.pre_exec(|| match libc::signal(libc::SIGINT, libc::SIG_DFL) {
            libc::SIG_ERR => Err(std::io::Error::last_os_error()),
            _ => Ok(()),
        });
    }
}

pub async fn run_hermes_turn(
    mut req: TurnRequest,
    program: &Path,
    event_tx: mpsc::UnboundedSender<RuntimeEvent>,
    mut cancel_rx: oneshot::Receiver<()>,
    cli_started: Option<&AtomicBool>,
    version_checked: &AtomicBool,
) -> Result<TurnOutcome, String> {
    let launch = req.hermes.clone().ok_or(HERMES_PROVIDER_MISSING)?;
    req.agent.browser_access = BrowserAccess::Off;

    if !version_checked.load(Ordering::Acquire) {
        let warning = tokio::select! {
            warning = check_version(program) => warning,
            _ = &mut cancel_rx => return Err(TURN_CANCELLED.to_string()),
        };
        version_checked.store(true, Ordering::Release);
        if let Some(message) = warning {
            let _ = event_tx.send(RuntimeEvent::TurnWarning {
                agent_id: req.agent.id,
                message,
            });
        }
    }

    if !matches!(cancel_rx.try_recv(), Err(TryRecvError::Empty)) {
        return Err(TURN_CANCELLED.to_string());
    }
    let mut cmd = Command::new(program);
    for name in APPROVAL_ENV {
        cmd.env_remove(name);
    }
    cmd.args(build_hermes_args(&req, &launch));
    accept_interrupts(&mut cmd);
    let prompt = Some(hermes_prompt(&req));
    run_cli_turn(
        Provider::Hermes,
        cmd,
        &req,
        prompt,
        &event_tx,
        cancel_rx,
        cli_started,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_missed_in_the_stream_is_added_once() {
        for (streamed, after_last_tool, full, expected) in [
            ("", 0, "All of it.", "All of it."),
            ("All of", 0, "All of it.", " it."),
            ("All of it.", 0, "All of it.", ""),
            ("Checking.\n\nThe", 9, "The end.", " end."),
            ("Checking.", 9, "The end.", "\n\nThe end."),
            ("Something else", 0, "The end.", "\n\nThe end."),
        ] {
            assert_eq!(missing_text(streamed, after_last_tool, full), expected);
        }
    }

    #[test]
    fn a_session_id_is_only_read_from_the_announcement() {
        assert_eq!(announced_session("Session: local-1\n"), Some("local-1"));
        for line in [
            "Session: ",
            "session_id: local-1",
            "Session: not an id",
            "x Session: y",
        ] {
            assert_eq!(announced_session(line), None, "{line}");
        }
    }

    #[test]
    fn a_plain_tool_output_is_its_own_summary() {
        let line = r#"{"type":"tool_result","name":"read_file","output":"plain","is_error":true}"#;
        let expected = ParsedStreamItem::ToolResult {
            id: "call".into(),
            ok: false,
            summary: "plain".into(),
        };
        assert_eq!(parse_hermes_stream_line(line), [expected]);
    }

    #[test]
    fn a_provider_name_cannot_be_read_as_a_flag() {
        assert!(is_hermes_provider_name("home-server"));
        for bad in ["", "--yolo", "two words"] {
            assert!(!is_hermes_provider_name(bad), "{bad}");
        }
    }
}
