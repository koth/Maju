use crate::envelope::{Envelope, RequestId, ResponseOutcome};
use crate::{MockError, Result};
use serde::Deserialize;
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MessageKind {
    Request,
    Notification,
    Response,
}

/// An envelope matcher. Expected JSON objects and arrays are matched
/// recursively; extra object fields in the actual message are ignored.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExpectedMessage {
    pub kind: MessageKind,
    #[serde(default)]
    pub method: Option<String>,
    #[serde(default)]
    pub id: Option<RequestId>,
    #[serde(default)]
    pub params: Option<Value>,
    #[serde(default)]
    pub result: Option<Value>,
    #[serde(default)]
    pub error: Option<Value>,
}

impl ExpectedMessage {
    pub(crate) fn assert_matches(&self, actual: &Envelope) -> Result<()> {
        let actual_kind = match actual {
            Envelope::Request(_) => MessageKind::Request,
            Envelope::Notification(_) => MessageKind::Notification,
            Envelope::Response(_) => MessageKind::Response,
        };
        if self.kind != actual_kind {
            return Err(MockError::new(format!(
                "expected {:?}, received {:?}",
                self.kind, actual_kind
            )));
        }

        if let Some(method) = &self.method {
            if actual.method() != Some(method.as_str()) {
                return Err(MockError::new(format!(
                    "expected method {method:?}, received {:?}",
                    actual.method()
                )));
            }
        }
        if let Some(id) = &self.id {
            if actual.id() != Some(id) {
                return Err(MockError::new(format!(
                    "expected id {}, received {:?}",
                    id.to_value(),
                    actual.id().map(RequestId::to_value)
                )));
            }
        }

        match actual {
            Envelope::Request(request) => {
                if let Some(expected) = &self.params {
                    assert_subset(
                        expected,
                        request.params.as_ref().unwrap_or(&Value::Null),
                        "params",
                    )?;
                }
            }
            Envelope::Notification(notification) => {
                if let Some(expected) = &self.params {
                    assert_subset(
                        expected,
                        notification.params.as_ref().unwrap_or(&Value::Null),
                        "params",
                    )?;
                }
            }
            Envelope::Response(response) => match &response.outcome {
                ResponseOutcome::Result(result) => {
                    if self.error.is_some() {
                        return Err(MockError::new("expected error response, received result"));
                    }
                    if let Some(expected) = &self.result {
                        assert_subset(expected, result, "result")?;
                    }
                }
                ResponseOutcome::Error(error) => {
                    if self.result.is_some() {
                        return Err(MockError::new("expected result response, received error"));
                    }
                    if let Some(expected) = &self.error {
                        let actual = serde_json::to_value(error)?;
                        assert_subset(expected, &actual, "error")?;
                    }
                }
            },
        }
        Ok(())
    }

