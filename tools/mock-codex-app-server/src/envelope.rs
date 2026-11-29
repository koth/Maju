use crate::{MockError, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Codex request ids are either JSON integers or JSON strings. Keeping these as
/// separate variants prevents the numeric id `1` and the string id `"1"` from
/// colliding in correlation tables.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RequestId {
    Number(i64),
    String(String),
}

impl RequestId {
    pub fn from_value(value: &Value) -> Result<Self> {
        serde_json::from_value(value.clone()).map_err(|_| {
            MockError::new(format!("request id must be an integer or string: {value}"))
        })
    }

    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).expect("RequestId serialization cannot fail")
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub id: RequestId,
    pub method: String,
    pub params: Option<Value>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Notification {
    pub method: String,
    pub params: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ErrorObject {
    pub code: i64,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ResponseOutcome {
    Result(Value),
    Error(ErrorObject),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Response {
    pub id: RequestId,
    pub outcome: ResponseOutcome,
}

/// A wire envelope classified without interpreting its method-specific payload.
#[derive(Debug, Clone, PartialEq)]
pub enum Envelope {
    Request(Request),
    Notification(Notification),
    Response(Response),
}

impl Envelope {
    pub fn from_value(value: Value) -> Result<Self> {
        let object = value
            .as_object()
            .ok_or_else(|| MockError::new("JSONL envelope must be a JSON object"))?;

        if object.contains_key("jsonrpc") {
            return Err(MockError::new(
                "Codex app-server wire envelopes must omit the jsonrpc member",
            ));
        }

        match object.get("method") {
            Some(Value::String(method)) => {
                if object.contains_key("result") || object.contains_key("error") {
                    return Err(MockError::new(
                        "request/notification envelope cannot contain result or error",
                    ));
                }
                let params = object.get("params").cloned();
                match object.get("id") {
                    Some(id) => Ok(Self::Request(Request {
                        id: RequestId::from_value(id)?,
                        method: method.clone(),
                        params,
                    })),
                    None => Ok(Self::Notification(Notification {
                        method: method.clone(),
                        params,
                    })),
                }
            }
            Some(_) => Err(MockError::new("envelope method must be a string")),
            None => {
                let id = object
                    .get("id")
                    .ok_or_else(|| MockError::new("response envelope is missing id"))
                    .and_then(RequestId::from_value)?;
                let has_result = object.contains_key("result");
                let has_error = object.contains_key("error");
                match (has_result, has_error) {
                    (true, false) => Ok(Self::Response(Response {
                        id,
                        outcome: ResponseOutcome::Result(
                            object.get("result").cloned().unwrap_or(Value::Null),
                        ),
                    })),
                    (false, true) => {
                        let error = serde_json::from_value(
                            object.get("error").cloned().unwrap_or(Value::Null),
                        )
                        .map_err(|error| {
                            MockError::new(format!("invalid JSON-RPC error object: {error}"))
                        })?;
                        Ok(Self::Response(Response {
                            id,
                            outcome: ResponseOutcome::Error(error),
                        }))
                    }
                    _ => Err(MockError::new(
                        "response envelope must contain exactly one of result or error",
                    )),
                }
            }
        }
    }

    pub fn parse_line(line: &str) -> Result<Self> {
        let value: Value = serde_json::from_str(line)
            .map_err(|error| MockError::new(format!("invalid JSONL envelope: {error}")))?;
        Self::from_value(value)
    }

    pub fn id(&self) -> Option<&RequestId> {
        match self {
            Self::Request(request) => Some(&request.id),
            Self::Response(response) => Some(&response.id),
            Self::Notification(_) => None,
        }
    }

    pub fn method(&self) -> Option<&str> {
        match self {
            Self::Request(request) => Some(&request.method),
            Self::Notification(notification) => Some(&notification.method),
            Self::Response(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::HashSet;

    #[test]
    fn classifies_request_notification_and_client_response() {
        let request = Envelope::from_value(json!({
            "method": "item/commandExecution/requestApproval",
            "id": "approval-1",
            "params": {"itemId": "item-1"},
            "trace": {"spanId": "additive-envelope-metadata"}
        }))
        .unwrap();
        assert!(matches!(request, Envelope::Request(_)));

        let notification = Envelope::from_value(json!({
            "method": "future/notification",
            "params": {"newField": true}
        }))
        .unwrap();
        assert!(matches!(notification, Envelope::Notification(_)));

        let response = Envelope::from_value(json!({
            "id": "approval-1",
            "result": {"decision": "accept"}
        }))
        .unwrap();
        assert!(matches!(response, Envelope::Response(_)));
    }

    #[test]
    fn classifies_error_response_and_preserves_data() {
        let envelope = Envelope::from_value(json!({
            "id": 7,
            "error": {
                "code": -32001,
                "message": "Server overloaded; retry later.",
                "data": {"retryable": true}
            }
        }))
        .unwrap();
        let Envelope::Response(response) = envelope else {
            panic!("expected response");
        };
        let ResponseOutcome::Error(error) = response.outcome else {
            panic!("expected error");
        };
        assert_eq!(error.code, -32001);
        assert_eq!(error.data, Some(json!({"retryable": true})));
    }

    #[test]
    fn numeric_and_string_ids_are_distinct() {
        let numeric = RequestId::from_value(&json!(1)).unwrap();
        let string = RequestId::from_value(&json!("1")).unwrap();
        assert_ne!(numeric, string);
        let ids = HashSet::from([numeric, string]);
        assert_eq!(ids.len(), 2);
    }

    #[test]
    fn rejects_jsonrpc_member_and_ambiguous_envelopes() {
        let error = Envelope::from_value(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": {}
        }))
        .unwrap_err();
        assert!(error.to_string().contains("omit the jsonrpc"));

        assert!(Envelope::from_value(json!({"id": 1})).is_err());
        assert!(Envelope::from_value(json!({
            "method": "initialize",
            "id": 1,
            "result": {}
        }))
        .is_err());
    }

    #[test]
    fn wire_corpus_contains_all_envelope_kinds_without_jsonrpc() {
        let envelopes = include_str!("../fixtures/wire/envelopes.jsonl")
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(Envelope::parse_line)
            .collect::<Result<Vec<_>>>()
            .unwrap();

        assert_eq!(envelopes.len(), 6);
        assert!(envelopes
            .iter()
            .any(|value| matches!(value, Envelope::Request(_))));
        assert!(envelopes
            .iter()
            .any(|value| matches!(value, Envelope::Notification(_))));
        assert!(envelopes.iter().any(|value| matches!(
            value,
            Envelope::Response(Response {
                outcome: ResponseOutcome::Result(_),
                ..
            })
        )));
        assert!(envelopes.iter().any(|value| matches!(
            value,
            Envelope::Response(Response {
                outcome: ResponseOutcome::Error(_),
                ..
            })
        )));
    }
}
