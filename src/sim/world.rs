use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use uuid::Uuid;

use crate::model::{
    ActivityChip, ActivityChipKind, AgentConfig, AgentKind, AgentSimState, AgentStatus,
    DiscoveredMcp, Lab, LabLink, LinkKind, McpStatus, StationKind, Workflow,
};

#[derive(Debug, Clone)]
pub struct StationLayout {
    pub kind: StationKind,
    pub label: String,
    pub sublabel: String,
    pub local_min: [f32; 2],
    pub local_size: [f32; 2],
    pub status_dot: Option<McpStatus>,
}

impl StationLayout {
    pub fn center(&self) -> [f32; 2] {
        [
            self.local_min[0] + self.local_size[0] * 0.5,
            self.local_min[1] + self.local_size[1] * 0.5,
        ]
    }
}

#[derive(Debug, Clone)]
pub struct EffectiveConduit {
    pub id: Option<Uuid>,
    pub from_lab_id: Uuid,
    pub to_lab_id: Uuid,
    pub kind: LinkKind,
    pub label: String,
    pub share_workspace_dir: bool,
    pub is_auto: bool,
}

#[derive(Debug, Clone)]
pub struct HandoffPacket {
    pub from_lab: Uuid,
    pub to_lab: Uuid,
    pub from_agent: Uuid,
    pub to_agent: Uuid,
    pub label: String,
    pub progress: f32,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct StationHeat {
    pub hits: u32,
    pub last_hit_elapsed: f32,
}

pub fn station_heat_key(kind: &StationKind) -> String {
    match kind {
        StationKind::IdleLounge => "lounge".to_string(),
        StationKind::ThinkingDesk => "think".to_string(),
        StationKind::Folder(p) => format!("folder:{}", p.to_string_lossy()),
        StationKind::Mcp(m) => format!("mcp:{}", m.to_lowercase()),
        StationKind::Skill(s) => format!("skill:{}", s.to_lowercase()),
        StationKind::ToolCode => "code".to_string(),
        StationKind::ToolTerminal => "shell".to_string(),
        StationKind::ToolWeb => "web".to_string(),
        StationKind::ToolBrowser => "browser".to_string(),
        StationKind::ToolGit => "git".to_string(),
        StationKind::Command => "command".to_string(),
    }
}

fn clean_tool_chip_label(tool_name: &str) -> String {
    if let Some(rest) = tool_name.strip_prefix("mcp__") {
        rest.split_once("__")
            .map(|(_, tool)| tool)
            .unwrap_or(rest)
            .to_string()
    } else if let Some(rest) = tool_name.strip_prefix("mcp_") {
        rest.split_once('_')
            .map(|(_, tool)| tool)
            .unwrap_or(rest)
            .to_string()
    } else {
        tool_name.to_string()
    }
}

pub const SUB_AGENT_FADE_SECS: f32 = 2.5;
pub const SUB_AGENT_MAX_VISIBLE: usize = 6;
pub const SUB_AGENT_ORBIT_RADIUS: f32 = 28.0;
pub const SUB_AGENT_OMEGA: f32 = 0.9;

#[derive(Debug, Clone)]
pub struct SubAgentSim {
    pub key: String,
    pub label: String,
    pub kind: String,
    pub spawned_at: f32,
    pub finished_at: Option<f32>,
    pub defer_finish_to_turn_end: bool,
}

pub fn sub_agent_orbit_angle(slot: usize, visible: usize, elapsed: f32) -> f32 {
    let n = visible.max(1) as f32;
    std::f32::consts::TAU * (slot as f32) / n + elapsed * SUB_AGENT_OMEGA
}

pub fn sub_agent_orbit_offset(slot: usize, visible: usize, elapsed: f32) -> [f32; 2] {
    let a = sub_agent_orbit_angle(slot, visible, elapsed);
    [
        a.cos() * SUB_AGENT_ORBIT_RADIUS,
        a.sin() * SUB_AGENT_ORBIT_RADIUS,
    ]
}

pub fn sorted_sub_agents(sats: &[SubAgentSim]) -> Vec<&SubAgentSim> {
    let mut ordered: Vec<&SubAgentSim> = sats.iter().collect();
    ordered.sort_by(|a, b| {
        a.spawned_at
            .total_cmp(&b.spawned_at)
            .then_with(|| a.key.cmp(&b.key))
    });
    ordered
}

pub struct WorldSim {
    pub agents: HashMap<Uuid, AgentSimState>,
    pub packets: Vec<HandoffPacket>,
    pub elapsed: f32,
    pub agent_chips: HashMap<Uuid, Vec<ActivityChip>>,
    pub station_heat: HashMap<(Uuid, String), StationHeat>,
    pub turn_started_at: HashMap<Uuid, f32>,
    pub sub_agents: HashMap<Uuid, Vec<SubAgentSim>>,
}

impl Default for WorldSim {
    fn default() -> Self {
        Self {
            agents: HashMap::new(),
            packets: Vec::new(),
            elapsed: 0.0,
            agent_chips: HashMap::new(),
            station_heat: HashMap::new(),
            turn_started_at: HashMap::new(),
            sub_agents: HashMap::new(),
        }
    }
}

impl WorldSim {
    pub fn record_status_changed(&mut self, agent_id: Uuid, status: &AgentStatus) {
        if status.is_busy() {
            self.turn_started_at.entry(agent_id).or_insert(self.elapsed);
        } else {
            self.turn_started_at.remove(&agent_id);
            if let Some(chips) = self.agent_chips.get_mut(&agent_id) {
                for chip in chips {
                    if chip.active {
                        chip.active = false;
                        chip.last_touched = self.elapsed;
                    }
                }
            }
            if let Some(sats) = self.sub_agents.get_mut(&agent_id) {
                for sat in sats {
                    if sat.finished_at.is_none() {
                        sat.finished_at = Some(self.elapsed);
                    }
                }
            }
        }
    }

