use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use uuid::Uuid;

use crate::model::{
    AgentConfig, AgentSimState, AgentStatus, DiscoveredMcp, Lab, LabLink, LinkKind, McpStatus,
    StationKind, Workflow,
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

pub struct WorldSim {
    pub agents: HashMap<Uuid, AgentSimState>,
    pub packets: Vec<HandoffPacket>,
    pub elapsed: f32,
}

impl Default for WorldSim {
    fn default() -> Self {
        Self {
            agents: HashMap::new(),
            packets: Vec::new(),
            elapsed: 0.0,
        }
    }
}

impl WorldSim {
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

        // Precompute station layouts per lab
        let labs_map: HashMap<Uuid, &Lab> = labs.iter().map(|l| (l.id, l)).collect();
        let mut lab_stations: HashMap<Uuid, Vec<StationLayout>> = HashMap::new();
        for lab in labs {
            let lab_agents: Vec<&AgentConfig> =
                agents.iter().filter(|a| a.lab_id == lab.id).collect();
            let linked_dirs = collect_linked_dirs_for_lab(lab.id, &labs_map, links);
            lab_stations.insert(
                lab.id,
                compute_lab_stations(lab, &lab_agents, &linked_dirs, mcps),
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
            let arena_min_x = 152.0_f32.min(w * 0.34);
            let arena_max_x = (w - 156.0).max(arena_min_x + 80.0);
            let arena_min_y = 64.0;
            let arena_max_y = (h - 76.0).max(arena_min_y + 60.0);

            if matches!(status, AgentStatus::Idle) {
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
            if let Some(target) = labs_map.get(&link.to_lab_id) {
                if !out.contains(&target.root_path) {
                    out.push(target.root_path.clone());
                }
            }
        }
    }
    out
}

/// Computes the visual positions of all stations (Folders, MCPs/Services, Tools, Desk, Lounge) inside a Lab.
pub fn compute_lab_stations(
    lab: &Lab,
    lab_agents: &[&AgentConfig],
    linked_dirs: &[PathBuf],
    all_mcps: &[DiscoveredMcp],
) -> Vec<StationLayout> {
    let mut stations = Vec::new();
    let w = lab.canvas_size[0];
    let h = lab.canvas_size[1];

    // 1. Left column: Connected Folders (root + extra_dirs + linked_dirs)
    let mut folders = lab.all_folders();
    for d in linked_dirs {
        if !folders.contains(d) {
            folders.push(d.clone());
        }
    }
    let col_w = 122.0_f32.min(w * 0.27);
    let max_folders = (((h - 120.0) / 34.0).floor() as usize).clamp(1, 6);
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
            local_min: [12.0, 62.0 + (i as f32) * 34.0],
            local_size: [col_w, 28.0],
            status_dot: None,
        });
    }

    // 2. Right column: Connected Services & MCPs
    let active_providers: HashSet<_> = lab_agents.iter().map(|a| a.provider).collect();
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
    let max_mcps = (((h - 120.0) / 32.0).floor() as usize).clamp(1, 6);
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
            local_min: [w - right_w - 12.0, 62.0 + (i as f32) * 32.0],
            local_size: [right_w, 26.0],
            status_dot: Some(mcp.status),
        });
    }

    // 3. Bottom bay: Core Tool Workbenches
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

    // 4. Center arena pads: Thinking Desk & Idle Lounge
    let cx = w * 0.5;
    let center_top_y = 66.0;
    let center_bot_y = (h - 92.0).max(center_top_y + 44.0);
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
