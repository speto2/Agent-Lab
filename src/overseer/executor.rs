//! Validates and applies overseer actions against a view of the app state.
//!
//! The executor writes to the store first, then updates the in-memory lists
//! (the same order the UI arms use), and returns [`Effect`]s that only the app
//! can carry out (dispatching turns, packets, forgetting deleted rows). It is
//! called from `AgentLabApp::drain_runtime_events` on the UI thread, so the
//! single-owner rule holds: background tasks never run it.

use std::collections::{HashMap, HashSet};
use std::time::Instant;
use uuid::Uuid;

use crate::db::Store;
use crate::model::{
    find_preset, AgentConfig, AgentKind, AgentStatus, BehaviorPreset, CapabilityProfile,
    EffortLevel, Lab, LabLink, LinkKind, MemorySource, PermissionMode, PresetKind, Provider,
    TaskSession, Workflow, WorkflowStep, WorkflowTrigger, HERMES_DEFAULT_MODEL,
};
use crate::overseer::actions::{parse_actions, OverseerAction, TriggerSpec};
use crate::overseer::guard::DispatchGuard;
use crate::overseer::memory::{check_remember, check_replace, MAX_REMEMBER_PER_REPLY};
use crate::ui::theme::ThemeConfig;

/// Longest summary a `ReportToOverseer` action delivers.
const MAX_REPORT_CHARS: usize = 2000;
/// Packet labels show the start of the task.
const PACKET_LABEL_CHARS: usize = 24;
pub const MAX_WORKFLOWS_PER_LAB: usize = 20;
pub const MIN_LO_WORKFLOW_INTERVAL_MINS: u32 = 15;

/// Mutable view of the app state the executor works on.
pub struct OverseerWorld<'a> {
    pub store: &'a Store,
    pub labs: &'a mut Vec<Lab>,
    pub agents: &'a mut Vec<AgentConfig>,
    pub links: &'a mut Vec<LabLink>,
    pub workflows: &'a mut Vec<Workflow>,
    pub statuses: &'a HashMap<Uuid, AgentStatus>,
    /// Agents with a live interactive terminal (they refuse headless turns).
    pub live_terminals: &'a HashSet<Uuid>,
    pub scheduler_enabled: &'a mut bool,
    pub auto_watch_default: &'a mut bool,
    pub theme: &'a mut ThemeConfig,
    /// User-created Role & Personality presets (built-ins are always available).
    pub custom_presets: &'a [BehaviorPreset],
    pub profiles: &'a [CapabilityProfile],
}

/// What happened to one action.
#[derive(Debug, Clone, PartialEq)]
pub enum ActionOutcome {
    Applied(String),
    /// Destructive: waits for the user's approval in the Actions tab.
    Pending(String),
    Rejected(String),
}

/// Follow-up work only the app can do.
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    /// Start a turn of `to` with `prompt`, as a task from `from` at `depth`.
    Dispatch {
        from: Uuid,
        to: Uuid,
        prompt: String,
        depth: u8,
        session: Option<TaskSession>,
    },
    Packet {
        from_lab: Uuid,
        to_lab: Uuid,
        from_agent: Uuid,
        to_agent: Uuid,
        label: String,
    },
    /// A report for the receiver's next turn: Lab Overseer to Environment
    /// Overseer, or worker to its Lab Overseer. `depth` is the sender's turn
    /// depth, so a report that wakes an LO stays inside the loop guard.
    Report {
        from: Uuid,
        to: Uuid,
        summary: String,
        depth: u8,
    },
    TriggerWorkflow {
        workflow_id: Uuid,
        input: String,
        origin_depth: u8,
    },
    SchedulerChanged(bool),
    ThemeChanged,
    LabCreated(Uuid),
    /// Deleted from the store; the app must forget it in memory.
    LabRemoved(Uuid),
    AgentCreated(Uuid),
    /// Edited by an overseer; an open Config draft of it is stale.
    AgentEdited(Uuid),
    /// Deleted from the store; the app must forget it in memory.
    AgentRemoved(Uuid),
    /// An overseer's memory notes changed in the store; reload its cache.
    MemoryChanged(Uuid),
}

/// Result of processing one overseer reply.
#[derive(Debug, Default)]
pub struct ReplyReport {
    pub results: Vec<(OverseerAction, ActionOutcome)>,
    pub parse_errors: Vec<String>,
    pub effects: Vec<Effect>,
}

impl ReplyReport {
    /// Feedback lines for the overseer's next turn (and the chat summary).
    pub fn feedback_lines(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .results
            .iter()
            .map(|(a, o)| match o {
                ActionOutcome::Applied(m) => format!("APPLIED {}: {m}", a.describe()),
                ActionOutcome::Pending(m) => {
                    format!("WAITING FOR USER APPROVAL {}: {m}", a.describe())
                }
                ActionOutcome::Rejected(m) => format!("REJECTED {}: {m}", a.describe()),
            })
            .collect();
        out.extend(self.parse_errors.iter().map(|e| format!("PARSE ERROR {e}")));
        out
    }
}

/// Parses and executes every action in an agent's final reply. Overseers act
/// within their scope; a worker may only use `ReportToOverseer` (anything else
/// is rejected). Replies of unknown agents are ignored entirely.
pub fn process_reply(
    world: &mut OverseerWorld<'_>,
    guard: &mut DispatchGuard,
    actor_id: Uuid,
    final_reply: &str,
    now: Instant,
) -> ReplyReport {
    if !world.agents.iter().any(|a| a.id == actor_id) {
        return ReplyReport::default();
    }
    let (actions, parse_errors) = parse_actions(final_reply);
    let mut report = ReplyReport {
        parse_errors,
        ..Default::default()
    };
    let mut remember_count = 0usize;
    let mut dispatched_targets = HashSet::new();
    for action in actions {
        let (outcome, effects) = execute_action_with_budget(
            world,
            guard,
            actor_id,
            &action,
            false,
            now,
            &mut remember_count,
            &mut dispatched_targets,
        );
        report.effects.extend(effects);
        report.results.push((action, outcome));
    }
    report
}

