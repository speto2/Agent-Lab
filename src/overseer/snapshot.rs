//! Compact text snapshots of the environment, prepended to overseer turns.

use std::collections::HashMap;
use std::fmt::Write;
use uuid::Uuid;

use crate::model::{
    find_preset_by_id, AgentConfig, AgentStatus, BehaviorPreset, ChatMessage, Lab, LabLink,
    MessageRole, PresetKind, Workflow,
};

/// Upper bound of one snapshot in bytes, truncation marker included.
pub const SNAPSHOT_MAX_BYTES: usize = 8 * 1024;
/// Appended when a snapshot was cut to fit [`SNAPSHOT_MAX_BYTES`].
pub const TRUNCATION_MARKER: &str = "\n[snapshot truncated]";
/// Longest memory excerpt (from the end of the file) put into a snapshot.
const MEMORY_MAX_BYTES: usize = 2 * 1024;
const LAST_MESSAGE_CHARS: usize = 160;

/// Read-only view of the app state a snapshot is built from.
pub struct SnapshotInput<'a> {
    pub labs: &'a [Lab],
    pub agents: &'a [AgentConfig],
    pub statuses: &'a HashMap<Uuid, AgentStatus>,
    pub links: &'a [LabLink],
    pub workflows: &'a [Workflow],
    pub messages: &'a HashMap<Uuid, Vec<ChatMessage>>,
    pub scheduler_enabled: bool,
    pub theme_name: &'a str,
    pub auto_watch_default: bool,
    /// User-created Role & Personality presets for resolving labels.
    pub custom_presets: &'a [BehaviorPreset],
    /// The overseer's memory file content (EO: `memory.md`; LO: its Lab note file).
    pub memory: &'a str,
}

fn on_off(v: bool) -> &'static str {
    if v {
        "on"
    } else {
        "off"
    }
}

fn status_text(input: &SnapshotInput<'_>, id: Uuid) -> String {
    match input.statuses.get(&id) {
        None | Some(AgentStatus::Idle) => "Idle".to_string(),
        Some(AgentStatus::Thinking) => "Thinking".to_string(),
        Some(AgentStatus::RunningTool { tool_name, .. }) => format!("RunningTool({tool_name})"),
        Some(AgentStatus::NeedsApproval { reason, .. }) => {
            format!("NeedsApproval({})", one_line(reason, 80))
        }
        Some(AgentStatus::Error(e)) => format!("Error({})", one_line(e, 80)),
    }
}

fn one_line(s: &str, max_chars: usize) -> String {
    let flat: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() > max_chars {
        let cut: String = flat.chars().take(max_chars).collect();
        format!("{cut}...")
    } else {
        flat
    }
}

fn lab_name(input: &SnapshotInput<'_>, id: Uuid) -> String {
    input
        .labs
        .iter()
        .find(|l| l.id == id)
        .map(|l| l.name.clone())
        .unwrap_or_else(|| "?".to_string())
}

fn auto_watch_text(lab: &Lab, global: bool) -> String {
    match lab.auto_watch {
        None => format!("auto-watch default ({})", on_off(global)),
        Some(v) => format!("auto-watch {}", on_off(v)),
    }
}

fn write_agent(out: &mut String, input: &SnapshotInput<'_>, a: &AgentConfig, last_message: bool) {
    let _ = write!(
        out,
        "  - {} id={} kind={} provider={} perm={} status={}",
        a.name,
        a.id,
        a.kind.as_str(),
        a.provider.as_str(),
        a.permission_mode.as_str(),
        status_text(input, a.id)
    );
    if !a.role.trim().is_empty() {
        let _ = write!(out, " role=\"{}\"", one_line(&a.role, 60));
    }
    if let Some(pid) = a.personality_id.as_deref() {
        if let Some(preset) = find_preset_by_id(pid, input.custom_presets) {
            let _ = write!(out, " personality=\"{}\"", one_line(&preset.name, 40));
        }
    }
    if let Some(m) = a.model.as_deref().filter(|m| !m.is_empty()) {
        let _ = write!(out, " model={m}");
    }
    if let Some(e) = a.effort {
        let _ = write!(out, " effort={}", e.as_cli_arg());
    }
    if last_message {
        let last = input.messages.get(&a.id).and_then(|msgs| {
            msgs.iter()
                .rev()
                .find(|m| m.role == MessageRole::Assistant && !m.content.trim().is_empty())
        });
        if let Some(m) = last {
            let _ = write!(out, " last=\"{}\"", one_line(&m.content, LAST_MESSAGE_CHARS));
        }
    }
    out.push('\n');
}

