use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tokio::sync::{oneshot, Mutex as AsyncMutex, OwnedMutexGuard};
use uuid::Uuid;

use crate::db::Store;
use crate::runtime::protocol::TurnId;

#[derive(Default)]
struct AgentSlot {
    newest: TurnId,
    cancel: Option<oneshot::Sender<()>>,
    cancelled_through: TurnId,
    session_reset_through: TurnId,
    cli: Arc<AsyncMutex<()>>,
    queued: Arc<AtomicUsize>,
}

impl AgentSlot {
    fn arm(&mut self) -> oneshot::Receiver<()> {
        let (tx, rx) = oneshot::channel();
        self.signal_cancel();
        self.cancel = Some(tx);
        rx
    }

    fn signal_cancel(&mut self) {
        if let Some(tx) = self.cancel.take() {
            let _ = tx.send(());
        }
    }
}

pub(crate) struct TurnTicket {
    cancel_rx: Option<oneshot::Receiver<()>>,
    cli: Arc<AsyncMutex<()>>,
    queued: Arc<AtomicUsize>,
    pub(crate) replaces_running: bool,
}

impl Drop for TurnTicket {
    fn drop(&mut self) {
        self.queued.fetch_sub(1, Ordering::AcqRel);
    }
}

impl TurnTicket {
    pub(crate) async fn wait_for_cli(
        mut self,
    ) -> Option<(oneshot::Receiver<()>, OwnedMutexGuard<()>)> {
        let mut cancel_rx = self.cancel_rx.take()?;
        let cli = self.cli.clone();
        tokio::select! {
            biased;
            _ = &mut cancel_rx => None,
            free_cli = cli.lock_owned() => Some((cancel_rx, free_cli)),
        }
    }
}

#[derive(Default)]
pub(crate) struct TurnSlots {
    agents: Mutex<HashMap<Uuid, AgentSlot>>,
}

impl TurnSlots {
    fn lock(&self) -> MutexGuard<'_, HashMap<Uuid, AgentSlot>> {
        self.agents.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn register(&self, agent_id: Uuid, turn_id: TurnId) -> Option<TurnTicket> {
        let mut agents = self.lock();
        let slot = agents.entry(agent_id).or_default();
        if turn_id <= slot.cancelled_through || turn_id <= slot.newest {
            return None;
        }
        slot.newest = turn_id;
        let replaces_running = slot.cli.try_lock().is_err();
        slot.queued.fetch_add(1, Ordering::AcqRel);
        Some(TurnTicket {
            cancel_rx: Some(slot.arm()),
            replaces_running,
            cli: slot.cli.clone(),
            queued: slot.queued.clone(),
        })
    }

    pub(crate) fn has_pending_turn(&self, agent_id: Uuid, turn_id: TurnId) -> bool {
        let agents = self.lock();
        agents
            .get(&agent_id)
            .is_some_and(|s| s.newest > turn_id && s.newest > s.cancelled_through)
    }

    pub(crate) fn try_lock_cli(&self, agent_id: Uuid) -> Option<OwnedMutexGuard<()>> {
        let (cli, queued) = {
            let mut agents = self.lock();
            let slot = agents.entry(agent_id).or_default();
            (slot.cli.clone(), slot.queued.clone())
        };
        let guard = cli.try_lock_owned().ok()?;
        if queued.load(Ordering::Acquire) > 0 {
            return None;
        }
        Some(guard)
    }

    pub(crate) fn rearm(&self, agent_id: Uuid, turn_id: TurnId) -> Option<oneshot::Receiver<()>> {
        let mut agents = self.lock();
        let slot = agents.get_mut(&agent_id)?;
        let still_wanted = slot.newest == turn_id && turn_id > slot.cancelled_through;
        still_wanted.then(|| slot.arm())
    }

    pub(crate) fn cancel(&self, agent_id: Uuid, through: TurnId) {
        let mut agents = self.lock();
        let slot = agents.entry(agent_id).or_default();
        slot.cancelled_through = slot.cancelled_through.max(through);
        if slot.newest <= through {
            slot.signal_cancel();
        }
    }

    pub(crate) fn reset_session(&self, store: &Store, agent_id: Uuid, through: TurnId) {
        self.cancel(agent_id, through);
        let mut agents = self.lock();
        let slot = agents.entry(agent_id).or_default();
        slot.session_reset_through = slot.session_reset_through.max(through);
        write_session(store, agent_id, None);
    }