enum Step {
    Applied(String, Vec<Effect>),
    Pending(String),
}

/// Validates and (unless it must wait for approval) applies one action.
/// `approved` is true only when the user approved a pending action.
pub fn execute_action(
    world: &mut OverseerWorld<'_>,
    guard: &mut DispatchGuard,
    actor_id: Uuid,
    action: &OverseerAction,
    approved: bool,
    now: Instant,
) -> (ActionOutcome, Vec<Effect>) {
    let mut remember_count = 0usize;
    let mut dispatched_targets = HashSet::new();
    execute_action_with_budget(
        world,
        guard,
        actor_id,
        action,
        approved,
        now,
        &mut remember_count,
        &mut dispatched_targets,
    )
}

#[allow(clippy::too_many_arguments)]
fn execute_action_with_budget(
    world: &mut OverseerWorld<'_>,
    guard: &mut DispatchGuard,
    actor_id: Uuid,
    action: &OverseerAction,
    approved: bool,
    now: Instant,
    remember_count: &mut usize,
    dispatched_targets: &mut HashSet<Uuid>,
) -> (ActionOutcome, Vec<Effect>) {
    match run(
        world,
        guard,
        actor_id,
        action,
        approved,
        now,
        remember_count,
        dispatched_targets,
    ) {
        Ok(Step::Applied(msg, effects)) => (ActionOutcome::Applied(msg), effects),
        Ok(Step::Pending(msg)) => (ActionOutcome::Pending(msg), Vec::new()),
        Err(msg) => (ActionOutcome::Rejected(msg), Vec::new()),
    }
}

// --- Resolution ---

enum Found {
    One(usize),
    None,
    Many(usize),
}

fn find_by<T>(
    items: &[T],
    key: &str,
    id_of: impl Fn(&T) -> Uuid,
    name_of: impl Fn(&T) -> &str,
) -> Found {
    let key = key.trim();
    if let Ok(id) = Uuid::parse_str(key) {
        return match items.iter().position(|x| id_of(x) == id) {
            Some(i) => Found::One(i),
            None => Found::None,
        };
    }
    let exact: Vec<usize> = (0..items.len())
        .filter(|&i| name_of(&items[i]) == key)
        .collect();
    let hits = if exact.is_empty() {
        (0..items.len())
            .filter(|&i| name_of(&items[i]).eq_ignore_ascii_case(key))
            .collect()
    } else {
        exact
    };
    match hits.len() {
        0 => Found::None,
        1 => Found::One(hits[0]),
        n => Found::Many(n),
    }
}

fn found_or_err(found: Found, what: &str, key: &str) -> Result<usize, String> {
    match found {
        Found::One(i) => Ok(i),
        Found::None => Err(format!("unknown {what} \"{key}\"")),
        Found::Many(n) => Err(format!(
            "{what} \"{key}\" is ambiguous ({n} matches); use its id"
        )),
    }
}

fn lab_idx(world: &OverseerWorld<'_>, key: &str) -> Result<usize, String> {
    found_or_err(
        find_by(world.labs, key, |l| l.id, |l| l.name.as_str()),
        "Lab",
        key,
    )
}

fn agent_idx(world: &OverseerWorld<'_>, key: &str) -> Result<usize, String> {
    found_or_err(
        find_by(world.agents, key, |a| a.id, |a| a.name.as_str()),
        "agent",
        key,
    )
}

fn standard_lab_idx(world: &OverseerWorld<'_>, key: &str) -> Result<usize, String> {
    let i = lab_idx(world, key)?;
    if world.labs[i].is_command() {
        return Err("the Command Lab cannot be changed by actions".to_string());
    }
    Ok(i)
}

const HERMES_NO_OVERSEER: &str =
    "overseers cannot run on hermes, because it has no read-only mode (use \"claude\" or \"agy\")";
const HERMES_NO_PROFILE: &str = "hermes agents cannot use a capability profile (use \"\" for Full)";
const HERMES_SWITCH_NEEDS_EO: &str = "only the Environment Overseer can switch a worker to or from hermes, because that changes its permission mode";

// --- Field parsing (strict: a typo is an error, not a silent default) ---

fn parse_provider(s: &str) -> Result<Provider, String> {
    match s.trim().to_lowercase().as_str() {
        "claude" | "claude-code" => Ok(Provider::Claude),
        "agy" | "antigravity" => Ok(Provider::Agy),
        "hermes" => Ok(Provider::Hermes),
        other => Err(format!(
            "unknown provider \"{other}\" (use \"claude\", \"agy\" or \"hermes\")"
        )),
    }
}

fn check_hermes_limits(agent: &AgentConfig) -> Result<(), String> {
    if agent.provider != Provider::Hermes {
        return Ok(());
    }
    if agent.is_overseer() {
        return Err(HERMES_NO_OVERSEER.to_string());
    }
    if !agent.permission_mode.can_run_on(Provider::Hermes) {
        return Err(agent
            .permission_mode
            .description_for(Provider::Hermes)
            .to_string());
    }
    if agent.capability_profile_id.is_some() {
        return Err(HERMES_NO_PROFILE.to_string());
    }
    Ok(())
}

