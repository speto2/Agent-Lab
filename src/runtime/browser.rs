use directories::ProjectDirs;
use serde_json::json;
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

pub const BROWSER_MCP_NAME: &str = "labbrowser";
pub const CHROME_DEVTOOLS_MCP_VERSION: &str = "1.17.0";
pub const DEFAULT_CDP_HOST: &str = "127.0.0.1";
pub const DEFAULT_CDP_PORT: u16 = 4444;
pub const AGY_DENY_BROWSER_SETTINGS: &str = r#"{"permissions":{"deny":["mcp(labbrowser/*)"]}}"#;
pub const CLAUDE_ALLOWED_BROWSER_TOOL: &str = "mcp__labbrowser";
pub const BROWSER_ATTACH_PROMPT_HINT: &str =
    "Open your own tab with `new_page` (use `isolatedContext` for a clean session). Do not touch other tabs.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserMcp {
    pub host: String,
    pub port: u16,
    pub profile_dir: PathBuf,
}

impl BrowserMcp {
    pub fn normalized(host: &str, port: u16, profile_dir: Option<PathBuf>) -> Self {
        let host = {
            let trimmed = host.trim();
            if trimmed.is_empty() {
                DEFAULT_CDP_HOST.to_string()
            } else {
                trimmed.to_string()
            }
        };
        let port = if port == 0 { DEFAULT_CDP_PORT } else { port };
        let profile_dir = profile_dir
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(default_browser_profile_dir);
        Self {
            host,
            port,
            profile_dir,
        }
    }

    pub fn browser_url(&self) -> String {
        format!("http://{}:{}", self.host, self.port)
    }

    pub fn addr_string(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }
}

pub fn default_browser_profile_dir() -> PathBuf {
    ProjectDirs::from("dev", "agent-lab", "AgentLab")
        .map(|d| d.data_local_dir().join("chrome-profile"))
        .unwrap_or_else(|| PathBuf::from(".agent_lab_chrome_profile"))
}

pub fn browser_mcp_args(host: &str, port: u16) -> Vec<String> {
    let host = if host.trim().is_empty() {
        DEFAULT_CDP_HOST
    } else {
        host.trim()
    };
    let port = if port == 0 { DEFAULT_CDP_PORT } else { port };
    vec![
        "-y".to_string(),
        format!("chrome-devtools-mcp@{CHROME_DEVTOOLS_MCP_VERSION}"),
        format!("--browser-url=http://{host}:{port}"),
        "--no-usage-statistics".to_string(),
        "--no-performance-crux".to_string(),
    ]
}

pub fn claude_mcp_config_json(host: &str, port: u16) -> String {
    let args = browser_mcp_args(host, port);
    json!({
        "mcpServers": {
            BROWSER_MCP_NAME: {
                "command": "npx",
                "args": args,
            }
        }
    })
    .to_string()
}

pub fn chrome_launch_command(host: &str, port: u16, profile_dir: &Path) -> String {
    let port = if port == 0 { DEFAULT_CDP_PORT } else { port };
    let host = host.trim();
    let profile_s = profile_dir.display().to_string();
    let quoted_profile = if profile_s.contains(' ') {
        format!("\"{profile_s}\"")
    } else {
        profile_s
    };
    if !host.is_empty() && host != DEFAULT_CDP_HOST {
        format!(
            "google-chrome --remote-debugging-address={host} --remote-debugging-port={port} --user-data-dir={quoted_profile}"
        )
    } else {
        format!("google-chrome --remote-debugging-port={port} --user-data-dir={quoted_profile}")
    }
}

pub fn agy_register_args(host: &str, port: u16) -> Vec<String> {
    let mut args = vec![
        "mcp".to_string(),
        "add".to_string(),
        BROWSER_MCP_NAME.to_string(),
        "--".to_string(),
        "npx".to_string(),
    ];
    args.extend(browser_mcp_args(host, port));
    args
}

pub fn agy_register_command_display(host: &str, port: u16) -> String {
    format!("agy {}", agy_register_args(host, port).join(" "))
}

pub fn run_agy_register(host: &str, port: u16) -> Result<String, String> {
    run_agy_register_with("agy", host, port, None)
}

pub fn run_agy_register_with(
    program: &str,
    host: &str,
    port: u16,
    home_override: Option<&Path>,
) -> Result<String, String> {
    let args = agy_register_args(host, port);
    let mut cmd = Command::new(program);
    cmd.args(&args);
    if let Some(home) = home_override {
        cmd.env("HOME", home);
    }
    let output = cmd
        .output()
        .map_err(|e| format!("Failed to run `{program}`: {e}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    if output.status.success() {
        if stdout.is_empty() {
            Ok(format!("Registered `{BROWSER_MCP_NAME}` with agy."))
        } else {
            Ok(stdout)
        }
    } else {
        let detail = if !stderr.is_empty() {
            stderr
        } else if !stdout.is_empty() {
            stdout
        } else {
            format!("exited with status {}", output.status)
        };
        Err(format!("Failed to register `{BROWSER_MCP_NAME}`: {detail}"))
    }
}

pub fn npx_on_path() -> bool {
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    npx_in_path_env(&path_var)
}

pub fn npx_in_path_env(path_var: &std::ffi::OsStr) -> bool {
    std::env::split_paths(path_var).any(|dir| {
        let candidate = dir.join("npx");
        candidate.is_file()
    })
}

pub async fn endpoint_reachable(host: &str, port: u16) -> bool {
    let host = host.trim().to_string();
    if host.is_empty() || port == 0 {
        return false;
    }
    tokio::task::spawn_blocking(move || {
        let Ok(addrs) = (host.as_str(), port).to_socket_addrs() else {
            return false;
        };
        let connect_timeout = Duration::from_millis(500);
        addrs
            .into_iter()
            .any(|addr| TcpStream::connect_timeout(&addr, connect_timeout).is_ok())
    })
    .await
    .unwrap_or(false)
}

pub async fn preflight_browser(mcp: &BrowserMcp) -> Result<(), String> {
    if !npx_on_path() {
        return Err(
            "Browser access requires `npx` on PATH so chrome-devtools-mcp can run.".to_string(),
        );
    }
    if !endpoint_reachable(&mcp.host, mcp.port).await {
        let cmd = chrome_launch_command(&mcp.host, mcp.port, &mcp.profile_dir);
        return Err(format!(
            "Browser endpoint {} not reachable. Start Chrome with: {}",
            mcp.addr_string(),
            cmd
        ));
    }
    Ok(())
}

pub fn is_browser_mcp_server(server: &str) -> bool {
    let lower = server.trim().to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "labbrowser"
            | "chrome-devtools"
            | "chrome_devtools"
            | "playwright"
            | "claude-in-chrome"
            | "claude_in_chrome"
    )
}