fn write_custom_presets(out: &mut String, custom_presets: &[BehaviorPreset]) {
    if custom_presets.is_empty() {
        return;
    }
    let roles: Vec<&str> = custom_presets
        .iter()
        .filter(|p| p.kind == PresetKind::Role)
        .map(|p| p.name.as_str())
        .collect();
    let personalities: Vec<&str> = custom_presets
        .iter()
        .filter(|p| p.kind == PresetKind::Personality)
        .map(|p| p.name.as_str())
        .collect();
    if !roles.is_empty() {
        let _ = writeln!(out, "Custom roles: {}", roles.join(", "));
    }
    if !personalities.is_empty() {
        let _ = writeln!(out, "Custom personalities: {}", personalities.join(", "));
    }
}

fn write_memory(out: &mut String, memory: &str) {
    let memory = memory.trim();
    out.push_str("Memory:\n");
    if memory.is_empty() {
        out.push_str("  (empty)\n");
        return;
    }
    let tail = if memory.len() > MEMORY_MAX_BYTES {
        let mut start = memory.len() - MEMORY_MAX_BYTES;
        while !memory.is_char_boundary(start) {
            start += 1;
        }
        format!("(older notes omitted)\n{}", &memory[start..])
    } else {
        memory.to_string()
    };
    for line in tail.lines() {
        let _ = writeln!(out, "  {line}");
    }
}

/// Cuts `s` to at most [`SNAPSHOT_MAX_BYTES`] on a char boundary and appends
/// [`TRUNCATION_MARKER`] when it was cut.
pub fn cap_snapshot(s: String) -> String {
    if s.len() <= SNAPSHOT_MAX_BYTES {
        return s;
    }
    let mut end = SNAPSHOT_MAX_BYTES - TRUNCATION_MARKER.len();
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = s[..end].to_string();
    out.push_str(TRUNCATION_MARKER);
    out
}

/// Whole-environment snapshot for the Environment Overseer.
pub fn build_env_snapshot(input: &SnapshotInput<'_>) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "Labs ({}):", input.labs.len());
    for lab in input.labs {
        if lab.is_command() {
            let _ = writeln!(out, "- {} [command] id={} (your Lab)", lab.name, lab.id);
        } else {
            let _ = writeln!(
                out,
                "- {} id={} folder={} {}",
                lab.name,
                lab.id,
                lab.root_path.display(),
                auto_watch_text(lab, input.auto_watch_default)
            );
            for d in &lab.extra_dirs {
                let _ = writeln!(out, "  extra folder: {}", d.display());
            }
        }
        for a in input.agents.iter().filter(|a| a.lab_id == lab.id) {
            write_agent(&mut out, input, a, !a.is_overseer());
        }
    }
    out.push_str("Links:\n");
    if input.links.is_empty() {
        out.push_str("  (none)\n");
    }
    for l in input.links {
        let _ = writeln!(
            out,
            "  - {} -> {} id={} kind={:?} label=\"{}\" share_workspace_dir={}",
            lab_name(input, l.from_lab_id),
            lab_name(input, l.to_lab_id),
            l.id,
            l.kind,
            l.label,
            l.share_workspace_dir
        );
    }
    out.push_str("Workflows:\n");
    if input.workflows.is_empty() {
        out.push_str("  (none)\n");
    }
    for wf in input.workflows {
        let _ = writeln!(
            out,
            "  - {} id={} lab={} enabled={} trigger={} steps={} last_run={}",
            wf.name,
            wf.id,
            wf.lab_id
                .map(|id| lab_name(input, id))
                .unwrap_or_else(|| "unassigned".to_string()),
            wf.enabled,
            wf.trigger.label(),
            wf.steps.len(),
            wf.last_run_at
                .map(|t| t.to_rfc3339())
                .unwrap_or_else(|| "never".to_string())
        );
    }
    let _ = writeln!(out, "Scheduler: {}", on_off(input.scheduler_enabled));
    let _ = writeln!(out, "Theme: {}", input.theme_name);
    let _ = writeln!(out, "Auto-watch default: {}", on_off(input.auto_watch_default));
    write_custom_presets(&mut out, input.custom_presets);
    write_memory(&mut out, input.memory);
    cap_snapshot(out)
}

/// One-Lab snapshot for that Lab's Lab Overseer: no other Labs, links or workflows.
pub fn build_lab_snapshot(lab_id: Uuid, input: &SnapshotInput<'_>) -> String {
    let mut out = String::new();
    match input.labs.iter().find(|l| l.id == lab_id) {
        Some(lab) => {
            let _ = writeln!(
                out,
                "Your Lab: {} id={} folder={} {}",
                lab.name,
                lab.id,
                lab.root_path.display(),
                auto_watch_text(lab, input.auto_watch_default)
            );
            for d in &lab.extra_dirs {
                let _ = writeln!(out, "  extra folder: {}", d.display());
            }
        }
        None => out.push_str("Your Lab: (not found)\n"),
    }
    out.push_str("Agents:\n");
    for a in input.agents.iter().filter(|a| a.lab_id == lab_id) {
        write_agent(&mut out, input, a, !a.is_overseer());
    }
    write_custom_presets(&mut out, input.custom_presets);
    write_memory(&mut out, input.memory);
    cap_snapshot(out)
}
