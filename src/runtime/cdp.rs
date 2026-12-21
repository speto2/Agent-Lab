use base64::Engine;
use eframe::egui;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;
use uuid::Uuid;

use crate::runtime::browser::{validate_loopback_host, DEFAULT_CDP_HOST, DEFAULT_CDP_PORT};
use crate::runtime::protocol::RuntimeEvent;

pub const MAX_HTTP_HEADER_BYTES: usize = 16 * 1024;
pub const MAX_VERSION_BODY_BYTES: usize = 1024 * 1024;
pub const MAX_SCREENCAST_JPEG_BYTES: usize = 8 * 1024 * 1024;
pub const SCREENCAST_QUALITY: u8 = 60;
pub const SCREENCAST_MAX_WIDTH: u32 = 1280;
pub const SCREENCAST_MAX_HEIGHT: u32 = 800;
pub const MIN_FRAME_INTERVAL: Duration = Duration::from_millis(100);
pub const INITIAL_BACKOFF: Duration = Duration::from_secs(1);
pub const MAX_BACKOFF: Duration = Duration::from_secs(15);
const HTTP_IO_TIMEOUT: Duration = Duration::from_secs(2);
const WS_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserTarget {
    pub target_id: String,
    pub title: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrowserConnectionStatus {
    Disconnected { reason: String },
    Connecting { endpoint: String },
    Connected { endpoint: String },
}

impl Default for BrowserConnectionStatus {
    fn default() -> Self {
        Self::Disconnected {
            reason: "Not connected".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CdpWatcherCmd {
    ConfigureEndpoint { host: String, port: u16 },
    Subscribe { target_id: Option<String> },
    Unsubscribe,
    SetPaused(bool),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CdpIncoming {
    TargetCreated(BrowserTarget),
    TargetInfoChanged(BrowserTarget),
    TargetDestroyed {
        target_id: String,
    },
    AttachedToTarget {
        target_id: String,
        session_id: String,
    },
    DetachedFromTarget {
        session_id: String,
        target_id: Option<String>,
    },
    ScreencastFrame {
        session_id: String,
        frame_session_id: i64,
        data_b64: String,
    },
    ProtocolError {
        id: Option<u64>,
        message: String,
    },
}

pub fn next_backoff(current: Duration) -> Duration {
    current.saturating_mul(2).min(MAX_BACKOFF)
}

pub fn format_endpoint(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

pub fn parse_http_content_length(header_bytes: &[u8]) -> Result<(u16, usize), String> {
    let text = std::str::from_utf8(header_bytes)
        .map_err(|_| "CDP /json/version returned non-UTF-8 HTTP headers".to_string())?;
    let mut lines = text.split("\r\n");
    let status_line = lines
        .next()
        .ok_or_else(|| "CDP /json/version returned empty HTTP response".to_string())?;
    let mut parts = status_line.split_whitespace();
    let proto = parts.next().unwrap_or_default();
    if !proto.starts_with("HTTP/") {
        return Err(format!(
            "CDP /json/version returned invalid HTTP status line: `{status_line}`"
        ));
    }
    let status_str = parts
        .next()
        .ok_or_else(|| format!("CDP /json/version missing status code: `{status_line}`"))?;
    let status: u16 = status_str
        .parse()
        .map_err(|_| format!("CDP /json/version invalid status code: `{status_str}`"))?;
    if status != 200 {
        return Err(format!("CDP /json/version returned HTTP {status}"));
    }

    let mut content_length: Option<usize> = None;
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            if name.trim().eq_ignore_ascii_case("content-length") {
                let parsed: usize = value.trim().parse().map_err(|_| {
                    format!(
                        "CDP /json/version invalid Content-Length: `{}`",
                        value.trim()
                    )
                })?;
                if parsed > MAX_VERSION_BODY_BYTES {
                    return Err(format!(
                        "CDP /json/version Content-Length {parsed} exceeds limit {MAX_VERSION_BODY_BYTES}"
                    ));
                }
                if let Some(prev) = content_length {
                    if prev != parsed {
                        return Err(
                            "CDP /json/version returned conflicting Content-Length headers"
                                .to_string(),
                        );
                    }
                }
                content_length = Some(parsed);
            }
        }
    }

    let len = content_length
        .ok_or_else(|| "CDP /json/version response missing Content-Length header".to_string())?;
    Ok((status, len))
}

pub fn validate_cdp_ws_url(ws_url: &str, expected_port: u16) -> Result<String, String> {
    let trimmed = ws_url.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("CDP webSocketDebuggerUrl contains invalid characters".to_string());
    }
    let rest = trimmed
        .strip_prefix("ws://")
        .ok_or_else(|| format!("CDP WebSocket URL must use ws:// scheme: `{trimmed}`"))?;
    let (authority, path_rest) = rest
        .split_once('/')
        .ok_or_else(|| format!("CDP WebSocket URL missing path: `{trimmed}`"))?;
    if path_rest.is_empty() {
        return Err(format!("CDP WebSocket URL has empty path: `{trimmed}`"));
    }
    let (host, port_str) = if let Some(after_open) = authority.strip_prefix('[') {
        let (ipv6, after_close) = after_open
            .split_once(']')
            .ok_or_else(|| format!("CDP WebSocket URL has malformed IPv6 host: `{trimmed}`"))?;
        let port_s = after_close
            .strip_prefix(':')
            .ok_or_else(|| format!("CDP WebSocket URL missing port: `{trimmed}`"))?;
        (ipv6, port_s)
    } else {
        authority
            .rsplit_once(':')
            .ok_or_else(|| format!("CDP WebSocket URL missing port: `{trimmed}`"))?
    };
    let port: u16 = port_str
        .parse()
        .map_err(|_| format!("CDP WebSocket URL has invalid port `{port_str}`"))?;
    if port != expected_port {
        return Err(format!(
            "CDP WebSocket URL port {port} does not match expected port {expected_port}"
        ));
    }
    validate_loopback_host(host)?;
    Ok(trimmed.to_string())
}

pub fn parse_version_json_ws_url(body: &[u8], expected_port: u16) -> Result<String, String> {
    let val: Value = serde_json::from_slice(body)
        .map_err(|e| format!("CDP /json/version returned invalid JSON: {e}"))?;
    let ws_url = val
        .get("webSocketDebuggerUrl")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "CDP /json/version missing `webSocketDebuggerUrl`".to_string())?;
    validate_cdp_ws_url(ws_url, expected_port)
}

pub async fn fetch_cdp_ws_url(host: &str, port: u16) -> Result<String, String> {
    let host = validate_loopback_host(host)?;
    let port = if port == 0 { DEFAULT_CDP_PORT } else { port };
    let endpoint = format_endpoint(&host, port);

    let mut stream = timeout(HTTP_IO_TIMEOUT, TcpStream::connect((host.as_str(), port)))
        .await
        .map_err(|_| format!("Chrome not reachable at {endpoint}: connection timed out"))?
        .map_err(|e| format!("Chrome not reachable at {endpoint}: {e}"))?;

    let req =
        format!("GET /json/version HTTP/1.1\r\nHost: {endpoint}\r\nConnection: close\r\n\r\n");
    timeout(HTTP_IO_TIMEOUT, stream.write_all(req.as_bytes()))
        .await
        .map_err(|_| format!("Timed out writing /json/version request to {endpoint}"))?
        .map_err(|e| format!("Failed writing /json/version request to {endpoint}: {e}"))?;

    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    let header_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
        if buf.len() >= MAX_HTTP_HEADER_BYTES {
            return Err("CDP /json/version response headers exceeded size limit".to_string());
        }
        let n = timeout(HTTP_IO_TIMEOUT, stream.read(&mut chunk))
            .await
            .map_err(|_| format!("Timed out reading /json/version headers from {endpoint}"))?
            .map_err(|e| format!("Failed reading /json/version headers from {endpoint}: {e}"))?;
        if n == 0 {
            return Err(format!(
                "Chrome at {endpoint} closed connection before sending /json/version headers"
            ));
        }
        buf.extend_from_slice(&chunk[..n]);
    };

    let (_status, content_len) = parse_http_content_length(&buf[..header_end])?;
    let body_start = header_end + 4;
    let mut body = Vec::with_capacity(content_len);
    let already = (buf.len() - body_start).min(content_len);
    body.extend_from_slice(&buf[body_start..body_start + already]);
    if body.len() < content_len {
        let remaining = content_len - body.len();
        let mut tail = vec![0u8; remaining];
        timeout(HTTP_IO_TIMEOUT, stream.read_exact(&mut tail))
            .await
            .map_err(|_| format!("Timed out reading /json/version body from {endpoint}"))?
            .map_err(|e| format!("Failed reading /json/version body from {endpoint}: {e}"))?;
        body.extend_from_slice(&tail);
    }

    parse_version_json_ws_url(&body, port)
}

pub fn build_ws_request_no_origin(
    ws_url: &str,
) -> Result<tokio_tungstenite::tungstenite::handshake::client::Request, String> {
    let mut request = ws_url
        .into_client_request()
        .map_err(|e| format!("Failed to build CDP WebSocket request: {e}"))?;
    request.headers_mut().remove("Origin");
    Ok(request)
}

pub fn cdp_discover_targets_cmd(id: u64) -> String {
    json!({
        "id": id,
        "method": "Target.setDiscoverTargets",
        "params": { "discover": true }
    })
    .to_string()
}

pub fn cdp_attach_target_cmd(id: u64, target_id: &str) -> String {
    json!({
        "id": id,
        "method": "Target.attachToTarget",
        "params": { "targetId": target_id, "flatten": true }
    })
    .to_string()
}

pub fn cdp_detach_target_cmd(id: u64, session_id: &str) -> String {
    json!({
        "id": id,
        "method": "Target.detachFromTarget",
        "params": { "sessionId": session_id }
    })
    .to_string()
}

pub fn cdp_page_enable_cmd(id: u64, session_id: &str) -> String {
    json!({
        "id": id,
        "sessionId": session_id,
        "method": "Page.enable",
        "params": {}
    })
    .to_string()
}

pub fn cdp_start_screencast_cmd(
    id: u64,
    session_id: &str,
    quality: u8,
    max_width: u32,
    max_height: u32,
) -> String {
    json!({
        "id": id,
        "sessionId": session_id,
        "method": "Page.startScreencast",
        "params": {
            "format": "jpeg",
            "quality": quality,
            "maxWidth": max_width,
            "maxHeight": max_height,
        }
    })
    .to_string()
}

pub fn cdp_stop_screencast_cmd(id: u64, session_id: &str) -> String {
    json!({
        "id": id,
        "sessionId": session_id,
        "method": "Page.stopScreencast",
        "params": {}
    })
    .to_string()
}

pub fn cdp_ack_screencast_cmd(id: u64, session_id: &str, frame_session_id: i64) -> String {
    json!({
        "id": id,
        "sessionId": session_id,
        "method": "Page.screencastFrameAck",
        "params": { "sessionId": frame_session_id }
    })
    .to_string()
}

fn parse_page_target_info(val: &Value) -> Option<BrowserTarget> {
    let info = val.get("targetInfo")?;
    if info.get("type").and_then(|v| v.as_str()) != Some("page") {
        return None;
    }
    let target_id = info.get("targetId").and_then(|v| v.as_str())?.to_string();
    let title = info
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    let url = info
        .get("url")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    Some(BrowserTarget {
        target_id,
        title,
        url,
    })
}

pub fn parse_cdp_message(raw: &str) -> Option<CdpIncoming> {
    let msg: Value = serde_json::from_str(raw).ok()?;
    if let Some(err) = msg.get("error") {
        let message = err
            .get("message")
            .and_then(|v| v.as_str())
            .unwrap_or("CDP protocol error")
            .to_string();
        return Some(CdpIncoming::ProtocolError {
            id: msg.get("id").and_then(|v| v.as_u64()),
            message,
        });
    }
    let method = msg.get("method").and_then(|v| v.as_str())?;
    let params = msg.get("params")?;
    match method {
        "Target.targetCreated" => Some(CdpIncoming::TargetCreated(parse_page_target_info(params)?)),
        "Target.targetInfoChanged" => Some(CdpIncoming::TargetInfoChanged(parse_page_target_info(
            params,
        )?)),
        "Target.targetDestroyed" => {
            let target_id = params.get("targetId").and_then(|v| v.as_str())?.to_string();
            Some(CdpIncoming::TargetDestroyed { target_id })
        }
        "Target.attachedToTarget" => {
            let session_id = params
                .get("sessionId")
                .and_then(|v| v.as_str())?
                .to_string();
            let target_id = params
                .get("targetInfo")
                .and_then(|i| i.get("targetId"))
                .and_then(|v| v.as_str())?
                .to_string();
            Some(CdpIncoming::AttachedToTarget {
                target_id,
                session_id,
            })
        }
        "Target.detachedFromTarget" => {
            let session_id = params
                .get("sessionId")
                .and_then(|v| v.as_str())?
                .to_string();
            let target_id = params
                .get("targetId")
                .and_then(|v| v.as_str())
                .map(String::from);
            Some(CdpIncoming::DetachedFromTarget {
                session_id,
                target_id,
            })
        }
        "Page.screencastFrame" => {
            let session_id = msg.get("sessionId").and_then(|v| v.as_str())?.to_string();
            let frame_session_id = params.get("sessionId").and_then(|v| v.as_i64())?;
            let data_b64 = params.get("data").and_then(|v| v.as_str())?.to_string();
            Some(CdpIncoming::ScreencastFrame {
                session_id,
                frame_session_id,
                data_b64,
            })
        }
        _ => None,
    }
}

pub fn decode_screencast_jpeg(b64: &str) -> Result<egui::ColorImage, String> {
    let max_b64_bytes = (MAX_SCREENCAST_JPEG_BYTES / 3 + 1) * 4;
    if b64.len() > max_b64_bytes {
        return Err(format!(
            "Screencast base64 payload ({} bytes) exceeded limit",
            b64.len()
        ));
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64.as_bytes())
        .map_err(|e| format!("Failed to base64-decode screencast frame: {e}"))?;
    if bytes.len() > MAX_SCREENCAST_JPEG_BYTES {
        return Err(format!(
            "Screencast JPEG frame ({} bytes) exceeded limit",
            bytes.len()
        ));
    }
    let dyn_img = image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg)
        .map_err(|e| format!("Failed to decode JPEG screencast frame: {e}"))?;
    let rgba = dyn_img.into_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Ok(egui::ColorImage::from_rgba_unmultiplied(
        size,
        rgba.as_raw(),
    ))
}