    pub fn record_subagent_spawned(
        &mut self,
        agent_id: Uuid,
        key: String,
        label: String,
        kind: String,
        background: bool,
    ) -> Option<String> {
        let sats = self.sub_agents.entry(agent_id).or_default();
        if let Some(existing) = sats.iter_mut().find(|s| s.key == key) {
            if existing.finished_at.is_some() {
                existing.label = label;
                existing.kind = kind;
                existing.spawned_at = self.elapsed;
                existing.finished_at = None;
                existing.defer_finish_to_turn_end = background;
                return None;
            }
            let old_label = std::mem::replace(&mut existing.label, label);
            existing.kind = kind;
            existing.defer_finish_to_turn_end |= background;
            Some(old_label)
        } else {
            sats.push(SubAgentSim {
                key,
                label,
                kind,
                spawned_at: self.elapsed,
                finished_at: None,
                defer_finish_to_turn_end: background,
            });
            None
        }
    }

    pub fn record_tool_started(
        &mut self,
        lab_id: Uuid,
        agent_id: Uuid,
        call_id: &str,
        tool_name: &str,
        _summary: &str,
        station: &StationKind,
    ) {
        let (kind, label) = match station {
            StationKind::Skill(s) => (ActivityChipKind::Skill, s.clone()),
            StationKind::Mcp(m) => {
                let short = m
                    .strip_prefix("claude.ai ")
                    .or_else(|| m.strip_prefix("plugin:"))
                    .unwrap_or(m)
                    .to_string();
                (ActivityChipKind::Mcp, short)
            }
            _ => (ActivityChipKind::Tool, clean_tool_chip_label(tool_name)),
        };

        let chips = self.agent_chips.entry(agent_id).or_default();
        let mut is_new_call = true;
        if !call_id.is_empty() {
            if let Some(existing) = chips.iter_mut().find(|c| c.call_id == call_id) {
                existing.label = label;
                existing.kind = kind;
                existing.station = station.clone();
                existing.active = true;
                existing.last_touched = self.elapsed;
                is_new_call = false;
            } else {
                chips.push(ActivityChip {
                    call_id: call_id.to_string(),
                    label,
                    kind,
                    station: station.clone(),
                    active: true,
                    last_touched: self.elapsed,
                });
            }
        } else {
            chips.push(ActivityChip {
                call_id: String::new(),
                label,
                kind,
                station: station.clone(),
                active: true,
                last_touched: self.elapsed,
            });
        }

        while chips.len() > 5 {
            if let Some(pos) = chips.iter().position(|c| !c.active) {
                chips.remove(pos);
            } else {
                chips.remove(0);
            }
        }

        let key = (lab_id, station_heat_key(station));
        let heat = self.station_heat.entry(key).or_default();
        if is_new_call || heat.hits == 0 {
            heat.hits = heat.hits.saturating_add(1);
        }
        heat.last_hit_elapsed = self.elapsed;
    }

    pub fn record_tool_finished(&mut self, agent_id: Uuid, call_id: &str) {
        if let Some(chips) = self.agent_chips.get_mut(&agent_id) {
            for chip in chips {
                if chip.call_id == call_id {
                    chip.active = false;
                    chip.last_touched = self.elapsed;
                }
            }
        }
        if let Some(sats) = self.sub_agents.get_mut(&agent_id) {
            for sat in sats {
                if sat.key == call_id && !sat.defer_finish_to_turn_end && sat.finished_at.is_none()
                {
                    sat.finished_at = Some(self.elapsed);
                }
            }
        }
    }

    pub fn active_skills_for_lab(&self, lab_id: Uuid, agents: &[AgentConfig]) -> Vec<String> {
        let mut entries: Vec<(&str, bool, f32)> = Vec::new();
        for agent in agents.iter().filter(|a| a.lab_id == lab_id) {
            if let Some(chips) = self.agent_chips.get(&agent.id) {
                for chip in chips {
                    if chip.kind == ActivityChipKind::Skill {
                        entries.push((&chip.label, chip.active, chip.last_touched));
                    }
                }
            }
        }
        entries.sort_by(|a, b| {
            b.1.cmp(&a.1)
                .then_with(|| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal))
        });
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for (label, _, _) in entries {
            if seen.insert(label.to_lowercase()) {
                out.push(label.to_string());
                if out.len() >= 3 {
                    break;
                }
            }
        }
        out
    }

    pub fn station_heat_info(&self, lab_id: Uuid, kind: &StationKind) -> Option<(u32, f32)> {
        if let Some(heat) = self.station_heat.get(&(lab_id, station_heat_key(kind))) {
            let glow = (1.0 - (self.elapsed - heat.last_hit_elapsed) / 14.0).clamp(0.0, 1.0);
            return Some((heat.hits, glow));
        }
        if let StationKind::Mcp(ref wanted) = kind {
            let wl = wanted.to_lowercase();
            let mut total_hits = 0u32;
            let mut latest_elapsed = f32::NEG_INFINITY;
            for ((lid, key), heat) in &self.station_heat {
                if *lid != lab_id {
                    continue;
                }
                if let Some(kl) = key.strip_prefix("mcp:") {
                    if kl == wl || kl.contains(&wl) || wl.contains(kl) {
                        total_hits = total_hits.saturating_add(heat.hits);
                        latest_elapsed = latest_elapsed.max(heat.last_hit_elapsed);
                    }
                }
            }
            if total_hits > 0 {
                let glow = (1.0 - (self.elapsed - latest_elapsed) / 14.0).clamp(0.0, 1.0);
                return Some((total_hits, glow));
            }
        }
        None
    }

    pub fn turn_elapsed_secs(&self, agent_id: Uuid) -> Option<f32> {
        self.turn_started_at
            .get(&agent_id)
            .map(|t| (self.elapsed - *t).max(0.0))
    }

    pub fn fire_packet(
        &mut self,
        from_lab: Uuid,
        to_lab: Uuid,
        from_agent: Uuid,
        to_agent: Uuid,
        label: String,
    ) {
        self.packets.push(HandoffPacket {
            from_lab,
            to_lab,
            from_agent,
            to_agent,
            label,
            progress: 0.0,
        });
    }

