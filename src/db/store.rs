use chrono::{DateTime, Datelike, NaiveDate, TimeZone, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use thiserror::Error;
use uuid::Uuid;

use crate::model::{
    AgentConfig, AgentKind, AgentUsageStats, AgyCapabilityCatalog, AgySelections, AvatarImage,
    AvatarShape, BehaviorPreset, BrowserAccess, CapabilityCatalog, CapabilityProfile, ChatMessage,
    EffortLevel, HermesSession, Lab, LabKind, LabLink, LinkKind, MemoryEntry, MemorySource,
    MessageRole, PermissionMode, PresetKind, Provider, RunStatus, Selection, StepRun,
    ToolCallRecord, Workflow, WorkflowRun, WorkflowStep, WorkflowTrigger,
};

#[derive(Debug, Error)]
pub enum DbError {
    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Lock poisoned")]
    LockPoisoned,
    #[error("Protected: {0}")]
    Protected(String),
}

pub const AUTO_WATCH_DEFAULT_KEY: &str = "overseer.auto_watch_default";
pub const LO_BACKFILL_PENDING_KEY: &str = "overseer.lo_backfill_pending";
pub const CAPABILITY_CATALOG_KEY: &str = "claude_capability_catalog_json";
pub const AGY_CAPABILITY_CATALOG_KEY: &str = "agy_capability_catalog_json";

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct StoredSelections {
    skills: Selection,
    plugins: Selection,
    subagents: Selection,
    mcp_servers: Selection,
    agy: AgySelections,
}

#[derive(Debug, Clone)]
pub struct OverseerBootstrap {
    pub command_lab_id: Uuid,
    pub env_overseer_id: Uuid,
    pub created_lab_overseers: Vec<Uuid>,
}

#[derive(Clone)]
pub struct Store {
    conn: Arc<Mutex<Connection>>,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self, DbError> {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let conn = Connection::open(path)?;
        let store = Self {
            conn: Arc::new(Mutex::new(conn)),
        };
        store.init_schema()?;
        Ok(store)
    }

    pub fn open_in_memory() -> Result<Self, DbError> {
        let conn = Connection::open_in_memory()?;
        let store = Self {
            conn: Arc::new(Mutex::new(conn)),
        };
        store.init_schema()?;
        Ok(store)
    }

    fn init_schema(&self) -> Result<(), DbError> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned)?;
        conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            PRAGMA foreign_keys = ON;

            CREATE TABLE IF NOT EXISTS labs (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                root_path TEXT NOT NULL,
                extra_dirs_json TEXT NOT NULL,
                canvas_x REAL NOT NULL,
                canvas_y REAL NOT NULL,
                canvas_w REAL NOT NULL,
                canvas_h REAL NOT NULL,
                accent_rgb_json TEXT NOT NULL,
                pinned_mcps_json TEXT NOT NULL,
                notes TEXT NOT NULL,
                created_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS lab_links (
                id TEXT PRIMARY KEY,
                from_lab_id TEXT NOT NULL,
                to_lab_id TEXT NOT NULL,
                kind TEXT NOT NULL,
                label TEXT NOT NULL,
                share_workspace_dir INTEGER NOT NULL DEFAULT 0
            );

            CREATE TABLE IF NOT EXISTS agents (
                id TEXT PRIMARY KEY,
                lab_id TEXT NOT NULL,
                name TEXT NOT NULL,
                role TEXT NOT NULL,
                provider TEXT NOT NULL,
                model TEXT,
                permission_mode TEXT NOT NULL,
                effort TEXT,
                system_prompt TEXT NOT NULL,
                extra_dirs_json TEXT NOT NULL,
                avatar_rgb_json TEXT NOT NULL,
                avatar_shape TEXT NOT NULL,
                session_id TEXT,
                created_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS messages (
                id TEXT PRIMARY KEY,
                agent_id TEXT NOT NULL,
                role TEXT NOT NULL,
                content TEXT NOT NULL,
                tool_calls_json TEXT NOT NULL,
                timestamp TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_messages_agent_ts ON messages(agent_id, timestamp);

            CREATE TABLE IF NOT EXISTS usage_stats (
                agent_id TEXT PRIMARY KEY,
                input_tokens INTEGER NOT NULL,
                output_tokens INTEGER NOT NULL,
                thinking_tokens INTEGER NOT NULL,
                cache_read_tokens INTEGER NOT NULL,
                total_turns INTEGER NOT NULL,
                total_tool_calls INTEGER NOT NULL,
                total_duration_secs REAL NOT NULL,
                last_active TEXT
            );

            CREATE TABLE IF NOT EXISTS workflows (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                description TEXT NOT NULL,
                enabled INTEGER NOT NULL,
                trigger_json TEXT NOT NULL,
                steps_json TEXT NOT NULL,
                last_run_at TEXT,
                next_run_at TEXT,
                created_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS workflow_runs (
                id TEXT PRIMARY KEY,
                workflow_id TEXT NOT NULL,
                workflow_name TEXT NOT NULL,
                trigger_source TEXT NOT NULL,
                initial_input TEXT NOT NULL,
                status TEXT NOT NULL,
                step_runs_json TEXT NOT NULL,
                started_at TEXT NOT NULL,
                finished_at TEXT
            );
            CREATE INDEX IF NOT EXISTS idx_wf_runs_started ON workflow_runs(started_at DESC);

            CREATE TABLE IF NOT EXISTS capability_profiles (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                selections_json TEXT NOT NULL,
                created_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS app_settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS agent_presets (
                id TEXT PRIMARY KEY,
                kind TEXT NOT NULL,
                name TEXT NOT NULL,
                summary TEXT NOT NULL DEFAULT '',
                instructions TEXT NOT NULL,
                created_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS agent_memories (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                agent_id TEXT NOT NULL,
                note TEXT NOT NULL,
                locked INTEGER NOT NULL DEFAULT 0,
                source TEXT NOT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_agent_memories_agent_id ON agent_memories(agent_id);
            ",
        )?;
        run_migrations(&conn, MIGRATIONS)?;
        Ok(())
    }

    pub fn schema_version(&self) -> Result<u32, DbError> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned)?;
        Ok(read_user_version(&conn)?)
    }

    pub fn bootstrap_if_empty(&self, default_root: PathBuf) -> Result<bool, DbError> {
        let labs = self.load_all_labs()?;
        if !labs.is_empty() {
            return Ok(false);
        }

        let mut primary = Lab::new("Main Lab", default_root, [80.0, 90.0]);
        primary.accent_color = [56, 189, 248];
        primary.notes = "Primary workspace lab".to_string();
        self.upsert_lab(&primary)?;

        let mut nova = AgentConfig::new(primary.id, "Nova", "Researcher", Provider::Agy);
        nova.role_id = Some("role:researcher".to_string());
        nova.personality_id = Some("personality:analytical".to_string());
        nova.permission_mode = PermissionMode::AcceptEdits;
        self.upsert_agent(&nova)?;

        let mut forge = AgentConfig::new(primary.id, "Forge", "Engineer", Provider::Claude);
        forge.role_id = Some("role:engineer".to_string());
        forge.personality_id = Some("personality:pragmatic".to_string());
        forge.permission_mode = PermissionMode::AcceptEdits;
        self.upsert_agent(&forge)?;

        Ok(true)
    }

    pub fn load_all_labs(&self) -> Result<Vec<Lab>, DbError> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned)?;
        let mut stmt = conn.prepare(
            "SELECT id, name, root_path, extra_dirs_json, canvas_x, canvas_y, canvas_w, canvas_h,
                    accent_rgb_json, pinned_mcps_json, notes, created_at, collapsed, kind, auto_watch
             FROM labs ORDER BY created_at ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            let id_s: String = row.get(0)?;
            let name: String = row.get(1)?;
            let root_s: String = row.get(2)?;
            let extra_s: String = row.get(3)?;
            let cx: f32 = row.get(4)?;
            let cy: f32 = row.get(5)?;
            let cw: f32 = row.get(6)?;
            let ch: f32 = row.get(7)?;
            let rgb_s: String = row.get(8)?;
            let mcp_s: String = row.get(9)?;
            let notes: String = row.get(10)?;
            let created_s: String = row.get(11)?;
            let collapsed: bool = row.get::<_, i64>(12).unwrap_or(0) != 0;
            let kind_s: String = row.get(13)?;
            let auto_watch: Option<i64> = row.get(14)?;

            Ok(Lab {
                id: Uuid::parse_str(&id_s).unwrap_or_else(|_| Uuid::new_v4()),
                name,
                root_path: PathBuf::from(root_s),
                extra_dirs: serde_json::from_str(&extra_s).unwrap_or_default(),
                canvas_pos: [cx, cy],
                canvas_size: [cw.max(360.0), ch.max(260.0)],
                accent_color: serde_json::from_str(&rgb_s).unwrap_or([56, 189, 248]),
                pinned_mcps: serde_json::from_str(&mcp_s).unwrap_or_default(),
                notes,
                created_at: DateTime::parse_from_rfc3339(&created_s)
                    .map(|dt| dt.with_timezone(&Utc))
                    .unwrap_or_else(|_| Utc::now()),
                collapsed,
                kind: LabKind::from_str_lossy(&kind_s),
                auto_watch: auto_watch.map(|v| v != 0),
            })
        })?;

        let mut labs = Vec::new();
        for row in rows {
            labs.push(row?);
        }
        Ok(labs)
    }

    pub fn upsert_lab(&self, lab: &Lab) -> Result<(), DbError> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned)?;
        conn.execute(
            "INSERT INTO labs (
                id, name, root_path, extra_dirs_json, canvas_x, canvas_y, canvas_w, canvas_h,
                accent_rgb_json, pinned_mcps_json, notes, created_at, collapsed, kind, auto_watch
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
             ON CONFLICT(id) DO UPDATE SET
                name=excluded.name,
                root_path=excluded.root_path,
                extra_dirs_json=excluded.extra_dirs_json,
                canvas_x=excluded.canvas_x,
                canvas_y=excluded.canvas_y,
                canvas_w=excluded.canvas_w,
                canvas_h=excluded.canvas_h,
                accent_rgb_json=excluded.accent_rgb_json,
                pinned_mcps_json=excluded.pinned_mcps_json,
                notes=excluded.notes,
                collapsed=excluded.collapsed,
                kind=excluded.kind,
                auto_watch=excluded.auto_watch",
            params![
                lab.id.to_string(),
                lab.name,
                lab.root_path.to_string_lossy().to_string(),
                serde_json::to_string(&lab.extra_dirs)?,
                lab.canvas_pos[0],
                lab.canvas_pos[1],
                lab.canvas_size[0],
                lab.canvas_size[1],
                serde_json::to_string(&lab.accent_color)?,
                serde_json::to_string(&lab.pinned_mcps)?,
                lab.notes,
                lab.created_at.to_rfc3339(),
                if lab.collapsed { 1i64 } else { 0i64 },
                lab.kind.as_str(),
                lab.auto_watch.map(|v| if v { 1i64 } else { 0i64 }),
            ],
        )?;
        Ok(())
    }

    pub fn delete_lab(&self, lab_id: Uuid) -> Result<(), DbError> {
        let mut conn = self.conn.lock().map_err(|_| DbError::LockPoisoned)?;
        let id = lab_id.to_string();
        let kind: Option<String> = conn
            .query_row("SELECT kind FROM labs WHERE id = ?1", params![&id], |r| {
                r.get(0)
            })
            .optional()?;
        if kind.as_deref().map(LabKind::from_str_lossy) == Some(LabKind::Command) {
            return Err(DbError::Protected(
                "the Command Lab cannot be deleted".to_string(),
            ));
        }
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM messages WHERE agent_id IN (SELECT id FROM agents WHERE lab_id = ?1)",
            params![&id],
        )?;
        tx.execute(
            "DELETE FROM usage_stats WHERE agent_id IN (SELECT id FROM agents WHERE lab_id = ?1)",
            params![&id],
        )?;
        tx.execute(
            "DELETE FROM agent_memories WHERE agent_id IN (SELECT id FROM agents WHERE lab_id = ?1)",
            params![&id],
        )?;
        tx.execute(
            "DELETE FROM hermes_sessions WHERE agent_id IN (SELECT id FROM agents WHERE lab_id = ?1)",
            params![&id],
        )?;
        tx.execute(
            "DELETE FROM lab_links WHERE from_lab_id = ?1 OR to_lab_id = ?1",
            params![&id],
        )?;
        tx.execute(
            "UPDATE workflows SET lab_id = NULL WHERE lab_id = ?1",
            params![&id],
        )?;
        tx.execute("DELETE FROM agents WHERE lab_id = ?1", params![&id])?;
        tx.execute("DELETE FROM labs WHERE id = ?1", params![&id])?;
        tx.commit()?;
        Ok(())
    }

    pub fn load_all_links(&self) -> Result<Vec<LabLink>, DbError> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned)?;
        let mut stmt = conn.prepare(
            "SELECT id, from_lab_id, to_lab_id, kind, label, share_workspace_dir FROM lab_links",
        )?;
        let rows = stmt.query_map([], |row| {
            let id_s: String = row.get(0)?;
            let from_s: String = row.get(1)?;
            let to_s: String = row.get(2)?;
            let kind_s: String = row.get(3)?;
            let label: String = row.get(4)?;
            let share: i64 = row.get(5)?;
            let kind = serde_json::from_str(&kind_s).unwrap_or(LinkKind::Manual);
            Ok(LabLink {
                id: Uuid::parse_str(&id_s).unwrap_or_else(|_| Uuid::new_v4()),
                from_lab_id: Uuid::parse_str(&from_s).unwrap_or_else(|_| Uuid::new_v4()),
                to_lab_id: Uuid::parse_str(&to_s).unwrap_or_else(|_| Uuid::new_v4()),
                kind,
                label,
                share_workspace_dir: share != 0,
            })
        })?;

        let mut links = Vec::new();
        for row in rows {
            let link = row?;
            if link.kind != LinkKind::Overseer {
                links.push(link);
            }
        }
        Ok(links)
    }

    pub fn upsert_link(&self, link: &LabLink) -> Result<(), DbError> {
        if link.kind == LinkKind::Overseer {
            return Err(DbError::Protected(
                "Overseer conduits are derived and never stored".to_string(),
            ));
        }
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned)?;
        conn.execute(
            "INSERT INTO lab_links (id, from_lab_id, to_lab_id, kind, label, share_workspace_dir)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(id) DO UPDATE SET
                from_lab_id=excluded.from_lab_id,
                to_lab_id=excluded.to_lab_id,
                kind=excluded.kind,
                label=excluded.label,
                share_workspace_dir=excluded.share_workspace_dir",
            params![
                link.id.to_string(),
                link.from_lab_id.to_string(),
                link.to_lab_id.to_string(),
                serde_json::to_string(&link.kind)?,
                link.label,
                if link.share_workspace_dir { 1i64 } else { 0i64 },
            ],
        )?;
        Ok(())
    }

    pub fn delete_link(&self, link_id: Uuid) -> Result<(), DbError> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned)?;
        conn.execute(
            "DELETE FROM lab_links WHERE id = ?1",
            params![link_id.to_string()],
        )?;
        Ok(())
    }

    pub fn load_all_agents(&self) -> Result<Vec<AgentConfig>, DbError> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned)?;
        let mut stmt = conn.prepare(
            "SELECT id, lab_id, name, role, provider, model, permission_mode, effort,
                    system_prompt, extra_dirs_json, avatar_rgb_json, avatar_shape, session_id, created_at, kind,
                    role_id, personality_id, memory_auto_prune, browser_access, avatar_image,
                    capability_profile_id
             FROM agents ORDER BY created_at ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            let id_s: String = row.get(0)?;
            let lab_s: String = row.get(1)?;
            let name: String = row.get(2)?;
            let role: String = row.get(3)?;
            let prov_s: String = row.get(4)?;
            let model: Option<String> = row.get(5)?;
            let perm_s: String = row.get(6)?;
            let effort_s: Option<String> = row.get(7)?;
            let system_prompt: String = row.get(8)?;
            let extra_s: String = row.get(9)?;
            let rgb_s: String = row.get(10)?;
            let shape_s: String = row.get(11)?;
            let session_id: Option<String> = row.get(12)?;
            let created_s: String = row.get(13)?;
            let kind_s: String = row.get(14)?;
            let role_id: Option<String> = row.get(15)?;
            let personality_id: Option<String> = row.get(16)?;
            let memory_auto_prune: bool = row.get::<_, i64>(17).unwrap_or(1) != 0;
            let browser_access_s: String = row.get(18).unwrap_or_else(|_| "off".to_string());
            let avatar_image_bytes: Option<Vec<u8>> = row.get(19)?;
            let capability_profile_id: Option<String> = row.get(20)?;
            let avatar_image = avatar_image_bytes
                .filter(|b| !b.is_empty())
                .map(AvatarImage::from_png);

            let effort = effort_s
                .as_deref()
                .and_then(|s| serde_json::from_str::<EffortLevel>(s).ok());
            let avatar_shape = serde_json::from_str(&shape_s).unwrap_or(AvatarShape::Circle);

            Ok(AgentConfig {
                id: Uuid::parse_str(&id_s).unwrap_or_else(|_| Uuid::new_v4()),
                lab_id: Uuid::parse_str(&lab_s).unwrap_or_else(|_| Uuid::new_v4()),
                name,
                role,
                role_id,
                personality_id,
                provider: Provider::from_str_lossy(&prov_s),
                model,
                permission_mode: PermissionMode::from_str_lossy(&perm_s),
                effort,
                system_prompt,
                extra_dirs: serde_json::from_str(&extra_s).unwrap_or_default(),
                avatar_color: serde_json::from_str(&rgb_s).unwrap_or([96, 165, 250]),
                avatar_shape,
                avatar_image,
                session_id,
                created_at: DateTime::parse_from_rfc3339(&created_s)
                    .map(|dt| dt.with_timezone(&Utc))
                    .unwrap_or_else(|_| Utc::now()),
                kind: AgentKind::from_str_lossy(&kind_s),
                memory_auto_prune,
                browser_access: BrowserAccess::from_str_lossy(&browser_access_s),
                capability_profile_id,
            })
        })?;

        let mut agents = Vec::new();
        for row in rows {
            agents.push(row?);
        }
        Ok(agents)
    }

    pub fn upsert_agent(&self, agent: &AgentConfig) -> Result<(), DbError> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned)?;
        let effort_json = agent
            .effort
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        conn.execute(
            "INSERT INTO agents (
                id, lab_id, name, role, provider, model, permission_mode, effort,
                system_prompt, extra_dirs_json, avatar_rgb_json, avatar_shape, session_id, created_at, kind,
                role_id, personality_id, memory_auto_prune, browser_access, avatar_image,
                capability_profile_id
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21)
             ON CONFLICT(id) DO UPDATE SET
                lab_id=excluded.lab_id,
                name=excluded.name,
                role=excluded.role,
                provider=CASE WHEN excluded.provider = ?22 THEN agents.provider ELSE excluded.provider END,
                model=excluded.model,
                permission_mode=excluded.permission_mode,
                effort=excluded.effort,
                system_prompt=excluded.system_prompt,
                extra_dirs_json=excluded.extra_dirs_json,
                avatar_rgb_json=excluded.avatar_rgb_json,
                avatar_shape=excluded.avatar_shape,
                session_id=excluded.session_id,
                kind=excluded.kind,
                role_id=excluded.role_id,
                personality_id=excluded.personality_id,
                memory_auto_prune=excluded.memory_auto_prune,
                browser_access=excluded.browser_access,
                avatar_image=excluded.avatar_image,
                capability_profile_id=excluded.capability_profile_id",
            params![
                agent.id.to_string(),
                agent.lab_id.to_string(),
                agent.name,
                agent.role,
                agent.provider.as_str(),
                agent.model,
                agent.permission_mode.as_str(),
                effort_json,
                agent.system_prompt,
                serde_json::to_string(&agent.extra_dirs)?,
                serde_json::to_string(&agent.avatar_color)?,
                serde_json::to_string(&agent.avatar_shape)?,
                agent.session_id,
                agent.created_at.to_rfc3339(),
                agent.kind.as_str(),
                agent.role_id,
                agent.personality_id,
                if agent.memory_auto_prune { 1i64 } else { 0i64 },
                agent.browser_access.as_str(),
                agent.avatar_image.as_ref().map(|img| img.png.as_ref()),
                agent.capability_profile_id,
                Provider::Unsupported.as_str(),
            ],
        )?;
        Ok(())
    }

    pub fn update_agent_session(
        &self,
        agent_id: Uuid,
        session_id: Option<&str>,
    ) -> Result<(), DbError> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned)?;
        conn.execute(
            "UPDATE agents SET session_id = ?1 WHERE id = ?2",
            params![session_id, agent_id.to_string()],
        )?;
        Ok(())
    }

    pub fn hermes_session(&self, agent_id: Uuid) -> Result<Option<HermesSession>, DbError> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned)?;
        let found = conn
            .query_row(
                "SELECT session_id, launch, totals_json, completed
                 FROM hermes_sessions WHERE agent_id = ?1",
                params![agent_id.to_string()],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, bool>(3)?,
                    ))
                },
            )
            .optional()?;
        let Some((session_id, launch, totals, completed)) = found else {
            return Ok(None);
        };
        Ok(Some(HermesSession {
            session_id,
            launch,
            totals: serde_json::from_str(&totals)?,
            completed,
        }))
    }

    pub fn save_hermes_session(
        &self,
        agent_id: Uuid,
        session: &HermesSession,
    ) -> Result<(), DbError> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned)?;
        conn.execute(
            "INSERT INTO hermes_sessions (agent_id, session_id, launch, totals_json, completed)
             SELECT id, ?2, ?3, ?4, ?5 FROM agents WHERE id = ?1
             ON CONFLICT(agent_id) DO UPDATE SET
                session_id=excluded.session_id,
                launch=excluded.launch,
                totals_json=excluded.totals_json,
                completed=excluded.completed",
            params![
                agent_id.to_string(),
                session.session_id,
                session.launch,
                serde_json::to_string(&session.totals)?,
                session.completed,
            ],
        )?;
        Ok(())
    }

    pub fn delete_agent(&self, agent_id: Uuid) -> Result<(), DbError> {
        let mut conn = self.conn.lock().map_err(|_| DbError::LockPoisoned)?;
        let id = agent_id.to_string();
        let kind: Option<String> = conn
            .query_row("SELECT kind FROM agents WHERE id = ?1", params![&id], |r| {
                r.get(0)
            })
            .optional()?;
        if kind.as_deref().map(AgentKind::from_str_lossy) == Some(AgentKind::EnvOverseer) {
            return Err(DbError::Protected(
                "the Environment Overseer cannot be deleted".to_string(),
            ));
        }
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM messages WHERE agent_id = ?1", params![&id])?;
        tx.execute("DELETE FROM usage_stats WHERE agent_id = ?1", params![&id])?;
        tx.execute(
            "DELETE FROM agent_memories WHERE agent_id = ?1",
            params![&id],
        )?;
        tx.execute(
            "DELETE FROM hermes_sessions WHERE agent_id = ?1",
            params![&id],
        )?;
        tx.execute("DELETE FROM agents WHERE id = ?1", params![&id])?;
        tx.execute(
            "DELETE FROM app_settings WHERE key = ?1",
            params![agy_persona_pending_key(agent_id)],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn count_messages(&self, agent_id: Uuid) -> Result<u64, DbError> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned)?;
        let n: i64 = conn.query_row(
            "SELECT COUNT(*) FROM messages WHERE agent_id = ?1",
            params![agent_id.to_string()],
            |row| row.get(0),
        )?;
        Ok(n as u64)
    }

    pub fn load_messages(&self, agent_id: Uuid, limit: usize) -> Result<Vec<ChatMessage>, DbError> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned)?;
        let mut stmt = conn.prepare(
            "SELECT id, agent_id, role, content, tool_calls_json, timestamp
             FROM (
                 SELECT rowid AS rid, id, agent_id, role, content, tool_calls_json, timestamp
                 FROM messages
                 WHERE agent_id = ?1
                 ORDER BY timestamp DESC, rowid DESC
                 LIMIT ?2
             )
             ORDER BY timestamp ASC, rid ASC",
        )?;
        let rows = stmt.query_map(params![agent_id.to_string(), limit as i64], |row| {
            let id_s: String = row.get(0)?;
            let agent_s: String = row.get(1)?;
            let role_s: String = row.get(2)?;
            let content: String = row.get(3)?;
            let tools_s: String = row.get(4)?;
            let ts_s: String = row.get(5)?;

            let role: MessageRole = serde_json::from_str(&role_s).unwrap_or(MessageRole::Assistant);
            let tool_calls: Vec<ToolCallRecord> =
                serde_json::from_str(&tools_s).unwrap_or_default();

            Ok(ChatMessage {
                id: Uuid::parse_str(&id_s).unwrap_or_else(|_| Uuid::new_v4()),
                agent_id: Uuid::parse_str(&agent_s).unwrap_or(agent_id),
                role,
                content,
                tool_calls,
                timestamp: DateTime::parse_from_rfc3339(&ts_s)
                    .map(|dt| dt.with_timezone(&Utc))
                    .unwrap_or_else(|_| Utc::now()),
                streaming: false,
            })
        })?;

        let mut msgs = Vec::new();
        for row in rows {
            msgs.push(row?);
        }
        Ok(msgs)
    }

    pub fn upsert_message(&self, msg: &ChatMessage) -> Result<(), DbError> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned)?;
        conn.execute(
            "INSERT INTO messages (id, agent_id, role, content, tool_calls_json, timestamp)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(id) DO UPDATE SET
                content=excluded.content,
                tool_calls_json=excluded.tool_calls_json",
            params![
                msg.id.to_string(),
                msg.agent_id.to_string(),
                serde_json::to_string(&msg.role)?,
                msg.content,
                serde_json::to_string(&msg.tool_calls)?,
                msg.timestamp.to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    pub fn clear_messages(&self, agent_id: Uuid) -> Result<(), DbError> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned)?;
        conn.execute(
            "DELETE FROM messages WHERE agent_id = ?1",
            params![agent_id.to_string()],
        )?;
        Ok(())
    }

    pub fn load_all_usage_stats(&self) -> Result<Vec<AgentUsageStats>, DbError> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned)?;
        let mut stmt = conn.prepare(
            "SELECT agent_id, input_tokens, output_tokens, thinking_tokens, cache_read_tokens,
                    total_turns, total_tool_calls, total_duration_secs, last_active,
                    last_context_tokens
             FROM usage_stats",
        )?;
        let rows = stmt.query_map([], |row| {
            let agent_s: String = row.get(0)?;
            let last_s: Option<String> = row.get(8)?;
            Ok(AgentUsageStats {
                agent_id: Uuid::parse_str(&agent_s).unwrap_or_else(|_| Uuid::new_v4()),
                input_tokens: row.get::<_, i64>(1)?.max(0) as u64,
                output_tokens: row.get::<_, i64>(2)?.max(0) as u64,
                thinking_tokens: row.get::<_, i64>(3)?.max(0) as u64,
                cache_read_tokens: row.get::<_, i64>(4)?.max(0) as u64,
                total_turns: row.get::<_, i64>(5)?.max(0) as u64,
                total_tool_calls: row.get::<_, i64>(6)?.max(0) as u64,
                total_duration_secs: row.get(7)?,
                last_active: last_s.and_then(|s| {
                    DateTime::parse_from_rfc3339(&s)
                        .ok()
                        .map(|dt| dt.with_timezone(&Utc))
                }),
                last_context_tokens: row.get::<_, i64>(9)?.max(0) as u64,
            })
        })?;

        let mut list = Vec::new();
        for row in rows {
            list.push(row?);
        }
        Ok(list)
    }

    pub fn upsert_usage_stats(&self, stats: &AgentUsageStats) -> Result<(), DbError> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned)?;
        conn.execute(
            "INSERT INTO usage_stats (
                agent_id, input_tokens, output_tokens, thinking_tokens, cache_read_tokens,
                total_turns, total_tool_calls, total_duration_secs, last_active,
                last_context_tokens
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(agent_id) DO UPDATE SET
                input_tokens=excluded.input_tokens,
                output_tokens=excluded.output_tokens,
                thinking_tokens=excluded.thinking_tokens,
                cache_read_tokens=excluded.cache_read_tokens,
                total_turns=excluded.total_turns,
                total_tool_calls=excluded.total_tool_calls,
                total_duration_secs=excluded.total_duration_secs,
                last_active=excluded.last_active,
                last_context_tokens=excluded.last_context_tokens",
            params![
                stats.agent_id.to_string(),
                stats.input_tokens as i64,
                stats.output_tokens as i64,
                stats.thinking_tokens as i64,
                stats.cache_read_tokens as i64,
                stats.total_turns as i64,
                stats.total_tool_calls as i64,
                stats.total_duration_secs,
                stats.last_active.map(|dt| dt.to_rfc3339()),
                stats.last_context_tokens as i64,
            ],
        )?;
        Ok(())
    }

    pub fn load_all_workflows(&self) -> Result<Vec<Workflow>, DbError> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned)?;
        let mut stmt = conn.prepare(
            "SELECT id, name, description, enabled, trigger_json, steps_json,
                    last_run_at, next_run_at, created_at, lab_id, origin_depth
             FROM workflows ORDER BY created_at ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            let id_s: String = row.get(0)?;
            let name: String = row.get(1)?;
            let description: String = row.get(2)?;
            let enabled: i64 = row.get(3)?;
            let trigger_s: String = row.get(4)?;
            let steps_s: String = row.get(5)?;
            let last_s: Option<String> = row.get(6)?;
            let next_s: Option<String> = row.get(7)?;
            let created_s: String = row.get(8)?;
            let lab_s: Option<String> = row.get(9)?;
            let origin_depth_i: i64 = row.get(10)?;

            let trigger: WorkflowTrigger =
                serde_json::from_str(&trigger_s).unwrap_or(WorkflowTrigger::Manual);
            let steps: Vec<WorkflowStep> = serde_json::from_str(&steps_s).unwrap_or_default();

            Ok(Workflow {
                id: Uuid::parse_str(&id_s).unwrap_or_else(|_| Uuid::new_v4()),
                name,
                description,
                lab_id: lab_s.and_then(|s| Uuid::parse_str(&s).ok()),
                origin_depth: origin_depth_i.clamp(0, u8::MAX as i64) as u8,
                enabled: enabled != 0,
                trigger,
                steps,
                last_run_at: last_s.and_then(|s| {
                    DateTime::parse_from_rfc3339(&s)
                        .ok()
                        .map(|dt| dt.with_timezone(&Utc))
                }),
                next_run_at: next_s.and_then(|s| {
                    DateTime::parse_from_rfc3339(&s)
                        .ok()
                        .map(|dt| dt.with_timezone(&Utc))
                }),
                created_at: DateTime::parse_from_rfc3339(&created_s)
                    .map(|dt| dt.with_timezone(&Utc))
                    .unwrap_or_else(|_| Utc::now()),
            })
        })?;

        let mut list = Vec::new();
        for row in rows {
            list.push(row?);
        }
        Ok(list)
    }

    pub fn upsert_workflow(&self, wf: &Workflow) -> Result<(), DbError> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned)?;
        conn.execute(
            "INSERT INTO workflows (
                id, name, description, enabled, trigger_json, steps_json,
                last_run_at, next_run_at, created_at, lab_id, origin_depth
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT(id) DO UPDATE SET
                name=excluded.name,
                description=excluded.description,
                lab_id=excluded.lab_id,
                origin_depth=excluded.origin_depth,
                enabled=excluded.enabled,
                trigger_json=excluded.trigger_json,
                steps_json=excluded.steps_json,
                last_run_at=excluded.last_run_at,
                next_run_at=excluded.next_run_at",
            params![
                wf.id.to_string(),
                wf.name,
                wf.description,
                if wf.enabled { 1i64 } else { 0i64 },
                serde_json::to_string(&wf.trigger)?,
                serde_json::to_string(&wf.steps)?,
                wf.last_run_at.map(|dt| dt.to_rfc3339()),
                wf.next_run_at.map(|dt| dt.to_rfc3339()),
                wf.created_at.to_rfc3339(),
                wf.lab_id.map(|id| id.to_string()),
                wf.origin_depth as i64,
            ],
        )?;
        Ok(())
    }

    pub fn delete_workflow(&self, wf_id: Uuid) -> Result<(), DbError> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned)?;
        conn.execute(
            "DELETE FROM workflows WHERE id = ?1",
            params![wf_id.to_string()],
        )?;
        Ok(())
    }

    pub fn load_recent_workflow_runs(&self, limit: usize) -> Result<Vec<WorkflowRun>, DbError> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned)?;
        let mut stmt = conn.prepare(
            "SELECT id, workflow_id, workflow_name, trigger_source, initial_input,
                    status, step_runs_json, started_at, finished_at
             FROM workflow_runs ORDER BY started_at DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], |row| {
            let id_s: String = row.get(0)?;
            let wf_s: String = row.get(1)?;
            let workflow_name: String = row.get(2)?;
            let trigger_source: String = row.get(3)?;
            let initial_input: String = row.get(4)?;
            let status_s: String = row.get(5)?;
            let steps_s: String = row.get(6)?;
            let started_s: String = row.get(7)?;
            let finished_s: Option<String> = row.get(8)?;

            let status: RunStatus = serde_json::from_str(&status_s).unwrap_or(RunStatus::Failed);
            let step_runs: Vec<StepRun> = serde_json::from_str(&steps_s).unwrap_or_default();

            Ok(WorkflowRun {
                id: Uuid::parse_str(&id_s).unwrap_or_else(|_| Uuid::new_v4()),
                workflow_id: Uuid::parse_str(&wf_s).unwrap_or_else(|_| Uuid::new_v4()),
                workflow_name,
                trigger_source,
                initial_input,
                status,
                step_runs,
                started_at: DateTime::parse_from_rfc3339(&started_s)
                    .map(|dt| dt.with_timezone(&Utc))
                    .unwrap_or_else(|_| Utc::now()),
                finished_at: finished_s.and_then(|s| {
                    DateTime::parse_from_rfc3339(&s)
                        .ok()
                        .map(|dt| dt.with_timezone(&Utc))
                }),
            })
        })?;

        let mut runs = Vec::new();
        for row in rows {
            runs.push(row?);
        }
        Ok(runs)
    }

    pub fn upsert_workflow_run(&self, run: &WorkflowRun) -> Result<(), DbError> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned)?;
        conn.execute(
            "INSERT INTO workflow_runs (
                id, workflow_id, workflow_name, trigger_source, initial_input,
                status, step_runs_json, started_at, finished_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(id) DO UPDATE SET
                status=excluded.status,
                step_runs_json=excluded.step_runs_json,
                finished_at=excluded.finished_at",
            params![
                run.id.to_string(),
                run.workflow_id.to_string(),
                run.workflow_name,
                run.trigger_source,
                run.initial_input,
                serde_json::to_string(&run.status)?,
                serde_json::to_string(&run.step_runs)?,
                run.started_at.to_rfc3339(),
                run.finished_at.map(|dt| dt.to_rfc3339()),
            ],
        )?;
        Ok(())
    }

    pub fn get_setting(&self, key: &str) -> Result<Option<String>, DbError> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned)?;
        let val = conn
            .query_row(
                "SELECT value FROM app_settings WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()?;
        Ok(val)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<(), DbError> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned)?;
        conn.execute(
            "INSERT INTO app_settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn agy_persona_pending(&self, agent_id: Uuid) -> bool {
        self.get_setting(&agy_persona_pending_key(agent_id))
            .ok()
            .flatten()
            .is_some()
    }

    pub fn set_agy_persona_pending(&self, agent_id: Uuid, pending: bool) -> Result<(), DbError> {
        let key = agy_persona_pending_key(agent_id);
        if pending {
            self.set_setting(&key, "1")
        } else {
            self.delete_setting(&key)
        }
    }

    pub fn delete_setting(&self, key: &str) -> Result<(), DbError> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned)?;
        conn.execute("DELETE FROM app_settings WHERE key = ?1", params![key])?;
        Ok(())
    }

    pub fn auto_watch_default(&self) -> bool {
        self.get_setting(AUTO_WATCH_DEFAULT_KEY)
            .ok()
            .flatten()
            .map(|v| v != "false")
            .unwrap_or(true)
    }

    pub fn set_auto_watch_default(&self, on: bool) -> Result<(), DbError> {
        self.set_setting(AUTO_WATCH_DEFAULT_KEY, if on { "true" } else { "false" })
    }

    pub fn ensure_overseers(&self, overseer_root: &Path) -> Result<OverseerBootstrap, DbError> {
        if let Err(e) = std::fs::create_dir_all(overseer_root) {
            tracing::warn!(
                "Could not create overseer folder {}: {e}",
                overseer_root.display()
            );
        }
        let labs = self.load_all_labs()?;

        let mut command: Option<Lab> = None;
        for lab in labs.iter().filter(|l| l.is_command()) {
            if command.is_none() {
                command = Some(lab.clone());
            } else {
                let mut demoted = lab.clone();
                demoted.kind = LabKind::Standard;
                demoted.name = format!("{} (former Command Lab)", demoted.name);
                self.upsert_lab(&demoted)?;
            }
        }
        let command = match command {
            Some(mut c) => {
                if c.root_path != overseer_root || c.name != crate::model::COMMAND_LAB_NAME {
                    c.root_path = overseer_root.to_path_buf();
                    c.name = crate::model::COMMAND_LAB_NAME.to_string();
                    self.upsert_lab(&c)?;
                }
                c
            }
            None => {
                let mut c = Lab::new_command_lab(overseer_root.to_path_buf(), [0.0, 0.0]);
                let standard: Vec<&Lab> = labs.iter().filter(|l| !l.is_command()).collect();
                if !standard.is_empty() {
                    let min_x = standard
                        .iter()
                        .map(|l| l.canvas_pos[0])
                        .fold(f32::INFINITY, f32::min);
                    let min_y = standard
                        .iter()
                        .map(|l| l.canvas_pos[1])
                        .fold(f32::INFINITY, f32::min);
                    c.canvas_pos = [min_x - c.canvas_size[0] - 120.0, min_y];
                } else {
                    c.canvas_pos = [80.0, 90.0];
                }
                self.upsert_lab(&c)?;
                c
            }
        };

        let agents = self.load_all_agents()?;
        let mut eo: Option<AgentConfig> = None;
        for a in agents.iter().filter(|a| a.kind == AgentKind::EnvOverseer) {
            if eo.is_none() {
                eo = Some(a.clone());
            } else {
                let mut demoted = a.clone();
                demoted.kind = AgentKind::Worker;
                self.upsert_agent(&demoted)?;
            }
        }
        let eo = match eo {
            Some(mut e) => {
                if e.lab_id != command.id {
                    e.lab_id = command.id;
                    e.session_id = None;
                    self.upsert_agent(&e)?;
                }
                e
            }
            None => {
                let e = AgentConfig::new_env_overseer(command.id, crate::model::Provider::Claude);
                self.upsert_agent(&e)?;
                e
            }
        };

        let agents = self.load_all_agents()?;
        let mut lo_labs = std::collections::HashSet::new();
        for a in agents.iter().filter(|a| a.kind == AgentKind::LabOverseer) {
            if !lo_labs.insert(a.lab_id) {
                let mut demoted = a.clone();
                demoted.kind = AgentKind::Worker;
                self.upsert_agent(&demoted)?;
            }
        }
        let mut created = Vec::new();
        if self.get_setting(LO_BACKFILL_PENDING_KEY)?.is_some() {
            for lab in self.load_all_labs()?.iter().filter(|l| !l.is_command()) {
                if !lo_labs.contains(&lab.id) {
                    let lo = AgentConfig::new_lab_overseer(lab.id, crate::model::Provider::Claude);
                    self.upsert_agent(&lo)?;
                    created.push(lo.id);
                }
            }
            self.delete_setting(LO_BACKFILL_PENDING_KEY)?;
        }

        Ok(OverseerBootstrap {
            command_lab_id: command.id,
            env_overseer_id: eo.id,
            created_lab_overseers: created,
        })
    }

    pub fn load_custom_presets(&self) -> Result<Vec<BehaviorPreset>, DbError> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned)?;
        let mut stmt = conn.prepare(
            "SELECT id, kind, name, summary, instructions, created_at
             FROM agent_presets ORDER BY name COLLATE NOCASE ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            let id: String = row.get(0)?;
            let kind_s: String = row.get(1)?;
            let name: String = row.get(2)?;
            let summary: String = row.get(3)?;
            let instructions: String = row.get(4)?;
            let created_s: String = row.get(5)?;
            Ok(BehaviorPreset {
                id,
                kind: PresetKind::from_str_lossy(&kind_s),
                name,
                summary,
                instructions,
                builtin: false,
                created_at: DateTime::parse_from_rfc3339(&created_s)
                    .map(|dt| dt.with_timezone(&Utc))
                    .unwrap_or_else(|_| Utc::now()),
            })
        })?;
        let mut presets = Vec::new();
        for row in rows {
            presets.push(row?);
        }
        Ok(presets)
    }

    pub fn upsert_custom_preset(&self, preset: &BehaviorPreset) -> Result<(), DbError> {
        if preset.builtin {
            return Err(DbError::Protected(
                "Built-in presets cannot be modified in the database".to_string(),
            ));
        }
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned)?;
        conn.execute(
            "INSERT INTO agent_presets (id, kind, name, summary, instructions, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(id) DO UPDATE SET
                kind=excluded.kind,
                name=excluded.name,
                summary=excluded.summary,
                instructions=excluded.instructions",
            params![
                preset.id,
                preset.kind.as_str(),
                preset.name,
                preset.summary,
                preset.instructions,
                preset.created_at.to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    pub fn delete_custom_preset(&self, preset_id: &str) -> Result<(), DbError> {
        let mut conn = self.conn.lock().map_err(|_| DbError::LockPoisoned)?;
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM agent_presets WHERE id = ?1",
            params![preset_id],
        )?;
        tx.execute(
            "UPDATE agents SET role_id = NULL, role = '' WHERE role_id = ?1",
            params![preset_id],
        )?;
        tx.execute(
            "UPDATE agents SET personality_id = NULL WHERE personality_id = ?1",
            params![preset_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn load_capability_profiles(&self) -> Result<Vec<CapabilityProfile>, DbError> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned)?;
        let mut stmt = conn.prepare(
            "SELECT id, name, selections_json, created_at
             FROM capability_profiles ORDER BY name COLLATE NOCASE ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            let id: String = row.get(0)?;
            let name: String = row.get(1)?;
            let stored = row
                .get::<_, String>(2)
                .map_err(DbError::from)
                .and_then(|json| Ok(serde_json::from_str::<StoredSelections>(&json)?));
            let created_s: String = row.get(3)?;
            let unreadable = stored.is_err();
            let selections = stored.unwrap_or_else(|e| {
                tracing::warn!(
                    profile = %name,
                    "Unreadable capability profile; its agents load everything: {e}"
                );
                StoredSelections::default()
            });
            Ok(CapabilityProfile {
                id,
                name,
                skills: selections.skills,
                plugins: selections.plugins,
                subagents: selections.subagents,
                mcp_servers: selections.mcp_servers,
                agy: selections.agy,
                created_at: DateTime::parse_from_rfc3339(&created_s)
                    .map(|dt| dt.with_timezone(&Utc))
                    .unwrap_or_else(|_| Utc::now()),
                unreadable,
            })
        })?;
        let mut profiles = Vec::new();
        for row in rows {
            profiles.push(row?);
        }
        Ok(profiles)
    }

    pub fn upsert_capability_profile(&self, profile: &CapabilityProfile) -> Result<(), DbError> {
        if profile.unreadable {
            return Err(DbError::Protected(
                "The stored data of an unreadable profile is kept until it is replaced on purpose"
                    .to_string(),
            ));
        }
        let selections = serde_json::to_string(&StoredSelections {
            skills: profile.skills.clone(),
            plugins: profile.plugins.clone(),
            subagents: profile.subagents.clone(),
            mcp_servers: profile.mcp_servers.clone(),
            agy: profile.agy.clone(),
        })?;
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned)?;
        conn.execute(
            "INSERT INTO capability_profiles (id, name, selections_json, created_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(id) DO UPDATE SET
                name=excluded.name,
                selections_json=excluded.selections_json",
            params![
                profile.id,
                profile.name,
                selections,
                profile.created_at.to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    pub fn delete_capability_profile(&self, profile_id: &str) -> Result<(), DbError> {
        let mut conn = self.conn.lock().map_err(|_| DbError::LockPoisoned)?;
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM capability_profiles WHERE id = ?1",
            params![profile_id],
        )?;
        tx.execute(
            "UPDATE agents SET capability_profile_id = NULL WHERE capability_profile_id = ?1",
            params![profile_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn load_capability_catalog(&self) -> Result<CapabilityCatalog, DbError> {
        match self.get_setting(CAPABILITY_CATALOG_KEY)? {
            Some(raw) => Ok(serde_json::from_str(&raw)?),
            None => Ok(CapabilityCatalog::default()),
        }
    }

    pub fn save_capability_catalog(&self, catalog: &CapabilityCatalog) -> Result<(), DbError> {
        self.set_setting(CAPABILITY_CATALOG_KEY, &serde_json::to_string(catalog)?)
    }

    pub fn load_agy_capability_catalog(&self) -> Result<AgyCapabilityCatalog, DbError> {
        match self.get_setting(AGY_CAPABILITY_CATALOG_KEY)? {
            Some(raw) => Ok(serde_json::from_str::<AgyCapabilityCatalog>(&raw)?.sanitized()),
            None => Ok(AgyCapabilityCatalog::default()),
        }
    }

    pub fn save_agy_capability_catalog(
        &self,
        catalog: &AgyCapabilityCatalog,
    ) -> Result<(), DbError> {
        self.set_setting(AGY_CAPABILITY_CATALOG_KEY, &serde_json::to_string(catalog)?)
    }

    pub fn list_memories(&self, agent_id: Uuid) -> Result<Vec<MemoryEntry>, DbError> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned)?;
        let mut stmt = conn.prepare(
            "SELECT id, agent_id, note, locked, source, created_at, updated_at
             FROM agent_memories
             WHERE agent_id = ?1
             ORDER BY locked DESC, updated_at DESC, id DESC",
        )?;
        let rows = stmt.query_map(params![agent_id.to_string()], map_memory_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn load_all_memories(&self) -> Result<HashMap<Uuid, Vec<MemoryEntry>>, DbError> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned)?;
        let mut stmt = conn.prepare(
            "SELECT id, agent_id, note, locked, source, created_at, updated_at
             FROM agent_memories
             ORDER BY locked DESC, updated_at DESC, id DESC",
        )?;
        let rows = stmt.query_map([], map_memory_row)?;
        let mut map: HashMap<Uuid, Vec<MemoryEntry>> = HashMap::new();
        for row in rows {
            let entry = row?;
            map.entry(entry.agent_id).or_default().push(entry);
        }
        Ok(map)
    }

    pub fn get_memory(&self, id: i64) -> Result<Option<MemoryEntry>, DbError> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned)?;
        conn.query_row(
            "SELECT id, agent_id, note, locked, source, created_at, updated_at
             FROM agent_memories WHERE id = ?1",
            params![id],
            map_memory_row,
        )
        .optional()
        .map_err(DbError::from)
    }

    pub fn add_memory(
        &self,
        agent_id: Uuid,
        note: &str,
        locked: bool,
        source: MemorySource,
    ) -> Result<MemoryEntry, DbError> {
        let now = Utc::now();
        self.add_memory_at(agent_id, note, locked, source, now, now)
    }

    pub fn add_memory_at(
        &self,
        agent_id: Uuid,
        note: &str,
        locked: bool,
        source: MemorySource,
        created_at: DateTime<Utc>,
        updated_at: DateTime<Utc>,
    ) -> Result<MemoryEntry, DbError> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned)?;
        conn.execute(
            "INSERT INTO agent_memories (agent_id, note, locked, source, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                agent_id.to_string(),
                note,
                if locked { 1i64 } else { 0i64 },
                source.as_str(),
                created_at.to_rfc3339(),
                updated_at.to_rfc3339(),
            ],
        )?;
        let id = conn.last_insert_rowid();
        Ok(MemoryEntry {
            id,
            agent_id,
            note: note.to_string(),
            locked,
            source,
            created_at,
            updated_at,
        })
    }

    pub fn update_memory(
        &self,
        id: i64,
        note: &str,
        locked: bool,
        source: MemorySource,
    ) -> Result<bool, DbError> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned)?;
        let updated_at = Utc::now().to_rfc3339();
        let n = conn.execute(
            "UPDATE agent_memories
             SET note = ?1, locked = ?2, source = ?3, updated_at = ?4
             WHERE id = ?5",
            params![
                note,
                if locked { 1i64 } else { 0i64 },
                source.as_str(),
                updated_at,
                id
            ],
        )?;
        Ok(n > 0)
    }

    pub fn set_memory_locked(&self, id: i64, locked: bool) -> Result<bool, DbError> {
        let conn = self.conn.lock().map_err(|_| DbError::LockPoisoned)?;
        let n = if locked {
            conn.execute(
                "UPDATE agent_memories SET locked = 1 WHERE id = ?1",
                params![id],
            )?
        } else {
            conn.execute(
                "UPDATE agent_memories SET locked = 0, updated_at = ?1 WHERE id = ?2",
                params![Utc::now().to_rfc3339(), id],
            )?
        };
        Ok(n > 0)
    }

    pub fn delete_memories(&self, ids: &[i64]) -> Result<usize, DbError> {
        if ids.is_empty() {
            return Ok(0);
        }
        let mut conn = self.conn.lock().map_err(|_| DbError::LockPoisoned)?;
        let tx = conn.transaction()?;
        let mut deleted = 0usize;
        for id in ids {
            deleted += tx.execute("DELETE FROM agent_memories WHERE id = ?1", params![id])?;
        }
        tx.commit()?;
        Ok(deleted)
    }

    pub fn prune_memories(&self, cutoff: DateTime<Utc>) -> Result<usize, DbError> {
        let mut conn = self.conn.lock().map_err(|_| DbError::LockPoisoned)?;
        let tx = conn.transaction()?;
        let to_delete: Vec<i64> = {
            let mut stmt = tx.prepare(
                "SELECT m.id, m.updated_at
                 FROM agent_memories m
                 INNER JOIN agents a ON a.id = m.agent_id
                 WHERE m.locked = 0
                   AND a.memory_auto_prune = 1
                   AND a.kind IN ('env_overseer', 'lab_overseer')",
            )?;
            let rows = stmt.query_map([], |row| {
                let id: i64 = row.get(0)?;
                let updated_s: String = row.get(1)?;
                Ok((id, updated_s))
            })?;
            let mut ids = Vec::new();
            for row in rows {
                let (id, updated_s) = row?;
                if let Ok(dt) = DateTime::parse_from_rfc3339(&updated_s) {
                    if dt.with_timezone(&Utc) < cutoff {
                        ids.push(id);
                    }
                }
            }
            ids
        };
        for id in &to_delete {
            tx.execute("DELETE FROM agent_memories WHERE id = ?1", params![id])?;
        }
        tx.commit()?;
        Ok(to_delete.len())
    }

    pub fn import_legacy_memory(&self, root: &Path) -> Result<usize, DbError> {
        use crate::overseer::knowledge::{LAB_MEMORY_DIR, MEMORY_FILE};

        let agents = self.load_all_agents()?;
        let mut total = 0usize;

        let eo_path = root.join(MEMORY_FILE);
        if eo_path.is_file() {
            if let Some(eo) = agents.iter().find(|a| a.kind == AgentKind::EnvOverseer) {
                total += self.import_legacy_file(&eo_path, eo.id)?;
            }
        }

        let lab_dir = root.join(LAB_MEMORY_DIR);
        if lab_dir.is_dir() {
            if let Ok(entries) = std::fs::read_dir(&lab_dir) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if !path.is_file() {
                        continue;
                    }
                    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
                        continue;
                    };
                    if ext != "md" {
                        continue;
                    }
                    let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                        continue;
                    };
                    let Ok(lab_id) = Uuid::parse_str(stem) else {
                        continue;
                    };
                    if let Some(lo) = agents
                        .iter()
                        .find(|a| a.lab_id == lab_id && a.kind == AgentKind::LabOverseer)
                    {
                        total += self.import_legacy_file(&path, lo.id)?;
                    }
                }
            }
        }

        Ok(total)
    }

    fn import_legacy_file(&self, path: &Path, agent_id: Uuid) -> Result<usize, DbError> {
        let Ok(content) = std::fs::read_to_string(path) else {
            return Ok(0);
        };
        let mut conn = self.conn.lock().map_err(|_| DbError::LockPoisoned)?;
        let existing_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM agent_memories WHERE agent_id = ?1",
            params![agent_id.to_string()],
            |r| r.get(0),
        )?;
        if existing_count > 0 {
            return Ok(0);
        }

        let today = Utc::now();
        let parsed = parse_legacy_memory_lines(&content, today);
        let tx = conn.transaction()?;
        for (ts, note) in &parsed {
            let ts_s = ts.to_rfc3339();
            tx.execute(
                "INSERT INTO agent_memories (agent_id, note, locked, source, created_at, updated_at)
                 VALUES (?1, ?2, 0, ?3, ?4, ?5)",
                params![
                    agent_id.to_string(),
                    note,
                    MemorySource::Import.as_str(),
                    ts_s,
                    ts_s,
                ],
            )?;
        }
        tx.commit()?;
        drop(conn);

        let mut migrated = path.as_os_str().to_os_string();
        migrated.push(".migrated");
        let migrated_path = PathBuf::from(migrated);
        if let Err(e) = std::fs::rename(path, &migrated_path) {
            tracing::warn!(
                from = %path.display(),
                to = %migrated_path.display(),
                "Imported legacy memory but failed to rename file: {e}"
            );
        }
        Ok(parsed.len())
    }
}