fn model_or_default(model: &str, provider: Provider) -> Option<String> {
    let default = (provider == Provider::Hermes).then(|| HERMES_DEFAULT_MODEL.to_string());
    Some(model.to_string())
        .filter(|m| !m.trim().is_empty())
        .or(default)
}

fn switch_provider(agent: &mut AgentConfig, next: Provider) {
    let previous = std::mem::replace(&mut agent.provider, next);
    if previous != next && [previous, next].contains(&Provider::Hermes) {
        agent.adopt_provider_defaults();
    }
}

fn parse_permission(s: &str) -> Result<PermissionMode, String> {
    PermissionMode::ALL
        .into_iter()
        .find(|m| m.as_str() == s.trim())
        .ok_or_else(|| {
            format!("unknown permission_mode \"{s}\" (plan, accept_edits, auto, sandbox, bypass)")
        })
}

fn parse_effort(s: &str) -> Result<EffortLevel, String> {
    EffortLevel::ALL
        .into_iter()
        .find(|e| e.as_cli_arg() == s.trim())
        .ok_or_else(|| format!("unknown effort \"{s}\" (low, medium, high, xhigh, max)"))
}

fn parse_profile(key: &str, profiles: &[CapabilityProfile]) -> Result<Option<String>, String> {
    let key = key.trim();
    if key.is_empty() {
        return Ok(None);
    }
    if let Some(profile) = profiles.iter().find(|p| p.id == key) {
        return Ok(Some(profile.id.clone()));
    }
    let quoted = |items: Vec<&str>| {
        let items: Vec<String> = items.iter().map(|item| format!("\"{item}\"")).collect();
        items.join(", ")
    };
    let exact: Vec<&CapabilityProfile> = profiles.iter().filter(|p| p.name == key).collect();
    let hits = if exact.is_empty() {
        let same = |p: &&CapabilityProfile| p.name.eq_ignore_ascii_case(key);
        profiles.iter().filter(same).collect()
    } else {
        exact
    };
    match hits[..] {
        [profile] => Ok(Some(profile.id.clone())),
        [] if profiles.is_empty() => Err(format!(
            "unknown profile \"{key}\" (no profiles exist; use \"\" for Full)"
        )),
        [] => Err(format!(
            "unknown profile \"{key}\" (use \"\" for Full, or one of: {})",
            quoted(profiles.iter().map(|p| p.name.as_str()).collect())
        )),
        _ => Err(format!(
            "profile \"{key}\" is ambiguous; use its id: {}",
            quoted(hits.iter().map(|p| p.id.as_str()).collect())
        )),
    }
}

fn non_empty<'s>(s: &'s str, what: &str) -> Result<&'s str, String> {
    let t = s.trim();
    if t.is_empty() {
        Err(format!("{what} must not be empty"))
    } else {
        Ok(t)
    }
}

fn packet_label(prompt: &str) -> String {
    let flat: String = prompt.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() > PACKET_LABEL_CHARS {
        format!(
            "{}...",
            flat.chars().take(PACKET_LABEL_CHARS).collect::<String>()
        )
    } else {
        flat
    }
}

fn db<T>(r: Result<T, crate::db::DbError>) -> Result<T, String> {
    r.map_err(|e| format!("not saved: {e}"))
}

// --- Execution ---

