use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex, PoisonError};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use anyhow::{Context, anyhow};
use futures_util::{SinkExt, StreamExt};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tokio::net::TcpStream;
use tokio::sync::Mutex as AsyncMutex;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

/// The bridge gives up on an op after 30 s; the rest is the round trip.
const CALL_TIMEOUT: Duration = Duration::from_secs(35);

static REQUEST_IDS: AtomicU64 = AtomicU64::new(1);

/// Which bridge of an instance answers a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Target {
    Client,
    Server,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    pub id: String,
    pub port: u16,
    pub token: String,
}

impl Endpoint {
    pub fn new(id: String, port: u16, token: String) -> Self {
        Self { id, port, token }
    }

    fn url(&self) -> String {
        format!("ws://127.0.0.1:{}/?token={}", self.port, self.token)
    }
}

#[derive(Default)]
pub struct Pool {
    connections: Mutex<HashMap<EndpointKey, SharedConnection>>,
}

type EndpointKey = (String, u16);
type SharedConnection = Arc<AsyncMutex<Connection>>;

impl Pool {
    pub async fn call(&self, endpoint: &Endpoint, op: &str, args: &Map<String, Value>) -> anyhow::Result<Value> {
        tokio::time::timeout(CALL_TIMEOUT, self.call_inner(endpoint, op, args))
            .await
            .map_err(|_| anyhow!("{op} got no answer from the bridge of {} within {} s", endpoint.id, CALL_TIMEOUT.as_secs()))?
    }

    pub async fn ops(&self, endpoint: &Endpoint) -> anyhow::Result<Vec<String>> {
        tokio::time::timeout(CALL_TIMEOUT, async {
            let connection = self.acquire(endpoint).await?;
            let guard = connection.lock().await;
            Ok(guard.ops.clone())
        })
        .await
        .map_err(|_| anyhow!("the bridge of {} sent no hello within {} s", endpoint.id, CALL_TIMEOUT.as_secs()))?
    }

    async fn call_inner(&self, endpoint: &Endpoint, op: &str, args: &Map<String, Value>) -> anyhow::Result<Value> {
        let id = next_request_id();
        match self.attempt(endpoint, &id, op, args).await {
            Ok(value) => Ok(value),
            // The bridge answered: the op failed, not the connection.
            Err(Failure::Bridge(err)) => Err(err),
            Err(Failure::Transport(_)) => {
                self.forget(endpoint);
                match self.attempt(endpoint, &id, op, args).await {
                    Ok(value) => Ok(value),
                    Err(Failure::Bridge(err)) => Err(err),
                    Err(Failure::Transport(err)) => Err(err.context(format!(
                        "{op} failed again after reconnecting to the bridge of {}",
                        endpoint.id
                    ))),
                }
            }
        }
    }

    async fn attempt(&self, endpoint: &Endpoint, id: &str, op: &str, args: &Map<String, Value>) -> Result<Value, Failure> {
        let connection = self.acquire(endpoint).await.map_err(Failure::Transport)?;
        let mut guard = connection.lock().await;
        guard.exchange(id, op, args).await
    }

    async fn acquire(&self, endpoint: &Endpoint) -> anyhow::Result<SharedConnection> {
        let key = (endpoint.id.clone(), endpoint.port);
        if let Some(found) = self.locked().get(&key).cloned() {
            return Ok(found);
        }
        let fresh = Arc::new(AsyncMutex::new(Connection::open(endpoint).await?));
        Ok(self.locked().entry(key).or_insert_with(|| Arc::clone(&fresh)).clone())
    }

    fn forget(&self, endpoint: &Endpoint) {
        self.locked().remove(&(endpoint.id.clone(), endpoint.port));
    }

    fn locked(&self) -> std::sync::MutexGuard<'_, HashMap<EndpointKey, SharedConnection>> {
        self.connections.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub async fn is_listening(port: u16) -> bool {
    TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await.is_ok()
}

struct Connection {
    stream: WebSocketStream<MaybeTlsStream<TcpStream>>,
    ops: Vec<String>,
}

impl Connection {
    async fn open(endpoint: &Endpoint) -> anyhow::Result<Self> {
        let url = endpoint.url();
        let (mut stream, _) = connect_async(url.as_str())
            .await
            .with_context(|| format!("failed to connect to the bridge of {} at {url}", endpoint.id))?;
        let ops = loop {
            let message = stream
                .next()
                .await
                .ok_or_else(|| anyhow!("the bridge of {} closed the connection before its hello", endpoint.id))?
                .with_context(|| format!("failed to read the hello of the bridge of {}", endpoint.id))?;
            if let Message::Text(text) = message
                && let Some(ops) = hello_ops(text.as_str())
            {
                break ops;
            }
        };
        Ok(Self { stream, ops })
    }

    async fn exchange(&mut self, id: &str, op: &str, args: &Map<String, Value>) -> Result<Value, Failure> {
        let request = request_json(id, op, args).map_err(Failure::Transport)?;
        self.stream
            .send(Message::text(request))
            .await
            .map_err(|err| Failure::Transport(anyhow!("failed to send {op} to the bridge: {err}")))?;
        loop {
            let message = self
                .stream
                .next()
                .await
                .ok_or_else(|| Failure::Transport(closed(op)))?
                .map_err(|err| Failure::Transport(anyhow!("failed to read the answer of {op}: {err}")))?;
            match message {
                Message::Text(text) => {
                    if let Some(response) = response_for(text.as_str(), id) {
                        return response.into_result().map_err(Failure::Bridge);
                    }
                }
                Message::Close(_) => return Err(Failure::Transport(closed(op))),
                _ => {}
            }
        }
    }
}

fn closed(op: &str) -> anyhow::Error {
    anyhow!("the bridge closed the connection while {op} was running")
}

/// Why one attempt failed; only a transport failure is worth a reconnect.
enum Failure {
    Transport(anyhow::Error),
    Bridge(anyhow::Error),
}

fn next_request_id() -> String {
    REQUEST_IDS.fetch_add(1, Ordering::Relaxed).to_string()
}

#[derive(Serialize)]
struct Request<'a> {
    id: &'a str,
    op: &'a str,
    args: &'a Map<String, Value>,
}