    pub fn step(
        &mut self,
        dt: f32,
        labs: &[Lab],
        agents: &[AgentConfig],
        statuses: &HashMap<Uuid, AgentStatus>,
    ) {
        let dt = dt.clamp(0.001, 0.1);
        self.elapsed += dt;

        for pkt in &mut self.packets {
            pkt.progress += dt * 0.65;
        }
        self.packets.retain(|p| p.progress < 1.0);

        for chips in self.agent_chips.values_mut() {
            chips.retain(|c| c.active || (self.elapsed - c.last_touched) <= CHIP_FADE_SECS);
        }
        self.agent_chips.retain(|_, chips| !chips.is_empty());

        for sats in self.sub_agents.values_mut() {
            sats.retain(|s| {
                s.finished_at
                    .is_none_or(|t| (self.elapsed - t) <= SUB_AGENT_FADE_SECS)
            });
        }
        self.sub_agents.retain(|_, sats| !sats.is_empty());

        let busy_labs: HashSet<Uuid> = agents
            .iter()
            .filter(|a| statuses.get(&a.id).is_some_and(|s| s.is_busy()))
            .map(|a| a.lab_id)
            .collect();
        self.station_heat.retain(|(lab_id, _), heat| {
            busy_labs.contains(lab_id) || (self.elapsed - heat.last_hit_elapsed) <= 45.0
        });

        for lab in labs {
            let lab_agents: Vec<&AgentConfig> =
                agents.iter().filter(|a| a.lab_id == lab.id).collect();
            for (agent_id, pos) in lab_agent_positions(lab, &lab_agents) {
                let status = statuses
                    .get(&agent_id)
                    .cloned()
                    .unwrap_or(AgentStatus::Idle);
                let seed = (agent_id.as_u128() % 997) as f32;
                let state = self
                    .agents
                    .entry(agent_id)
                    .or_insert_with(|| AgentSimState {
                        local_pos: pos,
                        bob_phase: seed * 0.13,
                        pulse_phase: 0.0,
                        active_station: StationKind::IdleLounge,
                        activity_label: "Idle".to_string(),
                    });
                state.local_pos = pos;
                state.bob_phase += dt * if status.is_busy() { 5.2 } else { 2.0 };
                state.pulse_phase += dt * 3.5;
                state.active_station = status.target_station();
                state.activity_label = status.short_text();
            }
        }

        let valid_ids: HashSet<Uuid> = agents.iter().map(|a| a.id).collect();
        self.agents.retain(|id, _| valid_ids.contains(id));
        self.agent_chips.retain(|id, _| valid_ids.contains(id));
        self.turn_started_at.retain(|id, _| valid_ids.contains(id));
        self.sub_agents.retain(|id, _| valid_ids.contains(id));
    }
}

pub fn resolve_station<'a>(
    stations: &'a [StationLayout],
    target: &StationKind,
) -> Option<&'a StationLayout> {
    if let Some(st) = stations.iter().find(|s| &s.kind == target) {
        return Some(st);
    }
    match target {
        StationKind::Mcp(wanted) => {
            let wl = wanted.to_lowercase();
            stations.iter().find(|s| match &s.kind {
                StationKind::Mcp(name) => {
                    let nl = name.to_lowercase();
                    nl == wl || nl.contains(&wl) || wl.contains(&nl)
                }
                _ => false,
            })
        }
        StationKind::Skill(wanted) => {
            let wl = wanted.to_lowercase();
            stations.iter().find(|s| match &s.kind {
                StationKind::Skill(name) => name.to_lowercase() == wl,
                _ => false,
            })
        }
        _ => None,
    }
}

pub fn find_station_anchor(
    stations: &[StationLayout],
    target: &StationKind,
    lab_size: [f32; 2],
) -> [f32; 2] {
    if let Some(st) = resolve_station(stations, target) {
        return st.center();
    }
    let same_family = |s: &&StationLayout| match target {
        StationKind::Mcp(_) => matches!(s.kind, StationKind::Mcp(_)),
        StationKind::Skill(_) => matches!(s.kind, StationKind::Skill(_)),
        StationKind::Folder(_) => matches!(s.kind, StationKind::Folder(_)),
        _ => false,
    };
    stations
        .iter()
        .find(same_family)
        .map(|s| s.center())
        .unwrap_or([lab_size[0] * 0.5, lab_size[1] * 0.5])
}

#[derive(Debug, Clone, PartialEq)]
pub struct LiveEdge {
    pub anchor: [f32; 2],
    pub kind: StationKind,
    pub active: bool,
    pub glow: f32,
}

pub fn agent_live_edges(
    sim: &WorldSim,
    agent_id: Uuid,
    stations: &[StationLayout],
) -> Vec<LiveEdge> {
    let Some(chips) = sim.agent_chips.get(&agent_id) else {
        return Vec::new();
    };
    let mut edges: Vec<LiveEdge> = Vec::new();
    for chip in chips {
        let glow = if chip.active {
            1.0
        } else {
            (1.0 - (sim.elapsed - chip.last_touched) / CHIP_FADE_SECS).clamp(0.0, 1.0)
        };
        if glow <= 0.0 {
            continue;
        }
        let Some(st) = resolve_station(stations, &chip.station) else {
            continue;
        };
        if let Some(existing) = edges.iter_mut().find(|e| e.kind == st.kind) {
            existing.active |= chip.active;
            existing.glow = existing.glow.max(glow);
        } else {
            edges.push(LiveEdge {
                anchor: st.center(),
                kind: st.kind.clone(),
                active: chip.active,
                glow,
            });
        }
    }
    edges
}

pub const CHIP_FADE_SECS: f32 = 12.0;

const RING_SPACING: f32 = 60.0;
const RING_MIN_RADIUS: f32 = 56.0;
const RING_GAP: f32 = 48.0;
const RING_MAX_RADIUS: f32 = 170.0;
const SINGLE_RING_MAX: usize = 8;
const RING_SIDE_PAD: f32 = 18.0;
const RING_TOP_PAD: f32 = 38.0;
const RING_BOTTOM_PAD: f32 = 34.0;
const STRIP_TOP_FROM_BOTTOM: f32 = 68.0;