    pub(crate) fn save_session(&self, store: &Store, agent_id: Uuid, turn_id: TurnId, sid: &str) {
        let agents = self.lock();
        let is_wanted = agents
            .get(&agent_id)
            .is_some_and(|s| s.newest == turn_id && turn_id > s.session_reset_through);
        if is_wanted {
            write_session(store, agent_id, Some(sid));
        }
    }
}

fn write_session(store: &Store, agent_id: Uuid, session_id: Option<&str>) {
    if let Err(e) = store.update_agent_session(agent_id, session_id) {
        tracing::error!(%agent_id, "Failed to save the agent's session: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AgentConfig, Lab, Provider};
    use std::path::PathBuf;

    fn is_cancelled(rx: &mut oneshot::Receiver<()>) -> bool {
        rx.try_recv().is_ok()
    }

    #[test]
    fn a_turn_that_registers_after_a_newer_one_is_refused() {
        let (slots, agent) = (TurnSlots::default(), Uuid::new_v4());
        let (older, newer) = (TurnId::fresh(), TurnId::fresh());
        let mut running = slots.register(agent, newer).unwrap();

        assert!(slots.register(agent, older).is_none());
        assert!(!is_cancelled(running.cancel_rx.as_mut().unwrap()));
        assert!(slots.register(Uuid::new_v4(), older).is_some());
    }

    #[test]
    fn a_newer_turn_cancels_the_running_one() {
        let (slots, agent) = (TurnSlots::default(), Uuid::new_v4());
        let mut first = slots.register(agent, TurnId::fresh()).unwrap();
        let mut second = slots.register(agent, TurnId::fresh()).unwrap();

        assert!(is_cancelled(first.cancel_rx.as_mut().unwrap()));
        assert!(!is_cancelled(second.cancel_rx.as_mut().unwrap()));
    }

    #[test]
    fn a_cancel_reaches_every_turn_requested_before_it_and_none_after() {
        let (slots, agent) = (TurnSlots::default(), Uuid::new_v4());
        let running = TurnId::fresh();
        let mut ticket = slots.register(agent, running).unwrap();
        let queued = TurnId::fresh();
        slots.cancel(agent, TurnId::fresh());

        assert!(is_cancelled(ticket.cancel_rx.as_mut().unwrap()));
        assert!(slots.rearm(agent, running).is_none());
        assert!(slots.register(agent, queued).is_none());
        let mut later = slots.register(agent, TurnId::fresh()).unwrap();
        slots.cancel(agent, queued);
        assert!(!is_cancelled(later.cancel_rx.as_mut().unwrap()));
    }

    #[tokio::test]
    async fn a_turn_waits_for_the_cli_before_it_unless_it_is_cancelled() {
        let (slots, agent) = (TurnSlots::default(), Uuid::new_v4());
        let first = slots.register(agent, TurnId::fresh()).unwrap();
        assert!(!first.replaces_running);
        let first_cli = first.wait_for_cli().await.unwrap();

        let second = slots.register(agent, TurnId::fresh()).unwrap();
        assert!(second.replaces_running);
        let second = tokio::spawn(second.wait_for_cli());
        tokio::task::yield_now().await;
        assert!(!second.is_finished());

        let third = slots.register(agent, TurnId::fresh()).unwrap();
        assert!(second.await.unwrap().is_none());
        drop(first_cli);
        assert!(third.wait_for_cli().await.is_some());
    }

    #[test]
    fn only_the_newest_turn_after_the_last_reset_saves_its_session() {
        let store = Store::open_in_memory().unwrap();
        let lab = Lab::new("Lab", PathBuf::from("/tmp/slots"), [0.0, 0.0]);
        let agent = AgentConfig::new(lab.id, "Builder", "Eng", Provider::Claude);
        store.upsert_lab(&lab).unwrap();
        store.upsert_agent(&agent).unwrap();
        let saved = || store.load_all_agents().unwrap()[0].session_id.clone();
        let slots = TurnSlots::default();

        let first = TurnId::fresh();
        slots.register(agent.id, first).unwrap();
        slots.save_session(&store, agent.id, first, "first");
        assert_eq!(saved().as_deref(), Some("first"));
        slots.reset_session(&store, agent.id, TurnId::fresh());
        assert_eq!(saved(), None);
        slots.save_session(&store, agent.id, first, "first");
        assert_eq!(saved(), None);

        let second = TurnId::fresh();
        slots.register(agent.id, second).unwrap();
        slots.save_session(&store, agent.id, second, "second");
        let third = TurnId::fresh();
        slots.register(agent.id, third).unwrap();
        slots.save_session(&store, agent.id, second, "late second");
        assert_eq!(saved().as_deref(), Some("second"));
    }
}
