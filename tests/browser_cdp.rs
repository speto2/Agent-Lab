use agent_lab::app::resolve_active_browser_watcher;
use agent_lab::model::{ActivityEntry, StationKind};
use agent_lab::runtime::browser::{DEFAULT_CDP_HOST, DEFAULT_CDP_PORT};
use agent_lab::runtime::cdp::{
    attribute_browser_targets, build_ws_request_no_origin, cdp_ws_config, decode_screencast_jpeg,
    fetch_cdp_ws_url, format_endpoint, next_backoff, parse_http_content_length,
    parse_version_json_ws_url, pick_target, run_cdp_watcher, run_cdp_watcher_with_backoff,
    run_cdp_watcher_with_intervals, validate_cdp_ws_url, BrowserConnectionStatus,
    BrowserFramePacket, BrowserTarget, CdpWatcherCmd, LatestBrowserFrameSlot, INITIAL_BACKOFF,
    MAX_BACKOFF, MAX_DECODE_HEIGHT, MAX_DECODE_PIXELS, MAX_DECODE_WIDTH, MAX_VERSION_BODY_BYTES,
    MAX_WS_FRAME_BYTES, MAX_WS_MESSAGE_BYTES,
};
use agent_lab::runtime::RuntimeEvent;
use agent_lab::ui::browser_view::{filter_browser_action_log, BrowserViewState};
use base64::Engine;
use chrono::Utc;
use eframe::egui;
use futures_util::{SinkExt, StreamExt};
use image::{ImageBuffer, Rgb};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpSocket};
use tokio::sync::mpsc;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
use tokio_tungstenite::tungstenite::Message;
use uuid::Uuid;

fn make_oversized_header_jpeg_b64(width: u16, height: u16) -> String {
    let img: ImageBuffer<Rgb<u8>, Vec<u8>> = ImageBuffer::from_pixel(1, 1, Rgb([10, 20, 30]));
    let mut cursor = Cursor::new(Vec::new());
    img.write_to(&mut cursor, image::ImageFormat::Jpeg)
        .expect("encode base jpeg");
    let mut bytes = cursor.into_inner();
    let mut patched = false;
    let mut i = 0;
    while i + 9 < bytes.len() {
        if bytes[i] == 0xFF && matches!(bytes[i + 1], 0xC0 | 0xC2) {
            let h_bytes = height.to_be_bytes();
            let w_bytes = width.to_be_bytes();
            bytes[i + 5] = h_bytes[0];
            bytes[i + 6] = h_bytes[1];
            bytes[i + 7] = w_bytes[0];
            bytes[i + 8] = w_bytes[1];
            patched = true;
            break;
        }
        i += 1;
    }
    assert!(patched, "base JPEG must contain SOF0/SOF2 marker");
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn reserve_closed_loopback_port() -> (TcpSocket, u16) {
    let sock = TcpSocket::new_v4().expect("create v4 socket");
    sock.bind("127.0.0.1:0".parse().unwrap())
        .expect("bind without listen");
    let port = sock.local_addr().unwrap().port();
    (sock, port)
}

fn make_test_jpeg_b64(width: u32, height: u32) -> String {
    let img: ImageBuffer<Rgb<u8>, Vec<u8>> = ImageBuffer::from_fn(width, height, |x, y| {
        Rgb([(x * 40) as u8, (y * 60) as u8, 120])
    });
    let mut bytes = Cursor::new(Vec::new());
    img.write_to(&mut bytes, image::ImageFormat::Jpeg)
        .expect("encode test jpeg");
    base64::engine::general_purpose::STANDARD.encode(bytes.into_inner())
}

#[test]
fn parse_http_content_length_handles_valid_and_invalid_headers() {
    let ok =
        b"HTTP/1.1 200 OK\r\nContent-Type: application/json; charset=UTF-8\r\nContent-Length: 445";
    assert_eq!(parse_http_content_length(ok).unwrap(), (200, 445));

    let lower = b"HTTP/1.1 200 OK\r\ncontent-length:   12";
    assert_eq!(parse_http_content_length(lower).unwrap(), (200, 12));

    let missing = b"HTTP/1.1 200 OK\r\nContent-Type: application/json";
    assert!(parse_http_content_length(missing)
        .unwrap_err()
        .contains("Content-Length"));

    let not_found = b"HTTP/1.1 404 Not Found\r\nContent-Length: 0";
    assert!(parse_http_content_length(not_found)
        .unwrap_err()
        .contains("404"));

    let bad_proto = b"GARBAGE 200 OK\r\nContent-Length: 0";
    assert!(parse_http_content_length(bad_proto).is_err());

    let bad_int = b"HTTP/1.1 200 OK\r\nContent-Length: abc";
    assert!(parse_http_content_length(bad_int).is_err());

    let conflicting = b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nContent-Length: 20";
    assert!(parse_http_content_length(conflicting)
        .unwrap_err()
        .contains("conflicting"));

    let huge = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}",
        MAX_VERSION_BODY_BYTES + 1
    );
    assert!(parse_http_content_length(huge.as_bytes())
        .unwrap_err()
        .contains("exceeds"));
}

