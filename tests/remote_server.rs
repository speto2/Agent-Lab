use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use agent_lab::remote::auth::{PairedDevice, Secret};
use agent_lab::remote::server::{router, RemoteServer, MAX_BODY_BYTES};
use agent_lab::remote::view::Overview;
use agent_lab::remote::{
    PermissionChoice, Refusal, RemoteAction, RemoteBridge, RemoteCommand, RemoteError, RemoteInbox,
    RemoteReply, REPLY_TIMEOUT, REQUEST_QUEUE, STRANGER_QUEUE,
};
use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use axum::response::Response;
use tokio::sync::watch;
use tower::ServiceExt;
use uuid::Uuid;

const SHORT_TIMEOUT: Duration = Duration::from_millis(50);

fn bridge(timeout: Duration) -> (RemoteBridge, RemoteInbox) {
    RemoteBridge::new(timeout, watch::channel(Vec::new()).1, || {})
}

fn bridge_with_a_paired_device(timeout: Duration) -> (RemoteBridge, RemoteInbox, RemoteCommand) {
    let (device, token) = PairedDevice::pair("Phone", chrono::Utc::now());
    let (bridge, inbox) = RemoteBridge::new(timeout, watch::channel(vec![device]).1, || {});
    (bridge, inbox, overview_as(token))
}

fn overview_as(token: Secret) -> RemoteCommand {
    RemoteCommand::Authorized {
        token,
        action: RemoteAction::Overview { seen: None },
    }
}

fn answer_next(inbox: RemoteInbox) -> JoinHandle<RemoteCommand> {
    answer_with(inbox, RemoteReply::Pong)
}

fn answer_with(mut inbox: RemoteInbox, reply: RemoteReply) -> JoinHandle<RemoteCommand> {
    std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if let Some(request) = inbox.next_waiting() {
                let command = request.command.clone();
                request.answer(reply);
                return command;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        panic!("no request arrived");
    })
}

async fn status_of(bridge: RemoteBridge, path: &str) -> StatusCode {
    let request = Request::builder().uri(path).body(Body::empty()).unwrap();
    router(bridge).oneshot(request).await.unwrap().status()
}

fn http_get(port: u16, path: &str) -> std::io::Result<String> {
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port))?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"
    )?;
    let mut response = String::new();
    stream.read_to_string(&mut response)?;
    Ok(response)
}

#[tokio::test]
async fn ping_answers_ok_when_the_app_replies() {
    let (bridge, inbox) = bridge(Duration::from_secs(5));
    let app = answer_next(inbox);

    assert_eq!(status_of(bridge, "/api/ping").await, StatusCode::OK);
    app.join().unwrap();
}

#[tokio::test]
async fn unknown_path_is_not_found_and_never_reaches_the_app() {
    let (bridge, mut inbox) = bridge(SHORT_TIMEOUT);

    assert_eq!(
        status_of(bridge, "/api/nothing").await,
        StatusCode::NOT_FOUND
    );
    assert!(inbox.next_waiting().is_none());
}

#[tokio::test]
async fn timed_out_request_gets_504_and_is_never_run_later() {
    let (bridge, mut inbox) = bridge(SHORT_TIMEOUT);

    assert_eq!(
        status_of(bridge, "/api/ping").await,
        StatusCode::GATEWAY_TIMEOUT
    );
    assert!(inbox.next_waiting().is_none());
}

#[tokio::test]
async fn abandoned_requests_do_not_hide_one_that_still_waits() {
    let (bridge, mut inbox) = bridge(SHORT_TIMEOUT);
    for _ in 0..3 {
        assert!(bridge.call(RemoteCommand::Ping).await.is_err());
    }
    let waiting = tokio::spawn({
        let bridge = bridge.clone();
        async move { bridge.call(RemoteCommand::Ping).await }
    });
    tokio::task::yield_now().await;

    inbox
        .next_waiting()
        .expect("the live request must be found")
        .answer(RemoteReply::Pong);
    assert_eq!(waiting.await.unwrap().unwrap(), RemoteReply::Pong);
}

#[tokio::test]
async fn full_queue_times_out_instead_of_growing() {
    let (bridge, inbox, overview) = bridge_with_a_paired_device(Duration::from_millis(1));
    for _ in 0..=STRANGER_QUEUE {
        assert!(bridge.call(RemoteCommand::Ping).await.is_err());
    }
    assert_eq!(inbox.queued(), STRANGER_QUEUE);

    for _ in 0..=REQUEST_QUEUE {
        assert!(bridge.call(overview.clone()).await.is_err());
    }
    assert_eq!(inbox.queued(), STRANGER_QUEUE + REQUEST_QUEUE);
}