#[allow(clippy::too_many_arguments)]
fn run(
    world: &mut OverseerWorld<'_>,
    guard: &mut DispatchGuard,
    actor_id: Uuid,
    action: &OverseerAction,
    approved: bool,
    now: Instant,
    remember_count: &mut usize,
    dispatched_targets: &mut HashSet<Uuid>,
) -> Result<Step, String> {
    let actor = world
        .agents
        .iter()
        .find(|a| a.id == actor_id)
        .cloned()
        .ok_or_else(|| "unknown acting agent".to_string())?;
    match actor.kind {
        AgentKind::Worker => {
            if !matches!(action, OverseerAction::ReportToOverseer { .. }) {
                return Err(
                    "workers can only use ReportToOverseer (to their Lab Overseer)".to_string(),
                );
            }
        }
        AgentKind::LabOverseer => {
            if !matches!(
                action,
                OverseerAction::SendTask { .. }
                    | OverseerAction::EditAgent { .. }
                    | OverseerAction::CreateWorkflow { .. }
                    | OverseerAction::TriggerWorkflow { .. }
                    | OverseerAction::Remember { .. }
                    | OverseerAction::ForgetMemory { .. }
                    | OverseerAction::ReplaceMemory { .. }
                    | OverseerAction::ReportToOverseer { .. }
            ) {
                return Err(
                    "outside a Lab Overseer's scope (allowed: SendTask, EditAgent, \
                            CreateWorkflow, TriggerWorkflow, Remember, ForgetMemory, \
                            ReplaceMemory, ReportToOverseer)"
                        .to_string(),
                );
            }
        }
        AgentKind::EnvOverseer => {
            if matches!(action, OverseerAction::ReportToOverseer { .. }) {
                return Err("only Lab Overseers report to the Environment Overseer".to_string());
            }
        }
    }

    match action {
        OverseerAction::CreateLab {
            name,
            root_path,
            lo_provider,
        } => {
            let name = non_empty(name, "name")?.to_string();
            if !root_path.is_absolute() || !root_path.is_dir() {
                return Err(format!(
                    "root_path must be an existing absolute folder: {}",
                    root_path.display()
                ));
            }
            let provider = match lo_provider {
                Some(p) => parse_provider(p)?,
                None => Provider::Claude,
            };
            if provider == Provider::Hermes {
                return Err(HERMES_NO_OVERSEER.to_string());
            }
            let pos = match world.labs.iter().rev().find(|l| !l.is_command()) {
                Some(last) => [
                    last.canvas_pos[0] + last.canvas_size[0] + 90.0,
                    last.canvas_pos[1],
                ],
                None => [80.0, 90.0],
            };
            let lab = Lab::new(name.clone(), root_path.clone(), pos);
            db(world.store.upsert_lab(&lab))?;
            let lo = AgentConfig::new_lab_overseer(lab.id, provider);
            db(world.store.upsert_agent(&lo))?;
            let (lab_id, lo_id) = (lab.id, lo.id);
            world.labs.push(lab);
            world.agents.push(lo);
            Ok(Step::Applied(
                format!(
                    "created Lab \"{name}\" with a {} Lab Overseer",
                    provider.as_str()
                ),
                vec![Effect::LabCreated(lab_id), Effect::AgentCreated(lo_id)],
            ))
        }

        OverseerAction::EditLab {
            lab,
            name,
            notes,
            accent_color,
        } => {
            let i = standard_lab_idx(world, lab)?;
            let mut updated = world.labs[i].clone();
            if let Some(n) = name {
                updated.name = non_empty(n, "name")?.to_string();
            }
            if let Some(n) = notes {
                updated.notes = n.clone();
            }
            if let Some(c) = accent_color {
                updated.accent_color = *c;
            }
            db(world.store.upsert_lab(&updated))?;
            world.labs[i] = updated;
            Ok(Step::Applied("Lab updated".to_string(), Vec::new()))
        }

        OverseerAction::DeleteLab { lab } => {
            let i = standard_lab_idx(world, lab)?;
            let (id, name) = (world.labs[i].id, world.labs[i].name.clone());
            if !approved {
                return Ok(Step::Pending(format!(
                    "deletes Lab \"{name}\" with its agents and chats"
                )));
            }
            db(world.store.delete_lab(id))?;
            Ok(Step::Applied(
                format!("deleted Lab \"{name}\""),
                vec![Effect::LabRemoved(id)],
            ))
        }

        OverseerAction::CreateAgent {
            lab,
            name,
            role,
            personality,
            provider,
            model,
            permission_mode,
            effort,
            system_prompt,
            profile,
        } => {
            let li = standard_lab_idx(world, lab)?;
            let provider = match provider {
                Some(p) => parse_provider(p)?,
                None => Provider::Claude,
            };
            let mut agent = AgentConfig::new(
                world.labs[li].id,
                non_empty(name, "name")?,
                String::new(),
                provider,
            );
            if let Some(r) = role {
                apply_role_str(&mut agent, r, world.custom_presets);
            }
            if let Some(p) = personality {
                apply_personality_str(&mut agent, p, world.custom_presets)?;
            }
            agent.model = model_or_default(model.as_deref().unwrap_or_default(), provider);
            if let Some(p) = permission_mode {
                agent.permission_mode = parse_permission(p)?;
            }
            if let Some(e) = effort {
                agent.effort = Some(parse_effort(e)?);
            }
            if let Some(s) = system_prompt {
                agent.system_prompt = s.clone();
            }
            if let Some(p) = profile {
                agent.capability_profile_id = parse_profile(p, world.profiles)?;
            }
            check_hermes_limits(&agent)?;
            if agent.permission_mode.is_elevated() && !approved {
                return Ok(Step::Pending(format!(
                    "creates \"{}\" on {} with permission mode bypass",
                    agent.name,
                    provider.as_str()
                )));
            }
            db(world.store.upsert_agent(&agent))?;
            let id = agent.id;
            let msg = format!("created agent \"{}\"", agent.name);
            world.agents.push(agent);
            Ok(Step::Applied(msg, vec![Effect::AgentCreated(id)]))
        }

        OverseerAction::EditAgent {
            agent,
            name,
            role,
            personality,
            provider,
            model,
            permission_mode,
            effort,
            system_prompt,
            profile,
        } => {
            let ai = agent_idx(world, agent)?;
            let existing = world.agents[ai].clone();
            if existing.kind == AgentKind::EnvOverseer {
                return Err("the Environment Overseer cannot be changed by actions".to_string());
            }
            if actor.kind == AgentKind::LabOverseer {
                if existing.lab_id != actor.lab_id || existing.kind != AgentKind::Worker {
                    return Err("a Lab Overseer may only edit workers in its own Lab".to_string());
                }
                if permission_mode.is_some() {
                    return Err("Lab Overseers cannot change permission modes".to_string());
                }
                if profile.is_some() {
                    return Err("Lab Overseers cannot change capability profiles".to_string());
                }
            }
            let mut updated = existing.clone();
            if let Some(n) = name {
                updated.name = non_empty(n, "name")?.to_string();
            }
            if let Some(r) = role {
                apply_role_str(&mut updated, r, world.custom_presets);
            }
            if let Some(p) = personality {
                apply_personality_str(&mut updated, p, world.custom_presets)?;
            }
            if let Some(p) = provider {
                switch_provider(&mut updated, parse_provider(p)?);
            }
            let is_hermes_switch = updated.provider != existing.provider
                && [updated.provider, existing.provider].contains(&Provider::Hermes);
            if is_hermes_switch && actor.kind == AgentKind::LabOverseer {
                return Err(HERMES_SWITCH_NEEDS_EO.to_string());
            }
            if let Some(m) = model {
                updated.model = model_or_default(m, updated.provider);
            }
            if let Some(p) = permission_mode {
                updated.permission_mode = parse_permission(p)?;
            }
            if let Some(e) = effort {
                updated.effort = Some(parse_effort(e)?);
            }
            if let Some(s) = system_prompt {
                updated.system_prompt = s.clone();
            }
            if let Some(p) = profile {
                updated.capability_profile_id = parse_profile(p, world.profiles)?;
            }
            if is_hermes_switch || permission_mode.is_some() || profile.is_some() {
                check_hermes_limits(&updated)?;
            }
            // Same merge as a Config-tab save, with the live agent as baseline
            // so a permission change here is applied, not dropped.
            let merged =
                crate::app::merge_saved_agent(&existing, updated, Some(&existing), world.labs);
            let to_bypass = merged.permission_mode.is_elevated()
                && (is_hermes_switch || !existing.permission_mode.is_elevated());
            if to_bypass && !approved {
                return Ok(Step::Pending(format!(
                    "switches \"{}\"{} to permission mode bypass",
                    existing.name,
                    if is_hermes_switch {
                        format!(" to {}", merged.provider.as_str())
                    } else {
                        String::new()
                    }
                )));
            }
            db(world.store.upsert_agent(&merged))?;
            let id = merged.id;
            world.agents[ai] = merged;
            Ok(Step::Applied(
                "agent updated".to_string(),
                vec![Effect::AgentEdited(id)],
            ))
        }

        OverseerAction::DeleteAgent { agent } => {
            let ai = agent_idx(world, agent)?;
            let target = world.agents[ai].clone();
            if target.kind == AgentKind::EnvOverseer {
                return Err("the Environment Overseer cannot be deleted".to_string());
            }
            if !approved {
                return Ok(Step::Pending(format!(
                    "deletes agent \"{}\" and its chat",
                    target.name
                )));
            }
            db(world.store.delete_agent(target.id))?;
            Ok(Step::Applied(
                format!("deleted agent \"{}\"", target.name),
                vec![Effect::AgentRemoved(target.id)],
            ))
        }

        OverseerAction::LinkLabs {
            from,
            to,
            label,
            share_workspace_dir,
        } => {
            let fi = standard_lab_idx(world, from)?;
            let ti = standard_lab_idx(world, to)?;
            let (f, t) = (world.labs[fi].id, world.labs[ti].id);
            if f == t {
                return Err("a Lab cannot link to itself".to_string());
            }
            if world
                .links
                .iter()
                .any(|l| l.from_lab_id == f && l.to_lab_id == t)
            {
                return Err("these Labs are already linked in this direction".to_string());
            }
            let share = share_workspace_dir.unwrap_or(false);
            let kind = if share {
                LinkKind::SharedFolder
            } else {
                LinkKind::Manual
            };
            let link = LabLink::new(f, t, kind, label.clone().unwrap_or_default(), share);
            db(world.store.upsert_link(&link))?;
            world.links.push(link);
            Ok(Step::Applied("Labs linked".to_string(), Vec::new()))
        }

        OverseerAction::UnlinkLabs { from, to } => {
            let fi = standard_lab_idx(world, from)?;
            let ti = standard_lab_idx(world, to)?;
            let (f, t) = (world.labs[fi].id, world.labs[ti].id);
            let ids: Vec<Uuid> = world
                .links
                .iter()
                .filter(|l| {
                    (l.from_lab_id == f && l.to_lab_id == t)
                        || (l.from_lab_id == t && l.to_lab_id == f)
                })
                .map(|l| l.id)
                .collect();
            // A missing link is no reason to ask the user anything.
            if ids.is_empty() {
                return Err("these Labs are not linked".to_string());
            }
            if !approved {
                return Ok(Step::Pending(format!(
                    "removes {} link(s) between these Labs",
                    ids.len()
                )));
            }
            for id in &ids {
                db(world.store.delete_link(*id))?;
            }
            world.links.retain(|l| !ids.contains(&l.id));
            Ok(Step::Applied(
                format!("removed {} link(s)", ids.len()),
                Vec::new(),
            ))
        }

        OverseerAction::SendTask {
            target,
            prompt,
            session,
        } => {
            let prompt = non_empty(prompt, "prompt")?.to_string();
            let as_agent = find_by(world.agents, target, |a| a.id, |a| a.name.as_str());
            let as_lab = find_by(world.labs, target, |l| l.id, |l| l.name.as_str());
            let target_agent = match (as_agent, as_lab) {
                (Found::One(_), Found::One(_)) | (Found::One(_), Found::Many(_)) => {
                    return Err(format!(
                        "target \"{target}\" names both an agent and a Lab; use an id"
                    ))
                }
                (Found::Many(n), _) => {
                    return Err(format!(
                        "target \"{target}\" is ambiguous ({n} agents); use its id"
                    ))
                }
                (Found::One(i), Found::None) => world.agents[i].clone(),
                (Found::None, Found::One(li)) => {
                    let lab = &world.labs[li];
                    if lab.is_command() {
                        return Err("the Command Lab takes no tasks".to_string());
                    }
                    world
                        .agents
                        .iter()
                        .find(|a| a.lab_id == lab.id && a.kind == AgentKind::LabOverseer)
                        .cloned()
                        .ok_or_else(|| {
                            format!("Lab \"{}\" has no Lab Overseer; target a worker", lab.name)
                        })?
                }
                (Found::None, Found::Many(n)) => {
                    return Err(format!(
                        "target \"{target}\" is ambiguous ({n} Labs); use its id"
                    ))
                }
                (Found::None, Found::None) => return Err(format!("unknown target \"{target}\"")),
            };
            if target_agent.id == actor.id {
                return Err("an overseer cannot send a task to itself".to_string());
            }
            if target_agent.kind == AgentKind::EnvOverseer {
                return Err("tasks cannot be sent to the Environment Overseer".to_string());
            }
            if *session == Some(TaskSession::Fresh) && target_agent.kind != AgentKind::Worker {
                return Err(
                    "fresh sessions are for workers only; a Lab Overseer keeps its session so it does not forget work in progress"
                        .to_string(),
                );
            }
            if dispatched_targets.contains(&target_agent.id) {
                return Err(format!(
                    "\"{}\" already received a task in this reply; send at most one task per agent per reply",
                    target_agent.name
                ));
            }
            if actor.kind == AgentKind::LabOverseer
                && (target_agent.lab_id != actor.lab_id || target_agent.kind != AgentKind::Worker)
            {
                return Err(
                    "a Lab Overseer may only send tasks to workers in its own Lab".to_string(),
                );
            }
            if guard.origin(actor.id).and_then(|o| o.sender) == Some(target_agent.id) {
                return Err("a task is never sent back to the agent that sent it".to_string());
            }
            match world.statuses.get(&target_agent.id) {
                Some(s) if s.is_busy() => {
                    return Err(format!(
                        "\"{}\" is busy; try again later",
                        target_agent.name
                    ))
                }
                Some(AgentStatus::NeedsApproval { .. }) => {
                    return Err(format!(
                        "\"{}\" is waiting for user approval",
                        target_agent.name
                    ))
                }
                _ => {}
            }
            if world.live_terminals.contains(&target_agent.id) {
                return Err(format!(
                    "\"{}\" has an interactive terminal open",
                    target_agent.name
                ));
            }
            let depth = guard.depth(actor.id).saturating_add(1);
            let max_depth = guard.max_depth();
            if depth > max_depth {
                return Err(format!("dispatch chain too deep (max {max_depth})"));
            }
            if !guard.can_send(actor.id, now) {
                return Err("rate limit reached (tasks per minute); wait".to_string());
            }
            guard.record_send(actor.id, now);
            dispatched_targets.insert(target_agent.id);
            let has_session = target_agent
                .session_id
                .as_deref()
                .is_some_and(|s| !s.is_empty());
            let feedback = match session {
                Some(TaskSession::Fresh) => {
                    format!("task sent to \"{}\" (fresh session)", target_agent.name)
                }
                Some(TaskSession::Continue) if has_session => {
                    format!(
                        "task sent to \"{}\" (continues its session)",
                        target_agent.name
                    )
                }
                Some(TaskSession::Continue) => {
                    format!(
                        "task sent to \"{}\" (it had no session, so it starts fresh)",
                        target_agent.name
                    )
                }
                None => format!("task sent to \"{}\"", target_agent.name),
            };
            Ok(Step::Applied(
                feedback,
                vec![
                    Effect::Dispatch {
                        from: actor.id,
                        to: target_agent.id,
                        prompt: prompt.clone(),
                        depth,
                        session: *session,
                    },
                    Effect::Packet {
                        from_lab: actor.lab_id,
                        to_lab: target_agent.lab_id,
                        from_agent: actor.id,
                        to_agent: target_agent.id,
                        label: packet_label(&prompt),
                    },
                ],
            ))
        }

        OverseerAction::CreateWorkflow {
            name,
            lab,
            trigger,
            steps,
            enabled,
        } => {
            let creator_depth = if actor.kind == AgentKind::LabOverseer {
                let depth = guard.depth(actor.id).saturating_add(1);
                let max_depth = guard.max_depth();
                if depth > max_depth {
                    return Err(format!("dispatch chain too deep (max {max_depth})"));
                }
                if !guard.can_send(actor.id, now) {
                    return Err("rate limit reached (tasks per minute); wait".to_string());
                }
                let lab_wf_count = world
                    .workflows
                    .iter()
                    .filter(|w| w.lab_id == Some(actor.lab_id))
                    .count();
                if lab_wf_count >= MAX_WORKFLOWS_PER_LAB {
                    return Err(format!(
                        "this Lab already has the maximum of {MAX_WORKFLOWS_PER_LAB} workflows"
                    ));
                }
                depth
            } else {
                0
            };
            let mut wf = Workflow::new(non_empty(name, "name")?);
            wf.origin_depth = creator_depth;
            if actor.kind == AgentKind::LabOverseer {
                if let Some(l) = lab {
                    let li = standard_lab_idx(world, l)?;
                    if world.labs[li].id != actor.lab_id {
                        return Err(
                            "a Lab Overseer may only create workflows in its own Lab".to_string()
                        );
                    }
                }
                wf.lab_id = Some(actor.lab_id);
            } else if let Some(l) = lab {
                let li = standard_lab_idx(world, l)?;
                wf.lab_id = Some(world.labs[li].id);
            }
            wf.trigger = match trigger.clone().unwrap_or(TriggerSpec::Manual) {
                TriggerSpec::Manual => WorkflowTrigger::Manual,
                TriggerSpec::Interval { minutes } => WorkflowTrigger::Interval { minutes },
                TriggerSpec::Cron { expression } => WorkflowTrigger::Cron { expression },
            };
            wf.enabled = enabled.unwrap_or(false);
            if actor.kind == AgentKind::LabOverseer {
                validate_lo_workflow_schedule(&wf.trigger, wf.enabled)?;
            }
            if steps.is_empty() {
                return Err("a workflow needs at least one step".to_string());
            }
            for (i, step) in steps.iter().enumerate() {
                let ai = agent_idx(world, &step.agent)?;
                let agent = &world.agents[ai];
                if agent.is_overseer() {
                    return Err(format!(
                        "step {}: overseers cannot be workflow steps",
                        i + 1
                    ));
                }
                if actor.kind == AgentKind::LabOverseer && agent.lab_id != actor.lab_id {
                    return Err(format!(
                        "step {}: a Lab Overseer may only use workers in its own Lab",
                        i + 1
                    ));
                }
                wf.steps
                    .push(WorkflowStep::new(i, agent.id, step.prompt.clone()));
            }
            let wf = crate::ui::workflow_panel::prepare_for_save(&wf)?;
            db(world.store.upsert_workflow(&wf))?;
            if actor.kind == AgentKind::LabOverseer {
                guard.record_send(actor.id, now);
            }
            let msg = format!("created workflow \"{}\"", wf.name);
            world.workflows.push(wf);
            Ok(Step::Applied(msg, Vec::new()))
        }

        OverseerAction::TriggerWorkflow { workflow, input } => {
            let wi = found_or_err(
                find_by(world.workflows, workflow, |w| w.id, |w| w.name.as_str()),
                "workflow",
                workflow,
            )?;
            let wf = &world.workflows[wi];
            let origin_depth = if actor.kind == AgentKind::LabOverseer {
                if wf.lab_id != Some(actor.lab_id) {
                    return Err(
                        "a Lab Overseer may only trigger workflows in its own Lab".to_string()
                    );
                }
                if wf.steps.is_empty() {
                    return Err("workflow has no steps".to_string());
                }
                for (i, step) in wf.steps.iter().enumerate() {
                    let valid = world.agents.iter().any(|a| {
                        a.id == step.agent_id
                            && a.kind == AgentKind::Worker
                            && a.lab_id == actor.lab_id
                    });
                    if !valid {
                        return Err(format!(
                            "step {}: a Lab Overseer may only trigger workflows whose steps are all workers in its own Lab",
                            i + 1
                        ));
                    }
                }
                let depth = guard.depth(actor.id).saturating_add(1);
                let max_depth = guard.max_depth();
                if depth > max_depth {
                    return Err(format!("dispatch chain too deep (max {max_depth})"));
                }
                if !guard.can_send(actor.id, now) {
                    return Err("rate limit reached (tasks per minute); wait".to_string());
                }
                guard.record_send(actor.id, now);
                depth
            } else {
                0
            };
            Ok(Step::Applied(
                format!("started workflow \"{}\"", wf.name),
                vec![Effect::TriggerWorkflow {
                    workflow_id: wf.id,
                    input: input.clone().unwrap_or_default(),
                    origin_depth,
                }],
            ))
        }

        OverseerAction::SetScheduler { enabled } => {
            db(world
                .store
                .set_setting("scheduler_enabled", if *enabled { "true" } else { "false" }))?;
            *world.scheduler_enabled = *enabled;
            Ok(Step::Applied(
                format!("scheduler {}", if *enabled { "on" } else { "off" }),
                vec![Effect::SchedulerChanged(*enabled)],
            ))
        }

        OverseerAction::SetTheme { preset } => {
            let found = ThemeConfig::presets()
                .into_iter()
                .find(|p| p.preset_name.eq_ignore_ascii_case(preset.trim()))
                .ok_or_else(|| {
                    let names: Vec<String> = ThemeConfig::presets()
                        .into_iter()
                        .map(|p| p.preset_name)
                        .collect();
                    format!("unknown theme preset \"{preset}\" ({})", names.join(", "))
                })?;
            let msg = format!("theme set to {}", found.preset_name);
            *world.theme = found;
            Ok(Step::Applied(msg, vec![Effect::ThemeChanged]))
        }

        OverseerAction::SetAutoWatch { lab, value } => match lab {
            None => {
                let v = value.ok_or_else(|| {
                    "the global auto-watch default needs value true or false".to_string()
                })?;
                db(world.store.set_auto_watch_default(v))?;
                *world.auto_watch_default = v;
                Ok(Step::Applied(
                    format!("auto-watch default {}", if v { "on" } else { "off" }),
                    Vec::new(),
                ))
            }
            Some(l) => {
                let li = standard_lab_idx(world, l)?;
                let mut updated = world.labs[li].clone();
                updated.auto_watch = *value;
                db(world.store.upsert_lab(&updated))?;
                world.labs[li] = updated;
                Ok(Step::Applied(
                    "Lab auto-watch updated".to_string(),
                    Vec::new(),
                ))
            }
        },

        OverseerAction::Remember { note } => {
            if *remember_count >= MAX_REMEMBER_PER_REPLY {
                return Err(format!(
                    "at most {MAX_REMEMBER_PER_REPLY} Remember actions per reply; consolidate instead"
                ));
            }
            let existing = db(world.store.list_memories(actor.id))?;
            let normalized = check_remember(&existing, note)?;
            let entry =
                db(world
                    .store
                    .add_memory(actor.id, &normalized, false, MemorySource::Overseer))?;
            *remember_count += 1;
            Ok(Step::Applied(
                format!("saved memory #{}", entry.id),
                vec![Effect::MemoryChanged(actor.id)],
            ))
        }

        OverseerAction::ForgetMemory { ids } => {
            if ids.is_empty() {
                return Err("ids must not be empty".to_string());
            }
            let mut unique = Vec::new();
            for &id in ids {
                if id <= 0 {
                    return Err(format!("invalid memory id #{id}"));
                }
                let entry = db(world.store.get_memory(id))?
                    .filter(|e| e.agent_id == actor.id)
                    .ok_or_else(|| format!("unknown memory note #{id}"))?;
                if entry.locked {
                    return Err(format!("note #{id} is locked by the user"));
                }
                if !unique.contains(&id) {
                    unique.push(id);
                }
            }
            let removed = db(world.store.delete_memories(&unique))?;
            Ok(Step::Applied(
                format!("forgot {removed} note(s)"),
                vec![Effect::MemoryChanged(actor.id)],
            ))
        }

        OverseerAction::ReplaceMemory { id, note } => {
            if *id <= 0 {
                return Err(format!("invalid memory id #{id}"));
            }
            let target = db(world.store.get_memory(*id))?
                .filter(|e| e.agent_id == actor.id)
                .ok_or_else(|| format!("unknown memory note #{id}"))?;
            if target.locked {
                return Err(format!("note #{id} is locked by the user"));
            }
            let existing = db(world.store.list_memories(actor.id))?;
            let normalized = check_replace(&existing, *id, note)?;
            db(world
                .store
                .update_memory(*id, &normalized, false, MemorySource::Overseer))?;
            Ok(Step::Applied(
                format!("replaced memory #{id}"),
                vec![Effect::MemoryChanged(actor.id)],
            ))
        }

        OverseerAction::ReportToOverseer { summary } => {
            let summary: String = non_empty(summary, "summary")?
                .chars()
                .take(MAX_REPORT_CHARS)
                .collect();
            // A worker reports to its own Lab's overseer; an LO to the EO.
            let (target, applied) = if actor.kind == AgentKind::Worker {
                let lo = world
                    .agents
                    .iter()
                    .find(|a| a.lab_id == actor.lab_id && a.kind == AgentKind::LabOverseer)
                    .cloned()
                    .ok_or_else(|| "your Lab has no Lab Overseer".to_string())?;
                let msg = format!("reported to the Lab Overseer {}", lo.name);
                (lo, msg)
            } else {
                let eo = world
                    .agents
                    .iter()
                    .find(|a| a.kind == AgentKind::EnvOverseer)
                    .cloned()
                    .ok_or_else(|| "there is no Environment Overseer".to_string())?;
                (eo, "reported to the Environment Overseer".to_string())
            };
            Ok(Step::Applied(
                applied,
                vec![
                    Effect::Report {
                        from: actor.id,
                        to: target.id,
                        summary,
                        depth: guard.depth(actor.id),
                    },
                    Effect::Packet {
                        from_lab: actor.lab_id,
                        to_lab: target.lab_id,
                        from_agent: actor.id,
                        to_agent: target.id,
                        label: "report".to_string(),
                    },
                ],
            ))
        }
    }
}

