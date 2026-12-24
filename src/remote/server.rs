use std::future::IntoFuture;
use std::io::ErrorKind;
use std::net::{Ipv4Addr, SocketAddr};
use std::thread::JoinHandle;

use axum::extract::rejection::JsonRejection;
use axum::extract::{DefaultBodyLimit, FromRequestParts, Path, RawQuery, State};
use axum::http::request::Parts;
use axum::http::{header, HeaderName, HeaderValue, StatusCode};
use axum::middleware::map_response;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::oneshot;
use uuid::Uuid;

use super::auth::Secret;
use super::{
    NoAnswer, PermissionChoice, Refusal, RemoteAction, RemoteBridge, RemoteCommand, RemoteError,
    RemoteReply,
};

pub const MAX_BODY_BYTES: usize = 64 * 1024;

const SECURITY_HEADERS: [(HeaderName, HeaderValue); 4] = [
    (
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
        ),
    ),
    (
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    ),
    (
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    ),
    (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
];

pub fn router(bridge: RemoteBridge) -> Router {
    Router::new()
        .route("/", get(page))
        .route("/app.js", get(script))
        .route("/app.css", get(styles))
        .route("/api/ping", get(ping))
        .route("/api/pair", post(pair))
        .route("/api/overview", get(overview))
        .route("/api/agents/{id}/messages", get(messages).post(send))
        .route("/api/agents/{id}/stop", post(stop))
        .route("/api/agents/{id}/permission", post(permission))
        .route("/api/actions/{id}/approve", post(approve))
        .route("/api/actions/{id}/reject", post(reject))
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .layer(map_response(add_security_headers))
        .with_state(bridge)
}

async fn add_security_headers(mut response: Response) -> Response {
    response.headers_mut().extend(SECURITY_HEADERS);
    response
}

fn asset(content_type: &'static str, body: &'static str) -> impl IntoResponse {
    ([(header::CONTENT_TYPE, content_type)], body)
}

async fn page() -> impl IntoResponse {
    asset(
        "text/html; charset=utf-8",
        include_str!("assets/index.html"),
    )
}

async fn script() -> impl IntoResponse {
    asset(
        "text/javascript; charset=utf-8",
        include_str!("assets/app.js"),
    )
}

async fn styles() -> impl IntoResponse {
    asset("text/css; charset=utf-8", include_str!("assets/app.css"))
}

struct ApiError(StatusCode, String);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

impl From<NoAnswer> for ApiError {
    fn from(error: NoAnswer) -> Self {
        Self(StatusCode::GATEWAY_TIMEOUT, error.to_string())
    }
}

impl From<JsonRejection> for ApiError {
    fn from(rejection: JsonRejection) -> Self {
        Self(rejection.status(), "The request was not valid".to_string())
    }
}

impl From<Refusal> for ApiError {
    fn from(refusal: Refusal) -> Self {
        let status = match refusal {
            Refusal::NotPaired | Refusal::WrongCode => StatusCode::UNAUTHORIZED,
            Refusal::TooManyAttempts => StatusCode::TOO_MANY_REQUESTS,
            Refusal::DeviceNotSaved => StatusCode::INTERNAL_SERVER_ERROR,
            Refusal::UnknownAgent | Refusal::UnknownAction => StatusCode::NOT_FOUND,
            Refusal::EmptyMessage => StatusCode::BAD_REQUEST,
            Refusal::AgentBusy
            | Refusal::TerminalOpen
            | Refusal::AlreadyResolved(_)
            | Refusal::StaleRequest
            | Refusal::NothingToResend => StatusCode::CONFLICT,
        };
        Self(status, refusal.to_string())
    }
}

type ApiResult = Result<Response, ApiError>;

struct BearerToken(Secret);

impl<S: Send + Sync> FromRequestParts<S> for BearerToken {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, ApiError> {
        parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Bearer "))
            .filter(|token| !token.is_empty())
            .map(|token| Self(Secret::new(token)))
            .ok_or_else(|| Refusal::NotPaired.into())
    }
}

#[derive(Deserialize)]
struct PairBody {
    code: String,
    device: String,
}

#[derive(Deserialize)]
struct SendBody {
    text: String,
}

#[derive(Deserialize)]
struct PermissionBody {
    choice: PermissionChoice,
    block: String,
}

fn parse_id(raw: &str, unknown: Refusal) -> Result<Uuid, ApiError> {
    Uuid::parse_str(raw).map_err(|_| unknown.into())
}

fn seen_version(query: Option<String>) -> Option<String> {
    query?
        .split('&')
        .find_map(|pair| pair.strip_prefix("v="))
        .map(str::to_string)
}

async fn run(bridge: &RemoteBridge, command: RemoteCommand) -> ApiResult {
    Ok(match bridge.call(command).await? {
        RemoteReply::Pong => StatusCode::OK.into_response(),
        RemoteReply::Paired { token } => Json(json!({ "token": token.expose() })).into_response(),
        RemoteReply::Unchanged => Json(json!({ "unchanged": true })).into_response(),
        RemoteReply::Overview { version, overview } => Json(json!({
            "version": version,
            "agents": overview.agents,
            "stalls": overview.stalls,
        }))
        .into_response(),
        RemoteReply::Messages { version, messages } => {
            Json(json!({ "version": version, "messages": messages })).into_response()
        }
        RemoteReply::Done(message) => Json(json!({ "message": message })).into_response(),
        RemoteReply::Refused(refusal) => return Err(refusal.into()),
    })
}