#[test]
fn validate_cdp_ws_url_accepts_loopback_and_rejects_non_loopback_or_bad_urls() {
    assert_eq!(
        validate_cdp_ws_url("ws://127.0.0.1:9222/devtools/browser/abc", 9222).unwrap(),
        "ws://127.0.0.1:9222/devtools/browser/abc"
    );
    assert_eq!(
        validate_cdp_ws_url("ws://[::1]:9222/devtools/browser/abc", 9222).unwrap(),
        "ws://[::1]:9222/devtools/browser/abc"
    );
    assert_eq!(
        validate_cdp_ws_url("ws://localhost:9222/devtools/browser/abc", 9222).unwrap(),
        "ws://localhost:9222/devtools/browser/abc"
    );

    for rejected in [
        "ws://0.0.0.0:9222/devtools/browser/abc",
        "ws://192.168.1.5:9222/devtools/browser/abc",
        "ws://example.com:9222/devtools/browser/abc",
        "ws://127.0.0.1:9333/devtools/browser/abc",
        "wss://127.0.0.1:9222/devtools/browser/abc",
        "http://127.0.0.1:9222/devtools/browser/abc",
        "ws://127.0.0.1:9222",
        "ws://127.0.0.1:9222/",
        "ws://127.0.0.1:9222/devtools/browser/a b",
        "ws://127.0.0.1:9222/devtools/browser/a\nb",
        "",
    ] {
        assert!(
            validate_cdp_ws_url(rejected, 9222).is_err(),
            "expected rejection for {rejected:?}"
        );
    }

    let ok_json = br#"{"webSocketDebuggerUrl":"ws://127.0.0.1:9222/devtools/browser/xyz"}"#;
    assert_eq!(
        parse_version_json_ws_url(ok_json, 9222).unwrap(),
        "ws://127.0.0.1:9222/devtools/browser/xyz"
    );

    let remote_json = br#"{"webSocketDebuggerUrl":"ws://10.0.0.5:9222/devtools/browser/xyz"}"#;
    assert!(parse_version_json_ws_url(remote_json, 9222).is_err());
    assert!(parse_version_json_ws_url(b"{}", 9222).is_err());
    assert!(parse_version_json_ws_url(b"not-json", 9222).is_err());
}

#[test]
fn build_ws_request_omits_origin_header() {
    let req = build_ws_request_no_origin("ws://127.0.0.1:9222/devtools/browser/test").unwrap();
    assert!(req.headers().get("Origin").is_none());
    assert!(req.headers().get("origin").is_none());
}

#[test]
fn next_backoff_doubles_and_caps_at_max() {
    let b1 = INITIAL_BACKOFF;
    let b2 = next_backoff(b1);
    let b3 = next_backoff(b2);
    let b4 = next_backoff(b3);
    let b5 = next_backoff(b4);
    let b6 = next_backoff(b5);
    assert_eq!(b1, Duration::from_secs(1));
    assert_eq!(b2, Duration::from_secs(2));
    assert_eq!(b3, Duration::from_secs(4));
    assert_eq!(b4, Duration::from_secs(8));
    assert_eq!(b5, MAX_BACKOFF);
    assert_eq!(b6, MAX_BACKOFF);
}

#[test]
fn attribute_browser_targets_single_in_flight_vs_ambiguous_and_prune() {
    let agent_a = Uuid::new_v4();
    let agent_b = Uuid::new_v4();
    let t1 = BrowserTarget {
        target_id: "t1".into(),
        title: "Home".into(),
        url: "https://example.com".into(),
    };
    let t1_nav = BrowserTarget {
        target_id: "t1".into(),
        title: "Docs".into(),
        url: "https://example.com/docs".into(),
    };
    let t2 = BrowserTarget {
        target_id: "t2".into(),
        title: "Other".into(),
        url: "https://other.test".into(),
    };

    let mut owners = HashMap::new();
    let mut in_flight: HashMap<Uuid, HashSet<String>> = HashMap::new();
    in_flight.entry(agent_a).or_default().insert("c1".into());

    let res = attribute_browser_targets(&[], std::slice::from_ref(&t1), &in_flight, &mut owners);
    assert_eq!(res, Some((agent_a, "t1".to_string())));
    assert_eq!(owners.get("t1"), Some(&agent_a));

    in_flight.entry(agent_b).or_default().insert("c2".into());
    let ambiguous = attribute_browser_targets(
        std::slice::from_ref(&t1),
        &[t1_nav.clone(), t2.clone()],
        &in_flight,
        &mut owners,
    );
    assert_eq!(ambiguous, None);
    assert_eq!(owners.get("t1"), Some(&agent_a));
    assert!(!owners.contains_key("t2"));

    in_flight.clear();
    let idle = attribute_browser_targets(
        std::slice::from_ref(&t1_nav),
        std::slice::from_ref(&t1_nav),
        &in_flight,
        &mut owners,
    );
    assert_eq!(idle, None);
    assert_eq!(owners.get("t1"), Some(&agent_a));

    let pruned = attribute_browser_targets(&[t1_nav], &[t2], &in_flight, &mut owners);
    assert_eq!(pruned, None);
    assert!(!owners.contains_key("t1"));
}

#[test]
fn filter_browser_action_log_keeps_only_tool_browser_entries() {
    let entries = vec![
        ActivityEntry {
            timestamp: Utc::now(),
            kind: "TOOL".into(),
            detail: "read_file -> CODE".into(),
            station: Some(StationKind::ToolCode),
        },
        ActivityEntry {
            timestamp: Utc::now(),
            kind: "TOOL".into(),
            detail: "navigate_page -> BROWSER".into(),
            station: Some(StationKind::ToolBrowser),
        },
        ActivityEntry {
            timestamp: Utc::now(),
            kind: "STATUS".into(),
            detail: "Thinking".into(),
            station: None,
        },
        ActivityEntry {
            timestamp: Utc::now(),
            kind: "TOOL".into(),
            detail: "click -> BROWSER".into(),
            station: Some(StationKind::ToolBrowser),
        },
    ];
    let filtered = filter_browser_action_log(&entries);
    assert_eq!(filtered.len(), 2);
    assert_eq!(filtered[0].detail, "navigate_page -> BROWSER");
    assert_eq!(filtered[1].detail, "click -> BROWSER");
}

#[test]
fn decode_screencast_jpeg_decodes_valid_jpeg_and_rejects_invalid() {
    let b64 = make_test_jpeg_b64(4, 3);
    let img = decode_screencast_jpeg(&b64).expect("valid jpeg decodes");
    assert_eq!(img.size, [4, 3]);

    assert!(decode_screencast_jpeg("!!!not-base64!!!").is_err());
    let non_jpeg = base64::engine::general_purpose::STANDARD.encode(b"not a jpeg");
    assert!(decode_screencast_jpeg(&non_jpeg).is_err());
}