fn notes_offset_for(lab: &Lab) -> f32 {
    if lab.notes.trim().is_empty() {
        0.0
    } else {
        18.0
    }
}

pub fn ring_center(lab_size: [f32; 2], notes_offset: f32) -> ([f32; 2], f32) {
    let [w, h] = lab_size;
    let left = 12.0 + 122.0_f32.min(w * 0.27) + RING_SIDE_PAD;
    let right = w - 12.0 - 128.0_f32.min(w * 0.28) - RING_SIDE_PAD;
    let top = 62.0 + notes_offset + RING_TOP_PAD;
    let bottom = h - STRIP_TOP_FROM_BOTTOM - RING_BOTTOM_PAD;
    let center = [(left + right) * 0.5, (top + bottom) * 0.5];
    let max_radius = ((right - left) * 0.5).min((bottom - top) * 0.5).max(0.0);
    (center, max_radius)
}

fn ring_split(n: usize) -> (usize, usize) {
    if n <= SINGLE_RING_MAX {
        (0, n)
    } else {
        (n / 3, n - n / 3)
    }
}

fn radius_for_count(count: usize) -> f32 {
    (count as f32 * RING_SPACING / std::f32::consts::TAU).max(RING_MIN_RADIUS)
}

fn required_ring_radius(n: usize) -> f32 {
    match ring_split(n) {
        (0, outer) => radius_for_count(outer),
        (inner, outer) => radius_for_count(outer).max(radius_for_count(inner) + RING_GAP),
    }
}

pub fn ring_min_lab_size(ring_agents: usize, notes_offset: f32) -> [f32; 2] {
    let r = required_ring_radius(ring_agents);
    let w = 12.0 + 122.0 + 12.0 + 128.0 + RING_SIDE_PAD * 2.0 + r * 2.0;
    let h = 62.0 + notes_offset + RING_TOP_PAD + RING_BOTTOM_PAD + STRIP_TOP_FROM_BOTTOM + r * 2.0;
    [w, h]
}

pub fn ring_layout(lab_size: [f32; 2], notes_offset: f32, n: usize) -> Vec<[f32; 2]> {
    let (center, max_radius) = ring_center(lab_size, notes_offset);
    let cap = RING_MAX_RADIUS.max(required_ring_radius(n));
    let outer_r = max_radius.min(cap).max(RING_MIN_RADIUS);
    let (inner_n, outer_n) = ring_split(n);
    let inner_r = (outer_r - RING_GAP).max(RING_MIN_RADIUS * 0.8);
    let ring = |count: usize, radius: f32, stagger: f32| {
        (0..count).map(move |i| {
            let angle = -std::f32::consts::FRAC_PI_2
                + (i as f32 + stagger) * std::f32::consts::TAU / count as f32;
            [
                center[0] + radius * angle.cos(),
                center[1] + radius * angle.sin(),
            ]
        })
    };
    let stagger = if inner_n > 0 { 0.5 } else { 0.0 };
    ring(inner_n, inner_r, 0.0)
        .chain(ring(outer_n, outer_r, stagger))
        .collect()
}

fn center_kind_for(lab: &Lab) -> AgentKind {
    if lab.is_command() {
        AgentKind::EnvOverseer
    } else {
        AgentKind::LabOverseer
    }
}

pub fn ring_agent_count(lab: &Lab, lab_agents: &[&AgentConfig]) -> usize {
    let center_kind = center_kind_for(lab);
    let has_center = lab_agents.iter().any(|a| a.kind == center_kind);
    lab_agents.len() - usize::from(has_center)
}

pub fn lab_agent_positions(lab: &Lab, lab_agents: &[&AgentConfig]) -> Vec<(Uuid, [f32; 2])> {
    let center_kind = center_kind_for(lab);
    let mut ordered: Vec<&AgentConfig> = lab_agents.to_vec();
    ordered.sort_by(|a, b| a.created_at.cmp(&b.created_at).then(a.id.cmp(&b.id)));
    let center_agent = ordered.iter().position(|a| a.kind == center_kind);
    let center_agent = center_agent.map(|i| ordered.remove(i));

    let notes_offset = notes_offset_for(lab);
    let mut out = Vec::with_capacity(lab_agents.len());
    if let Some(a) = center_agent {
        out.push((a.id, ring_center(lab.canvas_size, notes_offset).0));
    }
    let slots = ring_layout(lab.canvas_size, notes_offset, ordered.len());
    out.extend(ordered.iter().zip(slots).map(|(a, pos)| (a.id, pos)));
    out
}

pub fn collect_linked_dirs_for_lab(
    lab_id: Uuid,
    labs_map: &HashMap<Uuid, &Lab>,
    links: &[LabLink],
) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for link in links {
        if link.share_workspace_dir && link.from_lab_id == lab_id {
            if let Some(target) = labs_map.get(&link.to_lab_id).filter(|l| !l.is_command()) {
                if !out.contains(&target.root_path) {
                    out.push(target.root_path.clone());
                }
            }
        }
    }
    out
}

pub fn effective_lab_size(lab: &Lab) -> [f32; 2] {
    if lab.collapsed {
        [lab.canvas_size[0], 78.0]
    } else {
        lab.canvas_size
    }
}