pub fn attribute_browser_targets(
    prev: &[BrowserTarget],
    next: &[BrowserTarget],
    in_flight: &HashMap<Uuid, HashSet<String>>,
    owners: &mut HashMap<String, Uuid>,
) -> Option<(Uuid, String)> {
    let next_ids: HashSet<&str> = next.iter().map(|t| t.target_id.as_str()).collect();
    owners.retain(|tid, _| next_ids.contains(tid.as_str()));

    let mut active_agents = in_flight
        .iter()
        .filter(|(_, calls)| !calls.is_empty())
        .map(|(aid, _)| *aid);
    let sole_agent = match (active_agents.next(), active_agents.next()) {
        (Some(only), None) => Some(only),
        _ => None,
    };

    let agent_id = sole_agent?;

    let mut latest_changed: Option<String> = None;
    for target in next {
        let changed = match prev.iter().find(|p| p.target_id == target.target_id) {
            Some(old) => old.url != target.url || old.title != target.title,
            None => true,
        };
        if changed {
            owners.insert(target.target_id.clone(), agent_id);
            latest_changed = Some(target.target_id.clone());
        }
    }
    latest_changed.map(|tid| (agent_id, tid))
}

fn emit_event(
    event_tx: &mpsc::UnboundedSender<RuntimeEvent>,
    repaint_ctx: &Arc<Mutex<Option<egui::Context>>>,
    ev: RuntimeEvent,
) {
    let _ = event_tx.send(ev);
    if let Ok(guard) = repaint_ctx.lock() {
        if let Some(ref ctx) = *guard {
            ctx.request_repaint();
        }
    }
}