#[derive(Debug, Deserialize)]
struct Response {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    ok: Option<bool>,
    #[serde(default)]
    result: Option<Value>,
    #[serde(default)]
    error: Option<ErrorDetail>,
}

#[derive(Debug, Deserialize)]
struct ErrorDetail {
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    message: Option<String>,
}

impl Response {
    fn into_result(self) -> anyhow::Result<Value> {
        if self.ok == Some(true) {
            return Ok(self.result.unwrap_or(Value::Null));
        }
        let detail = self.error.unwrap_or(ErrorDetail { code: None, message: None });
        Err(anyhow!(
            "bridge error {}: {}",
            detail.code.unwrap_or_else(|| "unknown".to_owned()),
            detail.message.unwrap_or_default()
        ))
    }
}

fn request_json(id: &str, op: &str, args: &Map<String, Value>) -> anyhow::Result<String> {
    serde_json::to_string(&Request { id, op, args }).with_context(|| format!("failed to serialize the {op} request"))
}

/// The response to `id` in `frame`; pushed events and other calls give `None`.
fn response_for(frame: &str, id: &str) -> Option<Response> {
    let response: Response = serde_json::from_str(frame).ok()?;
    (response.ok.is_some() && response.id.as_deref() == Some(id)).then_some(response)
}

fn hello_ops(frame: &str) -> Option<Vec<String>> {
    let value: Value = serde_json::from_str(frame).ok()?;
    if value.get("event")?.as_str()? != "hello" {
        return None;
    }
    let ops = value.get("data")?.get("ops")?.as_array()?;
    Some(ops.iter().filter_map(Value::as_str).map(str::to_owned).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn args(value: Value) -> Map<String, Value> {
        value.as_object().cloned().expect("the test arguments should be an object")
    }

    #[test]
    fn the_request_envelope_carries_the_id_the_op_and_the_args() {
        let request = request_json("7", "input.key", &args(json!({"key": "w", "hold_ticks": 20}))).unwrap();

        assert_eq!(
            serde_json::from_str::<Value>(&request).unwrap(),
            json!({"id": "7", "op": "input.key", "args": {"key": "w", "hold_ticks": 20}})
        );
        assert_eq!(request_json("8", "client.status", &Map::new()).unwrap(), r#"{"id":"8","op":"client.status","args":{}}"#);
    }

    #[test]
    fn a_successful_response_is_matched_by_its_id() {
        let response = response_for(r#"{"id":"7","ok":true,"result":{"waited_ticks":20}}"#, "7").expect("the response should match");

        assert_eq!(response.into_result().unwrap(), json!({"waited_ticks": 20}));
    }

    #[test]
    fn interleaved_events_and_other_ids_are_ignored() {
        let frames = [
            r#"{"event":"chat","data":{"message":"hello"}}"#,
            r#"{"id":"41","ok":true,"result":{"mine":false}}"#,
            r#"not json at all"#,
            r#"{"id":"42","ok":true,"result":{"mine":true}}"#,
        ];

        let answers: Vec<Response> = frames.iter().filter_map(|frame| response_for(frame, "42")).collect();

        assert_eq!(answers.len(), 1, "{answers:?}");
        assert_eq!(answers.into_iter().next().unwrap().into_result().unwrap(), json!({"mine": true}));
    }

    #[test]
    fn a_failed_response_becomes_a_bridge_error() {
        let response = response_for(
            r#"{"id":"7","ok":false,"error":{"code":"no_player","message":"there is no player"}}"#,
            "7",
        )
        .expect("the response should match");

        assert_eq!(response.into_result().unwrap_err().to_string(), "bridge error no_player: there is no player");
    }

    #[test]
    fn a_response_without_a_result_is_null() {
        let response = response_for(r#"{"id":"7","ok":true}"#, "7").expect("the response should match");

        assert_eq!(response.into_result().unwrap(), Value::Null);
    }

    #[test]
    fn an_event_is_never_taken_for_a_response() {
        assert!(response_for(r#"{"event":"hello","data":{"ops":["client.status"]}}"#, "7").is_none());
        assert!(response_for(r#"{"id":"7","ok":true}"#, "8").is_none());
        assert!(response_for(r#"{"id":null,"ok":false,"error":{"code":"bad_request"}}"#, "7").is_none());
    }

    #[test]
    fn the_hello_event_gives_the_op_list() {
        let frame = r#"{"event":"hello","data":{"bridge":"client","ops":["client.status","input.key"]}}"#;

        assert_eq!(hello_ops(frame).unwrap(), ["client.status", "input.key"]);
        assert!(hello_ops(r#"{"event":"chat","data":{"ops":[]}}"#).is_none());
        assert!(hello_ops(r#"{"id":"7","ok":true,"result":{}}"#).is_none());
    }

    #[test]
    fn the_endpoint_url_carries_the_port_and_the_token() {
        let endpoint = Endpoint::new("client-1".to_owned(), 25585, "abc123".to_owned());

        assert_eq!(endpoint.url(), "ws://127.0.0.1:25585/?token=abc123");
    }

    #[test]
    fn request_ids_never_repeat() {
        assert_ne!(next_request_id(), next_request_id());
    }
}