fn validate_lo_workflow_schedule(trigger: &WorkflowTrigger, enabled: bool) -> Result<(), String> {
    match trigger {
        WorkflowTrigger::Manual => Ok(()),
        WorkflowTrigger::Interval { minutes } => {
            if *minutes < MIN_LO_WORKFLOW_INTERVAL_MINS {
                Err(format!(
                    "Lab Overseer scheduled workflows must have at least {MIN_LO_WORKFLOW_INTERVAL_MINS} minutes between runs (got {minutes}m)"
                ))
            } else {
                Ok(())
            }
        }
        WorkflowTrigger::Cron { expression } => {
            use cron::TimeUnitSpec;

            let schedule = crate::runtime::scheduler::parse_cron_schedule(expression)?;
            let min_gap_secs = MIN_LO_WORKFLOW_INTERVAL_MINS * 60;
            let mut first: Option<u32> = None;
            let mut prev: Option<u32> = None;
            for h in schedule.hours().iter() {
                for m in schedule.minutes().iter() {
                    for s in schedule.seconds().iter() {
                        let t = h * 3600 + m * 60 + s;
                        if let Some(p) = prev {
                            if t.saturating_sub(p) < min_gap_secs {
                                return Err(format!(
                                    "Lab Overseer cron workflows must have at least {MIN_LO_WORKFLOW_INTERVAL_MINS} minutes between time-of-day runs"
                                ));
                            }
                        } else {
                            first = Some(t);
                        }
                        prev = Some(t);
                    }
                }
            }
            let (Some(first_t), Some(last_t)) = (first, prev) else {
                return Err(
                    "Lab Overseer cron workflow has no valid time of day (schedule never fires)"
                        .to_string(),
                );
            };
            let wrap_gap = (86_400 - last_t) + first_t;
            if wrap_gap < min_gap_secs {
                return Err(format!(
                    "Lab Overseer cron workflows must have at least {MIN_LO_WORKFLOW_INTERVAL_MINS} minutes between time-of-day runs (including across midnight)"
                ));
            }
            if enabled
                && crate::runtime::scheduler::compute_next_run(trigger, chrono::Utc::now())?
                    .is_none()
            {
                return Err(
                    "Lab Overseer enabled cron workflow has no future run time (schedule never fires)"
                        .to_string(),
                );
            }
            Ok(())
        }
    }
}

fn apply_role_str(agent: &mut AgentConfig, raw: &str, custom_presets: &[BehaviorPreset]) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        agent.apply_role_preset(None);
    } else if let Some(preset) = find_preset(PresetKind::Role, trimmed, custom_presets) {
        agent.apply_role_preset(Some(&preset));
    } else {
        // Keep free-text role label for backwards compatibility.
        agent.role_id = None;
        agent.role = trimmed.to_string();
    }
}

fn apply_personality_str(
    agent: &mut AgentConfig,
    raw: &str,
    custom_presets: &[BehaviorPreset],
) -> Result<(), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        agent.apply_personality_preset(None);
        return Ok(());
    }
    if let Some(preset) = find_preset(PresetKind::Personality, trimmed, custom_presets) {
        agent.apply_personality_preset(Some(&preset));
        Ok(())
    } else {
        Err(format!("unknown personality \"{trimmed}\""))
    }
}
