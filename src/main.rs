use agent_lab::app::AgentLabApp;
use agent_lab::db::Store;
use agent_lab::runtime::spawn_runtime;
use directories::ProjectDirs;
use eframe::egui;
use std::path::PathBuf;

fn main() -> eframe::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let db_path = ProjectDirs::from("dev", "agent-lab", "AgentLab")
        .map(|d| d.data_local_dir().join("agent_lab.db"))
        .unwrap_or_else(|| PathBuf::from(".agent_lab.db"));

    let store = Store::open(&db_path).expect("Failed to open Agent Lab SQLite database");

    let default_root = std::env::current_dir().unwrap_or_else(|_| {
        directories::UserDirs::new()
            .map(|u| u.home_dir().to_path_buf())
            .unwrap_or_else(|| PathBuf::from("/"))
    });
    let _ = store.bootstrap_if_empty(default_root);

    let scheduler_enabled = store
        .get_setting("scheduler_enabled")
        .ok()
        .flatten()
        .map(|v| v == "true")
        .unwrap_or(false);

    let runtime = spawn_runtime(store.clone(), scheduler_enabled);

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
            )))
        }),
    )
}
