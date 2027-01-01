use chrono::{DateTime, Duration, Local, NaiveDate, TimeZone, Utc};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::io::{AsyncBufRead, AsyncBufReadExt};
use uuid::Uuid;

use crate::model::{
    AgentConfig, AgentStatus, AgyCapabilityCatalog, AgyQuotaSnapshot, CapabilityCatalog,
    CapabilityLimits, ClaudeDailyActivity, ClaudeRateLimitWindow, ClaudeUsageSnapshot,
    DiscoveredMcp, Lab, LabGitStatus, McpStatus, ModelOption, PermissionMode, Provider,
    QuotaBucket, QuotaGroup, StationKind, TaskSession, TurnUsage, WorkflowRun,
};
use crate::runtime::browser::{is_browser_mcp_server, BrowserMcp};
use crate::runtime::cdp::{BrowserConnectionStatus, BrowserTarget};
use crate::runtime::folders::{FolderListing, ListError};
use crate::runtime::hermes::HermesLaunch;

/// Runtime-owned session lifecycle and auto-compaction policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionPolicy {
    /// Idle seconds before clearing `session_id` (0 = disabled).
    pub idle_reset_secs: u64,
    /// Minimum `last_context_tokens` required before idle auto-reset fires.
    pub min_context_tokens: u64,
    /// Context size threshold for auto-compaction (0 = disabled).
    pub auto_compact_tokens: u64,
}

impl Default for SessionPolicy {
    fn default() -> Self {
        Self {
            idle_reset_secs: 300,
            min_context_tokens: 30_000,
            auto_compact_tokens: 400_000,
        }
    }
}

pub const TURN_CANCELLED: &str = "Turn cancelled by user";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct TurnId(u64);

impl TurnId {
    pub fn fresh() -> Self {
        static LAST: AtomicU64 = AtomicU64::new(0);
        Self(LAST.fetch_add(1, Ordering::Relaxed) + 1)
    }
}

#[derive(Debug, Clone)]
pub struct TurnRequest {
    pub turn_id: TurnId,
    pub agent: AgentConfig,
    pub lab: Lab,
    pub linked_dirs: Vec<PathBuf>,
    pub prompt: String,
    pub user_prompt: String,
    pub permission_override: Option<PermissionMode>,
    pub timeout_secs: Option<u64>,
    pub is_workflow: bool,
    /// Optional compact Role + Personality instructions re-injected on resumed
    /// `agy` turns (since `agy` has no `--append-system-prompt` flag).
    pub behavior_reminder: Option<String>,
    /// Optional compact worker-reporting reminder re-injected on resumed `agy`
    /// worker chat turns (where the app parses `ReportToOverseer` blocks).
    pub worker_reminder: Option<String>,
    /// When `true`, send `prompt` to the CLI with no adapter-added headers
    /// (used for `agy` slash commands so `-p` receives a leading `/name`).
    pub raw_prompt: bool,
    /// When `true`, inject `[System Persona & Instructions]` on a resumed `agy`
    /// turn (used when the first turn of a fresh session was a `raw_prompt`
    /// slash command and therefore skipped the initial system prompt).
    pub force_system_prompt: bool,
    /// Optional `CLAUDE_CODE_AUTO_COMPACT_WINDOW` value passed to Claude CLI
    /// (values below 100_000 are ignored).
    pub auto_compact_window: Option<u64>,
    pub browser_mcp: Option<BrowserMcp>,
    pub capability_limits: Option<CapabilityLimits>,
    pub agy_profile_dir: Option<PathBuf>,
    pub task_session: Option<TaskSession>,
    pub hermes: Option<HermesLaunch>,
}

impl TurnRequest {
    pub fn effective_permission_mode(&self) -> PermissionMode {
        self.permission_override
            .unwrap_or(self.agent.permission_mode)
    }

    /// Deduplicated `--add-dir` paths that exist on disk and are distinct from `lab.root_path`.
    pub fn extra_dirs_dedup(&self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for dir in self
            .lab
            .extra_dirs
            .iter()
            .chain(self.linked_dirs.iter())
            .chain(self.agent.extra_dirs.iter())
        {
            if dir != &self.lab.root_path && dir.exists() && !out.contains(dir) {
                out.push(dir.clone());
            }
        }
        out
    }

    pub fn all_lab_folders(&self) -> Vec<PathBuf> {
        let mut all = self.lab.all_folders();
        for d in self.linked_dirs.iter().chain(self.agent.extra_dirs.iter()) {
            if !all.contains(d) {
                all.push(d.clone());
            }
        }
        all
    }
}