pub fn compute_lab_auto_fit_size(
    lab: &Lab,
    lab_agents: &[&AgentConfig],
    linked_dirs: &[PathBuf],
    all_mcps: &[DiscoveredMcp],
    active_skills: &[String],
) -> [f32; 2] {
    let mut folders = lab.all_folders();
    for d in linked_dirs {
        if !folders.contains(d) {
            folders.push(d.clone());
        }
    }
    let folder_count = folders.len().clamp(1, 6);

    let active_providers: HashSet<_> = lab_agents.iter().map(|a| a.provider).collect();
    let mut seen_mcps = HashSet::new();
    for m in all_mcps {
        let include = if !lab.pinned_mcps.is_empty() {
            lab.pinned_mcps
                .iter()
                .any(|p| p.eq_ignore_ascii_case(&m.name))
        } else if active_providers.is_empty() {
            m.status != McpStatus::Disabled
        } else {
            active_providers.contains(&m.provider) && m.status != McpStatus::Disabled
        };
        if include {
            seen_mcps.insert(m.name.to_lowercase());
        }
    }
    let mcp_count = seen_mcps.len().min(6);
    let skill_count = active_skills.len().min(3);
    let notes_offset = notes_offset_for(lab);

    let left_h = 62.0 + notes_offset + (folder_count as f32) * 34.0 + 78.0;
    let skill_block = if skill_count > 0 {
        18.0 + (skill_count as f32) * 28.0
    } else {
        0.0
    };
    let right_h = 62.0 + notes_offset + (mcp_count as f32) * 32.0 + skill_block + 78.0;
    let ring = ring_min_lab_size(ring_agent_count(lab, lab_agents), notes_offset);
    let raw_h = left_h.max(right_h).max(ring[1]).max(340.0);

    let skill_bonus_w: f32 = if skill_count > 0 { 32.0 } else { 0.0 };
    let raw_w = (520.0 + skill_bonus_w).max(ring[0]);

    let snapped_w = ((raw_w / 32.0).ceil() * 32.0).max(512.0);
    let snapped_h = ((raw_h / 32.0).ceil() * 32.0).max(352.0);
    [snapped_w, snapped_h]
}

fn command_lab_stations(lab: &Lab, mut stations: Vec<StationLayout>) -> Vec<StationLayout> {
    push_tool_bay(&mut stations, lab.canvas_size[0], lab.canvas_size[1]);
    stations
}

fn push_tool_bay(stations: &mut Vec<StationLayout>, w: f32, h: f32) {
    let tools = [
        (StationKind::ToolCode, "CODE", "files"),
        (StationKind::ToolTerminal, "SHELL", "bash"),
        (StationKind::ToolWeb, "WEB", "net"),
        (StationKind::ToolBrowser, "BROWSER", "cdp"),
        (StationKind::ToolGit, "GIT", "vcs"),
    ];
    let bay_left = 14.0;
    let bay_right = w - 14.0;
    let gap = 8.0;
    let tool_w = ((bay_right - bay_left - gap * 4.0) / 5.0).max(58.0);
    let tool_y = h - 42.0;
    for (i, (kind, label, sub)) in tools.into_iter().enumerate() {
        stations.push(StationLayout {
            kind,
            label: label.to_string(),
            sublabel: sub.to_string(),
            local_min: [bay_left + (i as f32) * (tool_w + gap), tool_y],
            local_size: [tool_w, 30.0],
            status_dot: None,
        });
    }
}

pub fn compute_lab_stations(
    lab: &Lab,
    lab_agents: &[&AgentConfig],
    linked_dirs: &[PathBuf],
    all_mcps: &[DiscoveredMcp],
    active_skills: &[String],
) -> Vec<StationLayout> {
    let mut stations = Vec::new();
    let w = lab.canvas_size[0];
    let h = lab.canvas_size[1];
    let notes_offset = notes_offset_for(lab);
    let col_top_y = 62.0 + notes_offset;
    let col_avail_h = (h - 72.0 - col_top_y).max(34.0);

    let mut folders = lab.all_folders();
    for d in linked_dirs {
        if !folders.contains(d) {
            folders.push(d.clone());
        }
    }
    let col_w = 122.0_f32.min(w * 0.27);
    let max_folders = ((col_avail_h / 34.0).floor() as usize).clamp(1, 6);
    for (i, folder) in folders.iter().take(max_folders).enumerate() {
        let name = folder
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| folder.display().to_string());
        let sub = if i == 0 {
            "root".to_string()
        } else if linked_dirs.contains(folder) {
            "linked".to_string()
        } else {
            "mount".to_string()
        };
        stations.push(StationLayout {
            kind: StationKind::Folder(folder.clone()),
            label: name,
            sublabel: sub,
            local_min: [12.0, col_top_y + (i as f32) * 34.0],
            local_size: [col_w, 28.0],
            status_dot: None,
        });
    }

    if lab.is_command() {
        return command_lab_stations(lab, stations);
    }

    let active_providers: HashSet<_> = lab_agents
        .iter()
        .filter(|a| !a.is_overseer())
        .map(|a| a.provider)
        .collect();
    let mut filtered_mcps: Vec<&DiscoveredMcp> = all_mcps
        .iter()
        .filter(|m| {
            if !lab.pinned_mcps.is_empty() {
                lab.pinned_mcps
                    .iter()
                    .any(|p| p.eq_ignore_ascii_case(&m.name))
            } else if active_providers.is_empty() {
                m.status != McpStatus::Disabled
            } else {
                active_providers.contains(&m.provider) && m.status != McpStatus::Disabled
            }
        })
        .collect();

    filtered_mcps.sort_by_key(|m| match m.status {
        McpStatus::Connected => 0,
        McpStatus::NeedsAuth => 1,
        McpStatus::Unknown => 2,
        McpStatus::Disabled => 3,
    });
    let mut seen_names = HashSet::new();
    let mut unique_mcps = Vec::new();
    for m in filtered_mcps {
        let key = m.name.to_lowercase();
        if seen_names.insert(key) {
            unique_mcps.push(m);
        }
    }

    let right_w = 128.0_f32.min(w * 0.28);
    let skill_count = active_skills.len().min(3);
    let skill_block_h = if skill_count > 0 {
        18.0 + (skill_count as f32) * 28.0
    } else {
        0.0
    };
    let max_mcps = if skill_count > 0 {
        let mcp_avail = (col_avail_h - skill_block_h).max(0.0);
        ((mcp_avail / 32.0).floor() as usize).min(6)
    } else {
        ((col_avail_h / 32.0).floor() as usize).clamp(1, 6)
    };

    let mut placed_mcps = 0usize;
    for (i, mcp) in unique_mcps.iter().take(max_mcps).enumerate() {
        let short_name = mcp
            .name
            .strip_prefix("claude.ai ")
            .or_else(|| mcp.name.strip_prefix("plugin:"))
            .unwrap_or(&mcp.name)
            .to_string();
        stations.push(StationLayout {
            kind: StationKind::Mcp(mcp.name.clone()),
            label: short_name,
            sublabel: mcp.provider.short_badge().to_string(),
            local_min: [w - right_w - 12.0, col_top_y + (i as f32) * 32.0],
            local_size: [right_w, 26.0],
            status_dot: Some(mcp.status),
        });
        placed_mcps += 1;
    }

    if skill_count > 0 {
        let skills_start_y =
            col_top_y + (placed_mcps as f32) * 32.0 + if placed_mcps > 0 { 18.0 } else { 14.0 };
        for (i, skill) in active_skills.iter().take(skill_count).enumerate() {
            stations.push(StationLayout {
                kind: StationKind::Skill(skill.clone()),
                label: skill.clone(),
                sublabel: "skill".to_string(),
                local_min: [w - right_w - 12.0, skills_start_y + (i as f32) * 28.0],
                local_size: [right_w, 24.0],
                status_dot: None,
            });
        }
    }

    push_tool_bay(&mut stations, w, h);

    stations
}

