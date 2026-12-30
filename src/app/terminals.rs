use eframe::egui;
use std::collections::HashMap;
use std::ffi::OsString;
use std::path::PathBuf;
use uuid::Uuid;

use super::{log_db, AgentLabApp};
use crate::model::Lab;
use crate::runtime::agy::build_agy_interactive_args;
use crate::runtime::claude::build_claude_interactive_args;
use crate::runtime::scheduler::resolve_linked_dirs;
use crate::runtime::terminal::{GridSize, TerminalSession};
use crate::runtime::{RuntimeCommand, TurnId, TurnRequest};

pub(super) struct PreparedTerminal {
    pub(super) program: &'static str,
    pub(super) args: Vec<OsString>,
    pub(super) cwd: PathBuf,
    pub(super) fresh_sid: Option<String>,
}

impl AgentLabApp {
    pub(super) fn terminal_live(&self, agent_id: Uuid) -> bool {
        self.terminals
            .get(&agent_id)
            .is_some_and(|t| !t.has_exited())
    }

    pub(super) fn terminal_blocks_turns(&self, agent_id: Uuid) -> bool {
        self.terminals.contains_key(&agent_id) && !self.terminal_exit_seen.contains(&agent_id)
    }

    pub(super) fn prepare_terminal(&mut self, agent_id: Uuid) -> Option<PreparedTerminal> {
        if self.terminals.contains_key(&agent_id) {
            return None;
        }
        let agent = self.agents.iter().find(|a| a.id == agent_id)?.clone();
        if let Some(reason) = agent.provider.terminal_blocker() {
            self.push_system_message(agent_id, reason.to_string());
            return None;
        }
        let lab = self.labs.iter().find(|l| l.id == agent.lab_id)?.clone();
        let labs_map: HashMap<Uuid, Lab> = self.labs.iter().map(|l| (l.id, l.clone())).collect();
        let linked_dirs = resolve_linked_dirs(lab.id, &labs_map, &self.links);
        let cwd = lab.root_path.clone();
        let mut turn_agent = agent.clone();
        // No worker pack: the app does not parse replies in a terminal, so a
        // report written there would never be delivered.
        let memories = self.memories_for(agent_id);
        turn_agent.system_prompt = crate::overseer::knowledge::effective_system_prompt(
            &agent,
            &self.custom_presets,
            None,
            memories,
        );
        let behavior_reminder =
            crate::overseer::knowledge::active_behavior_reminder(&agent, &self.custom_presets);
        let browser_mcp = match crate::runtime::browser::preflight_terminal_browser(
            &turn_agent,
            &self.app_settings.browser_cdp_host,
            self.app_settings.browser_cdp_port,
            self.app_settings.browser_profile_dir.clone(),
        ) {
            Ok(mcp) => mcp,
            Err(err) => {
                self.push_system_message(agent_id, err.clone());
                self.push_activity(agent_id, "TERMINAL", err, None);
                return None;
            }
        };
        let capability_limits = self.capabilities.limits_for(&agent);
        let agy_profile_dir = if agent.provider == crate::model::Provider::Agy {
            if let Some(ref limits) = capability_limits {
                match crate::runtime::capabilities::prepare_agy_profile_dir(
                    &self.agy_profile_root,
                    agent_id,
                    limits,
                ) {
                    Ok(dir) => dir,
                    Err(err) => {
                        tracing::warn!(
                            %agent_id,
                            "Failed to prepare agy profile folder for terminal; starting full: {err}"
                        );
                        self.push_system_message(
                            agent_id,
                            format!(
                                "Could not write agy profile folder ({err}); starting with all \
                                 plugins and skills loaded. MCP denies still apply."
                            ),
                        );
                        None
                    }
                }
            } else {
                crate::runtime::capabilities::remove_agy_profile_dir(
                    &self.agy_profile_root,
                    agent_id,
                );
                None
            }
        } else {
            None
        };
        let req = TurnRequest {
            turn_id: TurnId::fresh(),
            agent: turn_agent,
            lab,
            linked_dirs,
            prompt: String::new(),
            user_prompt: String::new(),
            permission_override: None,
            timeout_secs: None,
            is_workflow: false,
            behavior_reminder,
            worker_reminder: None,
            raw_prompt: false,
            force_system_prompt: false,
            auto_compact_window: None,
            browser_mcp,
            capability_limits,
            agy_profile_dir,
            task_session: None,
            hermes: None,
        };

        let has_session = agent.session_id.as_deref().is_some_and(|s| !s.is_empty());
        let (program, args, fresh_sid) = match agent.provider {
            crate::model::Provider::Claude => {
                let fresh = (!has_session).then(|| Uuid::new_v4().to_string());
                let args = build_claude_interactive_args(&req, fresh.as_deref());
                ("claude", args, fresh)
            }
            crate::model::Provider::Agy => ("agy", build_agy_interactive_args(&req), None),
            crate::model::Provider::Hermes | crate::model::Provider::Unsupported => return None,
        };

        Some(PreparedTerminal {
            program,
            args,
            cwd,
            fresh_sid,
        })
    }