async fn run_authorized(
    bridge: &RemoteBridge,
    BearerToken(token): BearerToken,
    action: RemoteAction,
) -> ApiResult {
    run(bridge, RemoteCommand::Authorized { token, action }).await
}

async fn ping(State(bridge): State<RemoteBridge>) -> ApiResult {
    run(&bridge, RemoteCommand::Ping).await
}

async fn pair(
    State(bridge): State<RemoteBridge>,
    body: Result<Json<PairBody>, JsonRejection>,
) -> ApiResult {
    let Json(PairBody { code, device }) = body?;
    let code = Secret::new(code);
    run(&bridge, RemoteCommand::Pair { code, device }).await
}

async fn overview(
    State(bridge): State<RemoteBridge>,
    token: BearerToken,
    RawQuery(query): RawQuery,
) -> ApiResult {
    let seen = seen_version(query);
    run_authorized(&bridge, token, RemoteAction::Overview { seen }).await
}

async fn messages(
    State(bridge): State<RemoteBridge>,
    token: BearerToken,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> ApiResult {
    let agent_id = parse_id(&id, Refusal::UnknownAgent)?;
    let seen = seen_version(query);
    run_authorized(&bridge, token, RemoteAction::Messages { agent_id, seen }).await
}

async fn send(
    State(bridge): State<RemoteBridge>,
    token: BearerToken,
    Path(id): Path<String>,
    body: Result<Json<SendBody>, JsonRejection>,
) -> ApiResult {
    let agent_id = parse_id(&id, Refusal::UnknownAgent)?;
    let Json(SendBody { text }) = body?;
    let text = Secret::new(text);
    run_authorized(&bridge, token, RemoteAction::Send { agent_id, text }).await
}

async fn stop(
    State(bridge): State<RemoteBridge>,
    token: BearerToken,
    Path(id): Path<String>,
) -> ApiResult {
    let agent_id = parse_id(&id, Refusal::UnknownAgent)?;
    run_authorized(&bridge, token, RemoteAction::Stop { agent_id }).await
}

async fn permission(
    State(bridge): State<RemoteBridge>,
    token: BearerToken,
    Path(id): Path<String>,
    body: Result<Json<PermissionBody>, JsonRejection>,
) -> ApiResult {
    let agent_id = parse_id(&id, Refusal::UnknownAgent)?;
    let Json(PermissionBody { choice, block }) = body?;
    let action = RemoteAction::ResolvePermission {
        agent_id,
        choice,
        block,
    };
    run_authorized(&bridge, token, action).await
}

async fn approve(
    State(bridge): State<RemoteBridge>,
    token: BearerToken,
    Path(id): Path<String>,
) -> ApiResult {
    resolve(&bridge, token, &id, true).await
}

async fn reject(
    State(bridge): State<RemoteBridge>,
    token: BearerToken,
    Path(id): Path<String>,
) -> ApiResult {
    resolve(&bridge, token, &id, false).await
}

async fn resolve(bridge: &RemoteBridge, token: BearerToken, id: &str, approve: bool) -> ApiResult {
    let action_id = parse_id(id, Refusal::UnknownAction)?;
    run_authorized(
        bridge,
        token,
        RemoteAction::ResolveAction { action_id, approve },
    )
    .await
}

pub struct RemoteServer {
    local_addr: SocketAddr,
    shutdown: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl RemoteServer {
    pub fn start(port: u16, bridge: RemoteBridge) -> Result<Self, RemoteError> {
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)).map_err(
            |source| match source.kind() {
                ErrorKind::AddrInUse => RemoteError::PortInUse(port),
                _ => RemoteError::Listen { port, source },
            },
        )?;
        listener.set_nonblocking(true).map_err(RemoteError::Start)?;
        let local_addr = listener.local_addr().map_err(RemoteError::Start)?;

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(RemoteError::Start)?;
        let listener = {
            let _guard = runtime.enter();
            tokio::net::TcpListener::from_std(listener).map_err(RemoteError::Start)?
        };

        let (shutdown, stopped) = oneshot::channel::<()>();
        let thread = std::thread::Builder::new()
            .name("remote-server".to_string())
            .spawn(move || {
                runtime.block_on(async move {
                    tokio::select! {
                        result = axum::serve(listener, router(bridge)).into_future() => {
                            if let Err(e) = result {
                                tracing::error!("Remote server stopped: {e}");
                            }
                        }
                        _ = stopped => {}
                    }
                });
            })
            .map_err(RemoteError::Start)?;

        Ok(Self {
            local_addr,
            shutdown: Some(shutdown),
            thread: Some(thread),
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }
}

impl Drop for RemoteServer {
    fn drop(&mut self) {
        drop(self.shutdown.take());
        if self.thread.take().is_some_and(|t| t.join().is_err()) {
            tracing::error!("Remote server thread panicked");
        }
    }
}