fn map_memory_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<MemoryEntry> {
    let id: i64 = row.get(0)?;
    let agent_s: String = row.get(1)?;
    let note: String = row.get(2)?;
    let locked: bool = row.get::<_, i64>(3).unwrap_or(0) != 0;
    let source_s: String = row.get(4)?;
    let created_s: String = row.get(5)?;
    let updated_s: String = row.get(6)?;
    Ok(MemoryEntry {
        id,
        agent_id: Uuid::parse_str(&agent_s).unwrap_or_else(|_| Uuid::nil()),
        note,
        locked,
        source: MemorySource::from_str_lossy(&source_s),
        created_at: DateTime::parse_from_rfc3339(&created_s)
            .map(|dt| dt.with_timezone(&Utc))
            .unwrap_or_else(|_| Utc::now()),
        updated_at: DateTime::parse_from_rfc3339(&updated_s)
            .map(|dt| dt.with_timezone(&Utc))
            .unwrap_or_else(|_| Utc::now()),
    })
}

fn parse_legacy_memory_lines(
    content: &str,
    fallback: DateTime<Utc>,
) -> Vec<(DateTime<Utc>, String)> {
    use crate::overseer::memory::normalize_note;
    let mut out = Vec::new();
    for raw_line in content.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(after_dash) = trimmed.strip_prefix("- ") {
            let after_dash = after_dash.trim_start();
            if let Some(candidate) = after_dash.get(..10) {
                if candidate.is_ascii() {
                    if let Ok(date) = NaiveDate::parse_from_str(candidate, "%Y-%m-%d") {
                        let rest = &after_dash[10..];
                        if rest.starts_with(char::is_whitespace) || rest.is_empty() {
                            let note = normalize_note(rest);
                            if !note.is_empty() {
                                let ts = Utc
                                    .with_ymd_and_hms(
                                        date.year(),
                                        date.month(),
                                        date.day(),
                                        12,
                                        0,
                                        0,
                                    )
                                    .single()
                                    .unwrap_or(fallback);
                                out.push((ts, note));
                            }
                            continue;
                        }
                    }
                }
            }
            let note = normalize_note(after_dash);
            if !note.is_empty() {
                out.push((fallback, note));
            }
        } else {
            let note = normalize_note(trimmed);
            if !note.is_empty() {
                out.push((fallback, note));
            }
        }
    }
    out
}

