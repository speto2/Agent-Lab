use super::*;
use crate::model::{HermesSession, PermissionMode, TurnUsage};
use crate::runtime::hermes::{
    is_hermes_provider_name, HermesLaunch, HERMES_PROVIDER_MISSING, HERMES_READ_ONLY_UNAVAILABLE,
};
use crate::ui::theme::AppSettings;

#[derive(Clone)]
pub(super) struct HermesTurn {
    launch: String,
    totals_before: TurnUsage,
    was_completed: bool,
    keeps_session: bool,
}

impl HermesTurn {
    pub(super) fn keeps_session(&self) -> bool {
        self.keeps_session
    }

    pub(super) fn bound(&self, session_id: &str) -> HermesSession {
        HermesSession {
            session_id: session_id.to_string(),
            launch: self.launch.clone(),
            totals: self.totals_before.clone(),
            completed: self.was_completed,
        }
    }

    pub(super) fn completed(&self, outcome: &TurnOutcome) -> (TurnUsage, HermesSession) {
        let session_id = outcome.session_id.as_deref().unwrap_or_default();
        let mut session = HermesSession {
            completed: true,
            ..self.bound(session_id)
        };
        if outcome.usage.effective_total() == 0 {
            return (outcome.usage.clone(), session);
        }
        session.totals = outcome.usage.clone();
        (outcome.usage.since(&self.totals_before), session)
    }
}

pub(super) fn hermes_launch(store: &Store, req: &TurnRequest) -> Result<HermesLaunch, String> {
    let mode = req.effective_permission_mode();
    if !mode.can_run_on(req.agent.provider) {
        return Err(HERMES_READ_ONLY_UNAVAILABLE.to_string());
    }
    let settings = AppSettings::stored_in(store);
    let provider = settings.hermes_provider.trim();
    if !is_hermes_provider_name(provider) {
        return Err(HERMES_PROVIDER_MISSING.to_string());
    }
    Ok(HermesLaunch::new(provider, &req.agent, mode, &req.lab))
}

pub(super) fn save_hermes_session(store: &Store, agent_id: Uuid, session: &HermesSession) {
    if let Err(e) = store.save_hermes_session(agent_id, session) {
        tracing::error!(%agent_id, "Failed to save the Hermes session record: {e}");
    }
}

impl TurnRunner {
    pub(super) fn start_hermes_turn(
        &self,
        req: &mut TurnRequest,
        launch: HermesLaunch,
        policy: SessionPolicy,
        replaces_running: bool,
    ) -> Result<HermesTurn, String> {
        let agent_id = req.agent.id;
        let launch_record = serde_json::to_string(&launch)
            .map_err(|e| format!("Failed to describe the Hermes launch: {e}"))?;
        let agent_approvals_off = req.agent.permission_mode == PermissionMode::Bypass;
        let mut turn = HermesTurn {
            launch: launch_record,
            totals_before: TurnUsage::default(),
            was_completed: false,
            keeps_session: launch.approvals_off == agent_approvals_off,
        };
        req.hermes = Some(launch);
        if !turn.keeps_session {
            req.agent.session_id = None;
            return Ok(turn);
        }

        self.apply_session_policy(req, policy, replaces_running);
        let Some(session_id) = req.agent.session_id.clone().filter(|s| !s.is_empty()) else {
            return Ok(turn);
        };
        let recorded = self
            .store
            .hermes_session(agent_id)
            .map_err(|e| format!("Failed to load the Hermes session record: {e}"))?
            .filter(|r| r.session_id == session_id);
        let Some(recorded) = recorded else {
            return Ok(turn);
        };
        if recorded.launch != turn.launch {
            self.clear_session(req, SessionResetReason::SettingsChanged);
            return Ok(turn);
        }
        req.force_system_prompt |= !recorded.completed;
        turn.was_completed = recorded.completed;
        turn.totals_before = recorded.totals;
        Ok(turn)
    }

    fn clear_session(&self, req: &mut TurnRequest, reason: SessionResetReason) {
        let agent_id = req.agent.id;
        req.agent.session_id = None;
        if let Err(e) = self.store.update_agent_session(agent_id, None) {
            tracing::warn!(%agent_id, "Failed to clear the agent's session: {e}");
        }
        self.emit(RuntimeEvent::SessionReset {
            agent_id,
            turn_id: req.turn_id,
            reason,
        });
    }
}
