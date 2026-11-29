//! Provider-qualified model value codec shared by app-core and the direct
//! Codex bridge.
//!
//! Canonical forms:
//! - `kodex-provider/<provider>/<model>`
//! - `kodex-provider/byok/<source-provider>/<model>`
//!
//! Legacy colon form:
//! - `kodex-provider:<provider>:<model>`

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelValueParts<'a> {
    Standard {
        provider: &'a str,
        model: &'a str,
    },
    Byok {
        source_provider: &'a str,
        model: &'a str,
    },
}

impl<'a> ModelValueParts<'a> {
    pub fn provider(self) -> &'a str {
        match self {
            Self::Standard { provider, .. } => provider,
            Self::Byok {
                source_provider, ..
            } => source_provider,
        }
    }

    pub fn model(self) -> &'a str {
        match self {
            Self::Standard { model, .. } | Self::Byok { model, .. } => model,
        }
    }

    pub fn is_byok(self) -> bool {
        matches!(self, Self::Byok { .. })
    }
}

/// Decode a provider-qualified model value. Malformed values (empty segments,
/// unknown prefixes) return `None` so callers preserve their existing value
/// instead of guessing a provider.
pub fn decode_model_value(value: &str) -> Option<ModelValueParts<'_>> {
    let value = value.trim();
    if let Some(rest) = value.strip_prefix("kodex-provider/") {
        let (provider, model) = rest.split_once('/')?;
        if provider.is_empty() || model.is_empty() {
            return None;
        }
        if provider == "byok" {
            let (source_provider, model) = model.split_once('/')?;
            if source_provider.is_empty() || model.is_empty() {
                return None;
            }
            return Some(ModelValueParts::Byok {
                source_provider,
                model,
            });
        }
        return Some(ModelValueParts::Standard { provider, model });
    }
    if let Some(rest) = value.strip_prefix("kodex-provider:") {
        let (provider, model) = rest.split_once(':')?;
        if provider.is_empty() || model.is_empty() {
            return None;
        }
        return Some(ModelValueParts::Standard { provider, model });
    }
    None
}

/// Decode only the model segment, preserving the legacy
/// `kodex-provider/byok/<model>` form whose provider cannot be recovered but
/// whose model still matches a bare UI choice.
pub fn model_from_model_value(value: &str) -> Option<&str> {
    if let Some(parts) = decode_model_value(value) {
        return Some(parts.model());
    }
    let value = value.trim();
    if let Some(rest) = value.strip_prefix("kodex-provider/") {
        let (provider, model) = rest.split_once('/')?;
        if provider == "byok" && !model.is_empty() {
            return Some(model);
        }
    }
    if let Some(rest) = value.strip_prefix("kodex-provider:") {
        return rest.split_once(':').map(|(_, model)| model);
    }
    None
}

/// Encode a provider-qualified model value. Already-qualified values are
/// preserved; callers decide whether the provider is a BYOK source.
pub fn encode_model_value(value: &str, provider: &str, byok_source: bool) -> String {
    let value = value.trim();
    if value.is_empty() || decode_model_value(value).is_some() {
        return value.to_string();
    }
    if byok_source {
        format!("kodex-provider/byok/{provider}/{value}")
    } else {
        format!("kodex-provider/{provider}/{value}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_standard_byok_and_legacy_colon_values() {
        assert_eq!(
            decode_model_value("kodex-provider/venus/gpt-5.1"),
            Some(ModelValueParts::Standard {
                provider: "venus",
                model: "gpt-5.1"
            })
        );
        assert_eq!(
            decode_model_value("kodex-provider/byok/deepseek/deepseek-chat"),
            Some(ModelValueParts::Byok {
                source_provider: "deepseek",
                model: "deepseek-chat"
            })
        );
        assert_eq!(
            decode_model_value("kodex-provider:custom:cline/sonnet"),
            Some(ModelValueParts::Standard {
                provider: "custom",
                model: "cline/sonnet"
            })
        );
    }

    #[test]
    fn malformed_values_are_rejected_without_guessing() {
        for value in [
            "kodex-provider/",
            "kodex-provider/byok/",
            "kodex-provider/byok/deepseek",
            "kodex-provider/byok//model",
            "kodex-provider:venus",
            "gpt-5.1",
        ] {
            assert_eq!(decode_model_value(value), None, "{value}");
        }
    }

    #[test]
    fn model_only_decoder_preserves_legacy_byok_without_source() {
        assert_eq!(
            model_from_model_value("kodex-provider/byok/lab-model"),
            Some("lab-model")
        );
        assert_eq!(model_from_model_value("kodex-provider/byok/"), None);
    }

    #[test]
    fn encodes_only_unqualified_values() {
        assert_eq!(
            encode_model_value("deepseek-chat", "deepseek", true),
            "kodex-provider/byok/deepseek/deepseek-chat"
        );
        assert_eq!(
            encode_model_value("deepseek-chat", "venus", false),
            "kodex-provider/venus/deepseek-chat"
        );
        assert_eq!(
            encode_model_value("kodex-provider/byok/deepseek/deepseek-chat", "venus", false),
            "kodex-provider/byok/deepseek/deepseek-chat"
        );
    }
}
