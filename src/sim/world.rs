use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use uuid::Uuid;

use crate::model::{
    ActivityChip, ActivityChipKind, AgentConfig, AgentSimState, AgentStatus, DiscoveredMcp, Lab,
    LabLink, LinkKind, McpStatus, StationKind, Workflow,
};

#[derive(Debug, Clone)]
pub struct StationLayout {
    pub kind: StationKind,
    pub label: String,
    pub sublabel: String,
    /// Position & size relative to the Lab's top-left corner (in world units).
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

pub struct WorldSim {
    pub agents: HashMap<Uuid, AgentSimState>,
    pub packets: Vec<HandoffPacket>,
    pub elapsed: f32,
    /// Active + recently used tool/skill chips per agent (max 5 kept).
    pub agent_chips: HashMap<Uuid, Vec<ActivityChip>>,
    /// Per-(lab_id, station_heat_key) hit counts and recency for station afterglow.
    pub station_heat: HashMap<(Uuid, String), StationHeat>,
    /// `self.elapsed` timestamp when an agent entered a busy state (for turn timer).
    pub turn_started_at: HashMap<Uuid, f32>,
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
                existing.active = true;
                existing.last_touched = self.elapsed;
                is_new_call = false;
            } else {
                chips.push(ActivityChip {
                    call_id: call_id.to_string(),
                    label,
                    kind,
                    active: true,
                    last_touched: self.elapsed,
                });
            }
        } else {
            chips.push(ActivityChip {
                call_id: String::new(),
                label,
                kind,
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
        mcps: &[DiscoveredMcp],
        links: &[LabLink],
    ) {
        let dt = dt.clamp(0.001, 0.1);
        self.elapsed += dt;

        // Advance handoff packets
        for pkt in &mut self.packets {
            pkt.progress += dt * 0.65;
        }
        self.packets.retain(|p| p.progress < 1.0);

        // Prune faded inactive chips (> 12s)
        for chips in self.agent_chips.values_mut() {
            chips.retain(|c| c.active || (self.elapsed - c.last_touched) <= 12.0);
        }
        self.agent_chips.retain(|_, chips| !chips.is_empty());

        // Prune stale station heat (> 45s) when no agent in that lab is busy
        let busy_labs: HashSet<Uuid> = agents
            .iter()
            .filter(|a| statuses.get(&a.id).is_some_and(|s| s.is_busy()))
            .map(|a| a.lab_id)
            .collect();
        self.station_heat.retain(|(lab_id, _), heat| {
            busy_labs.contains(lab_id) || (self.elapsed - heat.last_hit_elapsed) <= 45.0
        });

        // Precompute station layouts per lab
        let labs_map: HashMap<Uuid, &Lab> = labs.iter().map(|l| (l.id, l)).collect();
        let mut lab_stations: HashMap<Uuid, Vec<StationLayout>> = HashMap::new();
        for lab in labs {
            let lab_agents: Vec<&AgentConfig> =
                agents.iter().filter(|a| a.lab_id == lab.id).collect();
            let linked_dirs = collect_linked_dirs_for_lab(lab.id, &labs_map, links);
            let active_skills = self.active_skills_for_lab(lab.id, agents);
            lab_stations.insert(
                lab.id,
                compute_lab_stations(lab, &lab_agents, &linked_dirs, mcps, &active_skills),
            );
        }

        // Group agents per lab so we can compute clean non-overlapping slot offsets
        let mut per_lab_index: HashMap<Uuid, usize> = HashMap::new();

        for agent in agents {
            let Some(lab) = labs_map.get(&agent.lab_id) else {
                continue;
            };
            let idx = *per_lab_index
                .entry(lab.id)
                .and_modify(|c| *c += 1)
                .or_insert(0);

            let stations = lab_stations
                .get(&lab.id)
                .map(|v| v.as_slice())
                .unwrap_or(&[]);

            let status = statuses
                .get(&agent.id)
                .cloned()
                .unwrap_or(AgentStatus::Idle);
            let target_station = status.target_station();

            let seed = (agent.id.as_u128() % 997) as f32;
            let state = self.agents.entry(agent.id).or_insert_with(|| {
                let start =
                    find_station_anchor(stations, &StationKind::IdleLounge, lab.canvas_size);
                let offset = slot_offset(idx);
                AgentSimState {
                    local_pos: [start[0] + offset[0], start[1] + offset[1]],
                    target_pos: [start[0] + offset[0], start[1] + offset[1]],
                    bob_phase: seed * 0.13,
                    roam_timer: 1.5 + (seed % 4.0),
                    pulse_phase: 0.0,
                    active_station: StationKind::IdleLounge,
                    activity_label: "Idle".to_string(),
                }
            });

            state.bob_phase += dt * if status.is_busy() { 5.2 } else { 2.0 };
            state.pulse_phase += dt * 3.5;
            state.active_station = target_station.clone();
            state.activity_label = status.short_text();

            let (w, h) = (lab.canvas_size[0], lab.canvas_size[1]);
            let notes_offset = if lab.notes.trim().is_empty() { 0.0 } else { 18.0 };
            let arena_min_x = 152.0_f32.min(w * 0.34);
            let arena_max_x = (w - 156.0).max(arena_min_x + 80.0);
            let arena_min_y = 64.0 + notes_offset;
            let arena_max_y = (h - 102.0).max(arena_min_y + 52.0);

            let command_post = if agent.is_overseer() && matches!(status, AgentStatus::Idle) {
                stations
                    .iter()
                    .find(|s| s.kind == StationKind::Command)
                    .map(|s| s.center())
            } else {
                None
            };
            if let Some(anchor) = command_post {
                // Overseers wait at their console or desk instead of roaming.
                state.active_station = StationKind::Command;
                let stand_pos = approach_point(anchor, lab.canvas_size, idx);
                state.target_pos = [
                    stand_pos[0].clamp(arena_min_x - 8.0, arena_max_x + 8.0),
                    stand_pos[1].clamp(arena_min_y - 4.0, arena_max_y + 12.0),
                ];
            } else if matches!(status, AgentStatus::Idle) {
                state.roam_timer -= dt;
                if state.roam_timer <= 0.0 {
                    state.roam_timer = 3.5 + ((self.elapsed * 13.7 + seed).sin().abs() * 4.5);
                    let rx =
                        ((self.elapsed * 0.73 + seed * 1.17).sin() * 0.5 + 0.5).clamp(0.12, 0.88);
                    let ry =
                        ((self.elapsed * 0.51 + seed * 2.31).cos() * 0.5 + 0.5).clamp(0.18, 0.86);
                    state.target_pos = [
                        arena_min_x + rx * (arena_max_x - arena_min_x),
                        arena_min_y + ry * (arena_max_y - arena_min_y),
                    ];
                }
            } else {
                let anchor = find_station_anchor(stations, &target_station, lab.canvas_size);
                let stand_pos = approach_point(anchor, lab.canvas_size, idx);
                state.target_pos = [
                    stand_pos[0].clamp(arena_min_x - 8.0, arena_max_x + 8.0),
                    stand_pos[1].clamp(arena_min_y - 4.0, arena_max_y + 12.0),
                ];
            }

            // Smooth exponential steering toward target_pos
            let dx = state.target_pos[0] - state.local_pos[0];
            let dy = state.target_pos[1] - state.local_pos[1];
            let dist = (dx * dx + dy * dy).sqrt();
            if dist > 0.5 {
                let speed = if status.is_busy() { 230.0 } else { 42.0 };
                let step_len = (speed * dt).min(dist);
                state.local_pos[0] += (dx / dist) * step_len;
                state.local_pos[1] += (dy / dist) * step_len;
            }
        }

        // Prune deleted agents
        let valid_ids: HashSet<Uuid> = agents.iter().map(|a| a.id).collect();
        self.agents.retain(|id, _| valid_ids.contains(id));
        self.agent_chips.retain(|id, _| valid_ids.contains(id));
        self.turn_started_at.retain(|id, _| valid_ids.contains(id));
    }
}

fn slot_offset(idx: usize) -> [f32; 2] {
    let angle = (idx as f32) * 2.094 + 0.4;
    let r = if idx == 0 { 0.0 } else { 22.0 };
    [angle.cos() * r, angle.sin() * r]
}

fn approach_point(anchor: [f32; 2], lab_size: [f32; 2], idx: usize) -> [f32; 2] {
    let cx = lab_size[0] * 0.5;
    let cy = lab_size[1] * 0.5;
    let vx = cx - anchor[0];
    let vy = cy - anchor[1];
    let len = (vx * vx + vy * vy).sqrt().max(1.0);
    let standoff = 34.0;
    let jitter = slot_offset(idx);
    [
        anchor[0] + (vx / len) * standoff + jitter[0] * 0.55,
        anchor[1] + (vy / len) * standoff + jitter[1] * 0.55,
    ]
}

pub fn find_station_anchor(
    stations: &[StationLayout],
    target: &StationKind,
    lab_size: [f32; 2],
) -> [f32; 2] {
    // Exact match first
    if let Some(st) = stations.iter().find(|s| &s.kind == target) {
        return st.center();
    }
    // Case-insensitive partial MCP match
    if let StationKind::Mcp(ref wanted) = target {
        let wl = wanted.to_lowercase();
        if let Some(st) = stations.iter().find(|s| {
            if let StationKind::Mcp(ref name) = s.kind {
                let nl = name.to_lowercase();
                nl == wl || nl.contains(&wl) || wl.contains(&nl)
            } else {
                false
            }
        }) {
            return st.center();
        }
        // Fallback to first MCP station if any
        if let Some(st) = stations
            .iter()
            .find(|s| matches!(s.kind, StationKind::Mcp(_)))
        {
            return st.center();
        }
    }
    // Skill match (case-insensitive, then fallback to first skill or ThinkingDesk)
    if let StationKind::Skill(ref wanted) = target {
        let wl = wanted.to_lowercase();
        if let Some(st) = stations.iter().find(|s| {
            if let StationKind::Skill(ref name) = s.kind {
                name.to_lowercase() == wl
            } else {
                false
            }
        }) {
            return st.center();
        }
        if let Some(st) = stations
            .iter()
            .find(|s| matches!(s.kind, StationKind::Skill(_)))
        {
            return st.center();
        }
        if let Some(st) = stations
            .iter()
            .find(|s| matches!(s.kind, StationKind::ThinkingDesk))
        {
            return st.center();
        }
    }
    // Folder fallback to root folder
    if matches!(target, StationKind::Folder(_)) {
        if let Some(st) = stations
            .iter()
            .find(|s| matches!(s.kind, StationKind::Folder(_)))
        {
            return st.center();
        }
    }
    [lab_size[0] * 0.5, lab_size[1] * 0.5]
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
    let notes_offset = if lab.notes.trim().is_empty() { 0.0 } else { 18.0 };

    let left_h = 62.0 + notes_offset + (folder_count as f32) * 34.0 + 78.0;
    let skill_block = if skill_count > 0 {
        18.0 + (skill_count as f32) * 28.0
    } else {
        0.0
    };
    let right_h = 62.0 + notes_offset + (mcp_count as f32) * 32.0 + skill_block + 78.0;
    let agent_bonus_h = if lab_agents.len() > 3 { 32.0 } else { 0.0 };
    let raw_h = left_h.max(right_h).max(340.0 + agent_bonus_h).clamp(340.0, 540.0);

    let agent_bonus_w = if lab_agents.len() > 2 {
        ((lab_agents.len() - 2) as f32) * 40.0
    } else {
        0.0
    };
    let skill_bonus_w = if skill_count > 0 { 32.0 } else { 0.0 };
    let raw_w = (520.0 + agent_bonus_w + skill_bonus_w).clamp(520.0, 680.0);

    let snapped_w = ((raw_w / 32.0).ceil() * 32.0).clamp(512.0, 672.0);
    let snapped_h = ((raw_h / 32.0).ceil() * 32.0).clamp(352.0, 544.0);
    [snapped_w, snapped_h]
}

/// Computes the visual positions of all stations (Folders, MCPs/Services, Skills, Tools, Desk, Lounge) inside a Lab.
/// Stations of the Command Lab: its folder column (already in `stations`),
/// the overseer console in the middle, the think desk, the lounge and the
/// tool bay (the Environment Overseer's own tool calls still need a
/// destination). There is no MCP or skill rack: no workers live here.
fn command_lab_stations(lab: &Lab, mut stations: Vec<StationLayout>, notes_offset: f32) -> Vec<StationLayout> {
    let w = lab.canvas_size[0];
    let h = lab.canvas_size[1];
    push_tool_bay(&mut stations, w, h);
    let cx = w * 0.5;
    let center_top_y = 66.0 + notes_offset;
    let center_bot_y = (h - 108.0).max(center_top_y + 44.0);
    let console_y = ((center_top_y + center_bot_y) * 0.5 - 15.0).max(center_top_y + 32.0);
    stations.push(StationLayout {
        kind: StationKind::Command,
        label: "CONSOLE".to_string(),
        sublabel: "overseer".to_string(),
        local_min: [cx - 62.0, console_y],
        local_size: [124.0, 30.0],
        status_dot: None,
    });
    push_center_pads(&mut stations, w, center_top_y, center_bot_y);
    stations
}

fn push_tool_bay(stations: &mut Vec<StationLayout>, w: f32, h: f32) {
    let tools = [
        (StationKind::ToolCode, "CODE", "files"),
        (StationKind::ToolTerminal, "SHELL", "bash"),
        (StationKind::ToolWeb, "WEB", "net"),
        (StationKind::ToolGit, "GIT", "vcs"),
    ];
    let bay_left = 14.0;
    let bay_right = w - 14.0;
    let gap = 8.0;
    let tool_w = ((bay_right - bay_left - gap * 3.0) / 4.0).max(58.0);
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

fn push_center_pads(stations: &mut Vec<StationLayout>, w: f32, center_top_y: f32, center_bot_y: f32) {
    let cx = w * 0.5;
    stations.push(StationLayout {
        kind: StationKind::ThinkingDesk,
        label: "THINK DESK".to_string(),
        sublabel: "plan".to_string(),
        local_min: [cx - 44.0, center_top_y],
        local_size: [88.0, 26.0],
        status_dot: None,
    });
    stations.push(StationLayout {
        kind: StationKind::IdleLounge,
        label: "LOUNGE".to_string(),
        sublabel: "idle".to_string(),
        local_min: [cx - 40.0, center_bot_y],
        local_size: [80.0, 24.0],
        status_dot: None,
    });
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
    let notes_offset = if lab.notes.trim().is_empty() { 0.0 } else { 18.0 };
    let col_top_y = 62.0 + notes_offset;
    let col_avail_h = (h - 72.0 - col_top_y).max(34.0);

    // 1. Left column: Connected Folders (root + extra_dirs + linked_dirs)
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
        return command_lab_stations(lab, stations, notes_offset);
    }

    // 2. Right column: Connected Services & MCPs + Active Skills mini-rack
    // Only workers decide which CLI's MCPs show; an overseer uses no MCPs here.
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

    // Deduplicate MCPs by name (prefer Connected status)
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
        let skills_start_y = col_top_y
            + (placed_mcps as f32) * 32.0
            + if placed_mcps > 0 { 18.0 } else { 14.0 };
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

    // 3. Bottom bay: Core Tool Workbenches
    push_tool_bay(&mut stations, w, h);

    // 4. Center arena pads: Thinking Desk & Idle Lounge
    let center_top_y = 66.0 + notes_offset;
    let center_bot_y = (h - 108.0).max(center_top_y + 44.0);
    push_center_pads(&mut stations, w, center_top_y, center_bot_y);

    // 5. Overseer desk between the think desk and the lounge, when the Lab has one
    if lab_agents.iter().any(|a| a.kind == crate::model::AgentKind::LabOverseer) {
        let desk_h = 24.0;
        let gap_top = center_top_y + 26.0;
        let desk_y = ((gap_top + center_bot_y) * 0.5 - desk_h * 0.5).max(gap_top + 2.0);
        stations.push(StationLayout {
            kind: StationKind::Command,
            label: "OVERSEER".to_string(),
            sublabel: "desk".to_string(),
            local_min: [w * 0.5 - 48.0, desk_y],
            local_size: [96.0, desk_h],
            status_dot: None,
        });
    }

    stations
}

/// Combines explicit user LabLinks with auto-detected SharedFolder links and cross-Lab Workflow Handoffs.
pub fn derive_effective_conduits(
    labs: &[Lab],
    agents: &[AgentConfig],
    explicit_links: &[LabLink],
    workflows: &[Workflow],
) -> Vec<EffectiveConduit> {
    let mut conduits = Vec::new();
    let mut seen_auto: HashSet<(Uuid, Uuid, LinkKind)> = HashSet::new();

    // 1. Explicit links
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

    // 1b. One derived Overseer conduit from the Command Lab to each Standard Lab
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

    // 2. Auto-detected cross-Lab workflow handoffs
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

    // 3. Auto-detected shared folders between Labs
    for i in 0..labs.len() {
        for j in (i + 1)..labs.len() {
            let a = &labs[i];
            let b = &labs[j];
            // The Command Lab's folder is the overseer's own, never a shared workspace.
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