fn agy_persona_pending_key(agent_id: Uuid) -> String {
    format!("agy_persona_pending:{agent_id}")
}

pub type Migration = fn(&Connection) -> rusqlite::Result<()>;

pub const MIGRATIONS: &[Migration] = &[
    |_conn| Ok(()),
    |c| add_column_if_missing(c, "workflows", "lab_id", "TEXT"),
    |c| add_column_if_missing(c, "labs", "collapsed", "INTEGER NOT NULL DEFAULT 0"),
    |c| add_column_if_missing(c, "labs", "kind", "TEXT NOT NULL DEFAULT 'standard'"),
    |c| {
        add_column_if_missing(c, "agents", "kind", "TEXT NOT NULL DEFAULT 'worker'")?;
        c.execute(
            "INSERT OR IGNORE INTO app_settings (key, value) VALUES (?1, '1')",
            params![LO_BACKFILL_PENDING_KEY],
        )?;
        Ok(())
    },
    |c| add_column_if_missing(c, "labs", "auto_watch", "INTEGER"),
    |c| {
        c.execute_batch(
            "CREATE TABLE IF NOT EXISTS agent_presets (
                id TEXT PRIMARY KEY,
                kind TEXT NOT NULL,
                name TEXT NOT NULL,
                summary TEXT NOT NULL DEFAULT '',
                instructions TEXT NOT NULL,
                created_at TEXT NOT NULL
            );",
        )?;
        add_column_if_missing(c, "agents", "role_id", "TEXT")?;
        add_column_if_missing(c, "agents", "personality_id", "TEXT")?;
        Ok(())
    },
    |c| {
        c.execute_batch(
            "CREATE TABLE IF NOT EXISTS agent_memories (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                agent_id TEXT NOT NULL,
                note TEXT NOT NULL,
                locked INTEGER NOT NULL DEFAULT 0,
                source TEXT NOT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_agent_memories_agent_id ON agent_memories(agent_id);",
        )?;
        add_column_if_missing(
            c,
            "agents",
            "memory_auto_prune",
            "INTEGER NOT NULL DEFAULT 1",
        )?;
        Ok(())
    },
    |c| {
        add_column_if_missing(
            c,
            "usage_stats",
            "last_context_tokens",
            "INTEGER NOT NULL DEFAULT 0",
        )
    },
    |c| add_column_if_missing(c, "agents", "browser_access", "TEXT NOT NULL DEFAULT 'off'"),
    |c| add_column_if_missing(c, "agents", "avatar_image", "BLOB"),
    |c| {
        c.execute_batch(
            "CREATE TABLE IF NOT EXISTS capability_profiles (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                selections_json TEXT NOT NULL,
                created_at TEXT NOT NULL
            );",
        )?;
        add_column_if_missing(c, "agents", "capability_profile_id", "TEXT")
    },
    |c| add_column_if_missing(c, "workflows", "origin_depth", "INTEGER NOT NULL DEFAULT 0"),
    |c| {
        c.execute_batch(
            "CREATE TABLE IF NOT EXISTS hermes_sessions (
                agent_id TEXT PRIMARY KEY,
                session_id TEXT NOT NULL,
                launch TEXT NOT NULL,
                totals_json TEXT NOT NULL,
                completed INTEGER NOT NULL DEFAULT 0
            );",
        )
    },
];

