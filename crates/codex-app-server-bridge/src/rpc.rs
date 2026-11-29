use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fmt::{Display, Formatter};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;
use tokio::sync::oneshot;

pub const CODEX_SERVER_OVERLOADED: i64 = -32001;
pub const JSONRPC_METHOD_NOT_FOUND: i64 = -32601;
pub const JSONRPC_INVALID_REQUEST: i64 = -32600;
const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const DEFAULT_RETRY_ATTEMPTS: u32 = 3;
const DEFAULT_RETRY_DELAY: Duration = Duration::from_millis(100);

/// Codex uses JSON-RPC-style messages but omits the `jsonrpc` member on wire.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RequestId {
    Number(i64),
    String(String),
}

impl Display for RequestId {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Number(value) => write!(formatter, "{value}"),
            Self::String(value) => formatter.write_str(value),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RpcErrorObject {
    pub code: i64,
    pub message: String,
    #[serde(default)]
    pub data: Option<Value>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RpcFailure {
    Server(RpcErrorObject),
    Transport(String),
    Timeout { method: String, timeout: Duration },
    ResponseChannelClosed(RequestId),
}

impl RpcFailure {
    pub fn is_overloaded(&self) -> bool {
        matches!(self, Self::Server(error) if error.code == CODEX_SERVER_OVERLOADED)
    }

    pub fn user_message(&self) -> String {
        match self {
            Self::Server(error) => format!("Codex RPC error {}: {}", error.code, error.message),
            Self::Transport(message) => message.clone(),
            Self::Timeout { method, timeout } => {
                format!(
                    "Codex RPC {method} timed out after {}ms",
                    timeout.as_millis()
                )
            }
            Self::ResponseChannelClosed(id) => {
                format!("Codex RPC response channel closed for request {id}")
            }
        }
    }
}

impl Display for RpcFailure {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.user_message())
    }
}

impl std::error::Error for RpcFailure {}

#[derive(Debug, Clone, Copy)]
pub struct RetryPolicy {
    pub max_attempts: u32,
    pub initial_delay: Duration,
}

impl RetryPolicy {
    pub const fn none() -> Self {
        Self {
            max_attempts: 1,
            initial_delay: Duration::ZERO,
        }
    }