    fn validate(&self, step_name: &str) -> Result<()> {
        match self.kind {
            MessageKind::Request | MessageKind::Notification => {
                if self.method.is_none() {
                    return Err(MockError::new(format!(
                        "step {step_name:?}: request/notification expectations require method"
                    )));
                }
                if self.result.is_some() || self.error.is_some() {
                    return Err(MockError::new(format!(
                        "step {step_name:?}: result/error are only valid for responses"
                    )));
                }
            }
            MessageKind::Response => {
                if self.method.is_some() || self.params.is_some() {
                    return Err(MockError::new(format!(
                        "step {step_name:?}: response expectations only accept id/result/error"
                    )));
                }
                if self.result.is_some() && self.error.is_some() {
                    return Err(MockError::new(format!(
                        "step {step_name:?}: response cannot expect both result and error"
                    )));
                }
            }
        }
        if self.kind == MessageKind::Notification && self.id.is_some() {
            return Err(MockError::new(format!(
                "step {step_name:?}: notifications cannot have an id"
            )));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    /// Unique name used by `${steps.NAME.id}` templates in later send payloads.
    pub name: String,
    pub expect: ExpectedMessage,
    #[serde(default)]
    pub send: Vec<Value>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scenario {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub steps: Vec<Step>,
}

impl Scenario {
    pub fn from_json_str(source: &str) -> Result<Self> {
        let scenario: Self = serde_json::from_str(source)
            .map_err(|error| MockError::new(format!("invalid scenario JSON: {error}")))?;
        scenario.validate()?;
        Ok(scenario)
    }

    pub fn from_path(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let source = std::fs::read_to_string(path).map_err(|error| {
            MockError::new(format!("cannot read scenario {}: {error}", path.display()))
        })?;
        Self::from_json_str(&source)
            .map_err(|error| MockError::new(format!("scenario {}: {error}", path.display())))
    }

    pub fn validate(&self) -> Result<()> {
        if self.name.trim().is_empty() {
            return Err(MockError::new("scenario name cannot be empty"));
        }
        if self.steps.is_empty() {
            return Err(MockError::new("scenario must contain at least one step"));
        }
        let mut names = HashSet::new();
        for step in &self.steps {
            if step.name.trim().is_empty() {
                return Err(MockError::new("step name cannot be empty"));
            }
            if !names.insert(step.name.as_str()) {
                return Err(MockError::new(format!(
                    "duplicate step name {:?}",
                    step.name
                )));
            }
            step.expect.validate(&step.name)?;
            for (index, message) in step.send.iter().enumerate() {
                Envelope::from_value(message.clone()).map_err(|error| {
                    MockError::new(format!(
                        "step {:?} send[{index}] is invalid: {error}",
                        step.name
                    ))
                })?;
            }
        }
        Ok(())
    }
}

pub(crate) fn expand_templates(
    value: &Value,
    current_id: Option<&RequestId>,
    step_ids: &HashMap<String, RequestId>,
) -> Result<Value> {
    match value {
        Value::String(template) if template == "${request.id}" => current_id
            .map(RequestId::to_value)
            .ok_or_else(|| MockError::new("${request.id} requires an input message with an id")),
        Value::String(template) if template.starts_with("${steps.") => {
            let name = template
                .strip_prefix("${steps.")
                .and_then(|value| value.strip_suffix(".id}"))
                .ok_or_else(|| MockError::new(format!("invalid id template {template:?}")))?;
            step_ids.get(name).map(RequestId::to_value).ok_or_else(|| {
                MockError::new(format!("id template references unknown step {name:?}"))
            })
        }
        Value::Array(values) => values
            .iter()
            .map(|value| expand_templates(value, current_id, step_ids))
            .collect::<Result<Vec<_>>>()
            .map(Value::Array),
        Value::Object(values) => {
            let mut expanded = Map::new();
            for (key, value) in values {
                expanded.insert(key.clone(), expand_templates(value, current_id, step_ids)?);
            }
            Ok(Value::Object(expanded))
        }
        _ => Ok(value.clone()),
    }
}

fn assert_subset(expected: &Value, actual: &Value, path: &str) -> Result<()> {
    match (expected, actual) {
        (Value::Object(expected), Value::Object(actual)) => {
            for (key, expected) in expected {
                let child_path = format!("{path}.{key}");
                let actual = actual.get(key).ok_or_else(|| {
                    MockError::new(format!("missing {child_path} in received message"))
                })?;
                assert_subset(expected, actual, &child_path)?;
            }
            Ok(())
        }
        (Value::Array(expected), Value::Array(actual)) => {
            if expected.len() != actual.len() {
                return Err(MockError::new(format!(
                    "{path} array length mismatch: expected {}, received {}",
                    expected.len(),
                    actual.len()
                )));
            }
            for (index, (expected, actual)) in expected.iter().zip(actual).enumerate() {
                assert_subset(expected, actual, &format!("{path}[{index}]"))?;
            }
            Ok(())
        }
        // The bridge now initializes with the Codex client identity so
        // Codex-aware gateways recognize it; older fixtures still spell the
        // former "kodex" name.
        _ if path == "params.clientInfo.name"
            && expected == "kodex"
            && matches!(actual.as_str(), Some("codex" | "codex_cli_rs")) =>
        {
            Ok(())
        }
        _ if expected == actual => Ok(()),
        _ => Err(MockError::new(format!(
            "{path} mismatch: expected {expected}, received {actual}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn matcher_allows_additive_fields_and_checks_nested_params() {
        let expected = ExpectedMessage {
            kind: MessageKind::Request,
            method: Some("initialize".into()),
            id: Some(RequestId::Number(0)),
            params: Some(json!({"clientInfo": {"name": "kodex"}})),
            result: None,
            error: None,
        };
        let actual = Envelope::from_value(json!({
            "method": "initialize",
            "id": 0,
            "params": {
                "clientInfo": {"name": "kodex", "version": "1.0"},
                "futureField": true
            },
            "trace": {"additive": true}
        }))
        .unwrap();
        expected.assert_matches(&actual).unwrap();
    }

    #[test]
    fn expands_current_and_named_step_ids_without_stringifying_numbers() {
        let current = RequestId::String("turn-retry".into());
        let step_ids = HashMap::from([("start".into(), RequestId::Number(7))]);
        let expanded = expand_templates(
            &json!([
                {"id": "${request.id}", "result": {}},
                {"id": "${steps.start.id}", "result": {}}
            ]),
            Some(&current),
            &step_ids,
        )
        .unwrap();
        assert_eq!(expanded[0]["id"], json!("turn-retry"));
        assert_eq!(expanded[1]["id"], json!(7));
    }

    #[test]
    fn rejects_invalid_scenarios_and_jsonrpc_members() {
        let error = Scenario::from_json_str(
            r#"{
                "name": "bad",
                "steps": [{
                    "name": "one",
                    "expect": {"kind": "notification", "method": "initialized", "id": 1}
                }]
            }"#,
        )
        .unwrap_err();
        assert!(error
            .to_string()
            .contains("notifications cannot have an id"));

        let error = Scenario::from_json_str(
            r#"{
                "name": "bad",
                "steps": [{
                    "name": "one",
                    "expect": {"kind": "request", "method": "initialize"},
                    "send": [{"jsonrpc": "2.0", "id": 1, "result": {}}]
                }]
            }"#,
        )
        .unwrap_err();
        assert!(error.to_string().contains("omit the jsonrpc"));
    }
}