#[test]
fn decode_screencast_jpeg_rejects_oversized_dimensions_without_huge_allocation() {
    let bomb_b64 = make_oversized_header_jpeg_b64(10_000, 10_000);
    assert!(bomb_b64.len() < 2048);
    let err = decode_screencast_jpeg(&bomb_b64)
        .expect_err("10000x10000 JPEG header must be rejected before pixel allocation");
    assert!(
        err.contains("limit")
            || err.contains("dimension")
            || err.contains(&MAX_DECODE_WIDTH.to_string())
            || err.contains(&MAX_DECODE_HEIGHT.to_string()),
        "{err}"
    );

    let too_many_pixels = make_oversized_header_jpeg_b64(4096, 3000);
    let pix_err =
        decode_screencast_jpeg(&too_many_pixels).expect_err("4096x3000 exceeds MAX_DECODE_PIXELS");
    assert!(
        pix_err.contains(&MAX_DECODE_PIXELS.to_string()) || pix_err.contains("limit"),
        "{pix_err}"
    );
}

#[test]
fn browser_view_state_default_uses_shared_default_cdp_port_4444() {
    let view = BrowserViewState::default();
    assert_eq!(
        view.endpoint_display,
        format_endpoint(DEFAULT_CDP_HOST, DEFAULT_CDP_PORT)
    );
    assert_eq!(view.endpoint_display, "127.0.0.1:4444");
    assert_ne!(view.endpoint_display, "127.0.0.1:9222");
}

#[test]
fn resolve_active_browser_watcher_keeps_owner_and_hands_off_on_close() {
    let a = Uuid::new_v4();
    let b = Uuid::new_v4();
    let c = Uuid::new_v4();

    assert_eq!(resolve_active_browser_watcher(None, &[]), None);
    assert_eq!(resolve_active_browser_watcher(None, &[a, b]), Some(a));
    assert_eq!(resolve_active_browser_watcher(Some(a), &[a, b]), Some(a));
    assert_eq!(resolve_active_browser_watcher(Some(a), &[b, a]), Some(a));
    assert_eq!(resolve_active_browser_watcher(Some(a), &[b, c]), Some(b));
    assert_eq!(resolve_active_browser_watcher(Some(b), &[]), None);
}

#[test]
fn latest_browser_frame_slot_coalesces_latest_frame_wins() {
    let slot = LatestBrowserFrameSlot::new();
    assert!(slot.take().is_none());

    for i in 0..5u32 {
        let replaced = slot.publish(BrowserFramePacket {
            target_id: "t1".into(),
            image: Arc::new(egui::ColorImage::from_rgba_unmultiplied([1, 1], &[255; 4])),
            url: format!("https://example.test/{i}"),
            title: format!("Frame {i}"),
        });
        assert_eq!(replaced, i > 0);
    }

    assert_eq!(slot.coalesced_count(), 4);
    let latest = slot.take().expect("latest frame present");
    assert_eq!(latest.title, "Frame 4");
    assert_eq!(latest.url, "https://example.test/4");
    assert!(slot.take().is_none());
}

#[tokio::test]
async fn fetch_cdp_ws_url_reads_by_content_length_without_waiting_for_eof() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();

    let (keep_alive_tx, keep_alive_rx) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let mut req_buf = [0u8; 512];
        let _ = sock.read(&mut req_buf).await.unwrap();
        let body = format!(
            r#"{{"webSocketDebuggerUrl":"ws://127.0.0.1:{port}/devtools/browser/keepalive"}}"#
        );
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        );
        sock.write_all(resp.as_bytes()).await.unwrap();
        sock.flush().await.unwrap();
        let _ = keep_alive_rx.await;
    });

    let ws_url = timeout(Duration::from_secs(2), fetch_cdp_ws_url("127.0.0.1", port))
        .await
        .expect("fetch_cdp_ws_url must not block waiting for EOF")
        .expect("fetch_cdp_ws_url should succeed");
    assert_eq!(
        ws_url,
        format!("ws://127.0.0.1:{port}/devtools/browser/keepalive")
    );

    let _ = keep_alive_tx.send(());
    let _ = server.await;
}

