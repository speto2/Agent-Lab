use serde_json::Value;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;

use crate::runtime::cdp::format_endpoint;

const CONNECT_LIMIT: Duration = Duration::from_secs(3);
const ANSWER_LIMIT: Duration = Duration::from_secs(3);
const MAX_ANSWER_BYTES: usize = 64 * 1024;
const HTTP_PORT: u16 = 80;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelState {
    NotLoaded,
    Loading,
    Ready,
    Unknown,
}

pub fn server_endpoint(address: &str) -> Option<(String, u16)> {
    let address = address.trim();
    let rest = address.strip_prefix("http://").unwrap_or(address);
    let authority = rest.split('/').next().unwrap_or_default();
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) if !port.ends_with(']') => (host, port.parse().ok()?),
        _ => (authority, HTTP_PORT),
    };
    let host = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    let is_plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':');
    (!host.is_empty() && host.chars().all(is_plain)).then(|| (host.to_string(), port))
}

pub async fn model_state(address: &str, model: &str) -> Result<ModelState, String> {
    let Some((host, port)) = server_endpoint(address) else {
        return Ok(ModelState::Unknown);
    };
    let endpoint = format_endpoint(&host, port);
    let unreachable = |why: String| {
        format!(
            "The model server at {endpoint} cannot be reached ({why}). Check that it is on, and the address under Settings > Workspace > Hermes."
        )
    };
    let stream = timeout(CONNECT_LIMIT, TcpStream::connect((host.as_str(), port)))
        .await
        .map_err(|_| unreachable("no answer".to_string()))?
        .map_err(|e| unreachable(e.to_string()))?;
    let health = timeout(ANSWER_LIMIT, read_health(stream, &endpoint)).await;
    Ok(state_in(&health.ok().flatten().unwrap_or_default(), model))
}

async fn read_health(mut stream: TcpStream, endpoint: &str) -> Option<Value> {
    let request = format!("GET /health HTTP/1.0\r\nHost: {endpoint}\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).await.ok()?;
    let mut answer = Vec::new();
    loop {
        let size = stream.read_buf(&mut answer).await.ok()?;
        if let Some(health) = parse_health(&answer) {
            return Some(health);
        }
        if size == 0 || answer.len() > MAX_ANSWER_BYTES {
            return None;
        }
    }
}

fn parse_health(answer: &[u8]) -> Option<Value> {
    let text = std::str::from_utf8(answer).ok()?;
    let (head, body) = text.split_once("\r\n\r\n")?;
    let status = head.split_whitespace().nth(1)?;
    (status == "200").then(|| serde_json::from_str(body).ok())?
}

fn state_in(health: &Value, model: &str) -> ModelState {
    let state = health.get("models").and_then(|m| m.get(model));
    match state.and_then(Value::as_str) {
        Some("unloaded") => ModelState::NotLoaded,
        Some("loading") => ModelState::Loading,
        Some("ready") => ModelState::Ready,
        _ => ModelState::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[test]
    fn an_address_may_have_a_scheme_a_port_and_a_path() {
        for (address, expected) in [
            (" http://10.0.0.5:8080/v1 ", Some(("10.0.0.5", 8080))),
            ("models.home:9000", Some(("models.home", 9000))),
            ("models.home", Some(("models.home", 80))),
            ("http://[::1]:8080", Some(("::1", 8080))),
            ("[::1]", Some(("::1", 80))),
            ("", None),
            ("https://models.home", None),
            ("http://user:pass@models.home:80", None),
            ("models.home:port", None),
            ("two words", None),
        ] {
            let expected = expected.map(|(h, p)| (h.to_string(), p));
            assert_eq!(server_endpoint(address), expected, "{address}");
        }
    }

    async fn state_from(answer: &'static str) -> (Result<ModelState, String>, String) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = vec![0; 1024];
            let size = stream.read(&mut request).await.unwrap();
            stream.write_all(answer.as_bytes()).await.unwrap();
            String::from_utf8_lossy(&request[..size]).into_owned()
        });
        (model_state(&address, "qwen4").await, server.await.unwrap())
    }

    #[tokio::test]
    async fn the_state_of_a_model_is_read_without_a_key() {
        const OK: &str = "HTTP/1.1 200 OK\r\nServer: x\r\n\r\n";
        let answers: [(&'static str, ModelState); 7] = [
            (
                r#"{"status": "ok", "models": {"glimmer": "ready", "qwen4": "unloaded"}}"#,
                ModelState::NotLoaded,
            ),
            (r#"{"models": {"qwen4": "loading"}}"#, ModelState::Loading),
            (r#"{"models": {"qwen4": "ready"}}"#, ModelState::Ready),
            (r#"{"models": {"qwen4": "melting"}}"#, ModelState::Unknown),
            (r#"{"models": {"glimmer": "ready"}}"#, ModelState::Unknown),
            ("not json", ModelState::Unknown),
            ("", ModelState::Unknown),
        ];
        for (body, expected) in answers {
            let answer: &'static str = format!("{OK}{body}").leak();
            let (state, request) = state_from(answer).await;
            assert_eq!(state, Ok(expected), "{body}");
            assert!(request.starts_with("GET /health HTTP/1.0\r\n"), "{request}");
            assert!(!request.to_lowercase().contains("authorization"));
        }
        let refused = "HTTP/1.1 401 Unauthorized\r\n\r\n{\"models\": {\"qwen4\": \"ready\"}}";
        assert_eq!(state_from(refused).await.0, Ok(ModelState::Unknown));
    }

    #[tokio::test]
    async fn a_server_that_is_off_is_an_error_and_a_missing_address_is_not() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        drop(listener);
        let err = model_state(&address, "qwen4").await.unwrap_err();
        assert!(err.contains(&address) && err.contains("cannot be reached"));
        assert_eq!(model_state("", "qwen4").await, Ok(ModelState::Unknown));
    }
}
