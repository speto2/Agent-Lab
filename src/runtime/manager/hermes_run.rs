use super::*;
use crate::runtime::hermes_queue::HermesSlot;
use crate::runtime::hermes_server::{model_state, ModelState};
use crate::ui::theme::AppSettings;
use tokio::sync::Notify;
use tokio::time::sleep;

pub(super) struct HermesLimits {
    pub(super) loading: Duration,
    pub(super) poll: Duration,
    pub(super) lost_turn: Duration,
}

impl Default for HermesLimits {
    fn default() -> Self {
        Self {
            loading: Duration::from_secs(300),
            poll: Duration::from_secs(2),
            lost_turn: Duration::from_secs(1800),
        }
    }
}

pub(super) struct HermesPass {
    slot: HermesSlot,
    server: String,
    model: String,
    state: ModelState,
    pub(super) first_work: Arc<Notify>,
}

impl HermesPass {
    fn is_loading(&self) -> bool {
        matches!(self.state, ModelState::NotLoaded | ModelState::Loading)
    }

    pub(super) fn end(self, is_turn_lost: bool, limits: &HermesLimits) {
        if is_turn_lost {
            self.slot.release_after(limits.lost_turn);
        }
    }

    async fn until_ready(&self, poll: Duration) {
        loop {
            sleep(poll).await;
            if model_state(&self.server, &self.model).await == Ok(ModelState::Ready) {
                return;
            }
        }
    }
}

impl TurnRunner {
    fn show_status(&self, (agent_id, turn_id): (Uuid, TurnId), status: AgentStatus) {
        self.emit(RuntimeEvent::StatusChanged {
            agent_id,
            turn_id,
            status,
        });
    }

    pub(super) async fn wait_for_hermes(
        &self,
        req: &TurnRequest,
        model: &str,
        cancel_rx: &mut oneshot::Receiver<()>,
    ) -> Result<HermesPass, String> {
        let turn = (req.agent.id, req.turn_id);
        let mut slot = self.hermes_queue.join(model);
        let mut has_waited = false;
        let own_place = slot.wait(|place| {
            has_waited = true;
            let status = AgentStatus::Waiting {
                model: model.to_string(),
                place: place.number,
                after_lost_turn: place.after_lost_turn,
            };
            self.show_status(turn, status);
        });
        tokio::select! {
            biased;
            _ = &mut *cancel_rx => return Err(TURN_CANCELLED.to_string()),
            place = own_place => place.ok_or(TURN_CANCELLED)?,
        }
        if has_waited {
            self.show_status(turn, AgentStatus::Thinking);
        }

        let server = AppSettings::stored_in(&self.store).hermes_server;
        let state = tokio::select! {
            biased;
            _ = &mut *cancel_rx => return Err(TURN_CANCELLED.to_string()),
            state = model_state(&server, model) => state?,
        };
        Ok(HermesPass {
            slot,
            server,
            model: model.to_string(),
            state,
            first_work: Arc::new(Notify::new()),
        })
    }

    pub(super) async fn wait_for_model(
        &self,
        cli: &mut CliTurn,
        pass: &HermesPass,
        turn: (Uuid, TurnId),
    ) -> Option<Result<TurnOutcome, String>> {
        if pass.state == ModelState::Ready {
            return None;
        }
        let is_loading = pass.is_loading();
        if is_loading {
            let model = pass.model.clone();
            self.show_status(turn, AgentStatus::Loading { model });
        }
        let limit = self.hermes_limits.loading;
        tokio::select! {
            biased;
            result = &mut *cli => return Some(result),
            _ = pass.first_work.notified() => return None,
            _ = pass.until_ready(self.hermes_limits.poll), if is_loading => {
                self.show_status(turn, AgentStatus::Thinking);
                return None;
            }
            _ = sleep(limit) => {}
        }
        if !is_loading {
            return None;
        }
        self.slots.cancel(turn.0, turn.1);
        let _ = cli.await;
        Some(Err(format!(
            "{} did not finish loading within {}s, so this turn was stopped. Check the model server.",
            pass.model,
            limit.as_secs()
        )))
    }
}