#[tokio::test]
async fn cdp_watcher_handles_frames_pause_resume_target_close_and_ws_drop() {
    let http_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = http_listener.local_addr().unwrap().port();
    let jpeg_b64 = make_test_jpeg_b64(2, 2);

    let (ack1_tx, ack1_rx) = tokio::sync::oneshot::channel::<i64>();
    let (ack2_tx, ack2_rx) = tokio::sync::oneshot::channel::<i64>();
    let (send_frame2_tx, send_frame2_rx) = tokio::sync::oneshot::channel::<()>();
    let (close_target_tx, close_target_rx) = tokio::sync::oneshot::channel::<()>();
    let (drop_ws_tx, drop_ws_rx) = tokio::sync::oneshot::channel::<()>();

    let server_jpeg = jpeg_b64.clone();
    let server = tokio::spawn(async move {
        let (mut http_sock, _) = http_listener.accept().await.unwrap();
        let mut req_buf = [0u8; 512];
        let _ = http_sock.read(&mut req_buf).await.unwrap();
        let body =
            format!(r#"{{"webSocketDebuggerUrl":"ws://127.0.0.1:{port}/devtools/browser/mock"}}"#);
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        );
        http_sock.write_all(resp.as_bytes()).await.unwrap();
        http_sock.flush().await.unwrap();

        let (ws_sock, _) = http_listener.accept().await.unwrap();
        #[allow(clippy::result_large_err)]
        let check_origin = |req: &Request, resp: Response| {
            assert!(
                req.headers().get("Origin").is_none(),
                "CDP WS client must not send an Origin header"
            );
            Ok(resp)
        };
        let ws = tokio_tungstenite::accept_hdr_async(ws_sock, check_origin)
            .await
            .expect("accept ws");
        let (mut ws_tx, mut ws_rx) = ws.split();

        let msg1 = ws_rx.next().await.unwrap().unwrap().into_text().unwrap();
        let v1: Value = serde_json::from_str(&msg1).unwrap();
        assert_eq!(v1["method"], "Target.setDiscoverTargets");

        ws_tx
            .send(Message::Text(
                json!({
                    "method": "Target.targetCreated",
                    "params": {
                        "targetInfo": {
                            "targetId": "t1",
                            "type": "page",
                            "title": "Example Page",
                            "url": "https://example.com"
                        }
                    }
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();

        let msg2 = ws_rx.next().await.unwrap().unwrap().into_text().unwrap();
        let v2: Value = serde_json::from_str(&msg2).unwrap();
        assert_eq!(v2["method"], "Target.attachToTarget");
        assert_eq!(v2["params"]["targetId"], "t1");

        ws_tx
            .send(Message::Text(
                json!({
                    "method": "Target.attachedToTarget",
                    "params": {
                        "sessionId": "sid-1",
                        "targetInfo": {
                            "targetId": "t1",
                            "type": "page",
                            "title": "Example Page",
                            "url": "https://example.com"
                        }
                    }
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();

        let mut saw_enable = false;
        let mut saw_start = false;
        for _ in 0..2 {
            let m = ws_rx.next().await.unwrap().unwrap().into_text().unwrap();
            let v: Value = serde_json::from_str(&m).unwrap();
            if v["method"] == "Page.enable" {
                saw_enable = true;
            }
            if v["method"] == "Page.startScreencast" {
                saw_start = true;
            }
        }
        assert!(saw_enable && saw_start);

        ws_tx
            .send(Message::Text(
                json!({
                    "method": "Page.screencastFrame",
                    "sessionId": "sid-1",
                    "params": {
                        "data": server_jpeg,
                        "sessionId": 1
                    }
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();

        let ack1_msg = ws_rx.next().await.unwrap().unwrap().into_text().unwrap();
        let ack1_val: Value = serde_json::from_str(&ack1_msg).unwrap();
        assert_eq!(ack1_val["method"], "Page.screencastFrameAck");
        let _ = ack1_tx.send(ack1_val["params"]["sessionId"].as_i64().unwrap());

        let _ = send_frame2_rx.await;
        ws_tx
            .send(Message::Text(
                json!({
                    "method": "Page.screencastFrame",
                    "sessionId": "sid-1",
                    "params": {
                        "data": server_jpeg,
                        "sessionId": 2
                    }
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();

        let ack2_msg = ws_rx.next().await.unwrap().unwrap().into_text().unwrap();
        let ack2_val: Value = serde_json::from_str(&ack2_msg).unwrap();
        assert_eq!(ack2_val["method"], "Page.screencastFrameAck");
        let _ = ack2_tx.send(ack2_val["params"]["sessionId"].as_i64().unwrap());

        let _ = close_target_rx.await;
        ws_tx
            .send(Message::Text(
                json!({
                    "method": "Target.targetDestroyed",
                    "params": { "targetId": "t1" }
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();

        let _ = drop_ws_rx.await;
        drop(ws_tx);
        drop(ws_rx);
        drop(http_sock);
    });

    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
    let frame_slot = LatestBrowserFrameSlot::new();
    let repaint = Arc::new(Mutex::new(None));
    let watcher = tokio::spawn(run_cdp_watcher(cmd_rx, ev_tx, frame_slot.clone(), repaint));

    cmd_tx
        .send(CdpWatcherCmd::ConfigureEndpoint {
            host: "127.0.0.1".to_string(),
            port,
        })
        .unwrap();
    cmd_tx
        .send(CdpWatcherCmd::Subscribe { target_id: None })
        .unwrap();

    timeout(Duration::from_secs(5), async {
        loop {
            if let RuntimeEvent::BrowserTargets(ts) = ev_rx.recv().await.unwrap() {
                if ts.iter().any(|t| t.target_id == "t1") {
                    break;
                }
            }
        }
    })
    .await
    .expect("timed out waiting for BrowserTargets");

    assert_eq!(
        timeout(Duration::from_secs(2), ack1_rx)
            .await
            .unwrap()
            .unwrap(),
        1
    );

    let frame = frame_slot
        .take()
        .expect("latest browser frame must be published before ack");
    assert_eq!(frame.target_id, "t1");
    assert_eq!(frame.image.size, [2, 2]);
    assert_eq!(frame.url, "https://example.com");
    assert_eq!(frame.title, "Example Page");

    cmd_tx.send(CdpWatcherCmd::SetPaused(true)).unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    let _ = send_frame2_tx.send(());

    let mut ack2_rx = ack2_rx;
    assert!(
        timeout(Duration::from_millis(200), &mut ack2_rx)
            .await
            .is_err(),
        "Paused watcher must withhold Page.screencastFrameAck"
    );

    cmd_tx.send(CdpWatcherCmd::SetPaused(false)).unwrap();
    assert_eq!(
        timeout(Duration::from_secs(2), ack2_rx)
            .await
            .expect("Resume must release pending ack")
            .unwrap(),
        2
    );

    let _ = close_target_tx.send(());
    timeout(Duration::from_secs(2), async {
        loop {
            if let RuntimeEvent::BrowserTargetClosed { target_id } = ev_rx.recv().await.unwrap() {
                assert_eq!(target_id, "t1");
                break;
            }
        }
    })
    .await
    .expect("timed out waiting for BrowserTargetClosed");

    let _ = drop_ws_tx.send(());
    timeout(Duration::from_secs(2), async {
        loop {
            if let RuntimeEvent::BrowserStatus(BrowserConnectionStatus::Disconnected { reason }) =
                ev_rx.recv().await.unwrap()
            {
                assert!(!reason.trim().is_empty());
                break;
            }
        }
    })
    .await
    .expect("timed out waiting for Disconnected status after WS drop");

    drop(cmd_tx);
    let _ = timeout(Duration::from_secs(2), watcher).await;
    let _ = timeout(Duration::from_secs(2), server).await;
}

#[tokio::test]
async fn cdp_watcher_rejects_non_loopback_host_and_reports_chrome_not_running() {
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
    let frame_slot = LatestBrowserFrameSlot::new();
    let watcher = tokio::spawn(run_cdp_watcher(
        cmd_rx,
        ev_tx,
        frame_slot,
        Arc::new(Mutex::new(None)),
    ));

    cmd_tx
        .send(CdpWatcherCmd::ConfigureEndpoint {
            host: "0.0.0.0".to_string(),
            port: 9222,
        })
        .unwrap();
    cmd_tx
        .send(CdpWatcherCmd::Subscribe { target_id: None })
        .unwrap();

    let reason = timeout(Duration::from_secs(2), async {
        loop {
            if let RuntimeEvent::BrowserStatus(BrowserConnectionStatus::Disconnected { reason }) =
                ev_rx.recv().await.unwrap()
            {
                break reason;
            }
        }
    })
    .await
    .expect("expected loopback rejection status");
    assert!(reason.to_lowercase().contains("loopback"), "{reason}");

    let (_reserved_sock, closed_port) = reserve_closed_loopback_port();

    cmd_tx
        .send(CdpWatcherCmd::ConfigureEndpoint {
            host: "127.0.0.1".to_string(),
            port: closed_port,
        })
        .unwrap();

    let down_reason = timeout(Duration::from_secs(3), async {
        loop {
            if let RuntimeEvent::BrowserStatus(BrowserConnectionStatus::Disconnected { reason }) =
                ev_rx.recv().await.unwrap()
            {
                if reason.contains("not reachable") {
                    break reason;
                }
            }
        }
    })
    .await
    .expect("expected Chrome-not-reachable status");
    assert!(
        down_reason.contains(&closed_port.to_string()),
        "{down_reason}"
    );

    drop(cmd_tx);
    let _ = timeout(Duration::from_secs(2), watcher).await;
}

#[tokio::test]
async fn cdp_watcher_rejects_oversized_ws_message_via_explicit_config() {
    let cfg = cdp_ws_config();
    assert_eq!(cfg.max_message_size, Some(MAX_WS_MESSAGE_BYTES));
    assert_eq!(cfg.max_frame_size, Some(MAX_WS_FRAME_BYTES));

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();

    let server = tokio::spawn(async move {
        let (mut http_sock, _) = listener.accept().await.unwrap();
        let mut req_buf = [0u8; 512];
        let _ = http_sock.read(&mut req_buf).await.unwrap();
        let body = format!(
            r#"{{"webSocketDebuggerUrl":"ws://127.0.0.1:{port}/devtools/browser/oversized"}}"#
        );
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        );
        http_sock.write_all(resp.as_bytes()).await.unwrap();
        http_sock.flush().await.unwrap();

        let (ws_sock, _) = listener.accept().await.unwrap();
        let ws = tokio_tungstenite::accept_async(ws_sock).await.unwrap();
        let (mut ws_tx, mut ws_rx) = ws.split();
        let _ = ws_rx.next().await;
        let huge_payload = "x".repeat(MAX_WS_MESSAGE_BYTES + 1024);
        let _ = ws_tx.send(Message::Text(huge_payload.into())).await;
        let _ = ws_rx.next().await;
    });

    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
    let watcher = tokio::spawn(run_cdp_watcher(
        cmd_rx,
        ev_tx,
        LatestBrowserFrameSlot::new(),
        Arc::new(Mutex::new(None)),
    ));

    cmd_tx
        .send(CdpWatcherCmd::ConfigureEndpoint {
            host: "127.0.0.1".to_string(),
            port,
        })
        .unwrap();
    cmd_tx
        .send(CdpWatcherCmd::Subscribe { target_id: None })
        .unwrap();

    let reason = timeout(Duration::from_secs(5), async {
        loop {
            if let RuntimeEvent::BrowserStatus(BrowserConnectionStatus::Disconnected { reason }) =
                ev_rx.recv().await.unwrap()
            {
                break reason;
            }
        }
    })
    .await
    .expect("oversized WS message must trigger Disconnected");
    let lower = reason.to_lowercase();
    assert!(
        lower.contains("message too long")
            || lower.contains("capacity")
            || lower.contains("too big")
            || lower.contains("dropped"),
        "{reason}"
    );

    drop(cmd_tx);
    let _ = timeout(Duration::from_secs(2), watcher).await;
    let _ = timeout(Duration::from_secs(2), server).await;
}

#[tokio::test]
async fn cdp_watcher_backs_off_on_immediate_ws_drop_without_tight_loop() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let ws_attempts = Arc::new(AtomicUsize::new(0));
    let attempts_for_server = ws_attempts.clone();

    let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(async move {
        loop {
            let accepted = tokio::select! {
                _ = &mut stop_rx => break,
                res = listener.accept() => res,
            };
            let Ok((mut sock, _)) = accepted else {
                break;
            };
            let mut peek_buf = [0u8; 64];
            let n = sock.peek(&mut peek_buf).await.unwrap_or(0);
            let head = std::str::from_utf8(&peek_buf[..n]).unwrap_or_default();
            if head.starts_with("GET /json/version") {
                let mut req_buf = [0u8; 512];
                let _ = sock.read(&mut req_buf).await;
                let body = format!(
                    r#"{{"webSocketDebuggerUrl":"ws://127.0.0.1:{port}/devtools/browser/drop"}}"#
                );
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.flush().await;
            } else {
                attempts_for_server.fetch_add(1, Ordering::SeqCst);
                if let Ok(ws) = tokio_tungstenite::accept_async(sock).await {
                    drop(ws);
                }
            }
        }
    });

    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let (ev_tx, _ev_rx) = mpsc::unbounded_channel();
    let watcher = tokio::spawn(run_cdp_watcher_with_backoff(
        cmd_rx,
        ev_tx,
        LatestBrowserFrameSlot::new(),
        Arc::new(Mutex::new(None)),
        Duration::from_millis(120),
        Duration::from_millis(480),
    ));

    cmd_tx
        .send(CdpWatcherCmd::ConfigureEndpoint {
            host: "127.0.0.1".to_string(),
            port,
        })
        .unwrap();
    cmd_tx
        .send(CdpWatcherCmd::Subscribe { target_id: None })
        .unwrap();

    tokio::time::sleep(Duration::from_millis(320)).await;
    let count = ws_attempts.load(Ordering::SeqCst);
    assert!(
        (1..=3).contains(&count),
        "expected bounded backoff (1..=3 WS attempts in 320ms with 120ms/240ms backoff), got {count}"
    );

    drop(cmd_tx);
    let _ = stop_tx.send(());
    let _ = timeout(Duration::from_secs(2), watcher).await;
    let _ = timeout(Duration::from_secs(2), server).await;
}

#[tokio::test]
async fn cdp_watcher_coalesces_unread_frames_without_stalling_acks() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let jpeg_b64 = make_test_jpeg_b64(2, 2);
    let (acks_done_tx, acks_done_rx) = tokio::sync::oneshot::channel::<Vec<i64>>();

    let server = tokio::spawn(async move {
        let (mut http_sock, _) = listener.accept().await.unwrap();
        let mut req_buf = [0u8; 512];
        let _ = http_sock.read(&mut req_buf).await.unwrap();
        let body = format!(
            r#"{{"webSocketDebuggerUrl":"ws://127.0.0.1:{port}/devtools/browser/coalesce"}}"#
        );
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        );
        http_sock.write_all(resp.as_bytes()).await.unwrap();
        http_sock.flush().await.unwrap();

        let (ws_sock, _) = listener.accept().await.unwrap();
        let ws = tokio_tungstenite::accept_async(ws_sock).await.unwrap();
        let (mut ws_tx, mut ws_rx) = ws.split();

        let _ = ws_rx.next().await;
        ws_tx
            .send(Message::Text(
                json!({
                    "method": "Target.targetCreated",
                    "params": {
                        "targetInfo": {
                            "targetId": "t1",
                            "type": "page",
                            "title": "Fast Page",
                            "url": "https://fast.example.test"
                        }
                    }
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();
        let _ = ws_rx.next().await;
        ws_tx
            .send(Message::Text(
                json!({
                    "method": "Target.attachedToTarget",
                    "params": {
                        "sessionId": "sid-c",
                        "targetInfo": {
                            "targetId": "t1",
                            "type": "page",
                            "title": "Fast Page",
                            "url": "https://fast.example.test"
                        }
                    }
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();
        let _ = ws_rx.next().await;
        let _ = ws_rx.next().await;

        let mut acks = Vec::new();
        for fid in 1..=3i64 {
            ws_tx
                .send(Message::Text(
                    json!({
                        "method": "Page.screencastFrame",
                        "sessionId": "sid-c",
                        "params": {
                            "data": jpeg_b64,
                            "sessionId": fid
                        }
                    })
                    .to_string()
                    .into(),
                ))
                .await
                .unwrap();
            let ack_msg = ws_rx.next().await.unwrap().unwrap().into_text().unwrap();
            let ack_val: Value = serde_json::from_str(&ack_msg).unwrap();
            assert_eq!(ack_val["method"], "Page.screencastFrameAck");
            acks.push(ack_val["params"]["sessionId"].as_i64().unwrap());
        }
        let _ = acks_done_tx.send(acks);
    });

    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let (ev_tx, _ev_rx) = mpsc::unbounded_channel();
    let frame_slot = LatestBrowserFrameSlot::new();
    let watcher = tokio::spawn(run_cdp_watcher(
        cmd_rx,
        ev_tx,
        frame_slot.clone(),
        Arc::new(Mutex::new(None)),
    ));

    cmd_tx
        .send(CdpWatcherCmd::ConfigureEndpoint {
            host: "127.0.0.1".to_string(),
            port,
        })
        .unwrap();
    cmd_tx
        .send(CdpWatcherCmd::Subscribe { target_id: None })
        .unwrap();

    let acks = timeout(Duration::from_secs(3), acks_done_rx)
        .await
        .expect("watcher must keep acking even while UI never drains frame_slot")
        .unwrap();
    assert_eq!(acks, vec![1, 2, 3]);
    assert_eq!(frame_slot.coalesced_count(), 2);
    let kept = frame_slot.take().expect("latest frame retained");
    assert_eq!(kept.target_id, "t1");
    assert!(frame_slot.take().is_none());

    drop(cmd_tx);
    let _ = timeout(Duration::from_secs(2), watcher).await;
    let _ = timeout(Duration::from_secs(2), server).await;
}

#[test]
fn pick_target_is_deterministic_and_does_not_attach_to_unintended_tab() {
    let t_a = BrowserTarget {
        target_id: "t_a".into(),
        title: "Alpha".into(),
        url: "https://a.test".into(),
    };
    let t_b = BrowserTarget {
        target_id: "t_b".into(),
        title: "Beta".into(),
        url: "https://b.test".into(),
    };

    assert_eq!(
        pick_target(&[t_b.clone(), t_a.clone()], Some("t_a")),
        Some("t_a".to_string())
    );
    assert_eq!(
        pick_target(&[t_b.clone(), t_a.clone()], Some("t_missing")),
        None
    );
    assert_eq!(
        pick_target(&[t_b.clone(), t_a.clone()], None),
        Some("t_a".to_string())
    );
    assert_eq!(
        pick_target(&[t_a.clone(), t_b.clone()], None),
        Some("t_a".to_string())
    );
    assert_eq!(pick_target(&[], None), None);
    assert_eq!(pick_target(&[], Some("t_a")), None);
}

#[tokio::test]
async fn cdp_watcher_surfaces_decode_errors_to_ui() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (ack_tx, ack_rx) = tokio::sync::oneshot::channel::<i64>();

    let server = tokio::spawn(async move {
        let (mut http_sock, _) = listener.accept().await.unwrap();
        let mut req_buf = [0u8; 512];
        let _ = http_sock.read(&mut req_buf).await.unwrap();
        let body = format!(
            r#"{{"webSocketDebuggerUrl":"ws://127.0.0.1:{port}/devtools/browser/decode-err"}}"#
        );
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        );
        http_sock.write_all(resp.as_bytes()).await.unwrap();
        http_sock.flush().await.unwrap();

        let (ws_sock, _) = listener.accept().await.unwrap();
        let ws = tokio_tungstenite::accept_async(ws_sock).await.unwrap();
        let (mut ws_tx, mut ws_rx) = ws.split();

        let _ = ws_rx.next().await;
        ws_tx
            .send(Message::Text(
                json!({
                    "method": "Target.targetCreated",
                    "params": {
                        "targetInfo": {
                            "targetId": "t1",
                            "type": "page",
                            "title": "Broken Frame Page",
                            "url": "https://broken.test"
                        }
                    }
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();
        let _ = ws_rx.next().await;
        ws_tx
            .send(Message::Text(
                json!({
                    "method": "Target.attachedToTarget",
                    "params": {
                        "sessionId": "sid-err",
                        "targetInfo": {
                            "targetId": "t1",
                            "type": "page",
                            "title": "Broken Frame Page",
                            "url": "https://broken.test"
                        }
                    }
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();
        let _ = ws_rx.next().await;
        let _ = ws_rx.next().await;

        ws_tx
            .send(Message::Text(
                json!({
                    "method": "Page.screencastFrame",
                    "sessionId": "sid-err",
                    "params": {
                        "data": "!!!not-base64!!!",
                        "sessionId": 7
                    }
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();

        let ack_msg = ws_rx.next().await.unwrap().unwrap().into_text().unwrap();
        let ack_val: Value = serde_json::from_str(&ack_msg).unwrap();
        assert_eq!(ack_val["method"], "Page.screencastFrameAck");
        let _ = ack_tx.send(ack_val["params"]["sessionId"].as_i64().unwrap());
    });

    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
    let watcher = tokio::spawn(run_cdp_watcher(
        cmd_rx,
        ev_tx,
        LatestBrowserFrameSlot::new(),
        Arc::new(Mutex::new(None)),
    ));

    cmd_tx
        .send(CdpWatcherCmd::ConfigureEndpoint {
            host: "127.0.0.1".to_string(),
            port,
        })
        .unwrap();
    cmd_tx
        .send(CdpWatcherCmd::Subscribe { target_id: None })
        .unwrap();

    let (err_tid, err_msg) = timeout(Duration::from_secs(2), async {
        loop {
            if let RuntimeEvent::BrowserDecodeError { target_id, message } =
                ev_rx.recv().await.unwrap()
            {
                break (target_id, message);
            }
        }
    })
    .await
    .expect("watcher must surface decode error to UI");
    assert_eq!(err_tid, "t1");
    assert!(!err_msg.is_empty());

    assert_eq!(
        timeout(Duration::from_secs(2), ack_rx)
            .await
            .unwrap()
            .unwrap(),
        7
    );

    drop(cmd_tx);
    let _ = timeout(Duration::from_secs(2), watcher).await;
    let _ = timeout(Duration::from_secs(2), server).await;
}

#[tokio::test]
async fn cdp_watcher_resets_backoff_on_valid_rpc_ack_with_zero_tabs() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (gap_tx, gap_rx) = tokio::sync::oneshot::channel::<Duration>();

    let server = tokio::spawn(async move {
        let mut ws_attempt = 0usize;
        let mut drop3_at: Option<std::time::Instant> = None;
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            let mut peek_buf = [0u8; 64];
            let n = sock.peek(&mut peek_buf).await.unwrap_or(0);
            let head = std::str::from_utf8(&peek_buf[..n]).unwrap_or_default();
            if head.starts_with("GET /json/version") {
                let mut req_buf = [0u8; 512];
                let _ = sock.read(&mut req_buf).await;
                let body = format!(
                    r#"{{"webSocketDebuggerUrl":"ws://127.0.0.1:{port}/devtools/browser/ack"}}"#
                );
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.flush().await;
            } else {
                ws_attempt += 1;
                if ws_attempt == 4 {
                    if let Some(t) = drop3_at {
                        let _ = gap_tx.send(t.elapsed());
                    }
                    break;
                }
                if let Ok(ws) = tokio_tungstenite::accept_async(sock).await {
                    let (mut ws_tx, mut ws_rx) = ws.split();
                    if ws_attempt == 3 {
                        if let Some(Ok(msg)) = ws_rx.next().await {
                            let v: Value = serde_json::from_str(&msg.into_text().unwrap()).unwrap();
                            let id = v["id"].as_u64().unwrap();
                            let _ = ws_tx
                                .send(Message::Text(
                                    json!({ "id": id, "result": {} }).to_string().into(),
                                ))
                                .await;
                            tokio::time::sleep(Duration::from_millis(20)).await;
                        }
                        drop(ws_tx);
                        drop(ws_rx);
                        drop3_at = Some(std::time::Instant::now());
                    } else {
                        drop(ws_tx);
                        drop(ws_rx);
                    }
                }
            }
        }
    });

    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let (ev_tx, _ev_rx) = mpsc::unbounded_channel();
    let watcher = tokio::spawn(run_cdp_watcher_with_backoff(
        cmd_rx,
        ev_tx,
        LatestBrowserFrameSlot::new(),
        Arc::new(Mutex::new(None)),
        Duration::from_millis(60),
        Duration::from_millis(600),
    ));

    cmd_tx
        .send(CdpWatcherCmd::ConfigureEndpoint {
            host: "127.0.0.1".to_string(),
            port,
        })
        .unwrap();
    cmd_tx
        .send(CdpWatcherCmd::Subscribe { target_id: None })
        .unwrap();

    let reconnect_gap = timeout(Duration::from_secs(4), gap_rx)
        .await
        .expect("timed out waiting for 4th WS connection")
        .unwrap();
    assert!(
        reconnect_gap < Duration::from_millis(180),
        "expected backoff reset to ~60ms after valid RPC ACK with 0 tabs, but reconnect took {reconnect_gap:?}"
    );

    drop(cmd_tx);
    let _ = timeout(Duration::from_secs(2), watcher).await;
    let _ = timeout(Duration::from_secs(2), server).await;
}

#[tokio::test]
async fn cdp_watcher_does_not_block_commands_during_frame_rate_limit() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let jpeg_b64 = make_test_jpeg_b64(2, 2);
    let (frame2_sent_tx, frame2_sent_rx) = tokio::sync::oneshot::channel::<()>();

    let server = tokio::spawn(async move {
        let (mut http_sock, _) = listener.accept().await.unwrap();
        let mut req_buf = [0u8; 512];
        let _ = http_sock.read(&mut req_buf).await.unwrap();
        let body = format!(
            r#"{{"webSocketDebuggerUrl":"ws://127.0.0.1:{port}/devtools/browser/ratelimit"}}"#
        );
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        );
        http_sock.write_all(resp.as_bytes()).await.unwrap();
        http_sock.flush().await.unwrap();

        let (ws_sock, _) = listener.accept().await.unwrap();
        let ws = tokio_tungstenite::accept_async(ws_sock).await.unwrap();
        let (mut ws_tx, mut ws_rx) = ws.split();

        let _ = ws_rx.next().await;
        ws_tx
            .send(Message::Text(
                json!({
                    "method": "Target.targetCreated",
                    "params": {
                        "targetInfo": {
                            "targetId": "t1",
                            "type": "page",
                            "title": "Rate Limit Test",
                            "url": "https://ratelimit.test"
                        }
                    }
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();
        let _ = ws_rx.next().await;
        ws_tx
            .send(Message::Text(
                json!({
                    "method": "Target.attachedToTarget",
                    "params": {
                        "sessionId": "sid-rl",
                        "targetInfo": {
                            "targetId": "t1",
                            "type": "page",
                            "title": "Rate Limit Test",
                            "url": "https://ratelimit.test"
                        }
                    }
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();
        let _ = ws_rx.next().await;
        let _ = ws_rx.next().await;

        ws_tx
            .send(Message::Text(
                json!({
                    "method": "Page.screencastFrame",
                    "sessionId": "sid-rl",
                    "params": { "data": jpeg_b64, "sessionId": 1 }
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();
        let _ = ws_rx.next().await;

        ws_tx
            .send(Message::Text(
                json!({
                    "method": "Page.screencastFrame",
                    "sessionId": "sid-rl",
                    "params": { "data": jpeg_b64, "sessionId": 2 }
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();
        let _ = frame2_sent_tx.send(());

        while ws_rx.next().await.is_some() {}
    });

    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
    let watcher = tokio::spawn(run_cdp_watcher_with_intervals(
        cmd_rx,
        ev_tx,
        LatestBrowserFrameSlot::new(),
        Arc::new(Mutex::new(None)),
        INITIAL_BACKOFF,
        MAX_BACKOFF,
        Duration::from_millis(600),
    ));

    cmd_tx
        .send(CdpWatcherCmd::ConfigureEndpoint {
            host: "127.0.0.1".to_string(),
            port,
        })
        .unwrap();
    cmd_tx
        .send(CdpWatcherCmd::Subscribe { target_id: None })
        .unwrap();

    timeout(Duration::from_secs(2), frame2_sent_rx)
        .await
        .unwrap()
        .unwrap();
    tokio::time::sleep(Duration::from_millis(15)).await;

    let started = std::time::Instant::now();
    cmd_tx.send(CdpWatcherCmd::Unsubscribe).unwrap();
    timeout(Duration::from_secs(2), async {
        loop {
            if let RuntimeEvent::BrowserStatus(BrowserConnectionStatus::Disconnected { reason }) =
                ev_rx.recv().await.unwrap()
            {
                if reason == "Not watching" {
                    break;
                }
            }
        }
    })
    .await
    .expect("timed out waiting for Unsubscribe disconnect");
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_millis(250),
        "Unsubscribe was blocked during 600ms frame rate-limit delay: took {elapsed:?}"
    );

    drop(cmd_tx);
    let _ = timeout(Duration::from_secs(2), watcher).await;
    let _ = timeout(Duration::from_secs(2), server).await;
}

#[tokio::test]
async fn cdp_watcher_queues_acks_for_pipelined_frames_without_dropping() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let jpeg_b64 = make_test_jpeg_b64(2, 2);
    let (acks_tx, acks_rx) = tokio::sync::oneshot::channel::<Vec<i64>>();

    let server = tokio::spawn(async move {
        let (mut http_sock, _) = listener.accept().await.unwrap();
        let mut req_buf = [0u8; 512];
        let _ = http_sock.read(&mut req_buf).await.unwrap();
        let body = format!(
            r#"{{"webSocketDebuggerUrl":"ws://127.0.0.1:{port}/devtools/browser/pipeline"}}"#
        );
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        );
        http_sock.write_all(resp.as_bytes()).await.unwrap();
        http_sock.flush().await.unwrap();

        let (ws_sock, _) = listener.accept().await.unwrap();
        let ws = tokio_tungstenite::accept_async(ws_sock).await.unwrap();
        let (mut ws_tx, mut ws_rx) = ws.split();

        let _ = ws_rx.next().await;
        ws_tx
            .send(Message::Text(
                json!({
                    "method": "Target.targetCreated",
                    "params": {
                        "targetInfo": {
                            "targetId": "t1",
                            "type": "page",
                            "title": "Pipeline Test",
                            "url": "https://pipeline.test"
                        }
                    }
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();
        let _ = ws_rx.next().await;
        ws_tx
            .send(Message::Text(
                json!({
                    "method": "Target.attachedToTarget",
                    "params": {
                        "sessionId": "sid-pipe",
                        "targetInfo": {
                            "targetId": "t1",
                            "type": "page",
                            "title": "Pipeline Test",
                            "url": "https://pipeline.test"
                        }
                    }
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();
        let _ = ws_rx.next().await;
        let _ = ws_rx.next().await;

        for fid in 1..=3i64 {
            ws_tx
                .send(Message::Text(
                    json!({
                        "method": "Page.screencastFrame",
                        "sessionId": "sid-pipe",
                        "params": { "data": jpeg_b64, "sessionId": fid }
                    })
                    .to_string()
                    .into(),
                ))
                .await
                .unwrap();
        }

        let mut acks = Vec::new();
        for _ in 0..3 {
            let ack_msg = ws_rx.next().await.unwrap().unwrap().into_text().unwrap();
            let ack_val: Value = serde_json::from_str(&ack_msg).unwrap();
            assert_eq!(ack_val["method"], "Page.screencastFrameAck");
            acks.push(ack_val["params"]["sessionId"].as_i64().unwrap());
        }
        let _ = acks_tx.send(acks);
    });

    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let (ev_tx, _ev_rx) = mpsc::unbounded_channel();
    let watcher = tokio::spawn(run_cdp_watcher(
        cmd_rx,
        ev_tx,
        LatestBrowserFrameSlot::new(),
        Arc::new(Mutex::new(None)),
    ));

    cmd_tx
        .send(CdpWatcherCmd::ConfigureEndpoint {
            host: "127.0.0.1".to_string(),
            port,
        })
        .unwrap();
    cmd_tx
        .send(CdpWatcherCmd::Subscribe { target_id: None })
        .unwrap();

    let acks = timeout(Duration::from_secs(3), acks_rx)
        .await
        .expect("all pipelined frames must be acknowledged without dropping")
        .unwrap();
    assert_eq!(acks, vec![1, 2, 3]);

    drop(cmd_tx);
    let _ = timeout(Duration::from_secs(2), watcher).await;
    let _ = timeout(Duration::from_secs(2), server).await;
}