#[derive(Debug, Clone)]
pub struct TurnOutcome {
    pub final_text: String,
    pub session_id: Option<String>,
    pub usage: TurnUsage,
    pub duration_secs: f64,
    pub permission_blocked: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionResetReason {
    Idle { secs: u64 },
    NewTask,
    SettingsChanged,
}

#[derive(Debug, Clone)]
pub enum RuntimeEvent {
    SessionBound {
        agent_id: Uuid,
        turn_id: TurnId,
        session_id: String,
    },
    SessionReset {
        agent_id: Uuid,
        turn_id: TurnId,
        reason: SessionResetReason,
    },
    SessionCompacted {
        agent_id: Uuid,
        turn_id: TurnId,
        before: u64,
        after: Option<u64>,
    },
    StatusChanged {
        agent_id: Uuid,
        turn_id: TurnId,
        status: AgentStatus,
    },
    TextDelta {
        agent_id: Uuid,
        turn_id: TurnId,
        delta: String,
    },
    ToolStarted {
        agent_id: Uuid,
        turn_id: TurnId,
        call_id: String,
        tool_name: String,
        summary: String,
        station: StationKind,
    },
    ToolFinished {
        agent_id: Uuid,
        turn_id: TurnId,
        call_id: String,
        ok: bool,
        summary: String,
    },
    ToolDenied {
        agent_id: Uuid,
        turn_id: TurnId,
        call_id: String,
        reason: String,
    },
    SubAgentSpawned {
        agent_id: Uuid,
        turn_id: TurnId,
        key: String,
        label: String,
        kind: String,
        background: bool,
    },
    PermissionBlocked {
        agent_id: Uuid,
        turn_id: TurnId,
        reason: String,
        pending_prompt: String,
    },
    TurnCompleted {
        agent_id: Uuid,
        turn_id: TurnId,
        final_text: String,
        usage: TurnUsage,
        duration_secs: f64,
        is_workflow: bool,
    },
    TurnFailed {
        agent_id: Uuid,
        turn_id: TurnId,
        error: String,
        cli_started: bool,
    },
    DiscoveryUpdated {
        agy_quota: Option<AgyQuotaSnapshot>,
        agy_models: Vec<ModelOption>,
        mcps: Vec<DiscoveredMcp>,
        claude_stats: Option<ClaudeUsageSnapshot>,
    },
    ClaudeRateLimitUpdated(ClaudeRateLimitWindow),
    WorkflowRunUpdated(WorkflowRun),
    HandoffPacketFired {
        from_lab: Uuid,
        to_lab: Uuid,
        from_agent: Uuid,
        to_agent: Uuid,
        label: String,
    },
    WorkflowTriggeredMessage {
        agent_id: Uuid,
        turn_id: TurnId,
        prompt: String,
        workflow_name: String,
        origin_depth: u8,
    },
    LabGitStatusesUpdated(HashMap<Uuid, LabGitStatus>),
    FolderListed {
        lab_id: Uuid,
        path: PathBuf,
        result: Result<FolderListing, ListError>,
    },
    RevealFailed {
        path: PathBuf,
        message: String,
    },
    /// Slash commands and skills available to an agent, from its stream's
    /// init line (`from_cli`) or a folder scan.
    SlashCommandsDiscovered {
        agent_id: Uuid,
        provider: Provider,
        commands: Vec<crate::runtime::slash::SlashCommandInfo>,
        from_cli: bool,
        /// The `ScanSlashCommands::scan_id` a folder scan answers; `None`
        /// for a CLI list.
        scan_id: Option<u64>,
    },
    CapabilitiesDiscovered {
        found: CapabilityCatalog,
        agy_found: AgyCapabilityCatalog,
        rule_mentions: Option<BTreeSet<String>>,
    },
    HermesTurnLost {
        agent_id: Uuid,
        turn_id: TurnId,
    },
    TurnWarning {
        agent_id: Uuid,
        message: String,
    },
    AgyBrowserRegistered(Result<String, String>),
    BrowserTargets(Vec<BrowserTarget>),
    BrowserStatus(BrowserConnectionStatus),
    BrowserTargetClosed {
        target_id: String,
    },
    BrowserDecodeError {
        target_id: String,
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum ParsedStreamItem {
    SessionId(String),
    TextDelta(String),
    FullAssistantText(String),
    ToolUse {
        id: String,
        name: String,
        args: Option<Value>,
    },
    ToolResult {
        id: String,
        ok: bool,
        summary: String,
    },
    ToolDenied {
        id: String,
        reason: String,
    },
    MissedText(String),
    SubAgents {
        id: String,
        spawns: Vec<SubAgentSpawn>,
    },
    SubAgentBackgrounded(String),
    PermissionBlocked(String),
    RateLimit(ClaudeRateLimitWindow),
    /// Per-call live context size (`input + cache_read + cache_creation`)
    /// emitted by an assistant/step event.
    ContextTokens(u64),
    /// Commands listed by a CLI `init` line.
    SlashCommands(Vec<crate::runtime::slash::SlashCommandInfo>),
    Capabilities(CapabilityCatalog),
    FinalResult {
        text: Option<String>,
        session_id: Option<String>,
        usage: TurnUsage,
        duration_secs: f64,
        is_error: bool,
        error_msg: Option<String>,
    },
}

/// Extracts a skill name when a tool call invokes a Claude Code `Skill` tool
/// or reads a skill definition (`.../skills/<name>/SKILL.md`) in Antigravity.
pub fn extract_skill_name(tool_name: &str, args: Option<&Value>) -> Option<String> {
    let args = args?;
    if tool_name.eq_ignore_ascii_case("skill") {
        for key in ["skill", "name"] {
            if let Some(raw) = args.get(key).and_then(|v| v.as_str()) {
                let cleaned = raw.trim().trim_start_matches('/').trim();
                if !cleaned.is_empty() {
                    return Some(cleaned.to_string());
                }
            }
        }
        return None;
    }

    let lower = tool_name.to_lowercase();
    let is_read_tool = matches!(
        lower.as_str(),
        "read_file" | "read" | "view_file" | "read_slices"
    ) || lower.contains("read");
    if is_read_tool {
        let mut paths = Vec::new();
        collect_path_strings(args, &mut paths);
        for p in paths {
            let segments: Vec<&str> = p.split(['/', '\\']).filter(|seg| !seg.is_empty()).collect();
            if segments.len() >= 2
                && segments
                    .last()
                    .is_some_and(|s| s.eq_ignore_ascii_case("SKILL.md"))
            {
                let parent = segments[segments.len() - 2].trim();
                if !parent.is_empty() {
                    return Some(parent.to_string());
                }
            }
        }
    }

    None
}

#[derive(Debug, Clone, PartialEq)]
pub struct SubAgentSpawn {
    pub key: String,
    pub label: String,
    pub kind: String,
    pub background: bool,
}

pub fn extract_subagent_spawns(
    call_id: &str,
    tool_name: &str,
    args: Option<&Value>,
) -> Vec<SubAgentSpawn> {
    if !tool_name.eq_ignore_ascii_case("agent") && !tool_name.eq_ignore_ascii_case("task") {
        return Vec::new();
    }
    let kind = args
        .and_then(|a| a.get("subagent_type"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("")
        .to_string();
    let label = args
        .and_then(|a| a.get("description"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| (!kind.is_empty()).then_some(kind.as_str()))
        .unwrap_or("sub-agent")
        .to_string();
    let background = args
        .and_then(|a| a.get("run_in_background"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    vec![SubAgentSpawn {
        key: call_id.to_string(),
        label,
        kind,
        background,
    }]
}

/// Parses `git status --porcelain=v1 --branch` stdout into a `LabGitStatus`.
pub fn parse_git_status_porcelain(stdout: &str) -> LabGitStatus {
    let mut lines = stdout.lines();
    let mut branch = String::new();
    let mut dirty_count = 0usize;

    if let Some(first) = lines.next() {
        if let Some(rest) = first.strip_prefix("## ") {
            let trimmed = rest.trim();
            let raw_branch = if let Some(b) = trimmed.strip_prefix("No commits yet on ") {
                b
            } else if let Some(b) = trimmed.strip_prefix("Initial commit on ") {
                b
            } else {
                trimmed
            };
            let base = raw_branch.split("...").next().unwrap_or(raw_branch).trim();
            branch = if base == "HEAD (no branch)" || base.starts_with("HEAD (") {
                "detached".to_string()
            } else {
                base.to_string()
            };
        } else if !first.trim().is_empty() {
            dirty_count += 1;
        }
    }

    for line in lines {
        if !line.trim().is_empty() {
            dirty_count += 1;
        }
    }

    LabGitStatus {
        branch,
        dirty_count,
        is_git_repo: true,
    }
}

/// Maps a tool invocation to the visual station inside a Lab.
pub fn classify_tool_station(
    tool_name: &str,
    args: Option<&Value>,
    lab_folders: &[PathBuf],
) -> StationKind {
    // 0. Skill invocations (Claude `Skill` tool or Antigravity `SKILL.md` reads)
    if let Some(skill) = extract_skill_name(tool_name, args) {
        return StationKind::Skill(skill);
    }

    let lower = tool_name.to_lowercase();

    // 1. Direct MCP tool calls (Claude: mcp__server__tool, Agy: mcp_server_tool, call_mcp_tool)
    if lower == "call_mcp_tool" {
        if let Some(server) = args
            .and_then(|v| v.get("ServerName").or_else(|| v.get("server_name")))
            .and_then(|v| v.as_str())
        {
            return classify_mcp_server_station(server);
        }
    }
    if let Some(rest) = tool_name.strip_prefix("mcp__") {
        if let Some((server, _)) = rest.split_once("__") {
            return classify_mcp_server_station(server);
        }
    }
    if let Some(rest) = tool_name.strip_prefix("mcp_") {
        if let Some((server, _)) = rest.split_once('_') {
            return classify_mcp_server_station(server);
        }
    }
    if let Some((server, _)) = tool_name.split_once(':') {
        if !server.eq_ignore_ascii_case("bash") && !server.eq_ignore_ascii_case("tool") {
            return classify_mcp_server_station(server);
        }
    }

    // 2. Git detection in shell/search commands
    let args_text = args.map(|v| v.to_string()).unwrap_or_default();
    let args_lower = args_text.to_lowercase();
    if lower.contains("git")
        || ((lower.contains("bash") || lower.contains("command") || lower.contains("shell"))
            && (args_lower.contains("\"git ")
                || args_lower.contains("git status")
                || args_lower.contains("git diff")
                || args_lower.contains("git commit")))
    {
        return StationKind::ToolGit;
    }

    // 3. Terminal / shell tools
    if lower == "bash"
        || lower.contains("run_command")
        || lower.contains("run_checks")
        || lower.contains("terminal")
        || lower.contains("shell")
        || lower.contains("exec")
    {
        return StationKind::ToolTerminal;
    }

    // 4. Web / browser / network tools
    if lower.contains("web")
        || lower.contains("search_web")
        || lower.contains("fetch")
        || lower.contains("browser")
        || lower.contains("http")
        || lower.contains("curl")
    {
        return StationKind::ToolWeb;
    }

    // 5. File / folder tools: route to the specific matching folder station if path matches
    let is_file_tool = matches!(
        lower.as_str(),
        "read"
            | "edit"
            | "write"
            | "multiedit"
            | "glob"
            | "grep"
            | "ls"
            | "read_file"
            | "edit_file"
            | "write_file"
            | "apply_edits"
            | "batch_search"
            | "quick_outline"
            | "read_slices"
    ) || lower.contains("file")
        || lower.contains("dir")
        || lower.contains("path");

    if is_file_tool {
        if let Some(matched) = find_matching_folder(args, lab_folders) {
            return StationKind::Folder(matched);
        }
        return StationKind::ToolCode;
    }

    // Even if tool name is unknown, if args explicitly reference a mounted folder, route there
    if let Some(matched) = find_matching_folder(args, lab_folders) {
        return StationKind::Folder(matched);
    }

    StationKind::ToolCode
}

fn classify_mcp_server_station(server: &str) -> StationKind {
    let normalized = normalize_mcp_name(server);
    if is_browser_mcp_server(&normalized) {
        StationKind::ToolBrowser
    } else {
        StationKind::Mcp(normalized)
    }
}

fn normalize_mcp_name(raw: &str) -> String {
    raw.trim().to_string()
}

fn find_matching_folder(args: Option<&Value>, lab_folders: &[PathBuf]) -> Option<PathBuf> {
    let val = args?;
    let mut candidate_paths = Vec::new();
    collect_path_strings(val, &mut candidate_paths);

    // Prefer longest matching folder path (so specific --add-dir wins over parent)
    let mut best: Option<PathBuf> = None;
    let mut best_len = 0usize;

    for folder in lab_folders {
        let folder_str = folder.to_string_lossy();
        if folder_str.is_empty() {
            continue;
        }
        for cand in &candidate_paths {
            // Component-wise: `/work/app2/x` is not inside `/work/app`.
            if Path::new(cand).starts_with(folder) && folder_str.len() > best_len {
                best_len = folder_str.len();
                best = Some(folder.clone());
            }
        }
    }

    // If a relative path was passed (e.g. "src/main.rs"), map to the primary root folder
    // (index 0). An absolute path outside every mounted folder maps to none.
    if best.is_none()
        && candidate_paths.iter().any(|c| Path::new(c).is_relative())
        && !lab_folders.is_empty()
    {
        return Some(lab_folders[0].clone());
    }

    best
}

fn collect_path_strings(val: &Value, out: &mut Vec<String>) {
    match val {
        Value::Object(map) => {
            for (k, v) in map {
                let kl = k.to_lowercase();
                if (kl.contains("path") || kl.contains("file") || kl.contains("dir") || kl == "cwd")
                    && v.is_string()
                {
                    if let Some(s) = v.as_str() {
                        out.push(s.to_string());
                    }
                } else {
                    collect_path_strings(v, out);
                }
            }
        }
        Value::Array(arr) => {
            for item in arr {
                collect_path_strings(item, out);
            }
        }
        _ => {}
    }
}

pub fn summarize_tool_call(tool_name: &str, args: Option<&Value>) -> String {
    if let Some(skill) = extract_skill_name(tool_name, args) {
        return format!("skill: {}", truncate_str(&skill, 28));
    }

    let clean_name = if let Some(rest) = tool_name.strip_prefix("mcp__") {
        rest.replace("__", ":")
    } else if let Some(rest) = tool_name.strip_prefix("mcp_") {
        rest.to_string()
    } else {
        tool_name.to_string()
    };

    if let Some(v) = args {
        for key in [
            "command",
            "CommandLine",
            "file_path",
            "Path",
            "path",
            "pattern",
            "query",
            "url",
            "toolSummary",
        ] {
            if let Some(s) = v.get(key).and_then(|x| x.as_str()) {
                let trimmed = s.trim();
                if !trimmed.is_empty() {
                    let short = truncate_str(trimmed, 34);
                    return format!("{}: {}", clean_name, short);
                }
            }
        }
    }
    truncate_str(&clean_name, 38)
}

pub fn truncate_str(s: &str, max_chars: usize) -> String {
    let single_line = s.replace('\n', " ");
    let mut chars = single_line.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{}...", collected)
    } else {
        collected
    }
}

pub const CLI_ENV_OVERRIDES: &[(&str, &str)] = &[("GIT_OPTIONAL_LOCKS", "0")];

pub fn apply_cli_env_overrides(cmd: &mut std::process::Command) {
    cmd.envs(CLI_ENV_OVERRIDES.iter().copied());
}

/// Removes inherited host-IDE agent-hook environment variables (e.g. when Agent Lab
/// is launched from an Orca terminal) so child CLI turns do not fire the host IDE's
/// status hooks or desktop notifications.
pub fn strip_host_hook_env(cmd: &mut tokio::process::Command) {
    for key in host_hook_env_keys() {
        cmd.env_remove(&key);
    }
}

/// Names of the inherited host-IDE hook variables that child CLIs must not see.
/// Shared by the headless turn runners and the interactive terminal.
pub fn host_hook_env_keys() -> Vec<std::ffi::OsString> {
    let mut keys = Vec::new();
    for (key, val) in std::env::vars_os() {
        let key_str = key.to_string_lossy();
        let is_host_hook = key_str.starts_with("ORCA_")
            || key_str == "ANTIGRAVITY_SOURCE_METADATA"
            || (key_str == "CLAUDE_CODE_PLUGIN_DIRS"
                && val.to_string_lossy().to_lowercase().contains("orca"));
        if is_host_hook {
            keys.push(key);
        }
    }
    keys
}

/// How long a discovery command (`agy usage`, `claude mcp list`, ...) may run.
pub const DISCOVERY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// Runs a short discovery command and captures its output. Returns `None` if it
/// cannot start, fails to run, or exceeds `limit`; the process is killed on
/// timeout so a hung CLI cannot pile up with every discovery poll.
pub async fn run_discovery_command(
    program: &str,
    args: &[&str],
    limit: std::time::Duration,
) -> Option<std::process::Output> {
    let mut cmd = tokio::process::Command::new(program);
    apply_cli_env_overrides(cmd.as_std_mut());
    cmd.args(args).kill_on_drop(true);
    tokio::time::timeout(limit, cmd.output()).await.ok()?.ok()
}

/// Reads one `\n`-terminated line, replacing invalid UTF-8 instead of failing.
///
/// `lines()` turns a single non-UTF-8 byte into a read error and stops draining
/// the pipe, which can leave the child blocked on a full pipe. `buf` carries any
/// partial line across calls, so the future is safe to drop (e.g. in `select!`).
/// Returns `Ok(None)` at end of stream.
pub async fn read_line_lossy<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    buf: &mut Vec<u8>,
) -> std::io::Result<Option<String>> {
    let n = reader.read_until(b'\n', buf).await?;
    if n == 0 && buf.is_empty() {
        return Ok(None);
    }
    let line = String::from_utf8_lossy(buf).into_owned();
    buf.clear();
    Ok(Some(line))
}

/// Parses a single NDJSON output line from either `claude --output-format stream-json`
/// or `agy --output-format stream-json`.
pub fn parse_stream_json_line(line: &str) -> Vec<ParsedStreamItem> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
        return Vec::new();
    };

    let mut items = Vec::new();

    // Capture session / conversation ID if present at top level
    let top_sid = v
        .get("session_id")
        .or_else(|| v.get("conversation_id"))
        .and_then(|x| x.as_str())
        .filter(|s| !s.is_empty());
    if let Some(sid) = top_sid {
        items.push(ParsedStreamItem::SessionId(sid.to_string()));
    }

    // Handle `agy --output-format stream-json` event envelopes:
    // {"event":"init","conversation_id":"...","init":{...}}
    // {"event":"step_update","step_update":{...}}
    // {"event":"result","result":{...}}
    if let Some(event_kind) = v.get("event").and_then(|x| x.as_str()) {
        match event_kind {
            "init" => {
                // conversation_id already captured above; forward any command list if present.
                let target = v.get("init").filter(|o| o.is_object()).unwrap_or(&v);
                let commands = crate::runtime::slash::commands_from_init(target);
                if !commands.is_empty() {
                    items.push(ParsedStreamItem::SlashCommands(commands));
                }
            }
            "step_update" => {
                if let Some(su) = v.get("step_update") {
                    parse_agy_step_update(su, top_sid.is_some(), &mut items);
                }
            }
            "result" => {
                let target = v.get("result").filter(|r| r.is_object()).unwrap_or(&v);
                items.push(parse_result_object(target));
            }
            "error" => {
                let msg = v
                    .get("error")
                    .and_then(|e| e.get("message").or(Some(e)))
                    .and_then(|x| x.as_str())
                    .or_else(|| v.get("message").and_then(|x| x.as_str()))
                    .unwrap_or("Unknown CLI error")
                    .to_string();
                if looks_like_permission_block(&msg) {
                    items.push(ParsedStreamItem::PermissionBlocked(msg.clone()));
                }
                items.push(ParsedStreamItem::FinalResult {
                    text: None,
                    session_id: None,
                    usage: TurnUsage::default(),
                    duration_secs: 0.0,
                    is_error: true,
                    error_msg: Some(msg),
                });
            }
            _ => {}
        }
        return items;
    }

    let msg_type = v.get("type").and_then(|x| x.as_str()).unwrap_or("");

    match msg_type {
        "system" => {
            // Init message: session_id already captured above.
            if v.get("subtype").and_then(|x| x.as_str()) == Some("init") {
                let commands = crate::runtime::slash::commands_from_init(&v);
                if !commands.is_empty() {
                    items.push(ParsedStreamItem::SlashCommands(commands));
                }
                let found = crate::runtime::capabilities::catalog_from_init(&v);
                if !found.is_empty() {
                    items.push(ParsedStreamItem::Capabilities(found));
                }
            }
        }
        "stream_event" => {
            if let Some(ev) = v.get("event") {
                parse_inner_stream_event(ev, &mut items);
            }
        }
        "content_block_delta" | "message_delta" => {
            parse_inner_stream_event(&v, &mut items);
        }
        "assistant" | "message" => {
            // Track per-call context size from the assistant message's usage
            // (`result.usage` sums the entire loop and would overstate it).
            let call_usage = v
                .get("message")
                .and_then(|m| m.get("usage"))
                .or_else(|| v.get("usage"));
            let ctx = call_context_tokens(call_usage);
            if ctx > 0 {
                items.push(ParsedStreamItem::ContextTokens(ctx));
            }

            // Claude / Agy assistant block containing text and/or tool_use blocks
            let content_arr = v
                .get("message")
                .and_then(|m| m.get("content"))
                .or_else(|| v.get("content"))
                .and_then(|c| c.as_array());

            if let Some(blocks) = content_arr {
                let mut text_acc = String::new();
                for block in blocks {
                    let btype = block.get("type").and_then(|x| x.as_str()).unwrap_or("");
                    match btype {
                        "text" => {
                            if let Some(t) = block.get("text").and_then(|x| x.as_str()) {
                                text_acc.push_str(t);
                            }
                        }
                        "tool_use" | "tool_call" => {
                            let id = block
                                .get("id")
                                .and_then(|x| x.as_str())
                                .unwrap_or("call")
                                .to_string();
                            let name = block
                                .get("name")
                                .and_then(|x| x.as_str())
                                .unwrap_or("tool")
                                .to_string();
                            let args = block.get("input").or_else(|| block.get("args")).cloned();
                            items.push(ParsedStreamItem::ToolUse { id, name, args });
                        }
                        _ => {}
                    }
                }
                if !text_acc.is_empty() {
                    items.push(ParsedStreamItem::FullAssistantText(text_acc));
                }
            } else if let Some(text) = v
                .get("delta")
                .or_else(|| v.get("text"))
                .or_else(|| v.get("content"))
                .and_then(|x| x.as_str())
            {
                if !text.is_empty() {
                    items.push(ParsedStreamItem::TextDelta(text.to_string()));
                }
            }
        }
        "user" => {
            let is_async_launch = v.get("tool_use_result").is_some_and(|tur| {
                tur.get("isAsync")
                    .and_then(|x| x.as_bool())
                    .unwrap_or(false)
                    || tur.get("status").and_then(|x| x.as_str()) == Some("async_launched")
            });
            // Tool results arrive inside user content arrays in Claude stream-json
            if let Some(blocks) = v
                .get("message")
                .and_then(|m| m.get("content"))
                .or_else(|| v.get("content"))
                .and_then(|c| c.as_array())
            {
                for block in blocks {
                    if block.get("type").and_then(|x| x.as_str()) == Some("tool_result") {
                        let id = block
                            .get("tool_use_id")
                            .and_then(|x| x.as_str())
                            .unwrap_or("call")
                            .to_string();
                        let is_err = block
                            .get("is_error")
                            .and_then(|x| x.as_bool())
                            .unwrap_or(false);
                        let summary = extract_tool_result_text(block.get("content"));
                        if is_err && looks_like_permission_block(&summary) {
                            items.push(ParsedStreamItem::PermissionBlocked(summary.clone()));
                        }
                        if is_async_launch && !is_err && id != "call" {
                            items.push(ParsedStreamItem::SubAgentBackgrounded(id.clone()));
                        }
                        items.push(ParsedStreamItem::ToolResult {
                            id,
                            ok: !is_err,
                            summary,
                        });
                    }
                }
            }
        }
        "tool_use" | "tool_call" => {
            let id = v
                .get("id")
                .or_else(|| v.get("call_id"))
                .and_then(|x| x.as_str())
                .unwrap_or("call")
                .to_string();
            let name = v
                .get("name")
                .or_else(|| v.get("tool_name"))
                .and_then(|x| x.as_str())
                .unwrap_or("tool")
                .to_string();
            let args = v
                .get("input")
                .or_else(|| v.get("args"))
                .or_else(|| v.get("arguments"))
                .cloned();
            items.push(ParsedStreamItem::ToolUse { id, name, args });
        }
        "tool_result" => {
            let id = v
                .get("tool_use_id")
                .or_else(|| v.get("call_id"))
                .or_else(|| v.get("id"))
                .and_then(|x| x.as_str())
                .unwrap_or("call")
                .to_string();
            let is_err = v.get("is_error").and_then(|x| x.as_bool()).unwrap_or(false)
                || v.get("status").and_then(|x| x.as_str()) == Some("error");
            let summary = extract_tool_result_text(v.get("output").or_else(|| v.get("content")));
            if is_err && looks_like_permission_block(&summary) {
                items.push(ParsedStreamItem::PermissionBlocked(summary.clone()));
            }
            items.push(ParsedStreamItem::ToolResult {
                id,
                ok: !is_err,
                summary,
            });
        }
        "text_delta" | "content_delta" | "delta" => {
            if let Some(text) = v
                .get("delta")
                .or_else(|| v.get("text"))
                .and_then(|x| x.as_str())
            {
                if !text.is_empty() {
                    items.push(ParsedStreamItem::TextDelta(text.to_string()));
                }
            }
        }
        "result" => {
            items.push(parse_result_object(&v));
        }
        "rate_limit_event" => {
            items.extend(
                parse_rate_limit_event(&v)
                    .into_iter()
                    .map(ParsedStreamItem::RateLimit),
            );
        }
        "error" => {
            let msg = v
                .get("error")
                .and_then(|e| e.get("message").or(Some(e)))
                .and_then(|x| x.as_str())
                .or_else(|| v.get("message").and_then(|x| x.as_str()))
                .unwrap_or("Unknown CLI error")
                .to_string();
            if looks_like_permission_block(&msg) {
                items.push(ParsedStreamItem::PermissionBlocked(msg.clone()));
            }
            items.push(ParsedStreamItem::FinalResult {
                text: None,
                session_id: None,
                usage: TurnUsage::default(),
                duration_secs: 0.0,
                is_error: true,
                error_msg: Some(msg),
            });
        }
        _ => {
            // Handle agy final JSON envelope without a "type" field:
            // {"conversation_id":"...","status":"SUCCESS","response":"...","duration_seconds":1.2,"usage":{...}}
            if v.get("response").is_some() || v.get("status").is_some() {
                items.push(parse_result_object(&v));
            }
        }
    }

    items
}

fn parse_agy_step_update(su: &Value, has_top_sid: bool, items: &mut Vec<ParsedStreamItem>) {
    if !has_top_sid {
        if let Some(sid) = su
            .get("conversation_id")
            .and_then(|x| x.as_str())
            .filter(|s| !s.is_empty())
        {
            items.push(ParsedStreamItem::SessionId(sid.to_string()));
        }
    }

    let step_type = su.get("step_type").and_then(|x| x.as_str()).unwrap_or("");
    let state = su.get("state").and_then(|x| x.as_str()).unwrap_or("");

    if state == "DONE" {
        let ctx = call_context_tokens(su.get("usage"));
        if ctx > 0 {
            items.push(ParsedStreamItem::ContextTokens(ctx));
        }
    }

    if let Some(entries) = su
        .get("subagent_info")
        .and_then(|si| si.get("subagents"))
        .and_then(|a| a.as_array())
    {
        if !entries.is_empty() {
            let id = su
                .get("step_index")
                .and_then(|x| x.as_u64())
                .map(|idx| format!("step-{idx}"))
                .unwrap_or_else(|| "call".to_string());
            let spawns = entries
                .iter()
                .enumerate()
                .map(|(index, entry)| {
                    let kind = entry
                        .get("type_name")
                        .and_then(|x| x.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("")
                        .to_string();
                    let label = entry
                        .get("role")
                        .and_then(|x| x.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .or_else(|| (!kind.is_empty()).then_some(kind.as_str()))
                        .unwrap_or("sub-agent")
                        .to_string();
                    SubAgentSpawn {
                        key: format!("{id}:{index}"),
                        label,
                        kind,
                        background: true,
                    }
                })
                .collect();
            items.push(ParsedStreamItem::SubAgents { id, spawns });
        }
    }

    match step_type {
        "agent_response" => {
            if let Some(delta) = su.get("text_delta").and_then(|x| x.as_str()) {
                if !delta.is_empty() {
                    items.push(ParsedStreamItem::TextDelta(delta.to_string()));
                }
            }
        }
        "tool" => {
            let id = su
                .get("step_index")
                .and_then(|x| x.as_u64())
                .map(|idx| format!("step-{idx}"))
                .unwrap_or_else(|| "call".to_string());
            let tool_info = su.get("tool_info");
            let name = su
                .get("tool_name")
                .or_else(|| tool_info.and_then(|ti| ti.get("name")))
                .and_then(|x| x.as_str())
                .unwrap_or("tool")
                .to_string();
            let args = tool_info
                .and_then(|ti| {
                    ti.get("parameters")
                        .or_else(|| ti.get("args"))
                        .or_else(|| ti.get("input"))
                })
                .cloned();

            match state {
                "ACTIVE" | "RUNNING" | "PENDING" => {
                    items.push(ParsedStreamItem::ToolUse { id, name, args });
                }
                "DONE" | "COMPLETED" | "ERROR" | "FAILED" | "CANCELLED" => {
                    let is_err = matches!(state, "ERROR" | "FAILED" | "CANCELLED")
                        || tool_info
                            .and_then(|ti| ti.get("is_error"))
                            .and_then(|x| x.as_bool())
                            .unwrap_or(false)
                        || tool_info.and_then(|ti| ti.get("error")).is_some();
                    let summary = extract_tool_result_text(tool_info.and_then(|ti| {
                        ti.get("error")
                            .or_else(|| ti.get("output"))
                            .or_else(|| ti.get("result"))
                    }));
                    if is_err && looks_like_permission_block(&summary) {
                        items.push(ParsedStreamItem::PermissionBlocked(summary.clone()));
                    }
                    items.push(ParsedStreamItem::ToolResult {
                        id,
                        ok: !is_err,
                        summary,
                    });
                }
                _ => {}
            }
        }
        _ => {}
    }
}

fn parse_inner_stream_event(ev: &Value, items: &mut Vec<ParsedStreamItem>) {
    let etype = ev.get("type").and_then(|x| x.as_str()).unwrap_or("");
    match etype {
        "content_block_delta" => {
            if let Some(delta) = ev.get("delta") {
                if delta.get("type").and_then(|x| x.as_str()) == Some("text_delta") {
                    if let Some(text) = delta.get("text").and_then(|x| x.as_str()) {
                        if !text.is_empty() {
                            items.push(ParsedStreamItem::TextDelta(text.to_string()));
                        }
                    }
                }
            }
        }
        "content_block_start" => {
            if let Some(cb) = ev.get("content_block") {
                if cb.get("type").and_then(|x| x.as_str()) == Some("tool_use") {
                    let id = cb
                        .get("id")
                        .and_then(|x| x.as_str())
                        .unwrap_or("call")
                        .to_string();
                    let name = cb
                        .get("name")
                        .and_then(|x| x.as_str())
                        .unwrap_or("tool")
                        .to_string();
                    let args = cb.get("input").cloned();
                    items.push(ParsedStreamItem::ToolUse { id, name, args });
                }
            }
        }
        _ => {}
    }
}

fn parse_result_object(v: &Value) -> ParsedStreamItem {
    let text = v
        .get("result")
        .or_else(|| v.get("response"))
        .and_then(|x| x.as_str())
        .map(|s| s.to_string());
    let session_id = v
        .get("session_id")
        .or_else(|| v.get("conversation_id"))
        .and_then(|x| x.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());
    let is_error = v.get("is_error").and_then(|x| x.as_bool()).unwrap_or(false)
        || matches!(
            v.get("subtype").and_then(|x| x.as_str()),
            Some("error" | "error_during_execution" | "error_max_turns")
        )
        || matches!(
            v.get("status").and_then(|x| x.as_str()),
            Some("ERROR" | "FAILED" | "CANCELLED")
        );

    let duration_secs = v
        .get("duration_seconds")
        .and_then(|x| x.as_f64())
        .or_else(|| {
            v.get("duration_ms")
                .and_then(|x| x.as_f64())
                .map(|ms| ms / 1000.0)
        })
        .unwrap_or(0.0);

    let usage = parse_usage_obj(v.get("usage"));
    let error_msg = if is_error {
        v.get("error")
            .and_then(|x| x.as_str())
            .map(|s| s.to_string())
            .or_else(|| text.clone())
            .or_else(|| Some("Agent turn failed".to_string()))
    } else {
        None
    };

    ParsedStreamItem::FinalResult {
        text,
        session_id,
        usage,
        duration_secs,
        is_error,
        error_msg,
    }
}

fn call_context_tokens(u: Option<&Value>) -> u64 {
    let Some(u) = u else {
        return 0;
    };
    let input = u.get("input_tokens").and_then(|x| x.as_u64()).unwrap_or(0);
    let cache_read = u
        .get("cache_read_tokens")
        .or_else(|| u.get("cache_read_input_tokens"))
        .and_then(|x| x.as_u64())
        .unwrap_or(0);
    let cache_create = u
        .get("cache_creation_tokens")
        .or_else(|| u.get("cache_creation_input_tokens"))
        .and_then(|x| x.as_u64())
        .unwrap_or(0);
    input
        .saturating_add(cache_read)
        .saturating_add(cache_create)
}

fn parse_usage_obj(u: Option<&Value>) -> TurnUsage {
    let Some(u) = u else {
        return TurnUsage::default();
    };
    let input_tokens = u.get("input_tokens").and_then(|x| x.as_u64()).unwrap_or(0);
    let output_tokens = u.get("output_tokens").and_then(|x| x.as_u64()).unwrap_or(0);
    let thinking_tokens = u
        .get("thinking_tokens")
        .and_then(|x| x.as_u64())
        .unwrap_or(0);
    let cache_read_tokens = u
        .get("cache_read_tokens")
        .or_else(|| u.get("cache_read_input_tokens"))
        .and_then(|x| x.as_u64())
        .unwrap_or(0);
    let cache_creation_tokens = u
        .get("cache_creation_tokens")
        .or_else(|| u.get("cache_creation_input_tokens"))
        .and_then(|x| x.as_u64())
        .unwrap_or(0);
    let total_tokens = u
        .get("total_tokens")
        .and_then(|x| x.as_u64())
        .unwrap_or_else(|| {
            input_tokens
                .saturating_add(output_tokens)
                .saturating_add(thinking_tokens)
        });

    TurnUsage {
        input_tokens,
        output_tokens,
        thinking_tokens,
        cache_read_tokens,
        cache_creation_tokens,
        context_tokens: 0,
        total_tokens,
        tool_calls: 0,
    }
}

fn extract_tool_result_text(v: Option<&Value>) -> String {
    let Some(v) = v else {
        return String::new();
    };
    if let Some(s) = v.as_str() {
        return truncate_str(s, 160);
    }
    if let Some(arr) = v.as_array() {
        for item in arr {
            if let Some(t) = item.get("text").and_then(|x| x.as_str()) {
                return truncate_str(t, 160);
            }
        }
    }
    truncate_str(&v.to_string(), 160)
}

pub fn looks_like_permission_block(text: &str) -> bool {
    let l = text.to_lowercase();
    l.contains("permission")
        && (l.contains("denied")
            || l.contains("not allowed")
            || l.contains("requires approval")
            || l.contains("blocked"))
}

pub fn is_expected_agy_mcp_deny(text: &str, denied_servers: &BTreeSet<String>) -> bool {
    if denied_servers.is_empty() {
        return false;
    }
    let mut remainder = text.to_lowercase();
    let mut matched = false;
    for server in denied_servers {
        let server_lower = server.to_lowercase();
        let deny_pat = format!("permission denied for mcp({server_lower}/");
        if remainder.contains(&deny_pat) {
            matched = true;
            remainder = remainder.replace(&deny_pat, "");
        }
        let check_pat = format!("permission check failed for mcp \"{server_lower}/");
        if remainder.contains(&check_pat) {
            remainder = remainder.replace(&check_pat, "");
        }
    }
    matched && !looks_like_permission_block(&remainder)
}

/// Claude CLI >= 2.1 reports every window under `unifiedWindows` and omits the
/// top-level `utilization` unless a single window is in a warning state. Read
/// `unifiedWindows` first; fall back to the legacy single-window shape.
fn parse_rate_limit_event(v: &Value) -> Vec<ClaudeRateLimitWindow> {
    let Some(info) = v.get("rate_limit_info").or_else(|| v.get("rateLimitInfo")) else {
        return Vec::new();
    };

    let unified: Vec<ClaudeRateLimitWindow> = info
        .get("unifiedWindows")
        .or_else(|| info.get("unified_windows"))
        .and_then(|w| w.as_object())
        .map(|windows| {
            windows
                .iter()
                .filter_map(|(name, win)| parse_rate_limit_window(name, win))
                .collect()
        })
        .unwrap_or_default();
    if !unified.is_empty() {
        return unified;
    }

    let window = info
        .get("rateLimitType")
        .or_else(|| info.get("rate_limit_type"))
        .or_else(|| info.get("kind"))
        .and_then(|x| x.as_str())
        .unwrap_or("five_hour");
    parse_rate_limit_window(window, info).into_iter().collect()
}

fn parse_rate_limit_window(window: &str, info: &Value) -> Option<ClaudeRateLimitWindow> {
    let window = window.to_string();

    let raw_util = info
        .get("utilization")
        .and_then(|x| x.as_f64())
        .or_else(|| {
            info.get("percentUsed")
                .or_else(|| info.get("percent_used"))
                .and_then(|x| x.as_f64())
                .map(|p| p / 100.0)
        })?;
    if !raw_util.is_finite() {
        return None;
    }
    let utilization = if raw_util > 1.0 {
        (raw_util / 100.0).clamp(0.0, 1.0)
    } else {
        raw_util.clamp(0.0, 1.0)
    };

    let resets_at = info
        .get("resetsAt")
        .or_else(|| info.get("resets_at"))
        .and_then(parse_flex_timestamp);

    let status = info
        .get("status")
        .and_then(|x| x.as_str())
        .unwrap_or("allowed")
        .to_string();

    Some(ClaudeRateLimitWindow {
        window,
        utilization,
        resets_at,
        status,
    })
}

fn parse_flex_timestamp(v: &Value) -> Option<DateTime<Utc>> {
    if let Some(s) = v.as_str() {
        return DateTime::parse_from_rfc3339(s)
            .ok()
            .map(|dt| dt.with_timezone(&Utc));
    }
    if let Some(n) = v.as_i64() {
        if n > 10_000_000_000 {
            return Utc.timestamp_millis_opt(n).single();
        }
        return Utc.timestamp_opt(n, 0).single();
    }
    if let Some(f) = v.as_f64() {
        if f.is_finite() && f > 0.0 {
            let secs = if f > 10_000_000_000.0 {
                (f / 1000.0) as i64
            } else {
                f as i64
            };
            return Utc.timestamp_opt(secs, 0).single();
        }
    }
    None
}

// --- Discovery Parsers ---

pub fn parse_agy_usage_json(raw: &str) -> Result<AgyQuotaSnapshot, String> {
    let trimmed = raw.trim();
    let v: Value = match serde_json::from_str(trimmed) {
        Ok(val) => val,
        Err(first_err) => {
            // Tolerate any non-JSON prefix/banner lines emitted before the JSON payload
            trimmed
                .lines()
                .rev()
                .find_map(|line| {
                    let l = line.trim();
                    if l.starts_with('{') {
                        serde_json::from_str::<Value>(l).ok()
                    } else {
                        None
                    }
                })
                .ok_or_else(|| first_err.to_string())?
        }
    };
    let groups_val = v
        .get("command")
        .and_then(|c| c.get("data"))
        .and_then(|d| d.get("groups"))
        .and_then(|g| g.as_array())
        .ok_or_else(|| "Missing command.data.groups in agy usage JSON".to_string())?;

    let mut groups = Vec::new();
    for g in groups_val {
        let name = g
            .get("name")
            .and_then(|x| x.as_str())
            .unwrap_or("Group")
            .to_string();
        let description = g
            .get("description")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let mut buckets = Vec::new();
        if let Some(b_arr) = g.get("buckets").and_then(|x| x.as_array()) {
            for b in b_arr {
                let raw_frac = b
                    .get("remaining_fraction")
                    .and_then(|x| x.as_f64())
                    .unwrap_or(0.0);
                let remaining_fraction = if raw_frac.is_finite() {
                    raw_frac.clamp(0.0, 1.0)
                } else {
                    0.0
                };
                buckets.push(QuotaBucket {
                    id: b
                        .get("id")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string(),
                    name: b
                        .get("name")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string(),
                    window: b
                        .get("window")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string(),
                    remaining_fraction,
                    reset_time: b
                        .get("reset_time")
                        .and_then(|x| x.as_str())
                        .map(|s| s.to_string()),
                    description: b
                        .get("description")
                        .and_then(|x| x.as_str())
                        .map(|s| s.to_string()),
                });
            }
        }
        groups.push(QuotaGroup {
            name,
            description,
            buckets,
        });
    }

    Ok(AgyQuotaSnapshot {
        fetched_at: Utc::now(),
        groups,
    })
}

pub fn parse_agy_models_output(raw: &str) -> Vec<ModelOption> {
    let mut models = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("Fetching") {
            continue;
        }
        if let Some((id, label)) = trimmed.split_once('\t') {
            models.push(ModelOption {
                id: id.trim().to_string(),
                label: label.trim().to_string(),
                provider: Provider::Agy,
            });
        }
    }
    models
}

fn split_table_columns(line: &str) -> Vec<&str> {
    let mut cols = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let start = i;
        while i < bytes.len() {
            if bytes[i] == b'\t' {
                break;
            }
            if bytes[i] == b' ' && i + 1 < bytes.len() && bytes[i + 1] == b' ' {
                break;
            }
            i += 1;
        }
        cols.push(line[start..i].trim());
    }
    cols
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgyMcpListParseResult {
    pub mcps: Vec<DiscoveredMcp>,
    pub skipped_line_numbers: Vec<usize>,
    pub unrecognized_output: bool,
    pub line_count: usize,
}

pub fn parse_agy_mcp_list_detailed(raw: &str) -> AgyMcpListParseResult {
    let mut mcps = Vec::new();
    let mut in_table = false;
    let mut saw_row = false;
    let mut skipped_line_numbers = Vec::new();
    for (idx, line) in raw.lines().enumerate() {
        let line_no = idx + 1;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            if saw_row {
                in_table = false;
            }
            continue;
        }
        let words: Vec<&str> = trimmed.split_whitespace().collect();
        if words.len() >= 3
            && words[0].eq_ignore_ascii_case("NAME")
            && words[1].eq_ignore_ascii_case("TYPE")
            && words[2].eq_ignore_ascii_case("STATUS")
        {
            in_table = true;
            saw_row = false;
            continue;
        }
        if !in_table || trimmed.starts_with("---") {
            continue;
        }
        let cols = split_table_columns(trimmed);
        if cols.len() < 3 {
            skipped_line_numbers.push(line_no);
            continue;
        }
        let name = cols[0];
        let transport = cols[1];
        let status_raw = cols[2];
        if name.ends_with(':')
            || !crate::model::is_valid_agy_mcp_server_name(name)
            || transport.chars().any(char::is_whitespace)
            || status_raw.chars().any(char::is_whitespace)
        {
            skipped_line_numbers.push(line_no);
            continue;
        }
        let status = match status_raw.to_lowercase().as_str() {
            "enabled" | "connected" => McpStatus::Connected,
            "disabled" => McpStatus::Disabled,
            _ => McpStatus::Unknown,
        };
        let endpoint = if cols.len() > 3 {
            cols[3..].join(" ")
        } else {
            String::new()
        };
        saw_row = true;
        mcps.push(DiscoveredMcp {
            name: name.to_string(),
            provider: Provider::Agy,
            transport: transport.to_string(),
            status,
            endpoint,
        });
    }
    let trimmed_raw = raw.trim();
    let line_count = if trimmed_raw.is_empty() {
        0
    } else {
        trimmed_raw.lines().count()
    };
    let unrecognized_output = skipped_line_numbers.is_empty()
        && mcps.is_empty()
        && !trimmed_raw.is_empty()
        && !trimmed_raw.to_ascii_lowercase().starts_with("no mcp");
    AgyMcpListParseResult {
        mcps,
        skipped_line_numbers,
        unrecognized_output,
        line_count,
    }
}

pub fn parse_agy_mcp_list(raw: &str) -> Vec<DiscoveredMcp> {
    let parsed = parse_agy_mcp_list_detailed(raw);
    if !parsed.skipped_line_numbers.is_empty() {
        tracing::warn!(
            skipped = parsed.skipped_line_numbers.len(),
            lines = ?parsed.skipped_line_numbers,
            "Skipped unparseable row(s) in `agy mcp list` output"
        );
    } else if parsed.unrecognized_output {
        tracing::warn!(
            lines = parsed.line_count,
            "Could not parse non-empty `agy mcp list` output"
        );
    }
    parsed.mcps
}

pub fn parse_claude_mcp_list(raw: &str) -> Vec<DiscoveredMcp> {
    let mut mcps = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("Checking MCP") {
            continue;
        }
        // Format: "name: endpoint - ✔ Connected" or "name: endpoint - ! Needs authentication"
        let Some((name_part, rest)) = trimmed.split_once(':') else {
            continue;
        };
        let name = name_part.trim().to_string();
        if name.is_empty() {
            continue;
        }
        let (endpoint_part, status_part) = rest.rsplit_once(" - ").unwrap_or((rest, ""));
        let endpoint = endpoint_part.trim().to_string();
        let status_lower = status_part.to_lowercase();
        let status = if status_lower.contains("connected") || status_part.contains('✔') {
            McpStatus::Connected
        } else if status_lower.contains("auth") || status_lower.contains("pending") {
            McpStatus::NeedsAuth
        } else if status_lower.contains("disabled") || status_lower.contains("failed") {
            McpStatus::Disabled
        } else {
            McpStatus::Unknown
        };
        let transport = if endpoint.starts_with("http://")
            || endpoint.starts_with("https://")
            || endpoint.contains("(HTTP)")
        {
            "http".to_string()
        } else {
            "stdio".to_string()
        };

        mcps.push(DiscoveredMcp {
            name,
            provider: Provider::Claude,
            transport,
            status,
            endpoint,
        });
    }
    mcps
}

pub fn parse_claude_stats_json_as_of(
    raw: &str,
    today: NaiveDate,
) -> Result<ClaudeUsageSnapshot, String> {
    let v: Value = serde_json::from_str(raw.trim()).map_err(|e| e.to_string())?;
    let last_computed_date = v
        .get("lastComputedDate")
        .and_then(|x| x.as_str())
        .map(|s| s.to_string());

    let cutoff = today - Duration::days(6);
    let mut recent_days = Vec::new();
    if let Some(arr) = v.get("dailyActivity").and_then(|x| x.as_array()) {
        for item in arr {
            let date_str = item.get("date").and_then(|x| x.as_str()).unwrap_or("");
            let Ok(parsed_date) = NaiveDate::parse_from_str(date_str, "%Y-%m-%d") else {
                continue;
            };
            if parsed_date < cutoff || parsed_date > today {
                continue;
            }
            recent_days.push(ClaudeDailyActivity {
                date: date_str.to_string(),
                message_count: item
                    .get("messageCount")
                    .and_then(|x| x.as_u64())
                    .unwrap_or(0),
                session_count: item
                    .get("sessionCount")
                    .and_then(|x| x.as_u64())
                    .unwrap_or(0),
                tool_call_count: item
                    .get("toolCallCount")
                    .and_then(|x| x.as_u64())
                    .unwrap_or(0),
            });
        }
    }

    recent_days.sort_by(|a, b| a.date.cmp(&b.date));

    let today_str = today.format("%Y-%m-%d").to_string();
    let today_entry = recent_days.iter().find(|d| d.date == today_str);
    let total_messages_7d: u64 = recent_days.iter().map(|d| d.message_count).sum();
    let total_sessions_7d: u64 = recent_days.iter().map(|d| d.session_count).sum();
    let total_tool_calls_7d: u64 = recent_days.iter().map(|d| d.tool_call_count).sum();
    let latest = recent_days.last();

    Ok(ClaudeUsageSnapshot {
        fetched_at: Utc::now(),
        source: "stats-cache.json".to_string(),
        last_computed_date,
        prompts_today: today_entry.map(|d| d.message_count).unwrap_or(0),
        sessions_today: today_entry.map(|d| d.session_count).unwrap_or(0),
        prompts_7d: total_messages_7d,
        sessions_7d: total_sessions_7d,
        latest_messages: latest.map(|d| d.message_count).unwrap_or(0),
        latest_sessions: latest.map(|d| d.session_count).unwrap_or(0),
        latest_tool_calls: latest.map(|d| d.tool_call_count).unwrap_or(0),
        total_messages_7d,
        total_tool_calls_7d,
        recent_days,
        rate_limits: Vec::new(),
    })
}

/// Parses Claude Code's real-time `~/.claude/history.jsonl` to compute accurate
/// local prompt and session counts for today and the exact last 7 calendar days.
pub fn parse_claude_history_jsonl_as_of(
    raw: &str,
    today: NaiveDate,
    use_utc_dates: bool,
) -> ClaudeUsageSnapshot {
    let cutoff = today - Duration::days(6);
    let mut per_day_prompts: BTreeMap<NaiveDate, u64> = BTreeMap::new();
    let mut per_day_sessions: BTreeMap<NaiveDate, HashSet<String>> = BTreeMap::new();
    let mut all_7d_sessions: HashSet<String> = HashSet::new();

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let Some(ts_ms) = v.get("timestamp").and_then(|x| x.as_i64()) else {
            continue;
        };
        let Some(dt_utc) = Utc.timestamp_millis_opt(ts_ms).single() else {
            continue;
        };
        let date = if use_utc_dates {
            dt_utc.date_naive()
        } else {
            dt_utc.with_timezone(&Local).date_naive()
        };
        if date < cutoff || date > today {
            continue;
        }
        *per_day_prompts.entry(date).or_insert(0) += 1;
        if let Some(sid) = v
            .get("sessionId")
            .and_then(|x| x.as_str())
            .filter(|s| !s.is_empty())
        {
            per_day_sessions
                .entry(date)
                .or_default()
                .insert(sid.to_string());
            all_7d_sessions.insert(sid.to_string());
        }
    }

    let mut recent_days = Vec::new();
    for (date, count) in &per_day_prompts {
        let sess_cnt = per_day_sessions
            .get(date)
            .map(|s| s.len() as u64)
            .unwrap_or(0);
        recent_days.push(ClaudeDailyActivity {
            date: date.format("%Y-%m-%d").to_string(),
            message_count: *count,
            session_count: sess_cnt,
            tool_call_count: 0,
        });
    }

    let prompts_today = per_day_prompts.get(&today).copied().unwrap_or(0);
    let sessions_today = per_day_sessions
        .get(&today)
        .map(|s| s.len() as u64)
        .unwrap_or(0);
    let prompts_7d: u64 = per_day_prompts.values().sum();
    let sessions_7d = all_7d_sessions.len() as u64;
    let latest = recent_days.last();

    ClaudeUsageSnapshot {
        fetched_at: Utc::now(),
        source: "history.jsonl".to_string(),
        last_computed_date: Some(today.format("%Y-%m-%d").to_string()),
        prompts_today,
        sessions_today,
        prompts_7d,
        sessions_7d,
        latest_messages: latest.map(|d| d.message_count).unwrap_or(0),
        latest_sessions: latest.map(|d| d.session_count).unwrap_or(0),
        latest_tool_calls: 0,
        total_messages_7d: prompts_7d,
        total_tool_calls_7d: 0,
        recent_days,
        rate_limits: Vec::new(),
    }
}
