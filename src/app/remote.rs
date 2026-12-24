mod act;
mod read;
#[cfg(test)]
mod tests;

use chrono::Utc;
use eframe::egui;
use tokio::sync::watch;
use uuid::Uuid;

use super::AgentLabApp;
use crate::db::{DbError, Store};
use crate::remote::auth::{PairedDevice, PairingCode, DEVICE_TOKENS_KEY};
use crate::remote::server::RemoteServer;
use crate::remote::{
    RemoteBridge, RemoteError, RemoteInbox, RemoteStatus, REPLY_TIMEOUT, REQUEST_QUEUE,
    STRANGER_QUEUE,
};

#[derive(Default)]
pub(super) struct RemoteAccess {
    requested_port: Option<u16>,
    session: Option<RemoteSession>,
    devices: watch::Sender<Vec<PairedDevice>>,
    pairing: Option<PairingCode>,
    device_error: Option<String>,
}

fn load_devices(store: &Store) -> Result<Vec<PairedDevice>, DbError> {
    match store.get_setting(DEVICE_TOKENS_KEY)? {
        Some(raw) => Ok(serde_json::from_str(&raw)?),
        None => Ok(Vec::new()),
    }
}

fn save_devices(store: &Store, devices: &[PairedDevice]) -> Result<(), DbError> {
    store.set_setting(DEVICE_TOKENS_KEY, &serde_json::to_string(devices)?)
}

impl RemoteAccess {
    pub(super) fn load(store: &Store) -> Self {
        let (devices, device_error) = match load_devices(store) {
            Ok(devices) => (devices, None),
            Err(e) => {
                tracing::error!("Failed to load paired devices: {e}");
                let shown = "Could not read the paired devices. Pair them again.";
                (Vec::new(), Some(shown.to_string()))
            }
        };
        Self {
            devices: watch::Sender::new(devices),
            device_error,
            ..Self::default()
        }
    }

    fn stop(&mut self) {
        self.requested_port = None;
        self.session = None;
        self.pairing = None;
    }
}

struct RemoteSession {
    server: RemoteServer,
    inbox: RemoteInbox,
}

impl RemoteSession {
    fn start(
        port: u16,
        devices: watch::Receiver<Vec<PairedDevice>>,
        ctx: &egui::Context,
    ) -> Result<Self, RemoteError> {
        let ctx = ctx.clone();
        let (bridge, inbox) =
            RemoteBridge::new(REPLY_TIMEOUT, devices, move || ctx.request_repaint());
        let server = RemoteServer::start(port, bridge)?;
        Ok(Self { server, inbox })
    }
}

impl AgentLabApp {
    pub(super) fn sync_remote_access(&mut self, ctx: &egui::Context) {
        let wanted = self
            .app_settings
            .remote_enabled
            .then_some(self.app_settings.remote_port);
        if wanted == self.remote.requested_port {
            return;
        }
        self.remote.stop();
        self.remote.requested_port = wanted;
        self.settings_panel_state.remote_status = match wanted {
            None => {
                tracing::info!("Remote access is off");
                RemoteStatus::Off
            }
            Some(port) => self.start_remote_session(port, ctx),
        };
    }

    fn start_remote_session(&mut self, port: u16, ctx: &egui::Context) -> RemoteStatus {
        match RemoteSession::start(port, self.remote.devices.subscribe(), ctx) {
            Ok(session) => {
                let port = session.server.local_addr().port();
                tracing::info!(port, "Remote access is on");
                self.remote.session = Some(session);
                RemoteStatus::Running(port)
            }
            Err(e) => {
                tracing::error!("Remote access failed to start: {e}");
                RemoteStatus::Failed(e.to_string())
            }
        }
    }

    pub(super) fn apply_remote_port(&mut self, port: u16) {
        self.app_settings.remote_port = port;
        self.settings_dirty = true;
        self.remote.stop();
        self.settings_panel_state.remote_status = RemoteStatus::Off;
    }

    pub(super) fn drain_remote_requests(&mut self) {
        for _ in 0..REQUEST_QUEUE + STRANGER_QUEUE {
            let Some(request) = self
                .remote
                .session
                .as_mut()
                .and_then(|session| session.inbox.next_waiting())
            else {
                return;
            };
            let reply = self.run_remote_command(&request.command);
            request.answer(reply);
        }
    }

    pub(super) fn create_pairing_code(&mut self) {
        self.remote.pairing = Some(PairingCode::generate(Utc::now()));
    }

    pub(super) fn remove_remote_device(&mut self, id: Uuid) {
        self.remote
            .devices
            .send_modify(|devices| devices.retain(|d| d.id != id));
        let saved = save_devices(&self.store, &self.remote.devices.borrow());
        self.remote.device_error = match saved {
            Ok(()) => None,
            Err(e) => {
                tracing::error!("Failed to save paired devices after a removal: {e}");
                Some("Removed for now, but not saved. The device returns after a restart.".into())
            }
        };
    }

    pub(super) fn refresh_remote_panel(&mut self) {
        let panel = &mut self.settings_panel_state;
        panel.remote_devices = self.remote.devices.borrow().clone();
        panel.remote_device_error = self.remote.device_error.clone();
        panel.remote_pairing = self
            .remote
            .pairing
            .as_ref()
            .map(|pairing| pairing.status(Utc::now()));
    }
}
