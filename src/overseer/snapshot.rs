//! Compact text snapshots of the environment, prepended to overseer turns.

use chrono::{Local, Utc};
use std::collections::HashMap;
use std::fmt::Write;
use uuid::Uuid;

use crate::model::{
    find_preset_by_id, AgentConfig, AgentStatus, AgentUsageStats, BehaviorPreset,
    CapabilityProfile, ChatMessage, Lab, LabLink, MemoryEntry, MessageRole, PresetKind, Workflow,
};
use crate::overseer::memory::render_for_snapshot;

/// Upper bound of one snapshot in bytes, truncation marker included.
pub const SNAPSHOT_MAX_BYTES: usize = 8 * 1024;
/// Appended when a snapshot was cut to fit [`SNAPSHOT_MAX_BYTES`].
pub const TRUNCATION_MARKER: &str = "\n[snapshot truncated]";
const LAST_MESSAGE_CHARS: usize = 160;

/// Read-only view of the app state a snapshot is built from.
pub struct SnapshotInput<'a> {
    pub labs: &'a [Lab],
    pub agents: &'a [AgentConfig],
    pub statuses: &'a HashMap<Uuid, AgentStatus>,
    pub usage_stats: &'a HashMap<Uuid, AgentUsageStats>,
    pub links: &'a [LabLink],
    pub workflows: &'a [Workflow],
    pub messages: &'a HashMap<Uuid, Vec<ChatMessage>>,
    pub scheduler_enabled: bool,
    pub theme_name: &'a str,
    pub auto_watch_default: bool,
    /// User-created Role & Personality presets for resolving labels.
    pub custom_presets: &'a [BehaviorPreset],
    pub profiles: &'a [CapabilityProfile],
    /// The overseer's stored memory entries (keyed by agent in SQLite).
    pub memory: &'a [MemoryEntry],
    /// Whether automatic TTL expiry is enabled for this overseer.
    pub memory_auto_prune: bool,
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
        Some(status @ (AgentStatus::Waiting { .. } | AgentStatus::Loading { .. })) => {
            status.short_text()
        }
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

fn format_context_tokens(tokens: u64) -> String {
    if tokens >= 1_000 {
        format!("{}K", tokens / 1_000)
    } else {
        tokens.to_string()
    }
}

fn format_idle_duration(secs: u64) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3_600 {
        format!("{}m", secs / 60)
    } else {
        let hours = secs / 3_600;
        let mins = (secs % 3_600) / 60;
        if mins == 0 {
            format!("{hours}h")
        } else {
            format!("{hours}h{mins}m")
        }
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
    if let Some(pid) = a.capability_profile_id.as_deref() {
        if let Some(profile) = input.profiles.iter().find(|p| p.id == pid) {
            let _ = write!(out, " profile=\"{}\"", one_line(&profile.name, 40));
        }
    }
    if let Some(m) = a.model.as_deref().filter(|m| !m.is_empty()) {
        let _ = write!(out, " model={m}");
    }
    if let Some(e) = a.effort {
        let _ = write!(out, " effort={}", e.as_cli_arg());
    }
    if !a.is_overseer() {
        let has_session = a.session_id.as_deref().is_some_and(|s| !s.is_empty());
        if has_session {
            let stats = input.usage_stats.get(&a.id);
            let tokens = stats.map(|s| s.last_context_tokens).unwrap_or(0);
            if a.provider == crate::model::Provider::Hermes {
                out.push_str(" session=unknown");
            } else {
                let _ = write!(out, " session={}", format_context_tokens(tokens));
            }
            if let Some(last_active) = stats.and_then(|s| s.last_active) {
                let secs = Utc::now()
                    .signed_duration_since(last_active)
                    .num_seconds()
                    .max(0) as u64;
                let _ = write!(out, " idle={}", format_idle_duration(secs));
            }
        } else {
            out.push_str(" session=none");
        }
    }
    if last_message {
        let last = input.messages.get(&a.id).and_then(|msgs| {
            msgs.iter()
                .rev()
                .find(|m| m.role == MessageRole::Assistant && !m.content.trim().is_empty())
        });
        if let Some(m) = last {
            let _ = write!(
                out,
                " last=\"{}\"",
                one_line(&m.content, LAST_MESSAGE_CHARS)
            );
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

fn write_profiles(out: &mut String, profiles: &[CapabilityProfile]) {
    if profiles.is_empty() {
        return;
    }
    let names: Vec<String> = profiles.iter().map(|p| format!("\"{}\"", p.name)).collect();
    let _ = writeln!(out, "Profiles: {}", names.join(", "));
}

fn write_memory(out: &mut String, memory: &[MemoryEntry], auto_prune: bool) {
    out.push_str(&render_for_snapshot(memory, auto_prune));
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
/// Memory is emitted first so `cap_snapshot` never truncates it in large environments.
pub fn build_env_snapshot(input: &SnapshotInput<'_>) -> String {
    let mut out = String::new();
    write_memory(&mut out, input.memory, input.memory_auto_prune);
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
                .map(|t| t.with_timezone(&Local).to_rfc3339())
                .unwrap_or_else(|| "never".to_string())
        );
    }
    let _ = writeln!(out, "Scheduler: {}", on_off(input.scheduler_enabled));
    let _ = writeln!(out, "Theme: {}", input.theme_name);
    let _ = writeln!(
        out,
        "Auto-watch default: {}",
        on_off(input.auto_watch_default)
    );
    write_custom_presets(&mut out, input.custom_presets);
    write_profiles(&mut out, input.profiles);
    cap_snapshot(out)
}

/// One-Lab snapshot for that Lab's Lab Overseer: its Lab, agents, workflows, and memory.
/// Memory is emitted before the agent list so `cap_snapshot` never truncates it.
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
    write_memory(&mut out, input.memory, input.memory_auto_prune);
    out.push_str("Agents:\n");
    for a in input.agents.iter().filter(|a| a.lab_id == lab_id) {
        write_agent(&mut out, input, a, !a.is_overseer());
    }
    out.push_str("Workflows:\n");
    let mut any_wf = false;
    for wf in input.workflows.iter().filter(|w| w.lab_id == Some(lab_id)) {
        any_wf = true;
        let _ = writeln!(
            out,
            "  - {} id={} enabled={} trigger={} steps={} last_run={}",
            wf.name,
            wf.id,
            wf.enabled,
            wf.trigger.label(),
            wf.steps.len(),
            wf.last_run_at
                .map(|t| t.with_timezone(&Local).to_rfc3339())
                .unwrap_or_else(|| "never".to_string())
        );
    }
    if !any_wf {
        out.push_str("  (none)\n");
    }
    write_custom_presets(&mut out, input.custom_presets);
    cap_snapshot(out)
}