fn upsert_target(targets: &mut Vec<BrowserTarget>, target: BrowserTarget) {
    if let Some(existing) = targets.iter_mut().find(|t| t.target_id == target.target_id) {
        *existing = target;
    } else {
        targets.push(target);
    }
}

pub async fn run_cdp_watcher(
    mut cmd_rx: mpsc::UnboundedReceiver<CdpWatcherCmd>,
    event_tx: mpsc::UnboundedSender<RuntimeEvent>,
    repaint_ctx: Arc<Mutex<Option<egui::Context>>>,
) {
    let mut host = DEFAULT_CDP_HOST.to_string();
    let mut port = DEFAULT_CDP_PORT;
    let mut subscribed = false;
    let mut desired_target_id: Option<String> = None;
    let mut paused = false;
    let mut backoff = INITIAL_BACKOFF;

    loop {
        while !subscribed {
            match cmd_rx.recv().await {
                Some(CdpWatcherCmd::ConfigureEndpoint { host: h, port: p }) => {
                    host = h;
                    port = if p == 0 { DEFAULT_CDP_PORT } else { p };
                }
                Some(CdpWatcherCmd::Subscribe { target_id }) => {
                    subscribed = true;
                    desired_target_id = target_id;
                    backoff = INITIAL_BACKOFF;
                }
                Some(CdpWatcherCmd::Unsubscribe) => {}
                Some(CdpWatcherCmd::SetPaused(p)) => {
                    paused = p;
                }
                None => return,
            }
        }

        let valid_host = match validate_loopback_host(&host) {
            Ok(h) => h,
            Err(reason) => {
                emit_event(
                    &event_tx,
                    &repaint_ctx,
                    RuntimeEvent::BrowserStatus(BrowserConnectionStatus::Disconnected { reason }),
                );
                loop {
                    match cmd_rx.recv().await {
                        Some(CdpWatcherCmd::ConfigureEndpoint { host: h, port: p }) => {
                            host = h;
                            port = if p == 0 { DEFAULT_CDP_PORT } else { p };
                            backoff = INITIAL_BACKOFF;
                            break;
                        }
                        Some(CdpWatcherCmd::Unsubscribe) => {
                            subscribed = false;
                            break;
                        }
                        Some(CdpWatcherCmd::Subscribe { target_id }) => {
                            desired_target_id = target_id;
                            break;
                        }
                        Some(CdpWatcherCmd::SetPaused(p)) => {
                            paused = p;
                        }
                        None => return,
                    }
                }
                continue;
            }
        };

        let endpoint = format_endpoint(&valid_host, port);
        emit_event(
            &event_tx,
            &repaint_ctx,
            RuntimeEvent::BrowserStatus(BrowserConnectionStatus::Connecting {
                endpoint: endpoint.clone(),
            }),
        );

        let ws_url = match fetch_cdp_ws_url(&valid_host, port).await {
            Ok(url) => url,
            Err(reason) => {
                emit_event(
                    &event_tx,
                    &repaint_ctx,
                    RuntimeEvent::BrowserStatus(BrowserConnectionStatus::Disconnected { reason }),
                );
                if !wait_backoff(
                    backoff,
                    &mut backoff,
                    &mut cmd_rx,
                    &mut host,
                    &mut port,
                    &mut subscribed,
                    &mut desired_target_id,
                    &mut paused,
                )
                .await
                {
                    return;
                }
                continue;
            }
        };

        let request = match build_ws_request_no_origin(&ws_url) {
            Ok(req) => req,
            Err(reason) => {
                emit_event(
                    &event_tx,
                    &repaint_ctx,
                    RuntimeEvent::BrowserStatus(BrowserConnectionStatus::Disconnected { reason }),
                );
                if !wait_backoff(
                    backoff,
                    &mut backoff,
                    &mut cmd_rx,
                    &mut host,
                    &mut port,
                    &mut subscribed,
                    &mut desired_target_id,
                    &mut paused,
                )
                .await
                {
                    return;
                }
                continue;
            }
        };

        let ws_stream = match timeout(
            WS_CONNECT_TIMEOUT,
            tokio_tungstenite::connect_async(request),
        )
        .await
        {
            Ok(Ok((stream, _resp))) => stream,
            Ok(Err(e)) => {
                emit_event(
                    &event_tx,
                    &repaint_ctx,
                    RuntimeEvent::BrowserStatus(BrowserConnectionStatus::Disconnected {
                        reason: format!("CDP WebSocket handshake failed at {endpoint}: {e}"),
                    }),
                );
                if !wait_backoff(
                    backoff,
                    &mut backoff,
                    &mut cmd_rx,
                    &mut host,
                    &mut port,
                    &mut subscribed,
                    &mut desired_target_id,
                    &mut paused,
                )
                .await
                {
                    return;
                }
                continue;
            }
            Err(_) => {
                emit_event(
                    &event_tx,
                    &repaint_ctx,
                    RuntimeEvent::BrowserStatus(BrowserConnectionStatus::Disconnected {
                        reason: format!("CDP WebSocket connect timed out at {endpoint}"),
                    }),
                );
                if !wait_backoff(
                    backoff,
                    &mut backoff,
                    &mut cmd_rx,
                    &mut host,
                    &mut port,
                    &mut subscribed,
                    &mut desired_target_id,
                    &mut paused,
                )
                .await
                {
                    return;
                }
                continue;
            }
        };

        backoff = INITIAL_BACKOFF;
        emit_event(
            &event_tx,
            &repaint_ctx,
            RuntimeEvent::BrowserStatus(BrowserConnectionStatus::Connected {
                endpoint: endpoint.clone(),
            }),
        );

        let (mut writer, mut reader) = ws_stream.split();
        let mut next_id: u64 = 1;
        let discover_cmd = cdp_discover_targets_cmd(next_id);
        next_id += 1;
        if let Err(e) = writer.send(Message::Text(discover_cmd.into())).await {
            emit_event(
                &event_tx,
                &repaint_ctx,
                RuntimeEvent::BrowserStatus(BrowserConnectionStatus::Disconnected {
                    reason: format!("WebSocket write failed: {e}"),
                }),
            );
            continue;
        }

        let mut targets: Vec<BrowserTarget> = Vec::new();
        let mut attached: Option<(String, String)> = None;
        let mut attach_requested_for: Option<String> = None;
        let mut pending_ack: Option<(String, i64)> = None;
        let mut last_frame_at: Option<Instant> = None;
        let mut disconnect_reason: Option<String> = None;

        loop {
            tokio::select! {
                cmd = cmd_rx.recv() => {
                    match cmd {
                        None => return,
                        Some(CdpWatcherCmd::ConfigureEndpoint { host: h, port: p }) => {
                            let new_port = if p == 0 { DEFAULT_CDP_PORT } else { p };
                            if h != host || new_port != port {
                                host = h;
                                port = new_port;
                                backoff = INITIAL_BACKOFF;
                                let _ = writer.close().await;
                                break;
                            }
                        }
                        Some(CdpWatcherCmd::Unsubscribe) => {
                            subscribed = false;
                            if let Some((_, sid)) = attached.take() {
                                let stop = cdp_stop_screencast_cmd(next_id, &sid);
                                next_id += 1;
                                let _ = writer.send(Message::Text(stop.into())).await;
                                let detach = cdp_detach_target_cmd(next_id, &sid);
                                let _ = writer.send(Message::Text(detach.into())).await;
                            }
                            let _ = writer.close().await;
                            emit_event(
                                &event_tx,
                                &repaint_ctx,
                                RuntimeEvent::BrowserStatus(BrowserConnectionStatus::Disconnected {
                                    reason: "Not watching".to_string(),
                                }),
                            );
                            break;
                        }
                        Some(CdpWatcherCmd::Subscribe { target_id }) => {
                            desired_target_id = target_id;
                            let target_to_watch = pick_target(&targets, desired_target_id.as_deref());
                            let current_tid = attached.as_ref().map(|(t, _)| t.as_str());
                            if target_to_watch.as_deref() != current_tid {
                                if let Some((_, sid)) = attached.take() {
                                    pending_ack = None;
                                    let stop = cdp_stop_screencast_cmd(next_id, &sid);
                                    next_id += 1;
                                    let _ = writer.send(Message::Text(stop.into())).await;
                                    let detach = cdp_detach_target_cmd(next_id, &sid);
                                    next_id += 1;
                                    let _ = writer.send(Message::Text(detach.into())).await;
                                }
                                if let Some(tid) = target_to_watch {
                                    attach_requested_for = Some(tid.clone());
                                    let attach = cdp_attach_target_cmd(next_id, &tid);
                                    next_id += 1;
                                    if let Err(e) = writer.send(Message::Text(attach.into())).await {
                                        disconnect_reason = Some(format!("WebSocket send failed: {e}"));
                                        break;
                                    }
                                }
                            }
                        }
                        Some(CdpWatcherCmd::SetPaused(p)) => {
                            paused = p;
                            if !paused {
                                if let Some((sid, fid)) = pending_ack.take() {
                                    let ack = cdp_ack_screencast_cmd(next_id, &sid, fid);
                                    next_id += 1;
                                    if let Err(e) = writer.send(Message::Text(ack.into())).await {
                                        disconnect_reason = Some(format!("WebSocket ack failed: {e}"));
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
                incoming = reader.next() => {
                    match incoming {
                        None => {
                            disconnect_reason = Some(format!("WebSocket connection closed by {endpoint}"));
                            break;
                        }
                        Some(Err(e)) => {
                            disconnect_reason = Some(format!("WebSocket connection dropped: {e}"));
                            break;
                        }
                        Some(Ok(Message::Close(_))) => {
                            disconnect_reason = Some(format!("Chrome closed CDP WebSocket at {endpoint}"));
                            break;
                        }
                        Some(Ok(Message::Ping(data))) => {
                            let _ = writer.send(Message::Pong(data)).await;
                        }
                        Some(Ok(Message::Text(text))) => {
                            let Some(parsed) = parse_cdp_message(text.as_str()) else {
                                continue;
                            };
                            match parsed {
                                CdpIncoming::TargetCreated(target)
                                | CdpIncoming::TargetInfoChanged(target) => {
                                    upsert_target(&mut targets, target);
                                    emit_event(
                                        &event_tx,
                                        &repaint_ctx,
                                        RuntimeEvent::BrowserTargets(targets.clone()),
                                    );
                                    if attached.is_none() && attach_requested_for.is_none() {
                                        if let Some(tid) = pick_target(&targets, desired_target_id.as_deref()) {
                                            attach_requested_for = Some(tid.clone());
                                            let attach = cdp_attach_target_cmd(next_id, &tid);
                                            next_id += 1;
                                            if let Err(e) = writer.send(Message::Text(attach.into())).await {
                                                disconnect_reason = Some(format!("WebSocket send failed: {e}"));
                                                break;
                                            }
                                        }
                                    }
                                }
                                CdpIncoming::TargetDestroyed { target_id } => {
                                    targets.retain(|t| t.target_id != target_id);
                                    emit_event(
                                        &event_tx,
                                        &repaint_ctx,
                                        RuntimeEvent::BrowserTargets(targets.clone()),
                                    );
                                    let was_attached = attached
                                        .as_ref()
                                        .is_some_and(|(tid, _)| tid == &target_id);
                                    let was_requested = attach_requested_for
                                        .as_deref()
                                        == Some(target_id.as_str());
                                    if was_attached {
                                        attached = None;
                                        pending_ack = None;
                                    }
                                    if was_requested {
                                        attach_requested_for = None;
                                    }
                                    if was_attached || desired_target_id.as_deref() == Some(target_id.as_str()) {
                                        if desired_target_id.as_deref() == Some(target_id.as_str()) {
                                            desired_target_id = None;
                                        }
                                        emit_event(
                                            &event_tx,
                                            &repaint_ctx,
                                            RuntimeEvent::BrowserTargetClosed { target_id },
                                        );
                                    }
                                }
                                CdpIncoming::AttachedToTarget { target_id, session_id } => {
                                    attach_requested_for = None;
                                    attached = Some((target_id, session_id.clone()));
                                    pending_ack = None;
                                    let enable = cdp_page_enable_cmd(next_id, &session_id);
                                    next_id += 1;
                                    let start = cdp_start_screencast_cmd(
                                        next_id,
                                        &session_id,
                                        SCREENCAST_QUALITY,
                                        SCREENCAST_MAX_WIDTH,
                                        SCREENCAST_MAX_HEIGHT,
                                    );
                                    next_id += 1;
                                    if let Err(e) = writer.send(Message::Text(enable.into())).await {
                                        disconnect_reason = Some(format!("WebSocket send failed: {e}"));
                                        break;
                                    }
                                    if let Err(e) = writer.send(Message::Text(start.into())).await {
                                        disconnect_reason = Some(format!("WebSocket send failed: {e}"));
                                        break;
                                    }
                                }
                                CdpIncoming::DetachedFromTarget { session_id, target_id } => {
                                    if let Some((attached_tid, attached_sid)) = attached.as_ref() {
                                        if attached_sid == &session_id {
                                            let closed_id = target_id.unwrap_or_else(|| attached_tid.clone());
                                            attached = None;
                                            pending_ack = None;
                                            emit_event(
                                                &event_tx,
                                                &repaint_ctx,
                                                RuntimeEvent::BrowserTargetClosed { target_id: closed_id },
                                            );
                                        }
                                    }
                                }
                                CdpIncoming::ScreencastFrame {
                                    session_id,
                                    frame_session_id,
                                    data_b64,
                                } => {
                                    let Some((ref attached_tid, ref attached_sid)) = attached else {
                                        continue;
                                    };
                                    if attached_sid != &session_id {
                                        continue;
                                    }
                                    if paused {
                                        pending_ack = Some((session_id, frame_session_id));
                                        continue;
                                    }
                                    let decoded = tokio::task::spawn_blocking(move || {
                                        decode_screencast_jpeg(&data_b64)
                                    })
                                    .await;
                                    match decoded {
                                        Ok(Ok(img)) => {
                                            let (url, title) = targets
                                                .iter()
                                                .find(|t| &t.target_id == attached_tid)
                                                .map(|t| (t.url.clone(), t.title.clone()))
                                                .unwrap_or_default();
                                            emit_event(
                                                &event_tx,
                                                &repaint_ctx,
                                                RuntimeEvent::BrowserFrame {
                                                    target_id: attached_tid.clone(),
                                                    image: Arc::new(img),
                                                    url,
                                                    title,
                                                },
                                            );
                                        }
                                        Ok(Err(err)) => {
                                            tracing::warn!("Failed to decode CDP screencast JPEG: {err}");
                                        }
                                        Err(err) => {
                                            tracing::warn!("CDP JPEG decode task failed: {err}");
                                        }
                                    }
                                    if let Some(prev) = last_frame_at {
                                        let elapsed = prev.elapsed();
                                        if elapsed < MIN_FRAME_INTERVAL {
                                            tokio::time::sleep(MIN_FRAME_INTERVAL - elapsed).await;
                                        }
                                    }
                                    last_frame_at = Some(Instant::now());
                                    let ack = cdp_ack_screencast_cmd(next_id, &session_id, frame_session_id);
                                    next_id += 1;
                                    if let Err(e) = writer.send(Message::Text(ack.into())).await {
                                        disconnect_reason = Some(format!("WebSocket ack failed: {e}"));
                                        break;
                                    }
                                }
                                CdpIncoming::ProtocolError { message, .. } => {
                                    tracing::warn!("CDP protocol error: {message}");
                                    attach_requested_for = None;
                                }
                            }
                        }
                        Some(Ok(_)) => {}
                    }
                }
            }
        }

        if let Some(reason) = disconnect_reason {
            emit_event(
                &event_tx,
                &repaint_ctx,
                RuntimeEvent::BrowserStatus(BrowserConnectionStatus::Disconnected { reason }),
            );
            if !subscribed {
                continue;
            }
            if !wait_backoff(
                backoff,
                &mut backoff,
                &mut cmd_rx,
                &mut host,
                &mut port,
                &mut subscribed,
                &mut desired_target_id,
                &mut paused,
            )
            .await
            {
                return;
            }
        }
    }
}

fn pick_target(targets: &[BrowserTarget], desired: Option<&str>) -> Option<String> {
    if let Some(wanted) = desired {
        if targets.iter().any(|t| t.target_id == wanted) {
            return Some(wanted.to_string());
        }
    }
    targets.first().map(|t| t.target_id.clone())
}

#[allow(clippy::too_many_arguments)]
async fn wait_backoff(
    delay: Duration,
    backoff: &mut Duration,
    cmd_rx: &mut mpsc::UnboundedReceiver<CdpWatcherCmd>,
    host: &mut String,
    port: &mut u16,
    subscribed: &mut bool,
    desired_target_id: &mut Option<String>,
    paused: &mut bool,
) -> bool {
    let sleep = tokio::time::sleep(delay);
    tokio::pin!(sleep);
    loop {
        tokio::select! {
            _ = &mut sleep => {
                *backoff = next_backoff(*backoff);
                return true;
            }
            cmd = cmd_rx.recv() => {
                match cmd {
                    None => return false,
                    Some(CdpWatcherCmd::ConfigureEndpoint { host: h, port: p }) => {
                        *host = h;
                        *port = if p == 0 { DEFAULT_CDP_PORT } else { p };
                        *backoff = INITIAL_BACKOFF;
                        return true;
                    }
                    Some(CdpWatcherCmd::Unsubscribe) => {
                        *subscribed = false;
                        *backoff = INITIAL_BACKOFF;
                        return true;
                    }
                    Some(CdpWatcherCmd::Subscribe { target_id }) => {
                        *subscribed = true;
                        *desired_target_id = target_id;
                        *backoff = INITIAL_BACKOFF;
                        return true;
                    }
                    Some(CdpWatcherCmd::SetPaused(p)) => {
                        *paused = p;
                    }
                }
            }
        }
    }
}