pub fn derive_effective_conduits(
    labs: &[Lab],
    agents: &[AgentConfig],
    explicit_links: &[LabLink],
    workflows: &[Workflow],
) -> Vec<EffectiveConduit> {
    let mut conduits = Vec::new();
    let mut seen_auto: HashSet<(Uuid, Uuid, LinkKind)> = HashSet::new();

    for link in explicit_links {
        if link.from_lab_id == link.to_lab_id {
            continue;
        }
        conduits.push(EffectiveConduit {
            id: Some(link.id),
            from_lab_id: link.from_lab_id,
            to_lab_id: link.to_lab_id,
            kind: link.kind,
            label: if link.label.is_empty() {
                if link.share_workspace_dir {
                    "Shared Workspace".to_string()
                } else {
                    link.kind.label().to_string()
                }
            } else {
                link.label.clone()
            },
            share_workspace_dir: link.share_workspace_dir,
            is_auto: false,
        });
        seen_auto.insert((link.from_lab_id, link.to_lab_id, link.kind));
    }

    if let Some(cmd) = labs.iter().find(|l| l.is_command()) {
        for lab in labs.iter().filter(|l| !l.is_command()) {
            conduits.push(EffectiveConduit {
                id: None,
                from_lab_id: cmd.id,
                to_lab_id: lab.id,
                kind: LinkKind::Overseer,
                label: "Overseer".to_string(),
                share_workspace_dir: false,
                is_auto: true,
            });
        }
    }

    let agent_lab: HashMap<Uuid, Uuid> = agents.iter().map(|a| (a.id, a.lab_id)).collect();
    for wf in workflows {
        for pair in wf.steps.windows(2) {
            let Some(&from_lab) = agent_lab.get(&pair[0].agent_id) else {
                continue;
            };
            let Some(&to_lab) = agent_lab.get(&pair[1].agent_id) else {
                continue;
            };
            if from_lab != to_lab && seen_auto.insert((from_lab, to_lab, LinkKind::WorkflowHandoff))
            {
                conduits.push(EffectiveConduit {
                    id: None,
                    from_lab_id: from_lab,
                    to_lab_id: to_lab,
                    kind: LinkKind::WorkflowHandoff,
                    label: format!("Handoff: {}", wf.name),
                    share_workspace_dir: false,
                    is_auto: true,
                });
            }
        }
    }

    for i in 0..labs.len() {
        for j in (i + 1)..labs.len() {
            let a = &labs[i];
            let b = &labs[j];
            if a.is_command() || b.is_command() {
                continue;
            }
            let a_folders = a.all_folders();
            let b_folders = b.all_folders();
            let shared = a_folders.iter().find(|fa| b_folders.contains(fa));
            if let Some(shared_path) = shared {
                let already = conduits.iter().any(|c| {
                    ((c.from_lab_id == a.id && c.to_lab_id == b.id)
                        || (c.from_lab_id == b.id && c.to_lab_id == a.id))
                        && (c.kind == LinkKind::SharedFolder || c.share_workspace_dir)
                });
                if !already {
                    let fname = shared_path
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| shared_path.display().to_string());
                    conduits.push(EffectiveConduit {
                        id: None,
                        from_lab_id: a.id,
                        to_lab_id: b.id,
                        kind: LinkKind::SharedFolder,
                        label: format!("Shared: {}", fname),
                        share_workspace_dir: true,
                        is_auto: true,
                    });
                }
            }
        }
    }

    conduits
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dist(a: [f32; 2], b: [f32; 2]) -> f32 {
        ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
    }

    fn check_ring(n: usize) {
        let size = ring_min_lab_size(n, 0.0).map(|v| v.max(520.0));
        let pts = ring_layout(size, 0.0, n);
        assert_eq!(pts.len(), n);
        let (center, _) = ring_center(size, 0.0);
        let (inner_n, _) = ring_split(n);
        for (i, a) in pts.iter().enumerate() {
            assert!(
                a[0] > 0.0 && a[0] < size[0] && a[1] > 0.0 && a[1] < size[1],
                "{a:?}"
            );
            assert!(
                dist(*a, center) >= RING_MIN_RADIUS * 0.8 - 0.01,
                "clear of center"
            );
            for b in &pts[i + 1..] {
                assert!(dist(*a, *b) > 30.0, "n={n}: {a:?} vs {b:?} too close");
            }
        }
        for ring in [&pts[..inner_n], &pts[inner_n..]] {
            if let Some(first) = ring.first() {
                let r = dist(*first, center);
                for p in ring {
                    assert!((dist(*p, center) - r).abs() < 0.01, "n={n}");
                }
            }
        }
    }

    #[test]
    fn ring_layout_places_distinct_equidistant_points_inside_the_lab() {
        for n in [1, 3, 9, 12] {
            check_ring(n);
        }
        assert!(ring_layout([520.0, 360.0], 0.0, 0).is_empty());
    }

    #[test]
    fn ring_splits_into_two_rings_past_eight_agents() {
        assert_eq!(ring_split(8), (0, 8));
        assert_eq!(ring_split(9), (3, 6));
        assert_eq!(ring_split(12), (4, 8));
    }

    #[test]
    fn ring_stays_clear_of_the_side_columns_and_bay() {
        let size = [520.0, 360.0];
        let (center, max_r) = ring_center(size, 0.0);
        let left_col_right = 12.0 + 122.0_f32.min(size[0] * 0.27);
        let right_col_left = size[0] - 12.0 - 128.0_f32.min(size[0] * 0.28);
        for p in ring_layout(size, 0.0, 4) {
            assert!(p[0] > left_col_right && p[0] < right_col_left, "{p:?}");
            assert!(p[1] < size[1] - STRIP_TOP_FROM_BOTTOM, "{p:?}");
        }
        assert!(max_r > RING_MIN_RADIUS, "default Lab fits a ring");
        assert!(center[0] > left_col_right && center[0] < right_col_left);
    }

    #[test]
    fn auto_fit_grows_with_worker_count() {
        let lab = Lab::new("A", PathBuf::from("/tmp/a"), [0.0, 0.0]);
        let few: Vec<AgentConfig> = (0..2)
            .map(|i| AgentConfig::new(lab.id, format!("w{i}"), "", crate::model::Provider::Agy))
            .collect();
        let many: Vec<AgentConfig> = (0..12)
            .map(|i| AgentConfig::new(lab.id, format!("w{i}"), "", crate::model::Provider::Agy))
            .collect();
        let few_refs: Vec<&AgentConfig> = few.iter().collect();
        let many_refs: Vec<&AgentConfig> = many.iter().collect();
        let small = compute_lab_auto_fit_size(&lab, &few_refs, &[], &[], &[]);
        let big = compute_lab_auto_fit_size(&lab, &many_refs, &[], &[], &[]);
        assert!(big[0] >= small[0] && big[1] > small[1], "{small:?} {big:?}");
        let (_, max_r) = ring_center(big, 0.0);
        assert!(
            max_r >= required_ring_radius(12) - 0.01,
            "auto-fit Lab holds the ring"
        );
    }

    #[test]
    fn overseer_takes_the_center_only_in_its_own_lab_kind() {
        let lab = Lab::new("A", PathBuf::from("/tmp/a"), [0.0, 0.0]);
        let lo = AgentConfig::new_lab_overseer(lab.id, crate::model::Provider::Claude);
        let w = AgentConfig::new(lab.id, "w", "", crate::model::Provider::Agy);
        let pos = lab_agent_positions(&lab, &[&w, &lo]);
        let (center, _) = ring_center(lab.canvas_size, 0.0);
        assert_eq!(pos.iter().find(|(id, _)| *id == lo.id).unwrap().1, center);
        assert_ne!(pos.iter().find(|(id, _)| *id == w.id).unwrap().1, center);

        let pos = lab_agent_positions(&lab, &[&w]);
        assert_ne!(pos[0].1, center);
    }

    #[test]
    fn spawn_creates_a_satellite_and_a_repeated_key_upserts() {
        let mut sim = WorldSim {
            elapsed: 1.0,
            ..Default::default()
        };
        let agent_id = Uuid::new_v4();
        assert!(sim
            .record_subagent_spawned(
                agent_id,
                "k1".into(),
                "sub-agent".into(),
                String::new(),
                false,
            )
            .is_none());
        sim.elapsed = 2.5;
        assert_eq!(
            sim.record_subagent_spawned(
                agent_id,
                "k1".into(),
                "Audit parser".into(),
                "Explore".into(),
                true,
            ),
            Some("sub-agent".to_string())
        );
        let sats = sim.sub_agents.get(&agent_id).unwrap();
        assert_eq!(sats.len(), 1);
        assert_eq!(sats[0].label, "Audit parser");
        assert_eq!(sats[0].kind, "Explore");
        assert_eq!(sats[0].spawned_at, 1.0);
        assert!(sats[0].defer_finish_to_turn_end);
        assert!(sats[0].finished_at.is_none());
    }

    #[test]
    fn finish_marks_the_satellite_and_step_prunes_it_after_the_fade() {
        let lab = Lab::new("A", PathBuf::from("/tmp/a"), [0.0, 0.0]);
        let agent = AgentConfig::new(lab.id, "w", "", crate::model::Provider::Claude);
        let statuses = HashMap::from([(agent.id, AgentStatus::Thinking)]);
        let mut sim = WorldSim {
            elapsed: 1.0,
            ..Default::default()
        };
        sim.record_subagent_spawned(
            agent.id,
            "c1".into(),
            "Task".into(),
            "Explore".into(),
            false,
        );
        sim.elapsed = 2.0;
        sim.record_tool_finished(agent.id, "c1");
        assert_eq!(sim.sub_agents[&agent.id][0].finished_at, Some(2.0));

        for _ in 0..20 {
            sim.step(
                0.1,
                std::slice::from_ref(&lab),
                std::slice::from_ref(&agent),
                &statuses,
            );
        }
        assert!(sim.sub_agents.contains_key(&agent.id));

        for _ in 0..10 {
            sim.step(
                0.1,
                std::slice::from_ref(&lab),
                std::slice::from_ref(&agent),
                &statuses,
            );
        }
        assert!(!sim.sub_agents.contains_key(&agent.id));
    }

    #[test]
    fn background_satellite_ignores_an_early_tool_result_and_clears_when_the_agent_stops_being_busy(
    ) {
        let mut sim = WorldSim {
            elapsed: 1.0,
            ..Default::default()
        };
        let agent_id = Uuid::new_v4();
        sim.record_subagent_spawned(agent_id, "bg1".into(), "Bg".into(), "Explore".into(), true);
        sim.elapsed = 1.5;
        sim.record_tool_finished(agent_id, "bg1");
        assert!(sim.sub_agents[&agent_id][0].finished_at.is_none());

        sim.elapsed = 4.0;
        sim.record_status_changed(agent_id, &AgentStatus::Idle);
        assert_eq!(sim.sub_agents[&agent_id][0].finished_at, Some(4.0));
    }

    #[test]
    fn agent_going_idle_finishes_every_unfinished_satellite() {
        let mut sim = WorldSim {
            elapsed: 1.0,
            ..Default::default()
        };
        let agent_id = Uuid::new_v4();
        sim.record_subagent_spawned(agent_id, "a".into(), "A".into(), String::new(), false);
        sim.record_subagent_spawned(agent_id, "b".into(), "B".into(), String::new(), true);
        sim.elapsed = 2.0;
        sim.record_tool_finished(agent_id, "a");
        sim.elapsed = 5.0;
        sim.record_status_changed(agent_id, &AgentStatus::Idle);
        let sats = &sim.sub_agents[&agent_id];
        assert_eq!(sats[0].finished_at, Some(2.0));
        assert_eq!(sats[1].finished_at, Some(5.0));
    }

    #[test]
    fn deleting_an_agent_drops_its_satellites() {
        let lab = Lab::new("A", PathBuf::from("/tmp/a"), [0.0, 0.0]);
        let agent = AgentConfig::new(lab.id, "w", "", crate::model::Provider::Claude);
        let mut sim = WorldSim::default();
        sim.record_subagent_spawned(agent.id, "k".into(), "K".into(), String::new(), false);
        sim.step(0.05, &[lab], &[], &HashMap::new());
        assert!(!sim.sub_agents.contains_key(&agent.id));
    }

    #[test]
    fn satellites_do_not_change_agent_ring_positions() {
        let lab = Lab::new("A", PathBuf::from("/tmp/a"), [0.0, 0.0]);
        let a1 = AgentConfig::new(lab.id, "w1", "", crate::model::Provider::Claude);
        let a2 = AgentConfig::new(lab.id, "w2", "", crate::model::Provider::Agy);
        let agents = vec![a1.clone(), a2.clone()];
        let statuses = HashMap::new();

        let mut sim_without = WorldSim::default();
        sim_without.step(0.05, std::slice::from_ref(&lab), &agents, &statuses);

        let mut sim_with = WorldSim::default();
        for i in 0..8 {
            sim_with.record_subagent_spawned(
                a1.id,
                format!("k{i}"),
                format!("S{i}"),
                "Explore".into(),
                false,
            );
        }
        sim_with.step(0.05, &[lab], &agents, &statuses);

        assert_eq!(sim_with.agents.len(), 2);
        assert_eq!(
            sim_with.agents[&a1.id].local_pos,
            sim_without.agents[&a1.id].local_pos
        );
        assert_eq!(
            sim_with.agents[&a2.id].local_pos,
            sim_without.agents[&a2.id].local_pos
        );
    }

    #[test]
    fn orbit_angle_is_deterministic_and_evenly_spaced() {
        let a0 = sub_agent_orbit_angle(0, 4, 2.0);
        let a1 = sub_agent_orbit_angle(1, 4, 2.0);
        let a2 = sub_agent_orbit_angle(2, 4, 2.0);
        let a3 = sub_agent_orbit_angle(3, 4, 2.0);
        assert_eq!(a0, sub_agent_orbit_angle(0, 4, 2.0));
        let step = std::f32::consts::FRAC_PI_2;
        assert!((a1 - a0 - step).abs() < 1e-5);
        assert!((a2 - a1 - step).abs() < 1e-5);
        assert!((a3 - a2 - step).abs() < 1e-5);

        let o0 = sub_agent_orbit_offset(0, 4, 0.0);
        assert!((o0[0] - SUB_AGENT_ORBIT_RADIUS).abs() < 1e-5);
        assert!(o0[1].abs() < 1e-5);
    }

    #[test]
    fn fading_satellites_keep_their_orbit_slot_until_pruned() {
        let lab = Lab::new("A", PathBuf::from("/tmp/a"), [0.0, 0.0]);
        let agent = AgentConfig::new(lab.id, "w", "", crate::model::Provider::Claude);
        let statuses = HashMap::from([(agent.id, AgentStatus::Thinking)]);
        let mut sim = WorldSim {
            elapsed: 1.0,
            ..Default::default()
        };

        sim.record_subagent_spawned(agent.id, "k1".into(), "First".into(), String::new(), false);
        sim.elapsed = 2.0;
        sim.record_subagent_spawned(agent.id, "k2".into(), "Second".into(), String::new(), false);
        sim.elapsed = 3.0;
        sim.record_tool_finished(agent.id, "k1");

        sim.step(
            0.1,
            std::slice::from_ref(&lab),
            std::slice::from_ref(&agent),
            &statuses,
        );
        let ordered = sorted_sub_agents(&sim.sub_agents[&agent.id]);
        assert_eq!(ordered.len(), 2);
        assert_eq!(ordered[0].key, "k1");
        assert_eq!(ordered[1].key, "k2");

        for _ in 0..30 {
            sim.step(
                0.1,
                std::slice::from_ref(&lab),
                std::slice::from_ref(&agent),
                &statuses,
            );
        }
        let ordered = sorted_sub_agents(&sim.sub_agents[&agent.id]);
        assert_eq!(ordered.len(), 1);
        assert_eq!(ordered[0].key, "k2");
    }

    #[test]
    fn reusing_a_fading_key_restarts_the_satellite() {
        let mut sim = WorldSim {
            elapsed: 1.0,
            ..Default::default()
        };
        let agent_id = Uuid::new_v4();
        sim.record_subagent_spawned(
            agent_id,
            "step-3:0".into(),
            "Old task".into(),
            "research".into(),
            true,
        );
        sim.elapsed = 2.0;
        sim.record_status_changed(agent_id, &AgentStatus::Idle);
        assert_eq!(sim.sub_agents[&agent_id][0].finished_at, Some(2.0));

        sim.elapsed = 3.0;
        assert!(sim
            .record_subagent_spawned(
                agent_id,
                "step-3:0".into(),
                "New task".into(),
                "coder".into(),
                true,
            )
            .is_none());
        let sats = &sim.sub_agents[&agent_id];
        assert_eq!(sats.len(), 1);
        assert_eq!(sats[0].label, "New task");
        assert_eq!(sats[0].kind, "coder");
        assert_eq!(sats[0].spawned_at, 3.0);
        assert!(sats[0].finished_at.is_none());
    }
}
