use agent_lab::app::AgentLabApp;
use agent_lab::db::Store;
use agent_lab::runtime::scheduler::resync_cron_next_runs;
use agent_lab::runtime::spawn_runtime_with_profile_root;
use directories::ProjectDirs;
use eframe::egui;
use std::path::{Path, PathBuf};

fn resolve_app_paths(data_dir: Option<&Path>) -> (PathBuf, PathBuf, PathBuf) {
    let db_path = data_dir
        .map(|d| d.join("agent_lab.db"))
        .unwrap_or_else(|| PathBuf::from(".agent_lab.db"));
    let overseer_root = data_dir
        .map(|d| d.join("overseer"))
        .unwrap_or_else(|| PathBuf::from(".agent_lab_overseer"));
    let agy_profile_root = agent_lab::runtime::capabilities::agy_profile_root_for(&overseer_root);
    (db_path, overseer_root, agy_profile_root)
}

fn main() -> eframe::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let data_dir =
        ProjectDirs::from("dev", "agent-lab", "AgentLab").map(|d| d.data_local_dir().to_path_buf());
    let (db_path, overseer_root, agy_profile_root) = resolve_app_paths(data_dir.as_deref());

    let store = Store::open(&db_path).expect("Failed to open Agent Lab SQLite database");

    let default_root = std::env::current_dir().unwrap_or_else(|_| {
        directories::UserDirs::new()
            .map(|u| u.home_dir().to_path_buf())
            .unwrap_or_else(|| PathBuf::from("/"))
    });
    let _ = store.bootstrap_if_empty(default_root);
    if let Err(e) = store.ensure_overseers(&overseer_root) {
        tracing::error!("Failed to set up the Command Lab and overseers: {e}");
    }
    match store.load_all_agents() {
        Ok(agents) => {
            let keep_ids = agents
                .into_iter()
                .filter(|a| {
                    a.provider == agent_lab::model::Provider::Agy
                        && a.capability_profile_id.is_some()
                })
                .map(|a| a.id)
                .collect();
            agent_lab::runtime::capabilities::sweep_agy_profile_dirs(&agy_profile_root, &keep_ids);
        }
        Err(e) => {
            tracing::warn!("Skipped agy profile folder sweep because agents failed to load: {e}");
        }
    }
    if let Err(e) = agent_lab::overseer::knowledge::write_command_lab_files(&overseer_root) {
        tracing::error!("Failed to write the overseer knowledge pack: {e}");
    }

    let scheduler_enabled = store
        .get_setting("scheduler_enabled")
        .ok()
        .flatten()
        .map(|v| v == "true")
        .unwrap_or(false);

    resync_cron_next_runs(&store, chrono::Utc::now());
    let runtime =
        spawn_runtime_with_profile_root(store.clone(), scheduler_enabled, agy_profile_root);

    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Agent Lab")
            .with_inner_size([1440.0, 900.0])
            .with_min_inner_size([960.0, 640.0]),
        ..Default::default()
    };

    eframe::run_native(
        "Agent Lab",
        native_options,
        Box::new(move |_cc| {
            Ok(Box::new(AgentLabApp::new(
                store,
                runtime,
                scheduler_enabled,
                overseer_root,
            )))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_lab::runtime::capabilities::{agy_profile_root_for, default_agy_profile_root_from};

    #[test]
    fn resolve_app_paths_keeps_sweep_runtime_and_app_profile_root_in_sync() {
        let fake_data = Path::new("/tmp/agent-lab-main-paths");
        let (_, overseer_with_home, profile_with_home) = resolve_app_paths(Some(fake_data));
        assert_eq!(profile_with_home, agy_profile_root_for(&overseer_with_home));
        assert_eq!(
            profile_with_home,
            default_agy_profile_root_from(Some(fake_data))
        );

        let (_, overseer_no_home, profile_no_home) = resolve_app_paths(None);
        assert_eq!(profile_no_home, agy_profile_root_for(&overseer_no_home));
        assert_eq!(profile_no_home, default_agy_profile_root_from(None));
    }
}