    pub const fn idempotent() -> Self {
        Self {
            max_attempts: DEFAULT_RETRY_ATTEMPTS,
            initial_delay: DEFAULT_RETRY_DELAY,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct RequestOptions {
    pub timeout: Duration,
    pub retry: RetryPolicy,
}

impl RequestOptions {
    pub const fn new(timeout: Duration) -> Self {
        Self {
            timeout,
            retry: RetryPolicy::none(),
        }
    }

    pub const fn idempotent(timeout: Duration) -> Self {
        Self {
            timeout,
            retry: RetryPolicy::idempotent(),
        }
    }
}

impl Default for RequestOptions {
    fn default() -> Self {
        Self::new(DEFAULT_REQUEST_TIMEOUT)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ServerRequest {
    pub id: RequestId,
    pub method: String,
    pub params: Value,
    pub raw: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ServerNotification {
    pub method: String,
    pub params: Value,
    pub raw: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub enum IncomingMessage {
    ServerRequest(ServerRequest),
    Notification(ServerNotification),
    /// A response with no remaining waiter (for example after a timeout).
    OrphanResponse(RequestId),
    Malformed(String),
}

#[derive(Debug)]
struct Inner {
    next_id: AtomicI64,
    pending: Mutex<HashMap<RequestId, oneshot::Sender<Result<Value, RpcFailure>>>>,
    writer: mpsc::Sender<String>,
}

/// Bidirectional JSONL RPC dispatcher. The writer channel is deliberately
/// synchronous and tiny: the process owner runs the blocking stdout/stderr and
/// stdin threads, while async callers await only their own response channel.
#[derive(Debug, Clone)]
pub struct RpcClient {
    inner: Arc<Inner>,
}

impl RpcClient {
    pub fn new(writer: mpsc::Sender<String>) -> Self {
        Self {
            inner: Arc::new(Inner {
                next_id: AtomicI64::new(1),
                pending: Mutex::new(HashMap::new()),
                writer,
            }),
        }
    }

    pub async fn request(
        &self,
        method: &str,
        params: Value,
        options: RequestOptions,
    ) -> Result<Value, RpcFailure> {
        let max_attempts = options.retry.max_attempts.max(1);
        let mut attempt = 0;
        loop {
            attempt += 1;
            let result = self
                .request_once(method, params.clone(), options.timeout)
                .await;
            let overloaded = result.as_ref().err().is_some_and(RpcFailure::is_overloaded);
            if !overloaded || attempt >= max_attempts {
                return result;
            }
            tokio::time::sleep(retry_delay(options.retry.initial_delay, attempt)).await;
        }
    }

    async fn request_once(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, RpcFailure> {
        let id = RequestId::Number(self.inner.next_id.fetch_add(1, Ordering::Relaxed));
        let (response_tx, response_rx) = oneshot::channel();
        self.inner
            .pending
            .lock()
            .map_err(|_| RpcFailure::Transport("Codex RPC pending lock poisoned".into()))?
            .insert(id.clone(), response_tx);

        let request = json!({"id": id, "method": method, "params": params});
        if let Err(error) = self.send_value(request) {
            self.remove_pending(&id);
            return Err(error);
        }

        match tokio::time::timeout(timeout, response_rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(RpcFailure::ResponseChannelClosed(id)),
            Err(_) => {
                self.remove_pending(&id);
                Err(RpcFailure::Timeout {
                    method: method.to_string(),
                    timeout,
                })
            }
        }
    }

    pub fn send_notification(&self, method: &str, params: Option<Value>) -> Result<(), RpcFailure> {
        let mut notification = json!({"method": method});
        if let Some(params) = params {
            notification["params"] = params;
        }
        self.send_value(notification)
    }

    pub fn respond_result(&self, id: RequestId, result: Value) -> Result<(), RpcFailure> {
        self.send_value(json!({"id": id, "result": result}))
    }

    pub fn respond_error(&self, id: RequestId, error: RpcErrorObject) -> Result<(), RpcFailure> {
        self.send_value(json!({"id": id, "error": error}))
    }

    pub fn method_not_found(&self, id: RequestId, method: &str) -> Result<(), RpcFailure> {
        self.respond_error(
            id,
            RpcErrorObject {
                code: JSONRPC_METHOD_NOT_FOUND,
                message: "Method not found".into(),
                data: Some(json!({"method": method})),
            },
        )
    }

    /// Process one stdout line. Server requests and notifications are returned
    /// to the session mapper; responses resolve only their matching waiter.
    pub fn handle_line(&self, line: &str) -> IncomingMessage {
        let raw = match serde_json::from_str::<Value>(line) {
            Ok(value) => value,
            Err(error) => return IncomingMessage::Malformed(error.to_string()),
        };
        let Some(object) = raw.as_object() else {
            return IncomingMessage::Malformed("Codex JSONL envelope is not an object".into());
        };
        let id = object
            .get("id")
            .filter(|id| !id.is_null())
            .and_then(|id| serde_json::from_value::<RequestId>(id.clone()).ok());
        if object.get("id").is_some_and(|id| !id.is_null()) && id.is_none() {
            return IncomingMessage::Malformed(
                "Codex JSONL id is neither string nor integer".into(),
            );
        }
        let method = object.get("method").and_then(Value::as_str);
        let params = object.get("params").cloned().unwrap_or(Value::Null);

        if let Some(method) = method {
            if let Some(id) = id {
                return IncomingMessage::ServerRequest(ServerRequest {
                    id,
                    method: method.to_string(),
                    params,
                    raw,
                });
            }
            return IncomingMessage::Notification(ServerNotification {
                method: method.to_string(),
                params,
                raw,
            });
        }

        let Some(id) = id else {
            return IncomingMessage::Malformed(
                "Codex JSONL message has neither method nor response id".into(),
            );
        };
        let has_result = object.contains_key("result");
        let has_error = object.contains_key("error");
        if !has_result && !has_error {
            return IncomingMessage::Malformed(format!(
                "Codex response {id} has neither result nor error"
            ));
        }
        let Some(waiter) = self.remove_pending(&id) else {
            return IncomingMessage::OrphanResponse(id);
        };
        let result = if has_error {
            match serde_json::from_value::<RpcErrorObject>(object["error"].clone()) {
                Ok(error) => Err(RpcFailure::Server(error)),
                Err(error) => Err(RpcFailure::Transport(format!(
                    "Malformed Codex RPC error for request {id}: {error}"
                ))),
            }
        } else {
            Ok(object["result"].clone())
        };
        // A dropped receiver means its caller was cancelled. This is not a
        // process error and a late response must not affect other waiters.
        let _ = waiter.send(result);
        IncomingMessage::OrphanResponse(id)
    }

    pub fn fail_all(&self, reason: impl Into<String>) {
        let reason = reason.into();
        let pending = {
            let mut pending = match self.inner.pending.lock() {
                Ok(pending) => pending,
                Err(_) => return,
            };
            std::mem::take(&mut *pending)
        };
        for (_, waiter) in pending {
            let _ = waiter.send(Err(RpcFailure::Transport(reason.clone())));
        }
    }

    pub fn pending_len(&self) -> usize {
        self.inner
            .pending
            .lock()
            .map(|pending| pending.len())
            .unwrap_or(0)
    }

    fn remove_pending(&self, id: &RequestId) -> Option<oneshot::Sender<Result<Value, RpcFailure>>> {
        self.inner.pending.lock().ok()?.remove(id)
    }

    fn send_value(&self, value: Value) -> Result<(), RpcFailure> {
        let encoded = serde_json::to_string(&value).map_err(|error| {
            RpcFailure::Transport(format!("failed to encode Codex JSONL: {error}"))
        })?;
        self.inner
            .writer
            .send(encoded)
            .map_err(|_| RpcFailure::Transport("Codex app-server stdin is closed".into()))
    }
}

fn retry_delay(initial: Duration, attempt: u32) -> Duration {
    let exponential = initial
        .as_millis()
        .saturating_mul(1_u128 << attempt.saturating_sub(1));
    // Deterministic per-attempt jitter keeps tests reproducible while avoiding
    // an exactly synchronized retry sequence across consecutive attempts.
    let jitter = u128::from(attempt.saturating_mul(17) % 23);
    Duration::from_millis(exponential.saturating_add(jitter).min(2_000) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn client() -> (RpcClient, mpsc::Receiver<String>) {
        let (tx, rx) = mpsc::channel();
        (RpcClient::new(tx), rx)
    }

    #[test]
    fn classifies_bidirectional_messages_without_jsonrpc_member() {
        let (client, _rx) = client();
        let request = client.handle_line(
            r#"{"id":"server-1","method":"item/commandExecution/requestApproval","params":{"itemId":"item-1"},"trace":{"future":true}}"#,
        );
        assert!(matches!(request, IncomingMessage::ServerRequest(_)));
        let notification = client.handle_line(
            r#"{"method":"future/notification","params":{"additive":true},"emittedAtMs":1}"#,
        );
        assert!(matches!(notification, IncomingMessage::Notification(_)));
        assert!(matches!(
            client.handle_line("not-json"),
            IncomingMessage::Malformed(_)
        ));
    }

    #[test]
    fn numeric_and_string_ids_resolve_out_of_order_without_collision() {
        let (client, _rx) = client();
        let (numeric_tx, numeric_rx) = oneshot::channel();
        let (string_tx, string_rx) = oneshot::channel();
        let numeric = RequestId::Number(1);
        let string = RequestId::String("1".into());
        client
            .inner
            .pending
            .lock()
            .unwrap()
            .insert(numeric.clone(), numeric_tx);
        client
            .inner
            .pending
            .lock()
            .unwrap()
            .insert(string.clone(), string_tx);

        client.handle_line(&json!({"id": string, "result": {"marker": "string"}}).to_string());
        assert_eq!(
            string_rx.blocking_recv().unwrap().unwrap()["marker"],
            "string"
        );
        assert_eq!(client.pending_len(), 1);
        client.handle_line(&json!({"id": numeric, "result": {"marker": "numeric"}}).to_string());
        assert_eq!(
            numeric_rx.blocking_recv().unwrap().unwrap()["marker"],
            "numeric"
        );
        assert_eq!(client.pending_len(), 0);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn server_request_does_not_consume_client_waiter() {
        let (client, rx) = client();
        let request = tokio::spawn({
            let client = client.clone();
            async move {
                client
                    .request("thread/start", json!({}), RequestOptions::default())
                    .await
            }
        });
        let line: Value = serde_json::from_str(&rx.recv().unwrap()).unwrap();
        let incoming = client.handle_line(
            r#"{"id":"approval-1","method":"item/commandExecution/requestApproval","params":{}}"#,
        );
        assert!(matches!(incoming, IncomingMessage::ServerRequest(_)));
        assert_eq!(client.pending_len(), 1);
        client.handle_line(&json!({"id": line["id"], "result": {"ok": true}}).to_string());
        assert!(request.await.unwrap().unwrap()["ok"].as_bool().unwrap());
    }

    #[tokio::test]
    async fn timeout_removes_pending_and_late_response_is_orphaned() {
        let (client, rx) = client();
        let result = client
            .request(
                "model/list",
                json!({}),
                RequestOptions::new(Duration::from_millis(5)),
            )
            .await;
        assert!(matches!(result, Err(RpcFailure::Timeout { .. })));
        assert_eq!(client.pending_len(), 0);
        let request: Value = serde_json::from_str(&rx.recv().unwrap()).unwrap();
        assert!(matches!(
            client.handle_line(&json!({"id": request["id"], "result": {}}).to_string()),
            IncomingMessage::OrphanResponse(_)
        ));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn idempotent_overload_retries_with_bounded_backoff() {
        let (client, rx) = client();
        let started = Instant::now();
        let request = tokio::spawn({
            let client = client.clone();
            async move {
                client
                    .request(
                        "model/list",
                        json!({}),
                        RequestOptions {
                            timeout: Duration::from_secs(1),
                            retry: RetryPolicy {
                                max_attempts: 2,
                                initial_delay: Duration::from_millis(2),
                            },
                        },
                    )
                    .await
            }
        });
        let first: Value = serde_json::from_str(&rx.recv().unwrap()).unwrap();
        client.handle_line(
            &json!({"id": first["id"], "error": {"code": -32001, "message": "Server overloaded; retry later."}})
                .to_string(),
        );
        let second: Value = serde_json::from_str(&rx.recv().unwrap()).unwrap();
        assert_ne!(first["id"], second["id"]);
        client.handle_line(&json!({"id": second["id"], "result": {"data": []}}).to_string());
        assert!(request.await.unwrap().is_ok());
        assert!(started.elapsed() >= Duration::from_millis(2));
        assert_eq!(client.pending_len(), 0);
    }

    #[test]
    fn error_response_and_notification_writers_omit_jsonrpc() {
        let (client, rx) = client();
        client.send_notification("initialized", None).unwrap();
        client
            .method_not_found(RequestId::String("server-unknown".into()), "future/request")
            .unwrap();
        let notification: Value = serde_json::from_str(&rx.recv().unwrap()).unwrap();
        let response: Value = serde_json::from_str(&rx.recv().unwrap()).unwrap();
        assert_eq!(notification, json!({"method": "initialized"}));
        assert_eq!(response["id"], "server-unknown");
        assert_eq!(response["error"]["code"], -32601);
        assert!(response.get("jsonrpc").is_none());
    }

    #[test]
    fn disconnect_fails_every_pending_waiter() {
        let (client, _rx) = client();
        let (tx, rx) = oneshot::channel();
        client
            .inner
            .pending
            .lock()
            .unwrap()
            .insert(RequestId::Number(1), tx);
        client.fail_all("codex exited");
        assert!(matches!(
            rx.blocking_recv().unwrap(),
            Err(RpcFailure::Transport(message)) if message == "codex exited"
        ));
        assert_eq!(client.pending_len(), 0);
    }
}