async fn wait_for_queued(inbox: &RemoteInbox, count: usize) {
    let reached = async {
        while inbox.queued() < count {
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(Duration::from_secs(5), reached)
        .await
        .expect("the requests must be queued");
}

#[tokio::test]
async fn strangers_cannot_hold_up_a_paired_device() {
    let strangers = [
        RemoteCommand::Ping,
        RemoteCommand::Pair {
            code: Secret::new("GUESS"),
            device: "Stranger".to_string(),
        },
        overview_as(Secret::new("made up")),
    ];
    for stranger in strangers {
        let (bridge, mut inbox, overview) = bridge_with_a_paired_device(Duration::from_secs(60));
        let spawn_call = |command: RemoteCommand| {
            let bridge = bridge.clone();
            tokio::spawn(async move { bridge.call(command).await })
        };
        for _ in 0..2 * REQUEST_QUEUE {
            spawn_call(stranger.clone());
        }
        wait_for_queued(&inbox, STRANGER_QUEUE).await;
        let phone = spawn_call(overview.clone());
        wait_for_queued(&inbox, STRANGER_QUEUE + 1).await;

        let first = inbox.next_waiting().expect("something is queued");
        assert_eq!(first.command, overview, "behind {stranger:?}");
        first.answer(RemoteReply::Unchanged);
        assert_eq!(phone.await.unwrap().unwrap(), RemoteReply::Unchanged);
    }
}

#[tokio::test]
async fn closed_app_side_answers_504_without_waiting() {
    let (bridge, inbox) = bridge(Duration::from_secs(60));
    drop(inbox);

    assert_eq!(
        status_of(bridge, "/api/ping").await,
        StatusCode::GATEWAY_TIMEOUT
    );
}

#[tokio::test]
async fn app_is_woken_once_per_queued_request() {
    let wakes = Arc::new(AtomicUsize::new(0));
    let counter = wakes.clone();
    let (bridge, _inbox) =
        RemoteBridge::new(SHORT_TIMEOUT, watch::channel(Vec::new()).1, move || {
            counter.fetch_add(1, Ordering::SeqCst);
        });

    let _ = bridge.call(RemoteCommand::Ping).await;
    let _ = bridge.call(RemoteCommand::Ping).await;
    assert_eq!(wakes.load(Ordering::SeqCst), 2);
}

#[test]
fn reply_timeout_is_five_seconds() {
    assert_eq!(REPLY_TIMEOUT, Duration::from_secs(5));
}

#[test]
fn server_answers_over_loopback_tcp() {
    let (bridge, inbox) = bridge(Duration::from_secs(5));
    let server = RemoteServer::start(0, bridge).unwrap();
    assert!(server.local_addr().ip().is_loopback());
    let app = answer_next(inbox);

    let response = http_get(server.local_addr().port(), "/api/ping").unwrap();
    assert!(response.starts_with("HTTP/1.1 200"), "got: {response}");
    app.join().unwrap();
}

#[test]
fn stopping_closes_the_port_and_frees_it_for_a_restart() {
    let (first, _first_inbox) = bridge(SHORT_TIMEOUT);
    let server = RemoteServer::start(0, first).unwrap();
    let port = server.local_addr().port();
    assert!(TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_ok());

    drop(server);
    assert!(TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_err());

    let (second, _second_inbox) = bridge(SHORT_TIMEOUT);
    let restarted = RemoteServer::start(port, second).unwrap();
    assert_eq!(restarted.local_addr().port(), port);
}

#[test]
fn stopping_abandons_a_request_that_is_still_waiting() {
    let (bridge, mut inbox) = bridge(Duration::from_secs(60));
    let server = RemoteServer::start(0, bridge).unwrap();
    let port = server.local_addr().port();
    let client = std::thread::spawn(move || http_get(port, "/api/ping"));
    let deadline = Instant::now() + Duration::from_secs(5);
    while inbox.queued() == 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(inbox.queued(), 1);

    let started = Instant::now();
    drop(server);
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(inbox.next_waiting().is_none());
    let response = client.join().unwrap().unwrap_or_default();
    assert!(!response.contains("200 OK"), "got: {response}");
}

#[test]
fn port_already_in_use_is_reported() {
    let taken = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = taken.local_addr().unwrap().port();
    let (bridge, _inbox) = bridge(SHORT_TIMEOUT);

    let error = RemoteServer::start(port, bridge).err().unwrap();
    assert!(matches!(error, RemoteError::PortInUse(p) if p == port));
    assert!(error.to_string().contains(&port.to_string()));
}

const PROTECTED: [(&str, &str); 7] = [
    ("GET", "/api/overview"),
    ("GET", "/api/agents/{id}/messages"),
    ("POST", "/api/agents/{id}/messages"),
    ("POST", "/api/agents/{id}/stop"),
    ("POST", "/api/agents/{id}/permission"),
    ("POST", "/api/actions/{id}/approve"),
    ("POST", "/api/actions/{id}/reject"),
];

fn request(method: &str, path: &str, token: Option<&str>, body: impl Into<Body>) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(path)
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(token) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    builder.body(body.into()).unwrap()
}

async fn body_text(response: Response) -> String {
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    String::from_utf8(bytes.to_vec()).unwrap()
}

async fn exchange(request: Request<Body>, reply: RemoteReply) -> (RemoteCommand, Response) {
    let (bridge, inbox) = bridge(Duration::from_secs(5));
    let app = answer_with(inbox, reply);
    let response = router(bridge).oneshot(request).await.unwrap();
    (app.join().unwrap(), response)
}

#[tokio::test]
async fn every_data_and_action_route_needs_a_token() {
    for (method, path) in PROTECTED {
        let path = path.replace("{id}", &Uuid::new_v4().to_string());
        for authorization in [None, Some("Bearer "), Some("Basic abc"), Some("abc")] {
            let (bridge, mut inbox) = bridge(SHORT_TIMEOUT);
            let mut request = request(method, &path, None, "{}");
            if let Some(value) = authorization {
                request
                    .headers_mut()
                    .insert(header::AUTHORIZATION, value.parse().unwrap());
            }
            let response = router(bridge).oneshot(request).await.unwrap();
            assert_eq!(
                response.status(),
                StatusCode::UNAUTHORIZED,
                "{method} {path} with {authorization:?}"
            );
            assert!(inbox.next_waiting().is_none(), "{method} {path}");
        }
    }
}

#[tokio::test]
async fn each_route_sends_its_command_with_the_token() {
    let id = Uuid::new_v4();
    let cases = [
        (
            "GET",
            "/api/overview?v=abc".to_string(),
            "",
            RemoteAction::Overview {
                seen: Some("abc".to_string()),
            },
        ),
        (
            "GET",
            format!("/api/agents/{id}/messages"),
            "",
            RemoteAction::Messages {
                agent_id: id,
                seen: None,
            },
        ),
        (
            "POST",
            format!("/api/agents/{id}/messages"),
            r#"{"text":"hi"}"#,
            RemoteAction::Send {
                agent_id: id,
                text: Secret::new("hi"),
            },
        ),
        (
            "POST",
            format!("/api/agents/{id}/stop"),
            "",
            RemoteAction::Stop { agent_id: id },
        ),
        (
            "POST",
            format!("/api/agents/{id}/permission"),
            r#"{"choice":"switch","block":"b1"}"#,
            RemoteAction::ResolvePermission {
                agent_id: id,
                choice: PermissionChoice::Switch,
                block: "b1".to_string(),
            },
        ),
        (
            "POST",
            format!("/api/actions/{id}/approve"),
            "",
            RemoteAction::ResolveAction {
                action_id: id,
                approve: true,
            },
        ),
        (
            "POST",
            format!("/api/actions/{id}/reject"),
            "",
            RemoteAction::ResolveAction {
                action_id: id,
                approve: false,
            },
        ),
    ];
    for (method, path, body, action) in cases {
        let (command, response) = exchange(
            request(method, &path, Some("t0ken"), body),
            RemoteReply::Done("ok".to_string()),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK, "{method} {path}");
        assert_eq!(
            command,
            RemoteCommand::Authorized {
                token: Secret::new("t0ken"),
                action
            }
        );
    }
}

#[tokio::test]
async fn pairing_returns_the_token() {
    let (command, response) = exchange(
        request(
            "POST",
            "/api/pair",
            None,
            r#"{"code":"ABCD2345","device":"Phone"}"#,
        ),
        RemoteReply::Paired {
            token: Secret::new("t0ken"),
        },
    )
    .await;

    assert_eq!(
        command,
        RemoteCommand::Pair {
            code: Secret::new("ABCD2345"),
            device: "Phone".to_string()
        }
    );
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_text(response).await, r#"{"token":"t0ken"}"#);
}

#[tokio::test]
async fn refusals_map_to_status_codes_with_a_message() {
    let cases = [
        (Refusal::NotPaired, StatusCode::UNAUTHORIZED),
        (Refusal::WrongCode, StatusCode::UNAUTHORIZED),
        (Refusal::TooManyAttempts, StatusCode::TOO_MANY_REQUESTS),
        (Refusal::DeviceNotSaved, StatusCode::INTERNAL_SERVER_ERROR),
        (Refusal::UnknownAgent, StatusCode::NOT_FOUND),
        (Refusal::UnknownAction, StatusCode::NOT_FOUND),
        (Refusal::EmptyMessage, StatusCode::BAD_REQUEST),
        (Refusal::AgentBusy, StatusCode::CONFLICT),
        (Refusal::TerminalOpen, StatusCode::CONFLICT),
        (
            Refusal::AlreadyResolved("Applied: done".to_string()),
            StatusCode::CONFLICT,
        ),
        (Refusal::StaleRequest, StatusCode::CONFLICT),
        (Refusal::NothingToResend, StatusCode::CONFLICT),
    ];
    for (refusal, status) in cases {
        let (_, response) = exchange(
            request("GET", "/api/overview", Some("t"), ""),
            RemoteReply::Refused(refusal.clone()),
        )
        .await;
        assert_eq!(response.status(), status, "{refusal:?}");
        let body: serde_json::Value = serde_json::from_str(&body_text(response).await).unwrap();
        assert_eq!(body["error"], refusal.to_string());
    }
}

#[tokio::test]
async fn overview_and_unchanged_are_told_apart() {
    let overview = Overview {
        agents: Vec::new(),
        stalls: Vec::new(),
    };
    let (_, full) = exchange(
        request("GET", "/api/overview", Some("t"), ""),
        RemoteReply::Overview {
            version: "v1".to_string(),
            overview,
        },
    )
    .await;
    let full: serde_json::Value = serde_json::from_str(&body_text(full).await).unwrap();
    assert_eq!(full["version"], "v1");
    assert_eq!(full["agents"], serde_json::json!([]));
    assert_eq!(full["stalls"], serde_json::json!([]));

    let (_, same) = exchange(
        request("GET", "/api/overview?v=v1", Some("t"), ""),
        RemoteReply::Unchanged,
    )
    .await;
    assert_eq!(body_text(same).await, r#"{"unchanged":true}"#);
}

#[tokio::test]
async fn body_over_the_limit_is_refused_before_the_app_sees_it() {
    let path = format!("/api/agents/{}/messages", Uuid::new_v4());
    let message = |len: usize| {
        let body = format!(
            r#"{{"text":"{}"}}"#,
            "x".repeat(len - r#"{"text":""}"#.len())
        );
        assert_eq!(body.len(), len);
        request("POST", &path, Some("t"), body)
    };

    let (bridge, mut inbox) = bridge(SHORT_TIMEOUT);
    let response = router(bridge)
        .oneshot(message(MAX_BODY_BYTES + 1))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert!(inbox.next_waiting().is_none());

    let (_, response) =
        exchange(message(MAX_BODY_BYTES), RemoteReply::Done("ok".to_string())).await;
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn malformed_input_never_reaches_the_app() {
    let id = Uuid::new_v4();
    let cases = [
        ("/api/agents/not-an-id/stop".to_string(), "{}", 404),
        ("/api/actions/not-an-id/approve".to_string(), "{}", 404),
        (format!("/api/agents/{id}/messages"), "{", 400),
        (format!("/api/agents/{id}/messages"), "{}", 422),
        (
            format!("/api/agents/{id}/permission"),
            r#"{"choice":"always","block":"b"}"#,
            422,
        ),
    ];
    for (path, body, status) in cases {
        let (bridge, mut inbox) = bridge(SHORT_TIMEOUT);
        let response = router(bridge)
            .oneshot(request("POST", &path, Some("t"), body))
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), status, "{path} {body}");
        assert!(body_text(response).await.contains("error"), "{path}");
        assert!(inbox.next_waiting().is_none());
    }
}

#[tokio::test]
async fn page_files_are_served_with_a_strict_content_policy() {
    for (path, content_type) in [
        ("/", "text/html; charset=utf-8"),
        ("/app.js", "text/javascript; charset=utf-8"),
        ("/app.css", "text/css; charset=utf-8"),
    ] {
        let (bridge, _inbox) = bridge(SHORT_TIMEOUT);
        let response = router(bridge)
            .oneshot(request("GET", path, None, ""))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{path}");
        let headers = response.headers();
        assert_eq!(headers[header::CONTENT_TYPE], content_type);
        assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
        assert_eq!(headers[header::CACHE_CONTROL], "no-store");
        let policy = headers[header::CONTENT_SECURITY_POLICY].to_str().unwrap();
        assert!(policy.starts_with("default-src 'self'"), "got: {policy}");
        assert!(!policy.contains("unsafe"), "got: {policy}");
    }
}

#[tokio::test]
async fn page_script_never_builds_html_from_text() {
    let (bridge, _inbox) = bridge(SHORT_TIMEOUT);
    let response = router(bridge)
        .oneshot(request("GET", "/app.js", None, ""))
        .await
        .unwrap();
    let script = body_text(response).await;
    assert!(script.contains("textContent"));
    for unsafe_call in [
        "innerHTML",
        "outerHTML",
        "insertAdjacentHTML",
        "document.write",
        "eval(",
    ] {
        assert!(!script.contains(unsafe_call), "found {unsafe_call}");
    }
}