    /// Starts the agent's interactive CLI in a PTY, resuming its stored session.
    pub(super) fn start_terminal(&mut self, agent_id: Uuid, ctx: &egui::Context) {
        let Some(prepared) = self.prepare_terminal(agent_id) else {
            return;
        };

        match TerminalSession::spawn(
            prepared.program,
            &prepared.args,
            &prepared.cwd,
            GridSize {
                cols: 100,
                rows: 30,
            },
            ctx.clone(),
        ) {
            Ok(term) => {
                if let Some(sid) = prepared.fresh_sid {
                    if let Some(a) = self.agents.iter_mut().find(|a| a.id == agent_id) {
                        a.session_id = Some(sid.clone());
                    }
                    log_db(
                        "save agent session",
                        self.store.update_agent_session(agent_id, Some(&sid)),
                    );
                }
                self.push_activity(
                    agent_id,
                    "TERMINAL",
                    format!("Started interactive {}", prepared.program),
                    None,
                );
                self.terminals.insert(agent_id, term);
                self.terminal_exit_seen.remove(&agent_id);
                self.runtime.send(RuntimeCommand::SetTerminalActive {
                    agent_id,
                    active: true,
                });
            }
            Err(e) => self.push_system_message(agent_id, e),
        }
    }

    /// Reports terminals that exited since the last frame: unblocks headless
    /// turns and notes in the chat that terminal turns are not shown there.
    pub(super) fn poll_terminal_exits(&mut self) {
        let newly_exited: Vec<(Uuid, Option<u32>)> = self
            .terminals
            .iter()
            .filter(|(id, t)| t.has_exited() && !self.terminal_exit_seen.contains(id))
            .map(|(id, t)| (*id, (!t.child_exited()).then(|| t.child_pid())))
            .collect();
        for (agent_id, wait_pid) in newly_exited {
            self.terminal_exit_seen.insert(agent_id);
            self.runtime.send(RuntimeCommand::SetTerminalActive {
                agent_id,
                active: false,
            });
            self.runtime
                .send(RuntimeCommand::CleanupAgyProfile { agent_id, wait_pid });
            self.push_activity(
                agent_id,
                "TERMINAL",
                "Interactive CLI exited".to_string(),
                None,
            );
            self.push_system_message(
                agent_id,
                "Terminal session ended. Turns made there are saved in the CLI session \
                 but are not shown in this chat."
                    .to_string(),
            );
        }
    }

    /// Kills (if needed) and drops the agent's terminal session.
    pub(super) fn close_terminal(&mut self, agent_id: Uuid) {
        let mut wait_pid = None;
        if let Some(term) = self.terminals.remove(&agent_id) {
            if !term.child_exited() {
                wait_pid = Some(term.child_pid());
            }
            term.kill();
            if !self.terminal_exit_seen.contains(&agent_id) {
                self.runtime.send(RuntimeCommand::SetTerminalActive {
                    agent_id,
                    active: false,
                });
            }
        }
        self.terminal_exit_seen.remove(&agent_id);
        self.runtime
            .send(RuntimeCommand::CleanupAgyProfile { agent_id, wait_pid });
    }
}