fn read_user_version(conn: &Connection) -> rusqlite::Result<u32> {
    conn.query_row("PRAGMA user_version", [], |row| row.get(0))
}

pub fn run_migrations(conn: &Connection, migrations: &[Migration]) -> Result<(), DbError> {
    let current = read_user_version(conn)? as usize;
    if current > migrations.len() {
        tracing::warn!(
            db_version = current,
            known_versions = migrations.len(),
            "Database schema is newer than this build of Agent Lab; skipping migrations"
        );
        return Ok(());
    }
    for (idx, migration) in migrations.iter().enumerate().skip(current) {
        let tx = conn.unchecked_transaction()?;
        migration(&tx)?;
        tx.execute_batch(&format!("PRAGMA user_version = {};", idx + 1))?;
        tx.commit()?;
    }
    Ok(())
}

pub fn add_column_if_missing(
    conn: &Connection,
    table: &str,
    column: &str,
    decl: &str,
) -> rusqlite::Result<()> {
    let exists = {
        let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
        let names = stmt.query_map([], |row| row.get::<_, String>(1))?;
        let mut found = false;
        for name in names {
            if name? == column {
                found = true;
                break;
            }
        }
        found
    };
    if !exists {
        conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {decl};"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn database_file_uses_wal_with_normal_synchronous() {
        let dir = std::env::temp_dir().join(format!("agent-lab-store-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(&dir.join("test.db")).unwrap();
        let (journal, synchronous) = {
            let conn = store.conn.lock().unwrap();
            let journal: String = conn
                .query_row("PRAGMA journal_mode", [], |row| row.get(0))
                .unwrap();
            let synchronous: i64 = conn
                .query_row("PRAGMA synchronous", [], |row| row.get(0))
                .unwrap();
            (journal, synchronous)
        };
        drop(store);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!((journal.as_str(), synchronous), ("wal", 1));
    }
}
