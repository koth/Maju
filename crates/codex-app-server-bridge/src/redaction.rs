use serde_json::{Map, Value};

const MAX_LOG_PAYLOAD: usize = 8 * 1024;
const REDACTED: &str = "[redacted]";

/// Serialize a diagnostic payload while recursively removing credentials.
/// Keys are matched case-insensitively and token counters such as
/// `input_tokens`/`total_tokens` are deliberately preserved.
pub fn redact_payload(value: &Value) -> String {
    let redacted = redact_value(value);
    let mut text = serde_json::to_string(&redacted).unwrap_or_default();
    if text.len() > MAX_LOG_PAYLOAD {
        let mut end = MAX_LOG_PAYLOAD;
        while end > 0 && !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push_str("…[truncated]");
    }
    text
}

fn redact_value(value: &Value) -> Value {
    match value {
        Value::Object(object) => Value::Object(
            object
                .iter()
                .map(|(key, value)| {
                    if sensitive_key(key) {
                        (key.clone(), Value::String(REDACTED.into()))
                    } else {
                        (key.clone(), redact_value(value))
                    }
                })
                .collect::<Map<_, _>>(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(redact_value).collect()),
        other => other.clone(),
    }
}

fn sensitive_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    matches!(
        key.as_str(),
        "authorization"
            | "cookie"
            | "set-cookie"
            | "password"
            | "secret"
            | "credential"
            | "credentials"
            | "api_key"
            | "api-key"
            | "apikey"
            | "token"
            | "access_token"
            | "refresh_token"
            | "bearer_token"
    ) || key.ends_with("_token")
        || key.ends_with("_api_key")
        || key.ends_with("_secret")
        || key.ends_with("_password")
        || key.ends_with("_credential")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn recursively_redacts_credentials_without_hiding_token_counts() {
        let text = redact_payload(&json!({
            "headers": {"Authorization": "Bearer secret", "X-Trace": "ok"},
            "config": {"mcp_servers": {"x": {"env": {"API_KEY": "k", "SAFE": "v"}}}},
            "access_token": "abc",
            "usage": {"input_tokens": 12, "total_tokens": 20}
        }));
        assert!(!text.contains("Bearer secret"));
        assert!(!text.contains("\"abc\""));
        assert!(!text.contains("\"k\""));
        assert!(text.contains("X-Trace"));
        assert!(text.contains("input_tokens"));
        assert!(text.contains("total_tokens"));
    }

    #[test]
    fn truncates_oversized_log_payload_on_a_character_boundary() {
        let text = redact_payload(&json!({"message": "汉".repeat(MAX_LOG_PAYLOAD)}));
        assert!(text.ends_with("[truncated]"));
        assert!(text.len() <= MAX_LOG_PAYLOAD + 32);
    }
}
