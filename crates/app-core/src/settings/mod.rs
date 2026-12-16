use crate::AppPaths;
mod agent_cli;
mod lsp;
mod remote;

pub use agent_cli::{
    CODEX_BACKEND_ENV, CODEX_NPM_PACKAGE, DSH_NPM_PACKAGE, agent_env_for_command,
    agent_id_for_label, agent_label_for_command, agent_label_for_id,
    codex_app_server_config_for_agent, codex_app_server_config_for_launch,
    codex_app_server_config_for_local_launch, codex_app_server_config_for_remote_launch,
    codex_app_server_enabled_for_agent, codex_binary_in_npm_prefix, codex_npm_binary_path,
    codex_on_path, command_for_agent, command_for_agent_label, command_for_agent_label_with_paths,
    command_for_agent_with_paths, default_agent_for_new_work, detect_agent,
    detect_agent_with_paths, dsh_version_info, ensure_agent_ready_for_command,
    install_codex_from_npm, is_builtin_codex_command, is_claude_agent_acp_command,
    is_codex_acp_command, is_deepseek_harness_agent, is_deepseek_harness_command,
    remote_agent_env_for_command, remote_codex_home, remote_codex_proxy_config,
    remote_linux_command_for_agent, remote_linux_command_for_agent_label,
    resolve_agent_command_with_settings, search_paths,
};

use agent_cli::{agent_statuses, binary_name};

pub use lsp::{
    DEFAULT_LSP_SERVERS, DefaultLspServerDefinition, EffectiveLspServerConfig,
    all_effective_lsp_servers, effective_lsp_server, reset_lsp_server_config,
    save_lsp_server_config,
};

pub use remote::{
    remote_clear_provider_configuration, remote_lsp_settings_snapshot, remote_probe_lsp_server,
    remote_reset_lsp_server_config, remote_reset_provider_models,
    remote_save_agent_provider_secret, remote_save_lsp_server_config, remote_save_provider_models,
    remote_save_provider_models_with_model_list_url, remote_select_agent,
    remote_select_agent_provider_profile, remote_select_claude_fast_model, remote_select_theme,
    remote_settings_snapshot,
};

#[cfg(test)]
use remote::{
    remote_select_agent_with_runner, remote_settings_snapshot_with_runner,
    remote_update_settings_with_runner,
};

use anyhow::{Context, Result, anyhow};
use dsh_bridge::{
    DshDefaultModel, DshModelEntry, DshProviderRoute, DshSettingsConfig, key_env_for_provider,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;
use toml_edit::{DocumentMut, Item, Table, value};
use workspace_model::{
    AgentCliId, AgentModelOption, AgentProviderFamily, AgentProviderProfile,
    AgentProviderProxyKind, AgentSettingsSnapshot, AppSettings, AppTheme, ClaudeProviderSettings,
    ClaudeProviderSettingsStatus, CodexAcpSettingsStatus, CodexConnectionMode,
    CommitAssistantSettingsStatus, CustomProviderInput, CustomProviderProtocol,
    ImageGenerateProtocol, ImageGenerateSettings, ImageSettings, ImageSettingsStatus,
    SessionTitleSettingsStatus, WebToolsSettings, WebToolsSettingsStatus,
};

const SETTINGS_FILE: &str = "settings.json";
const PROVIDER_SECRETS_FILE: &str = "provider-secrets.json";
const PROVIDER_MODELS_FILE: &str = "provider-models.json";
const PROVIDER_MODELS_VERSION: u32 = 2;
const WEB_TOOLS_PROVIDER_BRAVE: &str = "brave";
const WEB_TOOLS_PROVIDER_TAVILY: &str = "tavily";
const WEB_TOOLS_BRAVE_SECRET_KEY: &str = "web-tools:brave";
const WEB_TOOLS_TAVILY_SECRET_KEY: &str = "web-tools:tavily";
const KODEX_MODEL_PROVIDER_MAP_ENV: &str = "KODEX_MODEL_PROVIDER_MAP";
const CODEX_CONFIG_FILE: &str = "config.toml";
const CODEX_HOME_ENV: &str = "CODEX_HOME";
const CODEX_DEFAULT_PROVIDER_ID: &str = "default";
const BYOK_PROVIDER_ID: &str = "byok";
const BYOK_PROVIDER_NAME: &str = "BYOK";
const BYOK_API_KEY_ENV: &str = "BYOK_API_KEY";
const CODEBUDDY_PROVIDER_ID: &str = "codebuddy";
const CODEBUDDY_PROVIDER_NAME: &str = "CodeBuddy";
const CODEBUDDY_DEFAULT_PORT: u16 = 17856;
const CODEBUDDY_SECRET_KEY: &str = "codebuddy:proxy-api-key";
const CODEBUDDY_INTERNET_ENV_KEY: &str = "codebuddy:internet-env";
const CODEBUDDY_DEBUG_KEY: &str = "codebuddy:debug";

/// Derive the codebuddy proxy model-list URL from a port.
fn codebuddy_model_list_url(port: u16) -> String {
    format!("http://127.0.0.1:{port}/v1/models")
}

/// Read the persisted codebuddy proxy port (defaults to `CODEBUDDY_DEFAULT_PORT`).
pub fn codebuddy_port(paths: &AppPaths) -> u16 {
    provider_catalog_entry(paths, CODEBUDDY_PROVIDER_ID)
        .and_then(|entry| entry.port)
        .unwrap_or(CODEBUDDY_DEFAULT_PORT)
}

/// Read the persisted codebuddy proxy API key.
pub fn codebuddy_secret(paths: &AppPaths) -> Option<String> {
    let mut secrets = load_provider_secrets(paths);
    secrets
        .remove(CODEBUDDY_SECRET_KEY)
        .filter(|s| !s.trim().is_empty())
}

/// Default model for the codebuddy provider (from the catalog definition).
pub fn codebuddy_default_model(_paths: &AppPaths) -> String {
    "claude-sonnet-5".to_string()
}

/// Read the persisted codebuddy internet environment (`internal` | `ioa`).
/// Defaults to `internal` when unset.
pub fn codebuddy_internet_environment(paths: &AppPaths) -> String {
    let secrets = load_provider_secrets(paths);
    match secrets
        .get(CODEBUDDY_INTERNET_ENV_KEY)
        .map(|v| v.trim().to_string())
    {
        Some(v) if v == "ioa" => "ioa".to_string(),
        _ => "internal".to_string(),
    }
}

/// Read the persisted codebuddy proxy debug flag. Historically this toggled
/// file-append logging to `~/.kodex/logs/codebuddy-proxy.log`; logging is now
/// routed through `tracing` (target `codebuddy_proxy`) and controlled by the
/// subscriber's `EnvFilter` (e.g. `RUST_LOG=codebuddy_proxy=debug`). The flag
/// is kept for settings-page display but no longer gates log output.
pub fn codebuddy_debug(paths: &AppPaths) -> bool {
    let secrets = load_provider_secrets(paths);
    matches!(
        secrets.get(CODEBUDDY_DEBUG_KEY).map(|v| v.trim().to_ascii_lowercase()),
        Some(v) if v == "true" || v == "1" || v == "yes" || v == "on"
    )
}

/// Look up a raw catalog entry by provider id (no normalization side effects).
fn provider_catalog_entry(paths: &AppPaths, provider: &str) -> Option<ProviderModelsEntry> {
    let provider = normalize_codex_provider(provider).ok()?;
    load_provider_models_catalog(paths)
        .providers
        .get(&provider)
        .cloned()
}
const CUSTOM_PROVIDER_ID: &str = "custom";
const CUSTOM_PROVIDER_NAME: &str = "Custom Provider";
const CUSTOM_PROVIDER_API_KEY_ENV: &str = "CUSTOM_PROVIDER_API_KEY";
// Providers that expose a user-editable model list (BYOK "source" providers).
// The user's hand-entered model list in `provider-models.json` flows through
// `effective_catalog_models_for_provider` and surfaces in the model config
// control.
const BYOK_SOURCE_PROVIDER_IDS: &[&str] = &[
    TIMIAI_PROVIDER_ID,
    COMMANDCODE_PROVIDER_ID,
    DEEPSEEK_PROVIDER_ID,
    KIMI_PROVIDER_ID,
    MIMO_PROVIDER_ID,
];
const CODEX_PROXY_WIRE_API: &str = "responses";
const COMMANDCODE_PROVIDER_ID: &str = "commandcode";
const COMMANDCODE_PROVIDER_NAME: &str = "CommandCode";
const COMMANDCODE_MODEL: &str = "claude-sonnet-4-6";
const COMMANDCODE_API_KEY_ENV: &str = "COMMANDCODE_API_KEY";
const COMMANDCODE_BASE_URL: &str = "https://api.commandcode.ai/provider/v1";
const DEEPSEEK_MODEL: &str = "deepseek-v4-pro";
const DEEPSEEK_PROVIDER_ID: &str = "deepseek";
const DEEPSEEK_PROVIDER_NAME: &str = "DeepSeek";
const DEEPSEEK_API_KEY_ENV: &str = "DEEPSEEK_API_KEY";
const DEEPSEEK_UPSTREAM_HELP_URL: &str = "https://api.deepseek.com/v1/chat/completions";
const KIMI_PROVIDER_ID: &str = "kimi_code";
const KIMI_PROVIDER_NAME: &str = "Kimi Code";
const KIMI_MODEL: &str = "kimi-for-coding";
const KIMI_API_KEY_ENV: &str = "KIMI_CODE_API_KEY";
const KIMI_CODE_OPENAI_BASE_URL: &str = "https://api.kimi.com/coding/v1";
const KIMI_CODE_ANTHROPIC_BASE_URL: &str = "https://api.kimi.com/coding/";
const MIMO_PROVIDER_ID: &str = "xiaomi_mimo";
const MIMO_PROVIDER_NAME: &str = "Xiaomi Token Plan";
const MIMO_MODEL: &str = "MiMo-V2.5-Pro";
const MIMO_API_KEY_ENV: &str = "XIAOMI_MIMO_API_KEY";
const MIMO_OPENAI_BASE_URL: &str = "https://token-plan-cn.xiaomimimo.com/v1";
const MIMO_ANTHROPIC_BASE_URL: &str = "https://token-plan-cn.xiaomimimo.com/anthropic";
const TIMIAI_PROVIDER_ID: &str = "timiai";
const TIMIAI_PROVIDER_NAME: &str = "TimiAI";
const TIMIAI_API_KEY_ENV: &str = "TIMIAI_API_KEY";
const TIMIAI_BASE_URL: &str = "http://api.timiai.woa.com/ai_api_manage/llmproxy";
const TIMIAI_CODEX_MODEL: &str = "gpt-5.5";
const TIMIAI_CLAUDE_MODEL: &str = "claude-opus-4.8";
const TIMIAI_CATALOG_MODELS: &[&str] = &[
    "glm-5.2",
    "gpt-5.5",
    "gpt-5.4",
    "claude-opus-4.8",
    "claude-opus-4.7",
    "claude-opus-4.6",
    "claude-sonnet-4.6",
    "gemini-3.5-flash",
];
const CLAUDE_FAST_MODEL_ALIASES: &[&str] =
    &["haiku", "claude-haiku-4-5", "claude-haiku-4-5-20251001"];
const DEFAULT_MODEL_CONTEXT_WINDOW: i64 = 200_000;
const DEFAULT_MODEL_MAX_OUTPUT_TOKENS: i64 = 128_000;
const KIMI_MODEL_CONTEXT_WINDOW: i64 = 262_144;
const KIMI_MODEL_MAX_OUTPUT_TOKENS: i64 = 32_768;
const MIMO_MODEL_CONTEXT_WINDOW: i64 = 1_000_000;
const MIMO_MODEL_MAX_OUTPUT_TOKENS: i64 = 128_000;
const CODEX_AUTH_METHOD_API_KEY: &str = "apikey";
const CODEX_REASONING_EFFORT_NONE: &str = "none";
const PROVIDER_MODEL_ID_PREFIX: &str = "kodex-provider/";

const DEEPSEEK_CATALOG_MODELS: &[&str] = &["deepseek-v4-pro", "deepseek-v4-flash"];
const COMMANDCODE_CATALOG_MODELS: &[&str] = &[
    "claude-sonnet-4-6",
    "claude-opus-4-8",
    "claude-opus-4-7",
    "claude-haiku-4-5-20251001",
    "gpt-5.5",
    "gpt-5.4",
    "gpt-5.3-codex",
    "gpt-5.4-mini",
    "Qwen/Qwen3.7-Max-Free",
    "moonshotai/Kimi-K2.6",
    "moonshotai/Kimi-K2.5",
    "zai-org/GLM-5.2",
    "zai-org/GLM-5.1",
    "zai-org/GLM-5",
    "MiniMaxAI/MiniMax-M3",
    "MiniMaxAI/MiniMax-M2.7",
    "MiniMaxAI/MiniMax-M2.5",
    "deepseek/deepseek-v4-pro",
    "deepseek/deepseek-v4-flash",
    "Qwen/Qwen3.6-Max-Preview",
    "Qwen/Qwen3.6-Plus",
    "Qwen/Qwen3.7-Max",
    "stepfun/Step-3.7-Flash",
    "stepfun/Step-3.5-Flash",
    "xiaomi/mimo-v2.5-pro",
    "xiaomi/mimo-v2.5",
    "google/gemini-3.5-flash",
    "google/gemini-3.1-flash-lite",
];
const COMMANDCODE_MODEL_CONTEXT_WINDOWS: &[(&str, i64)] = &[
    ("claude-sonnet-4-6", 1_000_000),
    ("claude-opus-4-8", 1_000_000),
    ("claude-opus-4-7", 1_000_000),
    ("claude-haiku-4-5-20251001", 200_000),
    ("gpt-5.5", 200_000),
    ("gpt-5.4", 400_000),
    ("gpt-5.3-codex", 400_000),
    ("gpt-5.4-mini", 400_000),
    ("Qwen/Qwen3.7-Max-Free", 1_000_000),
    ("moonshotai/Kimi-K2.6", 256_000),
    ("moonshotai/Kimi-K2.5", 256_000),
    ("zai-org/GLM-5.2", 1_000_000),
    ("zai-org/GLM-5.1", 200_000),
    ("zai-org/GLM-5", 200_000),
    ("MiniMaxAI/MiniMax-M3", 1_000_000),
    ("MiniMaxAI/MiniMax-M2.7", 204_800),
    ("MiniMaxAI/MiniMax-M2.5", 204_800),
    ("deepseek/deepseek-v4-pro", 1_000_000),
    ("deepseek/deepseek-v4-flash", 1_000_000),
    ("Qwen/Qwen3.6-Max-Preview", 256_000),
    ("Qwen/Qwen3.6-Plus", 1_000_000),
    ("Qwen/Qwen3.7-Max", 1_000_000),
    ("stepfun/Step-3.7-Flash", 256_000),
    ("stepfun/Step-3.5-Flash", 1_000_000),
    ("xiaomi/mimo-v2.5-pro", 1_000_000),
    ("xiaomi/mimo-v2.5", 1_000_000),
    ("google/gemini-3.5-flash", 1_000_000),
    ("google/gemini-3.1-flash-lite", 1_000_000),
];
const COMMANDCODE_MODEL_MAX_OUTPUT_TOKENS: &[(&str, i64)] = &[
    ("Qwen/Qwen3.7-Max-Free", 65_536),
    ("MiniMaxAI/MiniMax-M3", 128_000),
    ("MiniMaxAI/MiniMax-M2.7", 128_000),
    ("MiniMaxAI/MiniMax-M2.5", 128_000),
    ("Qwen/Qwen3.6-Max-Preview", 65_536),
    ("Qwen/Qwen3.6-Plus", 65_536),
    ("Qwen/Qwen3.7-Max", 65_536),
];
const KIMI_CATALOG_MODELS: &[&str] = &[KIMI_MODEL];
const MIMO_CATALOG_MODELS: &[&str] = &["MiMo-V2.5-Pro", "MiMo-V2.5"];
const TIMIAI_MODEL_SLUG_MAP: &[(&str, &str)] = &[
    ("glm-5.2", "glm-5.2"),
    ("gpt-5.2", "gpt-5.2"),
    ("gpt-5.3", "gpt-5.3"),
    ("gpt-5.4", "gpt-5.4"),
    ("gpt-5.5", "gpt-5.5"),
    ("claude-opus-4.5", "claude-opus-4-5-20251101"),
    ("claude-sonnet-4.5", "claude-4-5-sonnet-20250929"),
    ("claude-opus-4.6", "claude-opus-4-6"),
    ("claude-sonnet-4.6", "claude-sonnet-4-6"),
    ("claude-opus-4.7", "claude-opus-4-7"),
    ("claude-opus-4.8", "claude-opus-4-8"),
];

const MIMO_MODEL_SLUG_MAP: &[(&str, &str)] = &[
    ("MiMo-V2.5-Pro", "mimo-v2.5-pro"),
    ("MiMo-V2.5", "mimo-v2.5"),
];

const MODEL_CONTEXT_WINDOWS: &[(&str, i64)] = &[
    ("gpt-5.3-codex", 200_000),
    ("gpt-5.2-codex", 200_000),
    ("gpt-5.1-codex-max", 1_000_000),
    ("gpt-5.1-codex-mini", 128_000),
    ("glm-5.2", 1_000_000),
    ("gpt-5.2", 400_000),
    ("gpt-5.3", 128_000),
    ("gpt-5.4", 1_050_000),
    ("gpt-5.5", 1_050_000),
    ("claude-opus-4.5", 200_000),
    ("claude-sonnet-4.5", 200_000),
    ("claude-opus-4.6", 1_000_000),
    ("claude-sonnet-4.6", 1_000_000),
    ("claude-opus-4.7", 1_000_000),
    ("claude-opus-4.8", 1_000_000),
    ("gemini-3.5-flash", 1_000_000),
    ("deepseek-v4-pro", 1_000_000),
    ("deepseek-v4-flash", 1_000_000),
    (KIMI_MODEL, KIMI_MODEL_CONTEXT_WINDOW),
    ("MiMo-V2.5-Pro", MIMO_MODEL_CONTEXT_WINDOW),
    ("MiMo-V2.5", MIMO_MODEL_CONTEXT_WINDOW),
];

const MODEL_MAX_OUTPUT_TOKENS: &[(&str, i64)] = &[
    ("gpt-5.3-codex", 128_000),
    ("gpt-5.2-codex", 128_000),
    ("gpt-5.1-codex-max", 128_000),
    ("gpt-5.1-codex-mini", 64_000),
    ("gpt-5.2", 128_000),
    ("gpt-5.3", 16_384),
    ("gpt-5.4", 128_000),
    ("gpt-5.5", 128_000),
    ("claude-opus-4.5", 64_000),
    ("claude-sonnet-4.5", 64_000),
    ("claude-opus-4.6", 128_000),
    ("claude-sonnet-4.6", 64_000),
    ("claude-opus-4.7", 128_000),
    ("claude-opus-4.8", 128_000),
    ("gemini-3.5-flash", 128_000),
    ("deepseek-v4-pro", 384_000),
    ("deepseek-v4-flash", 384_000),
    (KIMI_MODEL, KIMI_MODEL_MAX_OUTPUT_TOKENS),
    ("MiMo-V2.5-Pro", MIMO_MODEL_MAX_OUTPUT_TOKENS),
    ("MiMo-V2.5", MIMO_MODEL_MAX_OUTPUT_TOKENS),
];
const CODEX_ACP_BASE_INSTRUCTIONS: &str = r#"You are a coding agent. You and the user share one workspace, and your job is to collaborate with them until their goal is genuinely handled.

Use the available tools to inspect files, run commands, and edit the workspace when the request calls for action. Do not merely say that you will inspect or change something; perform the needed tool calls and then report the result.

When editing files, creating files, or deleting files, you MUST use the apply_patch tool. Do not use shell commands to modify the filesystem. Shell commands may only be used for reading, searching, building, testing, formatting, or inspecting files. Never use shell redirection, rm, mv, cp, sed -i, perl -pi, tee, truncate, or scripts to create, edit, move, or delete repository files.

When you need repository context, read the relevant files first. Keep responses concise, concrete, and grounded in what you actually observed or changed."#;

#[derive(Debug, Clone, Copy)]
struct ProviderProfileDefinition {
    family: AgentProviderFamily,
    id: &'static str,
    label: &'static str,
    proxy_kind: AgentProviderProxyKind,
    base_url: Option<&'static str>,
    default_model: Option<&'static str>,
    models: &'static [&'static str],
    credential_label: Option<&'static str>,
    requires_credential: bool,
    help_text: &'static str,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ProviderModelsCatalog {
    version: u32,
    #[serde(default)]
    providers: BTreeMap<String, ProviderModelsEntry>,
    #[serde(default)]
    hidden_providers: BTreeSet<String>,
}

impl Default for ProviderModelsCatalog {
    fn default() -> Self {
        Self {
            version: PROVIDER_MODELS_VERSION,
            providers: BTreeMap::new(),
            hidden_providers: BTreeSet::new(),
        }
    }
}

/// v1 on-disk shape: `models` was a flat `Vec<String>`. The deserializer still
/// accepts this legacy form for backward compatibility, but the in-memory
/// representation is always the v2 rich-entry list. Writes always land as v2.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct LegacyProviderModelsEntry {
    #[serde(default)]
    models: Vec<String>,
    #[serde(default)]
    model_list_url: Option<String>,
    #[serde(default)]
    custom: bool,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    base_url: Option<String>,
    #[serde(default)]
    protocol: Option<CustomProviderProtocol>,
    #[serde(default)]
    port: Option<u16>,
}

impl From<LegacyProviderModelsEntry> for ProviderModelsEntry {
    fn from(legacy: LegacyProviderModelsEntry) -> Self {
        ProviderModelsEntry {
            models: legacy
                .models
                .into_iter()
                .map(workspace_model::ModelCatalogEntry::from_slug)
                .collect(),
            model_list_url: legacy.model_list_url,
            custom: legacy.custom,
            label: legacy.label,
            base_url: legacy.base_url,
            protocol: legacy.protocol,
            port: legacy.port,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct ProviderModelsEntry {
    #[serde(default)]
    models: Vec<workspace_model::ModelCatalogEntry>,
    #[serde(default)]
    model_list_url: Option<String>,
    #[serde(default)]
    custom: bool,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    base_url: Option<String>,
    #[serde(default)]
    protocol: Option<CustomProviderProtocol>,
    #[serde(default)]
    port: Option<u16>,
}

fn is_custom_provider_id(provider: &str) -> bool {
    let provider = provider.trim().to_ascii_lowercase();
    provider == CUSTOM_PROVIDER_ID || provider.starts_with("custom_")
}

fn custom_provider_id_base(label: &str) -> String {
    let mut slug = String::new();
    for ch in label.trim().to_ascii_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch);
        } else if !slug.ends_with('_') {
            slug.push('_');
        }
    }
    let slug = slug.trim_matches('_');
    if slug.is_empty() {
        "custom_provider".to_string()
    } else {
        format!("custom_{slug}")
    }
}

fn unique_custom_provider_id(
    catalog: &ProviderModelsCatalog,
    label: &str,
    existing_provider_id: Option<&str>,
) -> String {
    if let Some(provider_id) = existing_provider_id
        .map(str::trim)
        .filter(|provider_id| !provider_id.is_empty())
    {
        return provider_id.to_ascii_lowercase();
    }

    let base = custom_provider_id_base(label);
    if !catalog.providers.contains_key(&base) {
        return base;
    }

    for index in 2.. {
        let candidate = format!("{base}_{index}");
        if !catalog.providers.contains_key(&candidate) {
            return candidate;
        }
    }
    unreachable!("custom provider id suffix search is unbounded")
}

fn custom_provider_env_key(provider: &str) -> String {
    let provider = provider.trim();
    if provider == CUSTOM_PROVIDER_ID {
        return CUSTOM_PROVIDER_API_KEY_ENV.to_string();
    }
    let suffix = provider.strip_prefix("custom_").unwrap_or("provider");
    let mut normalized = String::new();
    for ch in suffix.chars() {
        if ch.is_ascii_alphanumeric() {
            normalized.push(ch.to_ascii_uppercase());
        } else if !normalized.ends_with('_') {
            normalized.push('_');
        }
    }
    let normalized = normalized.trim_matches('_');
    if normalized.is_empty() {
        CUSTOM_PROVIDER_API_KEY_ENV.to_string()
    } else {
        format!("CUSTOM_PROVIDER_{normalized}_API_KEY")
    }
}

const CODEX_PROVIDER_PROFILES: &[ProviderProfileDefinition] = &[
    ProviderProfileDefinition {
        family: AgentProviderFamily::Codex,
        id: TIMIAI_PROVIDER_ID,
        label: TIMIAI_PROVIDER_NAME,
        proxy_kind: AgentProviderProxyKind::Responses,
        base_url: Some(TIMIAI_BASE_URL),
        default_model: Some(TIMIAI_CODEX_MODEL),
        models: TIMIAI_CATALOG_MODELS,
        credential_label: Some("TimiAI key"),
        requires_credential: true,
        help_text: "通过本机 Codex API Proxy 转发到 TimiAI Responses API，Codex / Claude 共用同一个 key。",
    },
    ProviderProfileDefinition {
        family: AgentProviderFamily::Codex,
        id: COMMANDCODE_PROVIDER_ID,
        label: COMMANDCODE_PROVIDER_NAME,
        proxy_kind: AgentProviderProxyKind::CompletionToResponses,
        base_url: Some(COMMANDCODE_BASE_URL),
        default_model: Some(COMMANDCODE_MODEL),
        models: COMMANDCODE_CATALOG_MODELS,
        credential_label: Some("CommandCode API key"),
        requires_credential: true,
        help_text: "通过本机 Codex API Proxy 将 Responses 请求转为 CommandCode chat completions。",
    },
    ProviderProfileDefinition {
        family: AgentProviderFamily::Codex,
        id: BYOK_PROVIDER_ID,
        label: BYOK_PROVIDER_NAME,
        proxy_kind: AgentProviderProxyKind::CompletionToResponses,
        base_url: None,
        default_model: None,
        models: &[],
        credential_label: None,
        requires_credential: false,
        help_text: "用户自带 Key 的共享模型池，通过本机 proxy 按模型路由。",
    },
    ProviderProfileDefinition {
        family: AgentProviderFamily::Codex,
        id: CUSTOM_PROVIDER_ID,
        label: CUSTOM_PROVIDER_NAME,
        proxy_kind: AgentProviderProxyKind::CompletionToResponses,
        base_url: None,
        default_model: None,
        models: &[],
        credential_label: Some("API key"),
        requires_credential: true,
        help_text: "自定义 BYOK provider，可配置 endpoint 与协议类型。",
    },
    ProviderProfileDefinition {
        family: AgentProviderFamily::Codex,
        id: DEEPSEEK_PROVIDER_ID,
        label: "DeepSeek",
        proxy_kind: AgentProviderProxyKind::CompletionToResponses,
        base_url: Some(DEEPSEEK_UPSTREAM_HELP_URL),
        default_model: Some(DEEPSEEK_MODEL),
        models: DEEPSEEK_CATALOG_MODELS,
        credential_label: Some("DeepSeek API key"),
        requires_credential: true,
        help_text: "通过本机 Codex API Proxy 将 Responses 请求转为 DeepSeek chat completions。",
    },
    ProviderProfileDefinition {
        family: AgentProviderFamily::Codex,
        id: KIMI_PROVIDER_ID,
        label: "Kimi Code",
        proxy_kind: AgentProviderProxyKind::CompletionToResponses,
        base_url: Some(KIMI_CODE_OPENAI_BASE_URL),
        default_model: Some(KIMI_MODEL),
        models: KIMI_CATALOG_MODELS,
        credential_label: Some("Kimi API key"),
        requires_credential: true,
        help_text: "通过本机 Codex API Proxy 将 Responses 请求转为 Kimi Code Anthropic Messages。",
    },
    ProviderProfileDefinition {
        family: AgentProviderFamily::Codex,
        id: MIMO_PROVIDER_ID,
        label: MIMO_PROVIDER_NAME,
        proxy_kind: AgentProviderProxyKind::CompletionToResponses,
        base_url: Some(MIMO_OPENAI_BASE_URL),
        default_model: Some(MIMO_MODEL),
        models: MIMO_CATALOG_MODELS,
        credential_label: Some("Xiaomi Token Plan API key"),
        requires_credential: true,
        help_text: "通过本机 Codex API Proxy 将 Responses 请求转为 Xiaomi Token Plan chat completions。",
    },
];

const CLAUDE_PROVIDER_PROFILES: &[ProviderProfileDefinition] = &[
    ProviderProfileDefinition {
        family: AgentProviderFamily::Claude,
        id: TIMIAI_PROVIDER_ID,
        label: TIMIAI_PROVIDER_NAME,
        proxy_kind: AgentProviderProxyKind::ClaudeNative,
        base_url: Some(TIMIAI_BASE_URL),
        default_model: Some(TIMIAI_CLAUDE_MODEL),
        models: TIMIAI_CATALOG_MODELS,
        credential_label: Some("TimiAI key"),
        requires_credential: true,
        help_text: "通过本机 proxy 转发到 TimiAI Anthropic Messages API，Codex / Claude 共用同一个 key。",
    },
    ProviderProfileDefinition {
        family: AgentProviderFamily::Claude,
        id: COMMANDCODE_PROVIDER_ID,
        label: COMMANDCODE_PROVIDER_NAME,
        proxy_kind: AgentProviderProxyKind::ClaudeNative,
        base_url: Some(COMMANDCODE_BASE_URL),
        default_model: Some(COMMANDCODE_MODEL),
        models: COMMANDCODE_CATALOG_MODELS,
        credential_label: Some("CommandCode API key"),
        requires_credential: true,
        help_text: "通过本机 proxy 转发到 CommandCode Anthropic-compatible Messages API。",
    },
    ProviderProfileDefinition {
        family: AgentProviderFamily::Claude,
        id: BYOK_PROVIDER_ID,
        label: BYOK_PROVIDER_NAME,
        proxy_kind: AgentProviderProxyKind::ClaudeNative,
        base_url: None,
        default_model: None,
        models: &[],
        credential_label: None,
        requires_credential: false,
        help_text: "用户自带 Key 的共享模型池，通过本机 proxy 按模型路由。",
    },
    ProviderProfileDefinition {
        family: AgentProviderFamily::Claude,
        id: CUSTOM_PROVIDER_ID,
        label: CUSTOM_PROVIDER_NAME,
        proxy_kind: AgentProviderProxyKind::ClaudeNative,
        base_url: None,
        default_model: None,
        models: &[],
        credential_label: Some("API key"),
        requires_credential: true,
        help_text: "自定义 BYOK provider，可配置 endpoint 与协议类型。",
    },
    ProviderProfileDefinition {
        family: AgentProviderFamily::Claude,
        id: DEEPSEEK_PROVIDER_ID,
        label: "DeepSeek",
        proxy_kind: AgentProviderProxyKind::CompletionToClaude,
        base_url: Some(DEEPSEEK_UPSTREAM_HELP_URL),
        default_model: Some(DEEPSEEK_MODEL),
        models: DEEPSEEK_CATALOG_MODELS,
        credential_label: Some("DeepSeek API key"),
        requires_credential: true,
        help_text: "通过 completion-to-Claude 代理对接 DeepSeek。",
    },
    ProviderProfileDefinition {
        family: AgentProviderFamily::Claude,
        id: KIMI_PROVIDER_ID,
        label: "Kimi Code",
        proxy_kind: AgentProviderProxyKind::ClaudeNative,
        base_url: Some(KIMI_CODE_ANTHROPIC_BASE_URL),
        default_model: Some(KIMI_MODEL),
        models: KIMI_CATALOG_MODELS,
        credential_label: Some("Kimi API key"),
        requires_credential: true,
        help_text: "通过 Kimi Code Anthropic-compatible Messages API 对接 Claude Agent ACP。",
    },
    ProviderProfileDefinition {
        family: AgentProviderFamily::Claude,
        id: MIMO_PROVIDER_ID,
        label: MIMO_PROVIDER_NAME,
        proxy_kind: AgentProviderProxyKind::ClaudeNative,
        base_url: Some(MIMO_ANTHROPIC_BASE_URL),
        default_model: Some(MIMO_MODEL),
        models: MIMO_CATALOG_MODELS,
        credential_label: Some("Xiaomi Token Plan API key"),
        requires_credential: true,
        help_text: "通过 Xiaomi Token Plan Anthropic-compatible Messages API 对接 Claude Agent ACP。",
    },
];

fn default_settings() -> AppSettings {
    AppSettings {
        selected_agent: AgentCliId::CodexAcp,
        acp_port: 0,
        theme: AppTheme::Graphite,
        lsp_servers: BTreeMap::new(),
        codex_connection_mode: CodexConnectionMode::Managed,
        selected_codex_provider_profile_id: None,
        selected_claude_provider_profile_id: Some(BYOK_PROVIDER_ID.to_string()),
        claude: ClaudeProviderSettings::default(),
        web_tools: WebToolsSettings::default(),
        browser: workspace_model::BrowserSettings::default(),
        computer_use: workspace_model::ComputerUseSettings::default(),
        image: workspace_model::ImageSettings::default(),
        commit_assistant: workspace_model::CommitAssistantSettings::default(),
        dsh_default_preset: None,
        session_title: workspace_model::SessionTitleSettings::default(),
    }
}

#[cfg(test)]
fn default_claude_available_models() -> Vec<String> {
    ["claude-opus-4-7[1m]", "claude-opus-4-6[1m]"]
        .iter()
        .map(|model| (*model).to_string())
        .collect()
}

pub fn load_app_settings(paths: &AppPaths) -> AppSettings {
    let path = settings_path(paths);
    let mut settings = std::fs::read_to_string(&path)
        .ok()
        .and_then(|content| serde_json::from_str(&content).ok())
        .unwrap_or_else(default_settings);
    let migrated = migrate_app_settings(paths, &mut settings);
    if migrated && path.exists() {
        let _ = save_app_settings(paths, &settings);
    }
    settings
}

pub fn save_app_settings(paths: &AppPaths, settings: &AppSettings) -> Result<()> {
    let dir = paths.config_dir();
    std::fs::create_dir_all(&dir)
        .with_context(|| format!("failed to create config directory {}", dir.display()))?;
    let path = settings_path(paths);
    let content = serde_json::to_string_pretty(settings)?;
    std::fs::write(&path, content)
        .with_context(|| format!("failed to write app settings {}", path.display()))
}

fn migrate_app_settings(paths: &AppPaths, settings: &mut AppSettings) -> bool {
    let mut changed = false;

    if settings.selected_agent == AgentCliId::Goose {
        settings.selected_agent = if detect_agent_with_paths(paths, AgentCliId::CodexAcp).installed
        {
            AgentCliId::CodexAcp
        } else {
            AgentCliId::Codebuddy
        };
        changed = true;
    }

    if settings.selected_codex_provider_profile_id.is_none() {
        settings.selected_codex_provider_profile_id =
            Some(infer_legacy_codex_provider_profile_id(paths, settings).to_string());
        changed = true;
    }
    if settings
        .selected_codex_provider_profile_id
        .as_deref()
        .is_some_and(codex_is_byok_source)
    {
        settings.selected_codex_provider_profile_id = Some(BYOK_PROVIDER_ID.to_string());
        changed = true;
    }
    if settings
        .selected_codex_provider_profile_id
        .as_deref()
        .is_some_and(|profile_id| {
            profile_definition(AgentProviderFamily::Codex, profile_id).is_none()
        })
    {
        settings.selected_codex_provider_profile_id =
            Some(infer_legacy_codex_provider_profile_id(paths, settings).to_string());
        changed = true;
    }

    if settings.selected_claude_provider_profile_id.is_none() {
        settings.selected_claude_provider_profile_id = Some(BYOK_PROVIDER_ID.to_string());
        changed = true;
    }
    if settings
        .selected_claude_provider_profile_id
        .as_deref()
        .is_some_and(claude_is_byok_source)
    {
        settings.selected_claude_provider_profile_id = Some(BYOK_PROVIDER_ID.to_string());
        changed = true;
    }
    if settings
        .selected_claude_provider_profile_id
        .as_deref()
        .is_some_and(|profile_id| {
            profile_definition(AgentProviderFamily::Claude, profile_id).is_none()
        })
    {
        settings.selected_claude_provider_profile_id = Some(BYOK_PROVIDER_ID.to_string());
        changed = true;
    }
    changed
}

fn infer_legacy_codex_provider_profile_id(paths: &AppPaths, settings: &AppSettings) -> String {
    // The "default" channel has been removed; legacy default users fall back to
    // BYOK so they are gated into settings to pick an explicit provider.
    let _ = settings;
    normalize_codex_provider(&codex_active_provider(&codex_config_path(paths)))
        .unwrap_or_else(|_| BYOK_PROVIDER_ID.to_string())
}

/// Commit-assistant status: the configured provider+model pair, and whether
/// it actually resolves to a configured BYOK provider profile whose catalog
/// contains the model. Unconfigured pairs surface as `configured: false` so
/// the commit assistant can fall back to the session model.
pub fn commit_assistant_settings_status(
    paths: &AppPaths,
    settings: &AppSettings,
) -> CommitAssistantSettingsStatus {
    let provider = settings.commit_assistant.provider.trim().to_string();
    let model = settings.commit_assistant.model.trim().to_string();
    let configured = !provider.is_empty()
        && !model.is_empty()
        && commit_assistant_model_is_available(paths, &provider, &model);
    CommitAssistantSettingsStatus {
        provider,
        model,
        configured,
    }
}

fn commit_assistant_model_is_available(paths: &AppPaths, provider: &str, model: &str) -> bool {
    byok_model_is_available(paths, provider, model)
}

/// Whether `provider` is a configured Codex-family BYOK source and `model` is
/// in its catalog. Shared by every auxiliary-LLM feature that picks a model
/// from the same catalog the composer offers (commit assistant, session
/// titles), so none of them can be pointed at a model they cannot
/// authenticate against.
fn byok_model_is_available(paths: &AppPaths, provider: &str, model: &str) -> bool {
    let selected_profile_id = selected_codex_provider_profile_id(paths, &load_app_settings(paths));
    provider_profiles(paths, AgentProviderFamily::Codex, &selected_profile_id)
        .iter()
        .find(|profile| profile.id == provider)
        .is_some_and(|profile| profile.configured && profile.models.iter().any(|m| m == model))
}

/// Persist the commit-assistant model selection. `provider` must be a
/// configured BYOK source provider and `model` must be in that provider's
/// model catalog, so the assistant can never start with a model it cannot
/// authenticate against. Passing an empty provider AND model clears the
/// override — the assistant then falls back to the visible session's model.
pub fn save_commit_assistant_settings(
    paths: &AppPaths,
    provider: &str,
    model: &str,
) -> Result<AgentSettingsSnapshot> {
    let provider = provider.trim().to_string();
    let model = model.trim().to_string();
    if provider.is_empty() != model.is_empty() {
        anyhow::bail!("commit assistant requires both a provider and a model");
    }
    if !provider.is_empty() && !commit_assistant_model_is_available(paths, &provider, &model) {
        anyhow::bail!(
            "commit assistant model \"{model}\" is not available for provider \"{provider}\"; pick a model from the provider's configured catalog"
        );
    }
    let mut settings = load_app_settings(paths);
    settings.commit_assistant.provider = provider;
    settings.commit_assistant.model = model;
    save_app_settings(paths, &settings)?;
    Ok(settings_snapshot(paths))
}

pub fn settings_snapshot(paths: &AppPaths) -> AgentSettingsSnapshot {
    let settings = load_app_settings(paths);
    let agents = agent_statuses(paths, settings.selected_agent);
    let commit_assistant = commit_assistant_settings_status(paths, &settings);
    let session_title = session_title_settings_status(paths, &settings);
    AgentSettingsSnapshot {
        web_tools: web_tools_settings_status(paths, &settings),
        browser: browser_preflight(paths).into(),
        image: image_settings_status(paths, &settings),
        commit_assistant,
        session_title,
        settings,
        agents,
        env_override: std::env::var("ACP_AGENT_COMMAND").ok(),
        codex_acp: codex_acp_settings_status(paths),
        claude: claude_provider_settings_status(paths),
    }
}

/// Resolve the session-title model status. `configured` requires both a
/// provider and a model that resolve in the configured BYOK catalog; an
/// unconfigured pair surfaces as `configured: false`, which the dsh bring-up
/// reads as "let the local provider inherit the current turn's route".
pub fn session_title_settings_status(
    paths: &AppPaths,
    settings: &AppSettings,
) -> SessionTitleSettingsStatus {
    let provider = settings.session_title.provider.trim().to_string();
    let model = settings.session_title.model.trim().to_string();
    let configured = !provider.is_empty()
        && !model.is_empty()
        && byok_model_is_available(paths, &provider, &model);
    SessionTitleSettingsStatus {
        provider,
        model,
        configured,
    }
}

/// The configured session-title route, or `None` when Kodex's local DSH
/// provider should inherit the current turn's route. Consumed by the harness
/// bring-up when it renders the Kodex patch overlay.
pub fn session_title_route(paths: &AppPaths) -> Option<(String, String)> {
    let settings = load_app_settings(paths);
    let status = session_title_settings_status(paths, &settings);
    status.configured.then_some((status.provider, status.model))
}

/// Persist the session-title model selection.
///
/// The pair is all-or-nothing for two reasons: Kodex's local DSH title provider
/// rejects a half-configured route (`provider and model must be supplied
/// together), and clearing one field alone would leave the overlay in a state
/// that cannot boot. Passing an empty provider AND an empty model clears the
/// override so title generation falls back to the current turn's route.
pub fn save_session_title_settings(
    paths: &AppPaths,
    provider: &str,
    model: &str,
) -> Result<AgentSettingsSnapshot> {
    let provider = provider.trim().to_string();
    let model = model.trim().to_string();
    if provider.is_empty() != model.is_empty() {
        anyhow::bail!("session title requires both a provider and a model");
    }
    if !provider.is_empty() && !byok_model_is_available(paths, &provider, &model) {
        anyhow::bail!(
            "session title model \"{model}\" is not available for provider \"{provider}\"; pick a model from the provider's configured catalog"
        );
    }
    let mut settings = load_app_settings(paths);
    settings.session_title.provider = provider;
    settings.session_title.model = model;
    save_app_settings(paths, &settings)?;
    Ok(settings_snapshot(paths))
}

pub fn select_agent(paths: &AppPaths, agent: AgentCliId) -> Result<AgentSettingsSnapshot> {
    let status = detect_agent_with_paths(paths, agent);
    if !status.installed {
        anyhow::bail!("{} is not installed", status.binary);
    }

    let existing = load_app_settings(paths);
    let settings = AppSettings {
        selected_agent: agent,
        acp_port: existing.acp_port,
        theme: existing.theme,
        lsp_servers: existing.lsp_servers,
        codex_connection_mode: existing.codex_connection_mode,
        selected_codex_provider_profile_id: existing.selected_codex_provider_profile_id,
        selected_claude_provider_profile_id: existing.selected_claude_provider_profile_id,
        claude: existing.claude,
        web_tools: existing.web_tools,
        browser: existing.browser,
        computer_use: existing.computer_use,
        image: existing.image,
        commit_assistant: existing.commit_assistant,
        dsh_default_preset: existing.dsh_default_preset,
        session_title: existing.session_title,
    };
    save_app_settings(paths, &settings)?;
    Ok(settings_snapshot(paths))
}

pub fn select_theme(paths: &AppPaths, theme: AppTheme) -> Result<AgentSettingsSnapshot> {
    let existing = load_app_settings(paths);
    let settings = AppSettings { theme, ..existing };
    save_app_settings(paths, &settings)?;
    Ok(settings_snapshot(paths))
}

/// The configured DeepSeek Harness default agent preset (mode) for new dsh
/// sessions. `None` = the dsh deployment default.
pub fn dsh_default_preset(paths: &AppPaths) -> Option<String> {
    load_app_settings(paths).dsh_default_preset
}

/// Set the DeepSeek Harness default agent preset for new sessions. Pass an
/// empty/None value to restore the dsh deployment default.
pub fn set_dsh_default_preset(
    paths: &AppPaths,
    preset: Option<String>,
) -> Result<AgentSettingsSnapshot> {
    let existing = load_app_settings(paths);
    let preset = preset.filter(|p| !p.trim().is_empty());
    let settings = AppSettings {
        dsh_default_preset: preset,
        ..existing
    };
    save_app_settings(paths, &settings)?;
    Ok(settings_snapshot(paths))
}

fn settings_path(paths: &AppPaths) -> PathBuf {
    paths.config_dir().join(SETTINGS_FILE)
}

fn provider_secrets_path(paths: &AppPaths) -> PathBuf {
    paths.config_dir().join(PROVIDER_SECRETS_FILE)
}

fn provider_models_path(paths: &AppPaths) -> PathBuf {
    paths.config_dir().join(PROVIDER_MODELS_FILE)
}

fn read_provider_models_catalog(paths: &AppPaths) -> Result<ProviderModelsCatalog> {
    let path = provider_models_path(paths);
    if !path.exists() {
        return Ok(ProviderModelsCatalog::default());
    }
    let content = std::fs::read_to_string(&path)
        .with_context(|| format!("failed to read provider model catalog {}", path.display()))?;
    // Try the current schema first; on shape mismatch (legacy v1 used
    // `models: Vec<String>`), fall back to the legacy deserializer and
    // upgrade each entry in place.
    match serde_json::from_str::<ProviderModelsCatalog>(&content) {
        Ok(catalog) => Ok(catalog),
        Err(primary_err) => match serde_json::from_str::<LegacyProviderModelsCatalog>(&content) {
            Ok(legacy) => Ok(legacy.upgrade()),
            Err(_) => Err(primary_err).with_context(|| {
                format!("failed to parse provider model catalog {}", path.display())
            }),
        },
    }
}

/// v1 on-disk shape (version 1): `ProviderModelsEntry.models` is a flat
/// `Vec<String>`. Used only for backward-compatible reads.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct LegacyProviderModelsCatalog {
    #[serde(default = "legacy_provider_models_version")]
    version: u32,
    #[serde(default)]
    providers: BTreeMap<String, LegacyProviderModelsEntry>,
    #[serde(default)]
    hidden_providers: BTreeSet<String>,
}

fn legacy_provider_models_version() -> u32 {
    1
}

impl LegacyProviderModelsCatalog {
    fn upgrade(self) -> ProviderModelsCatalog {
        let providers = self
            .providers
            .into_iter()
            .map(|(id, entry)| (id, ProviderModelsEntry::from(entry)))
            .collect();
        ProviderModelsCatalog {
            version: PROVIDER_MODELS_VERSION,
            providers,
            hidden_providers: self.hidden_providers,
        }
    }
}

fn load_provider_models_catalog(paths: &AppPaths) -> ProviderModelsCatalog {
    read_provider_models_catalog(paths).unwrap_or_default()
}

fn save_provider_models_catalog(paths: &AppPaths, catalog: &ProviderModelsCatalog) -> Result<()> {
    let dir = paths.config_dir();
    std::fs::create_dir_all(&dir)
        .with_context(|| format!("failed to create config directory {}", dir.display()))?;
    let path = provider_models_path(paths);
    let content = serde_json::to_string_pretty(catalog)?;
    std::fs::write(&path, content)
        .with_context(|| format!("failed to write provider model catalog {}", path.display()))
}

fn normalize_model_list(models: Vec<String>) -> Result<Vec<String>> {
    let mut normalized = Vec::new();
    for model in models {
        let model = model.trim();
        if model.is_empty() {
            continue;
        }
        if model.len() > 160 {
            anyhow::bail!("model name is too long: {model}");
        }
        if !normalized.iter().any(|item: &String| item == model) {
            normalized.push(model.to_string());
        }
    }
    if normalized.is_empty() {
        anyhow::bail!("model list cannot be empty");
    }
    if normalized.len() > 200 {
        anyhow::bail!("model list cannot contain more than 200 models");
    }
    Ok(normalized)
}

/// Normalize a list of rich model entries: trim/dedupe slugs, validate
/// numeric ranges, and preserve the optional attributes the user authored.
fn normalize_model_entries(
    models: Vec<workspace_model::ModelAttributesInput>,
) -> Result<Vec<workspace_model::ModelCatalogEntry>> {
    let mut normalized: Vec<workspace_model::ModelCatalogEntry> = Vec::new();
    for entry in models {
        let slug = entry.slug.trim();
        if slug.is_empty() {
            continue;
        }
        if slug.len() > 160 {
            anyhow::bail!("model name is too long: {slug}");
        }
        if let Some(window) = entry.context_window {
            if window <= 0 {
                anyhow::bail!("context_window must be a positive integer: {window}");
            }
        }
        if let Some(max_output) = entry.max_output_tokens {
            if max_output <= 0 {
                anyhow::bail!("max_output_tokens must be a positive integer: {max_output}");
            }
        }
        if normalized.iter().any(|existing| existing.slug == slug) {
            continue;
        }
        let display_name = entry
            .display_name
            .map(|name| name.trim().to_string())
            .filter(|name| !name.is_empty());
        normalized.push(workspace_model::ModelCatalogEntry {
            slug: slug.to_string(),
            display_name,
            context_window: entry.context_window,
            max_output_tokens: entry.max_output_tokens,
            supports_image_input: entry.supports_image_input,
            reasoning_effort: entry.reasoning_effort.map(normalize_reasoning_effort),
        });
    }
    if normalized.is_empty() {
        anyhow::bail!("model list cannot be empty");
    }
    if normalized.len() > 200 {
        anyhow::bail!("model list cannot contain more than 200 models");
    }
    Ok(normalized)
}

/// Fold the legacy `Minimal` reasoning tier into `Low`. The settings UI
/// exposes a single "Low" option, and for the GPT family `low` is the same
/// level as Codex's `minimal`, so old `minimal` catalog values normalize to
/// `low` instead of surfacing a second near-duplicate tier.
fn normalize_reasoning_effort(
    effort: workspace_model::ReasoningEffort,
) -> workspace_model::ReasoningEffort {
    match effort {
        workspace_model::ReasoningEffort::Minimal => workspace_model::ReasoningEffort::Low,
        other => other,
    }
}

fn normalize_model_list_url(url: &str) -> Result<String> {
    let url = url.trim();
    if url.is_empty() {
        anyhow::bail!("model list URL cannot be empty");
    }
    let parsed =
        reqwest::Url::parse(url).with_context(|| format!("invalid model list URL: {url}"))?;
    match parsed.scheme() {
        "http" | "https" => Ok(parsed.to_string()),
        scheme => anyhow::bail!("unsupported model list URL scheme: {scheme}"),
    }
}

fn extract_model_ids_from_json(value: &serde_json::Value) -> Vec<String> {
    let Some(candidates) = model_list_candidates(value) else {
        return Vec::new();
    };
    candidates
        .iter()
        .filter_map(model_id_from_json_value)
        .collect()
}

fn model_list_candidates(value: &serde_json::Value) -> Option<&Vec<serde_json::Value>> {
    if let Some(items) = value.as_array() {
        return Some(items);
    }
    for key in ["data", "models", "items", "result", "results"] {
        if let Some(items) = value.get(key).and_then(|item| item.as_array()) {
            return Some(items);
        }
    }
    None
}

fn model_id_from_json_value(value: &serde_json::Value) -> Option<String> {
    if let Some(model) = value.as_str() {
        return Some(model.to_string());
    }
    for key in ["id", "model", "name", "slug"] {
        if let Some(model) = value.get(key).and_then(|item| item.as_str()) {
            return Some(model.to_string());
        }
    }
    None
}

fn parse_provider_models_response(body: &str) -> Result<Vec<String>> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        anyhow::bail!("model list response is empty");
    }
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) {
        let models = extract_model_ids_from_json(&value);
        return normalize_model_list(models);
    }
    normalize_model_list(
        trimmed
            .lines()
            .map(|line| {
                line.trim()
                    .trim_start_matches('-')
                    .trim()
                    .trim_matches('"')
                    .trim_matches('\'')
                    .to_string()
            })
            .collect(),
    )
}

fn normalize_model_source_provider(provider: &str) -> Result<String> {
    let provider = normalize_codex_provider(provider)?;
    if !codex_is_byok_source(&provider) {
        anyhow::bail!("{} does not have an editable model list", provider);
    }
    Ok(provider)
}

fn provider_secret_key(family: AgentProviderFamily, profile_id: &str) -> String {
    let family = match family {
        AgentProviderFamily::Codex => "codex",
        AgentProviderFamily::Claude => "claude",
    };
    format!("{family}:{profile_id}")
}

fn provider_secret_storage_key(family: AgentProviderFamily, profile_id: &str) -> String {
    if profile_id == TIMIAI_PROVIDER_ID {
        return format!("shared:{TIMIAI_PROVIDER_ID}");
    }
    if is_custom_provider_id(profile_id) {
        return format!("shared:{profile_id}");
    }
    provider_secret_key(family, profile_id)
}

fn load_provider_secrets(paths: &AppPaths) -> BTreeMap<String, String> {
    std::fs::read_to_string(provider_secrets_path(paths))
        .ok()
        .and_then(|content| serde_json::from_str(&content).ok())
        .unwrap_or_default()
}

fn save_provider_secrets(paths: &AppPaths, secrets: &BTreeMap<String, String>) -> Result<()> {
    let dir = paths.config_dir();
    std::fs::create_dir_all(&dir)
        .with_context(|| format!("failed to create config directory {}", dir.display()))?;
    let path = provider_secrets_path(paths);
    let content = serde_json::to_string_pretty(secrets)?;
    std::fs::write(&path, content)
        .with_context(|| format!("failed to write provider secrets {}", path.display()))
}

fn provider_secret(
    paths: &AppPaths,
    family: AgentProviderFamily,
    profile_id: &str,
) -> Option<String> {
    let from_store = provider_secret_from_store(paths, family, profile_id);
    if profile_id == TIMIAI_PROVIDER_ID {
        return from_store.or_else(|| {
            codex_provider_key(&codex_config_path(paths), TIMIAI_PROVIDER_ID)
                .filter(|secret| !secret.trim().is_empty())
        });
    }
    from_store
}

fn provider_secret_from_store(
    paths: &AppPaths,
    family: AgentProviderFamily,
    profile_id: &str,
) -> Option<String> {
    let mut secrets = load_provider_secrets(paths);
    secrets.remove(&provider_secret_storage_key(family, profile_id))
}

fn normalize_web_tools_provider(provider: &str) -> Result<&'static str> {
    match provider.trim().to_ascii_lowercase().as_str() {
        "" | WEB_TOOLS_PROVIDER_BRAVE => Ok(WEB_TOOLS_PROVIDER_BRAVE),
        WEB_TOOLS_PROVIDER_TAVILY => Ok(WEB_TOOLS_PROVIDER_TAVILY),
        other => anyhow::bail!("Unsupported web tools provider: {other}"),
    }
}

fn web_tools_secret_key(provider: &str) -> Result<&'static str> {
    match normalize_web_tools_provider(provider)? {
        WEB_TOOLS_PROVIDER_BRAVE => Ok(WEB_TOOLS_BRAVE_SECRET_KEY),
        WEB_TOOLS_PROVIDER_TAVILY => Ok(WEB_TOOLS_TAVILY_SECRET_KEY),
        _ => unreachable!("normalize_web_tools_provider only returns supported providers"),
    }
}

pub fn web_tools_provider_secret(paths: &AppPaths, provider: &str) -> Option<String> {
    let key = web_tools_secret_key(provider).ok()?;
    let mut secrets = load_provider_secrets(paths);
    secrets
        .remove(key)
        .filter(|secret| !secret.trim().is_empty())
}

const IMAGE_GENERATE_SECRET_KEY: &str = "image-generate";

/// Resolve the API key for the image-understanding (`view_image`) model.
///
/// `view` reuses the existing BYOK provider key (same secret used for the
/// model-pool provider), so it delegates to `byok_source_secret` rather than
/// maintaining a separate `image-view:` entry.
pub fn image_view_provider_secret(paths: &AppPaths, provider: &str) -> Option<String> {
    // Try Codex family first, then Claude — BYOK keys are shared.
    byok_source_secret(paths, AgentProviderFamily::Codex, provider)
        .or_else(|| byok_source_secret(paths, AgentProviderFamily::Claude, provider))
}

/// Resolve the API key for the shared generation/edit model.
///
/// Prefers the `api_key_env` environment variable; falls back to the
/// `image-generate` entry in `provider-secrets.json`.
pub fn image_generate_api_key(
    paths: &AppPaths,
    generate: &ImageGenerateSettings,
) -> Option<String> {
    if !generate.api_key_env.is_empty() {
        if let Ok(value) = std::env::var(&generate.api_key_env) {
            if !value.trim().is_empty() {
                return Some(value);
            }
        }
    }
    let mut secrets = load_provider_secrets(paths);
    secrets
        .remove(IMAGE_GENERATE_SECRET_KEY)
        .filter(|secret| !secret.trim().is_empty())
}

/// Validate that the configured `view` model can actually accept image input.
///
/// Mirrors the catalog `input_modalities` check: a text-only model selected
/// for image understanding is a configuration error. Returns `Ok(())` when
/// image fallback is disabled or the view model is image-capable.
pub fn validate_image_settings(settings: &ImageSettings) -> Result<()> {
    if !settings.enabled {
        return Ok(());
    }
    if !settings.view.model.is_empty()
        && !crate::image_capability::model_supports_image_input(&settings.view.model)
    {
        return Err(anyhow!(
            "image.view.model \"{}\" does not support image input; choose a multimodal model from the catalog",
            settings.view.model
        ));
    }
    Ok(())
}

fn web_tools_settings_status(paths: &AppPaths, settings: &AppSettings) -> WebToolsSettingsStatus {
    let provider = normalize_web_tools_provider(&settings.web_tools.provider)
        .unwrap_or(WEB_TOOLS_PROVIDER_BRAVE)
        .to_string();
    WebToolsSettingsStatus {
        enabled: settings.web_tools.enabled,
        configured: web_tools_provider_secret(paths, &provider).is_some(),
        provider,
    }
}

/// UI-facing image capability fallback status. `view_models` lists the catalog
/// models available for the configured view provider so the picker can offer
/// them; `view_configured` / `generate_configured` report whether each model
/// has a resolved key.
fn image_settings_status(paths: &AppPaths, settings: &AppSettings) -> ImageSettingsStatus {
    let view = &settings.image.view;
    let generate = &settings.image.generate;
    let view_configured =
        !view.provider.is_empty() && image_view_provider_secret(paths, &view.provider).is_some();
    let view_models = if view.provider.is_empty() {
        Vec::new()
    } else {
        effective_catalog_model_slugs_for_provider(paths, &view.provider)
    };
    let generate_configured = image_generate_api_key(paths, generate).is_some()
        && !generate.base_url.trim().is_empty()
        && !generate.model.trim().is_empty();
    ImageSettingsStatus {
        enabled: settings.image.enabled,
        view_provider: view.provider.clone(),
        view_model: view.model.clone(),
        view_configured,
        view_models,
        generate_protocol: generate.protocol,
        generate_model: generate.model.clone(),
        generate_base_url: generate.base_url.clone(),
        generate_default_size: generate.default_size.clone(),
        generate_timeout_seconds: generate.timeout_seconds,
        generate_configured,
    }
}

/// Save the image-understanding (`view_image`) configuration: the enable
/// toggle plus the catalog provider + model selected for `view_image`.
pub fn save_image_view_settings(
    paths: &AppPaths,
    enabled: bool,
    provider: &str,
    model: &str,
) -> Result<AgentSettingsSnapshot> {
    let provider = provider.trim().to_string();
    let model = model.trim().to_string();
    let mut settings = load_app_settings(paths);
    settings.image.enabled = enabled;
    settings.image.view.provider = provider;
    settings.image.view.model = model;
    validate_image_settings(&settings.image)?;
    save_app_settings(paths, &settings)?;
    Ok(settings_snapshot(paths))
}

/// Save the image generation/edit configuration: wire protocol, base URL,
/// model, default size, request timeout (seconds). The API key is stored
/// separately (`save_image_generate_api_key`) so it never round-trips through
/// the settings file.
pub fn save_image_generate_settings(
    paths: &AppPaths,
    protocol: ImageGenerateProtocol,
    base_url: &str,
    model: &str,
    default_size: &str,
    api_key_env: &str,
    timeout_seconds: u64,
) -> Result<AgentSettingsSnapshot> {
    let mut settings = load_app_settings(paths);
    settings.image.generate.protocol = protocol;
    settings.image.generate.base_url = base_url.trim().trim_end_matches('/').to_string();
    settings.image.generate.model = model.trim().to_string();
    settings.image.generate.default_size = if default_size.trim().is_empty() {
        default_image_generate_size_string()
    } else {
        default_size.trim().to_string()
    };
    settings.image.generate.api_key_env = api_key_env.trim().to_string();
    // 超时时间（秒）：0 表示"未设置"→ 恢复默认；上限 24 小时防误填。
    settings.image.generate.timeout_seconds = if timeout_seconds == 0 {
        ImageGenerateSettings::default().timeout_seconds
    } else {
        timeout_seconds.min(86_400)
    };
    save_app_settings(paths, &settings)?;
    Ok(settings_snapshot(paths))
}

fn default_image_generate_size_string() -> String {
    "1024x1024".to_string()
}

/// Persist the generation/edit model API key into `provider-secrets.json`
/// under the `image-generate` entry (resolved at tool-call time via
/// `image_generate_api_key`, which prefers `api_key_env`).
pub fn save_image_generate_api_key(
    paths: &AppPaths,
    api_key: &str,
) -> Result<AgentSettingsSnapshot> {
    let api_key = api_key.trim();
    if api_key.is_empty() {
        anyhow::bail!("api_key cannot be empty");
    }
    let mut secrets = load_provider_secrets(paths);
    secrets.insert(IMAGE_GENERATE_SECRET_KEY.to_string(), api_key.to_string());
    save_provider_secrets(paths, &secrets)?;
    Ok(settings_snapshot(paths))
}

pub fn save_web_tools_settings(
    paths: &AppPaths,
    enabled: bool,
    provider: &str,
) -> Result<AgentSettingsSnapshot> {
    let provider = normalize_web_tools_provider(provider)?.to_string();
    let mut settings = load_app_settings(paths);
    settings.web_tools.enabled = enabled;
    settings.web_tools.provider = provider;
    save_app_settings(paths, &settings)?;
    Ok(settings_snapshot(paths))
}

/// Persist browser-use settings.
///
/// Validation runs before the write, so a configuration that cannot work — an
/// attach mode with no endpoint, or attach mode without its explicit opt-in —
/// is rejected where the user made the change rather than surfacing much later
/// as a capability that silently never appears.
pub fn save_browser_settings(
    paths: &AppPaths,
    candidate: workspace_model::BrowserSettings,
) -> Result<AgentSettingsSnapshot> {
    candidate
        .validate()
        .map_err(|reason| anyhow::anyhow!("invalid browser settings: {reason}"))?;

    let mut settings = load_app_settings(paths);
    settings.browser = candidate;
    save_app_settings(paths, &settings)?;
    Ok(settings_snapshot(paths))
}

/// Run browser preflight against the stored settings.
pub fn browser_preflight(paths: &AppPaths) -> crate::browser_preflight::BrowserPreflight {
    let settings = load_app_settings(paths);
    crate::browser_preflight::check_browser(
        &settings.browser,
        &crate::browser_preflight::HostEnvironment,
    )
}

pub fn save_web_tools_provider_key(
    paths: &AppPaths,
    provider: &str,
    api_key: &str,
) -> Result<AgentSettingsSnapshot> {
    let provider = normalize_web_tools_provider(provider)?;
    let api_key = api_key.trim();
    if api_key.is_empty() {
        anyhow::bail!("api_key cannot be empty");
    }
    let mut secrets = load_provider_secrets(paths);
    secrets.insert(
        web_tools_secret_key(provider)?.to_string(),
        api_key.to_string(),
    );
    save_provider_secrets(paths, &secrets)?;
    Ok(settings_snapshot(paths))
}

fn save_provider_secret(
    paths: &AppPaths,
    family: AgentProviderFamily,
    profile_id: &str,
    secret: &str,
) -> Result<()> {
    let secret = secret.trim();
    if secret.is_empty() {
        anyhow::bail!("api_key cannot be empty");
    }
    let mut secrets = load_provider_secrets(paths);
    secrets.insert(
        provider_secret_storage_key(family, profile_id),
        secret.to_string(),
    );
    save_provider_secrets(paths, &secrets)
}

pub fn codex_config_path(paths: &AppPaths) -> PathBuf {
    paths.root().join(CODEX_CONFIG_FILE)
}

pub fn codex_acp_bin_dir(paths: &AppPaths) -> PathBuf {
    paths.root().join("bin")
}

pub fn codex_acp_binary_path(paths: &AppPaths) -> PathBuf {
    codex_acp_bin_dir(paths).join(binary_name("codex-acp"))
}

/// Codex CLI used by the gated app-server backend. Resolve the npm global
/// install; never use the legacy bundled `resources/codex` directory.
pub fn codex_binary_path(_paths: &AppPaths) -> PathBuf {
    agent_cli::codex_npm_binary_path().unwrap_or_else(|| PathBuf::from(binary_name("codex")))
}

/// Build the dsh `settings.yaml` document from Kodex's configured BYOK
/// provider catalog. One `llm-pi-ai` route per source provider that has a
/// key; `agent-default-model` picks the currently selected provider/model.
///
/// Route fields are mapped from Kodex's provider metadata:
/// - `baseURL` is the provider's upstream endpoint (never the local codex
///   proxy — dsh calls the provider directly).
/// - `api` is derived from the provider protocol (`openai-completions` /
///   `openai-responses` / `anthropic-messages`).
/// - `apiKeyEnv` is a Kodex-owned env-var name; the actual secret is injected
///   into the spawned `dsh web` process env (never written to YAML).
pub fn build_dsh_settings_config(paths: &AppPaths) -> Result<DshSettingsConfig, String> {
    let mut routes = Vec::new();
    for provider in byok_source_provider_ids(paths) {
        if let Some(route) = dsh_provider_route(paths, &provider) {
            routes.push(route);
        }
    }
    let default_model = dsh_default_model(paths, &routes);
    // Point dsh's `web-search-deepseek` plugin at the env var Kodex injects
    // for the DeepSeek BYOK provider; the plugin defaults to `DEEPSEEK_API_KEY`,
    // which nothing in the spawned process provides.
    let web_search_api_key_env = routes
        .iter()
        .find(|route| route.id == DEEPSEEK_PROVIDER_ID)
        .map(|route| route.api_key_env.clone());
    Ok(DshSettingsConfig {
        deepseek_byok_configured: web_search_api_key_env.is_some(),
        providers: routes,
        default_model,
        web_search_api_key_env,
        default_preset: load_app_settings(paths).dsh_default_preset,
    })
}

/// Resolve the `(apiKeyEnv, secret)` pairs to inject into a spawned `dsh web`
/// process. Mirrors [`build_dsh_settings_config`] provider selection: one pair
/// per configured BYOK source provider.
pub fn dsh_provider_keys(paths: &AppPaths) -> Vec<(String, String)> {
    byok_source_provider_ids(paths)
        .into_iter()
        .filter_map(|provider| {
            byok_source_secret(paths, AgentProviderFamily::Codex, &provider)
                .map(|secret| (key_env_for_provider(&provider), secret))
        })
        .collect()
}

/// Apply provider edits to a live dsh host when one exists. Persistence has
/// already succeeded at this point, so an older/unreachable host degrades to
/// the previous next-restart behavior instead of turning a saved edit into a
/// settings-command failure.
fn sync_running_dsh_provider_configuration(paths: &AppPaths, removed_provider: Option<&str>) {
    if let Err(error) =
        crate::dsh_bringup::dsh_bringup().sync_provider_configuration(paths, removed_provider)
    {
        tracing::warn!(
            target: "app-core::settings",
            %error,
            "provider saved, but live dsh synchronization failed; restart applies it"
        );
    }
}

/// Map one Kodex BYOK source provider to a dsh `llm-pi-ai` route. Returns
/// `None` when the provider has no configured key or lacks a resolvable
/// base URL.
fn dsh_provider_route(paths: &AppPaths, provider: &str) -> Option<DshProviderRoute> {
    if byok_source_secret(paths, AgentProviderFamily::Codex, provider).is_none() {
        return None;
    }

    let (base_url, api, display_name) =
        if let Some(definition) = profile_definition(AgentProviderFamily::Codex, provider) {
            (
                dsh_upstream_base_url(definition.base_url?),
                dsh_api_for_proxy_kind(definition.proxy_kind),
                None,
            )
        } else {
            // Custom provider: base_url/protocol and the user-facing label come
            // from the saved catalog entry, rather than exposing custom_* as the
            // dsh picker label.
            let entry = custom_provider_entries(paths)
                .into_iter()
                .find(|(id, _)| id == provider)?
                .1;
            (
                dsh_upstream_base_url(entry.base_url.as_deref()?),
                dsh_api_for_protocol(entry.protocol),
                entry.label.and_then(|label| {
                    let label = label.trim().to_string();
                    (!label.is_empty()).then_some(label)
                }),
            )
        };

    let models = effective_catalog_models_for_provider(paths, provider)
        .into_iter()
        .map(|entry| {
            // The harness decides image support from its own catalog and
            // defaults an undeclared model to text-only (rejecting images with
            // `attachment-error`). Declare the same answer Kodex resolves for
            // the session, so both sides agree: the user's per-model override
            // wins, then the keyword table.
            let supports_image_input = entry.supports_image_input.unwrap_or_else(|| {
                crate::image_capability::model_supports_image_input(&entry.slug)
            });
            let input = crate::image_capability::harness_model_input(supports_image_input);
            let name = entry
                .display_name
                .clone()
                .unwrap_or_else(|| entry.slug.clone());
            DshModelEntry {
                id: entry.slug,
                name,
                context_window: entry.context_window.unwrap_or(DEFAULT_MODEL_CONTEXT_WINDOW),
                input,
            }
        })
        .collect();

    // Route openai-completions providers through the local codex_api_proxy so
    // the proxy can normalize parameters the upstream rejects (notably
    // `max_completion_tokens` → `max_tokens` for zai/litellm-fronted glm
    // models). The harness's pi-ai adapter sends a bare model slug, so the
    // proxy resolves the upstream from its provider_configs map; pinning the
    // provider in the path (`/providers/<provider>`) disambiguates providers
    // that share a model id (e.g. timiai/glm-5.2 vs custom_ollama/glm-5.2).
    // Responses/anthropic-messages protocols keep their direct upstream URL:
    // the proxy's /responses entry requires a session-id header the harness
    // does not send, and those protocols do not emit max_completion_tokens.
    let base_url = if api == "openai-completions" {
        format!(
            "{}/providers/{}",
            acp_core::codex_api_proxy_base_url(),
            provider
        )
    } else {
        base_url
    };

    Some(DshProviderRoute {
        id: provider.to_string(),
        api_key_env: key_env_for_provider(provider),
        api,
        base_url,
        models,
        display_name,
    })
}

/// Strip an upstream "help" URL down to the API base dsh appends paths to
/// (`…/chat/completions` → the parent). `base_url` values in the Kodex table
/// are sometimes full endpoint URLs shown to users as examples; dsh's
/// `llm-pi-ai` treats `baseURL` as the endpoint root.
fn dsh_upstream_base_url(base_url: &str) -> String {
    base_url
        .strip_suffix("/chat/completions")
        .unwrap_or(base_url)
        .trim_end_matches('/')
        .to_string()
}

fn dsh_api_for_proxy_kind(kind: AgentProviderProxyKind) -> String {
    match kind {
        // dsh calls the upstream directly — there is no local codex_api_proxy
        // in its path. So the route's `api` must be the protocol the UPSTREAM
        // speaks, not the proxy entry point `proxy_kind` describes. Every
        // built-in Kodex provider's upstream is chat/completions or
        // anthropic/messages; none is a native OpenAI Responses endpoint.
        //
        // `Responses` (timiai) only means "reach the local proxy's /responses
        // entry"; its upstream is chat/completions
        // (`codex_api_proxy` forwards timiai to `…/llmproxy/chat/completions`).
        // Marking it `openai-responses` made pi-ai send `max_output_tokens`,
        // which the gateway translated to `max_tokens` and then injected its
        // own default on top — the duplicated-`max_tokens` upstream error.
        AgentProviderProxyKind::Responses
        | AgentProviderProxyKind::CompletionToResponses
        | AgentProviderProxyKind::CodexDefault => "openai-completions".to_string(),
        AgentProviderProxyKind::ClaudeNative | AgentProviderProxyKind::CompletionToClaude => {
            "anthropic-messages".to_string()
        }
    }
}

fn dsh_api_for_protocol(protocol: Option<CustomProviderProtocol>) -> String {
    match protocol {
        Some(CustomProviderProtocol::Responses) => "openai-responses".to_string(),
        Some(CustomProviderProtocol::AnthropicMessages) => "anthropic-messages".to_string(),
        _ => "openai-completions".to_string(),
    }
}

/// Pick the dsh `agent-default-model` selection: prefer the currently selected
/// Codex provider when it has a route; otherwise fall back to the first
/// configured route and its first model.
fn dsh_default_model(paths: &AppPaths, routes: &[DshProviderRoute]) -> DshDefaultModel {
    let current = codex_current_provider(paths);
    if let Some(route) = routes.iter().find(|route| route.id == current) {
        let model =
            if let Some(definition) = profile_definition(AgentProviderFamily::Codex, &current) {
                definition.default_model.map(str::to_string)
            } else {
                None
            }
            .or_else(|| route.models.first().map(|model| model.id.clone()))
            .unwrap_or_default();
        return DshDefaultModel {
            provider: current,
            model,
        };
    }
    if let Some(route) = routes.first() {
        return DshDefaultModel {
            provider: route.id.clone(),
            model: route
                .models
                .first()
                .map(|model| model.id.clone())
                .unwrap_or_default(),
        };
    }
    DshDefaultModel {
        provider: String::new(),
        model: String::new(),
    }
}

pub fn claude_agent_acp_binary_path(paths: &AppPaths) -> PathBuf {
    codex_acp_bin_dir(paths).join(binary_name("claude-agent-acp"))
}

pub fn claude_agent_acp_package_dir(paths: &AppPaths) -> PathBuf {
    codex_acp_bin_dir(paths).join("claude-agent-acp-package")
}

pub fn claude_provider_settings_status(paths: &AppPaths) -> ClaudeProviderSettingsStatus {
    let settings = load_app_settings(paths);
    let selected_profile_id = selected_claude_provider_profile_id(&settings);
    let fast_model_options = claude_fast_model_options(paths);
    let fast_model = settings
        .claude
        .fast_model
        .as_ref()
        .filter(|model| fast_model_options.iter().any(|option| &option.id == *model))
        .cloned();
    ClaudeProviderSettingsStatus {
        selected_profile_id: selected_profile_id.clone(),
        profiles: provider_profiles(paths, AgentProviderFamily::Claude, &selected_profile_id),
        fast_model,
        fast_model_options,
    }
}

pub fn codex_acp_settings_status(paths: &AppPaths) -> CodexAcpSettingsStatus {
    let config_path = codex_config_path(paths);
    let settings = load_app_settings(paths);
    let connection_mode = settings.codex_connection_mode;
    let selected_profile_id = selected_codex_provider_profile_id(paths, &settings);
    CodexAcpSettingsStatus {
        provider: selected_profile_id.clone(),
        selected_profile_id: selected_profile_id.clone(),
        profiles: provider_profiles(paths, AgentProviderFamily::Codex, &selected_profile_id),
        connection_mode,
        deepseek_key_configured: codex_deepseek_key_configured(&config_path),
        config_path,
    }
}

pub fn codex_current_provider(paths: &AppPaths) -> String {
    let settings = load_app_settings(paths);
    selected_codex_provider_profile_id(paths, &settings)
}

fn selected_codex_provider_profile_id(paths: &AppPaths, settings: &AppSettings) -> String {
    let candidate = settings
        .selected_codex_provider_profile_id
        .clone()
        .unwrap_or_else(|| infer_legacy_codex_provider_profile_id(paths, settings));
    if codex_is_byok_source(&candidate) {
        return BYOK_PROVIDER_ID.to_string();
    }
    if profile_definition(AgentProviderFamily::Codex, &candidate).is_some() {
        candidate
    } else {
        infer_legacy_codex_provider_profile_id(paths, settings)
    }
}

fn selected_claude_provider_profile_id(settings: &AppSettings) -> String {
    let candidate = settings
        .selected_claude_provider_profile_id
        .as_deref()
        .unwrap_or(BYOK_PROVIDER_ID);
    if claude_is_byok_source(candidate) {
        return BYOK_PROVIDER_ID.to_string();
    }
    if profile_definition(AgentProviderFamily::Claude, candidate).is_some() {
        candidate.to_string()
    } else {
        BYOK_PROVIDER_ID.to_string()
    }
}

fn provider_profiles(
    paths: &AppPaths,
    family: AgentProviderFamily,
    selected_profile_id: &str,
) -> Vec<AgentProviderProfile> {
    let mut profiles = profile_definitions(family)
        .iter()
        .map(|definition| provider_profile(paths, definition, selected_profile_id))
        .collect::<Vec<_>>();
    profiles.extend(
        custom_provider_entries(paths)
            .into_iter()
            .filter(|(provider_id, _)| provider_id != CUSTOM_PROVIDER_ID)
            .map(|(provider_id, entry)| {
                custom_provider_profile(paths, family, provider_id, entry, selected_profile_id)
            }),
    );
    profiles
}

fn provider_profile(
    paths: &AppPaths,
    definition: &ProviderProfileDefinition,
    selected_profile_id: &str,
) -> AgentProviderProfile {
    let custom_entry = (definition.id == CUSTOM_PROVIDER_ID)
        .then(|| custom_provider_entry(paths, definition.id))
        .flatten();
    let custom_protocol = custom_entry.as_ref().and_then(|entry| entry.protocol);
    let model_entries: Vec<workspace_model::ModelCatalogEntry> =
        if definition.id == BYOK_PROVIDER_ID {
            match definition.family {
                AgentProviderFamily::Codex => configured_codex_byok_models(paths)
                    .into_iter()
                    .map(workspace_model::ModelCatalogEntry::from_slug)
                    .collect(),
                AgentProviderFamily::Claude => configured_claude_byok_models(paths)
                    .into_iter()
                    .map(workspace_model::ModelCatalogEntry::from_slug)
                    .collect(),
            }
        } else if definition.id == CUSTOM_PROVIDER_ID {
            // The custom provider has no static catalog; its model list is
            // user-configured in provider-models.json. Surface those models so the
            // settings page and composer show them instead of an empty list.
            custom_entry
                .as_ref()
                .map(|entry| entry.models.clone())
                .unwrap_or_default()
        } else if BYOK_SOURCE_PROVIDER_IDS.contains(&definition.id) {
            effective_catalog_models_for_provider(paths, definition.id)
        } else {
            definition
                .models
                .iter()
                .map(|model| workspace_model::ModelCatalogEntry::from_slug(*model))
                .collect()
        };
    let models: Vec<String> = model_entries
        .iter()
        .map(|entry| entry.slug.clone())
        .collect();
    let model_list_url = custom_model_list_url_for_provider(paths, definition.id);
    AgentProviderProfile {
        family: definition.family,
        id: definition.id.to_string(),
        label: custom_entry
            .as_ref()
            .and_then(|entry| entry.label.as_ref())
            .filter(|label| !label.trim().is_empty())
            .cloned()
            .unwrap_or_else(|| definition.label.to_string()),
        proxy_kind: custom_protocol
            .map(|protocol| custom_provider_proxy_kind(definition.family, protocol))
            .unwrap_or(definition.proxy_kind),
        selected: definition.id == selected_profile_id,
        configured: provider_profile_configured(paths, definition),
        base_url: custom_entry
            .as_ref()
            .and_then(|entry| entry.base_url.clone())
            .or_else(|| definition.base_url.map(str::to_string)),
        managed_proxy_kind: workspace_model::ManagedProxyKind::None,
        port: None,
        hidden: provider_profile_hidden(paths, definition.id),
        custom: definition.id == CUSTOM_PROVIDER_ID,
        protocol: custom_protocol,
        default_model: definition.default_model.map(str::to_string),
        model_entries: model_entries.clone(),
        models,
        model_list_url,
        credential_label: definition.credential_label.map(str::to_string),
        requires_credential: definition.requires_credential,
        help_text: definition.help_text.to_string(),
    }
}

fn custom_provider_entry(paths: &AppPaths, provider: &str) -> Option<ProviderModelsEntry> {
    let provider = normalize_codex_provider(provider).ok()?;
    let entry = load_provider_models_catalog(paths)
        .providers
        .remove(&provider)?;
    (entry.custom || entry.base_url.is_some() || entry.protocol.is_some()).then_some(entry)
}

fn custom_provider_entries(paths: &AppPaths) -> Vec<(String, ProviderModelsEntry)> {
    load_provider_models_catalog(paths)
        .providers
        .into_iter()
        .filter(|(provider_id, entry)| {
            is_custom_provider_id(provider_id)
                && (entry.custom || entry.base_url.is_some() || entry.protocol.is_some())
        })
        .collect()
}

fn custom_provider_profile(
    paths: &AppPaths,
    family: AgentProviderFamily,
    provider_id: String,
    entry: ProviderModelsEntry,
    selected_profile_id: &str,
) -> AgentProviderProfile {
    let protocol = entry.protocol;
    let label = entry
        .label
        .as_ref()
        .map(|label| label.trim().to_string())
        .filter(|label| !label.is_empty())
        .unwrap_or_else(|| CUSTOM_PROVIDER_NAME.to_string());
    AgentProviderProfile {
        family,
        id: provider_id.clone(),
        label,
        proxy_kind: protocol
            .map(|protocol| custom_provider_proxy_kind(family, protocol))
            .unwrap_or(match family {
                AgentProviderFamily::Codex => AgentProviderProxyKind::CompletionToResponses,
                AgentProviderFamily::Claude => AgentProviderProxyKind::ClaudeNative,
            }),
        selected: provider_id == selected_profile_id,
        configured: custom_provider_configured(paths, family, &provider_id, &entry),
        base_url: entry.base_url.clone(),
        managed_proxy_kind: workspace_model::ManagedProxyKind::None,
        port: None,
        hidden: provider_profile_hidden(paths, &provider_id),
        custom: true,
        protocol,
        default_model: None,
        model_entries: entry.models.clone(),
        models: entry.models.iter().map(|m| m.slug.clone()).collect(),
        model_list_url: entry.model_list_url.clone(),
        credential_label: Some("API key".to_string()),
        requires_credential: true,
        help_text: "自定义 BYOK provider，可配置 endpoint 与协议类型。".to_string(),
    }
}

fn custom_provider_configured(
    paths: &AppPaths,
    family: AgentProviderFamily,
    provider_id: &str,
    entry: &ProviderModelsEntry,
) -> bool {
    let has_endpoint = entry
        .base_url
        .as_deref()
        .map(str::trim)
        .is_some_and(|value| !value.is_empty());
    has_endpoint
        && entry.protocol.is_some()
        && provider_secret(paths, family, provider_id)
            .map(|secret| !secret.trim().is_empty())
            .unwrap_or(false)
}

fn custom_provider_protocol_id(protocol: CustomProviderProtocol) -> &'static str {
    match protocol {
        CustomProviderProtocol::ChatCompletions => "chat_completions",
        CustomProviderProtocol::Responses => "responses",
        CustomProviderProtocol::AnthropicMessages => "anthropic_messages",
    }
}
fn custom_provider_proxy_kind(
    family: AgentProviderFamily,
    protocol: CustomProviderProtocol,
) -> AgentProviderProxyKind {
    match (family, protocol) {
        (AgentProviderFamily::Codex, CustomProviderProtocol::Responses) => {
            AgentProviderProxyKind::Responses
        }
        (AgentProviderFamily::Codex, _) => AgentProviderProxyKind::CompletionToResponses,
        (AgentProviderFamily::Claude, CustomProviderProtocol::AnthropicMessages) => {
            AgentProviderProxyKind::ClaudeNative
        }
        (AgentProviderFamily::Claude, _) => AgentProviderProxyKind::CompletionToClaude,
    }
}
fn provider_profile_hidden(_paths: &AppPaths, _profile_id: &str) -> bool {
    false
}

fn set_provider_hidden(_paths: &AppPaths, _provider: &str, _hidden: bool) -> Result<()> {
    Ok(())
}
fn provider_profile_configured(paths: &AppPaths, definition: &ProviderProfileDefinition) -> bool {
    if definition.id == CUSTOM_PROVIDER_ID {
        let Some(entry) = custom_provider_entry(paths, definition.id) else {
            return false;
        };
        return custom_provider_configured(paths, definition.family, definition.id, &entry);
    }
    if definition.id == BYOK_PROVIDER_ID {
        // BYOK is "configured" when at least one source provider (built-in or
        // custom) has both a saved credential and a catalog model. This mirrors
        // `configured_codex_byok_models` / `configured_claude_byok_models`, which
        // the backend readiness gate (`codex_agent_configured_for_settings` /
        // `claude_agent_configured_for_settings`) uses. The earlier form only
        // iterated the built-in `BYOK_SOURCE_PROVIDER_IDS` and skipped custom
        // providers, so a session that configured *only* a custom provider showed
        // BYOK as unconfigured on the welcome screen even though the backend
        // readiness gate already returned true.
        return match definition.family {
            AgentProviderFamily::Codex => !configured_codex_byok_models(paths).is_empty(),
            AgentProviderFamily::Claude => !configured_claude_byok_models(paths).is_empty(),
        };
    }
    if !definition.requires_credential {
        return true;
    }
    if definition.id == TIMIAI_PROVIDER_ID {
        return provider_secret(paths, definition.family, definition.id)
            .map(|secret| !secret.trim().is_empty())
            .unwrap_or(false);
    }
    match definition.family {
        AgentProviderFamily::Codex => codex_provider_key(&codex_config_path(paths), definition.id)
            .map(|key| !key.trim().is_empty())
            .unwrap_or(false),
        AgentProviderFamily::Claude => provider_secret(paths, definition.family, definition.id)
            .map(|secret| !secret.trim().is_empty())
            .unwrap_or(false),
    }
}

fn profile_definitions(family: AgentProviderFamily) -> &'static [ProviderProfileDefinition] {
    match family {
        AgentProviderFamily::Codex => CODEX_PROVIDER_PROFILES,
        AgentProviderFamily::Claude => CLAUDE_PROVIDER_PROFILES,
    }
}

fn profile_definition(
    family: AgentProviderFamily,
    profile_id: &str,
) -> Option<&'static ProviderProfileDefinition> {
    profile_definitions(family)
        .iter()
        .find(|definition| definition.id == profile_id)
}

pub fn select_agent_provider_profile(
    paths: &AppPaths,
    family: AgentProviderFamily,
    profile_id: &str,
) -> Result<AgentSettingsSnapshot> {
    let normalized_profile_id = match family {
        AgentProviderFamily::Codex if codex_is_byok_source(profile_id) => BYOK_PROVIDER_ID,
        AgentProviderFamily::Claude if claude_is_byok_source(profile_id) => BYOK_PROVIDER_ID,
        _ => profile_id,
    };
    let definition = profile_definition(family, normalized_profile_id)
        .ok_or_else(|| anyhow::anyhow!("Unsupported provider profile: {profile_id}"))?;
    let mut settings = load_app_settings(paths);
    match family {
        AgentProviderFamily::Codex => {
            settings.selected_codex_provider_profile_id = Some(definition.id.to_string());
            // The "default" channel has been removed; always run in managed mode.
            settings.codex_connection_mode = CodexConnectionMode::Managed;
            if definition.id == BYOK_PROVIDER_ID {
                write_codex_byok_channel_config(paths)?;
            }
            if definition.requires_credential {
                let api_key = codex_provider_key(&codex_config_path(paths), definition.id)
                    .or_else(|| provider_secret(paths, family, definition.id));
                let Some(api_key) = api_key else {
                    save_app_settings(paths, &settings)?;
                    return Ok(settings_snapshot(paths));
                };
                if !api_key.trim().is_empty() {
                    write_codex_acp_provider_config(paths, definition.id, &api_key)?;
                }
            }
        }
        AgentProviderFamily::Claude => {
            settings.selected_claude_provider_profile_id = Some(definition.id.to_string());
        }
    }
    save_app_settings(paths, &settings)?;
    Ok(settings_snapshot(paths))
}

pub fn save_agent_provider_secret(
    paths: &AppPaths,
    family: AgentProviderFamily,
    profile_id: &str,
    secret: &str,
) -> Result<AgentSettingsSnapshot> {
    let definition = profile_definition(family, profile_id)
        .ok_or_else(|| anyhow::anyhow!("Unsupported provider profile: {profile_id}"))?;
    if !definition.requires_credential {
        anyhow::bail!("{} does not require a credential", definition.label);
    }
    match family {
        AgentProviderFamily::Codex => {
            if definition.id == CUSTOM_PROVIDER_ID {
                save_provider_secret(paths, family, definition.id, secret)?;
                refresh_codex_model_catalog_after_provider_models_change(paths)?;
            } else if codex_is_byok_source(definition.id) {
                save_codex_byok_source_secret(paths, definition.id, secret)?;
            } else {
                save_provider_secret(paths, family, definition.id, secret)?;
                write_codex_acp_provider_config(paths, definition.id, secret)?;
                save_codex_managed_mode_with_profile(paths, definition.id)?;
            }
        }
        AgentProviderFamily::Claude => {
            save_provider_secret(paths, family, definition.id, secret)?;
        }
    }
    set_provider_hidden(paths, definition.id, false)?;
    Ok(settings_snapshot(paths))
}

pub fn remove_custom_provider(paths: &AppPaths, provider: &str) -> Result<AgentSettingsSnapshot> {
    let provider = normalize_codex_provider(provider)?;
    if !is_custom_provider_id(&provider) {
        anyhow::bail!("provider is not custom: {provider}");
    }
    let mut catalog = read_provider_models_catalog(paths)?;
    catalog.providers.remove(&provider);
    catalog.version = PROVIDER_MODELS_VERSION;
    save_provider_models_catalog(paths, &catalog)?;

    let mut secrets = load_provider_secrets(paths);
    secrets.remove(&provider_secret_storage_key(
        AgentProviderFamily::Codex,
        &provider,
    ));
    secrets.remove(&provider_secret_storage_key(
        AgentProviderFamily::Claude,
        &provider,
    ));
    save_provider_secrets(paths, &secrets)?;

    let mut settings = load_app_settings(paths);
    if settings.selected_codex_provider_profile_id.as_deref() == Some(provider.as_str()) {
        settings.selected_codex_provider_profile_id = Some(BYOK_PROVIDER_ID.to_string());
    }
    if settings.selected_claude_provider_profile_id.as_deref() == Some(provider.as_str()) {
        settings.selected_claude_provider_profile_id = Some(BYOK_PROVIDER_ID.to_string());
    }
    save_app_settings(paths, &settings)?;

    clear_codex_provider_config(paths, &provider)?;
    refresh_codex_model_catalog_after_provider_models_change(paths)?;
    sync_codex_api_proxy_model_provider_map_for_paths(paths);
    sync_running_dsh_provider_configuration(paths, Some(provider.as_str()));
    Ok(settings_snapshot(paths))
}
pub fn clear_provider_configuration(
    paths: &AppPaths,
    provider: &str,
) -> Result<AgentSettingsSnapshot> {
    let provider = normalize_model_source_provider(provider)?;
    if is_custom_provider_id(&provider) {
        anyhow::bail!("use remove_custom_provider for custom provider");
    }

    let mut catalog = read_provider_models_catalog(paths)?;
    catalog.providers.remove(&provider);
    catalog.version = PROVIDER_MODELS_VERSION;
    save_provider_models_catalog(paths, &catalog)?;

    let mut secrets = load_provider_secrets(paths);
    secrets.remove(&provider_secret_storage_key(
        AgentProviderFamily::Codex,
        &provider,
    ));
    secrets.remove(&provider_secret_storage_key(
        AgentProviderFamily::Claude,
        &provider,
    ));
    save_provider_secrets(paths, &secrets)?;

    clear_codex_provider_config(paths, &provider)?;
    refresh_codex_model_catalog_after_provider_models_change(paths)?;
    sync_codex_api_proxy_model_provider_map_for_paths(paths);
    sync_running_dsh_provider_configuration(paths, Some(provider.as_str()));
    Ok(settings_snapshot(paths))
}
pub fn save_custom_provider(
    paths: &AppPaths,
    input: CustomProviderInput,
) -> Result<AgentSettingsSnapshot> {
    let label = input.label.trim();
    if label.is_empty() {
        anyhow::bail!("provider label cannot be empty");
    }
    let endpoint = normalize_custom_provider_endpoint(&input.endpoint)?;
    let model_list_url = input
        .model_list_url
        .as_deref()
        .map(str::trim)
        .filter(|url| !url.is_empty())
        .map(normalize_model_list_url)
        .transpose()?;

    let mut catalog = read_provider_models_catalog(paths)?;
    let existing_provider_id = input
        .provider_id
        .as_deref()
        .map(str::trim)
        .filter(|provider_id| !provider_id.is_empty())
        .map(normalize_codex_provider)
        .transpose()?;
    if existing_provider_id
        .as_deref()
        .is_some_and(|provider_id| !is_custom_provider_id(provider_id))
    {
        anyhow::bail!("provider_id must refer to a custom provider");
    }
    let provider_id = unique_custom_provider_id(&catalog, label, existing_provider_id.as_deref());
    let existing_entry = catalog
        .providers
        .get(&provider_id)
        .cloned()
        .unwrap_or_default();
    let api_key = input.api_key.trim();
    if api_key.is_empty()
        && provider_secret(paths, AgentProviderFamily::Codex, &provider_id)
            .map(|secret| secret.trim().is_empty())
            .unwrap_or(true)
    {
        anyhow::bail!("api_key cannot be empty");
    }

    catalog.version = PROVIDER_MODELS_VERSION;
    catalog.providers.insert(
        provider_id.clone(),
        ProviderModelsEntry {
            models: existing_entry.models,
            model_list_url,
            custom: true,
            label: Some(label.to_string()),
            base_url: Some(endpoint),
            protocol: Some(input.protocol),
            port: None,
        },
    );
    save_provider_models_catalog(paths, &catalog)?;
    if !api_key.is_empty() {
        save_provider_secret(paths, AgentProviderFamily::Codex, &provider_id, api_key)?;
    }
    refresh_codex_model_catalog_after_provider_models_change(paths)?;
    sync_codex_api_proxy_model_provider_map_for_paths(paths);
    sync_running_dsh_provider_configuration(paths, None);
    Ok(settings_snapshot(paths))
}

fn normalize_custom_provider_endpoint(endpoint: &str) -> Result<String> {
    let endpoint = endpoint.trim().trim_end_matches('/');
    if endpoint.is_empty() {
        anyhow::bail!("endpoint cannot be empty");
    }
    if !(endpoint.starts_with("https://") || endpoint.starts_with("http://")) {
        anyhow::bail!("endpoint must start with http:// or https://");
    }
    Ok(endpoint.to_string())
}
pub fn save_provider_models(
    paths: &AppPaths,
    provider: &str,
    models: Vec<workspace_model::ModelAttributesInput>,
) -> Result<AgentSettingsSnapshot> {
    save_provider_models_with_model_list_url(paths, provider, models, None)
}

pub fn save_provider_models_with_model_list_url(
    paths: &AppPaths,
    provider: &str,
    models: Vec<workspace_model::ModelAttributesInput>,
    model_list_url: Option<String>,
) -> Result<AgentSettingsSnapshot> {
    let provider = normalize_model_source_provider(provider)?;
    let models = normalize_model_entries(models)?;
    let mut catalog = read_provider_models_catalog(paths)?;
    let existing_model_list_url = catalog
        .providers
        .get(&provider)
        .and_then(|entry| entry.model_list_url.clone());
    let model_list_url = match model_list_url {
        Some(url) => Some(normalize_model_list_url(&url)?),
        None => existing_model_list_url,
    };
    catalog.version = PROVIDER_MODELS_VERSION;
    let mut entry = catalog.providers.remove(&provider).unwrap_or_default();
    entry.models = models;
    entry.model_list_url = model_list_url;
    catalog.providers.insert(provider.clone(), entry);
    catalog.hidden_providers.remove(&provider);
    save_provider_models_catalog(paths, &catalog)?;
    refresh_codex_model_catalog_after_provider_models_change(paths)?;
    // Keep the in-process Codex API proxy's per-model provider map (which
    // carries each model's authored `reasoning_effort`) in sync with the
    // saved catalog so the kimi output_config.effort injection and any other
    // effort-driven proxying pick up the new value immediately.
    sync_codex_api_proxy_model_provider_map_for_paths(paths);
    sync_running_dsh_provider_configuration(paths, None);
    Ok(settings_snapshot(paths))
}

pub async fn fetch_provider_models_from_url(
    paths: &AppPaths,
    provider: &str,
    model_list_url: &str,
) -> Result<Vec<String>> {
    let provider = normalize_model_source_provider(provider)?;
    let model_list_url = normalize_model_list_url(model_list_url)?;
    let api_key = byok_source_secret(paths, AgentProviderFamily::Codex, &provider)
        .or_else(|| byok_source_secret(paths, AgentProviderFamily::Claude, &provider));
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(25))
        .build()?;
    let mut request = client.get(model_list_url.as_str());
    if let Some(api_key) = api_key.as_deref().filter(|key| !key.trim().is_empty()) {
        request = request.bearer_auth(api_key.trim());
    }
    let response = request
        .send()
        .await
        .with_context(|| format!("failed to request model list URL {model_list_url}"))?;
    let status = response.status();
    let body = response
        .text()
        .await
        .context("failed to read model list response")?;
    if !status.is_success() {
        anyhow::bail!("model list URL returned {status}: {body}");
    }
    parse_provider_models_response(&body)
}

pub async fn sync_provider_models_from_url(
    paths: &AppPaths,
    provider: &str,
    model_list_url: &str,
) -> Result<AgentSettingsSnapshot> {
    let models = fetch_provider_models_from_url(paths, provider, model_list_url).await?;
    let entries = models
        .into_iter()
        .map(workspace_model::ModelAttributesInput::from_slug)
        .collect();
    save_provider_models_with_model_list_url(
        paths,
        provider,
        entries,
        Some(model_list_url.to_string()),
    )
}

pub fn reset_provider_models(paths: &AppPaths, provider: &str) -> Result<AgentSettingsSnapshot> {
    let provider = normalize_model_source_provider(provider)?;
    let mut catalog = read_provider_models_catalog(paths)?;
    if is_custom_provider_id(&provider) {
        if let Some(entry) = catalog.providers.get_mut(&provider) {
            entry.models.clear();
            entry.model_list_url = None;
        }
    } else {
        catalog.providers.remove(&provider);
    }
    catalog.version = PROVIDER_MODELS_VERSION;
    save_provider_models_catalog(paths, &catalog)?;
    refresh_codex_model_catalog_after_provider_models_change(paths)?;
    sync_running_dsh_provider_configuration(paths, None);
    Ok(settings_snapshot(paths))
}

/// Save the CodeBuddy proxy configuration: port goes into the provider-models
/// catalog, API key into the secrets store. The proxy URL is derived from the
/// port at read time, never persisted directly.
///
/// An empty `api_key` is treated as "leave the stored key unchanged" so that
/// re-saving (the frontend clears the key draft after each save for security)
/// does not wipe a previously configured key. To remove the key, use
/// [`clear_codebuddy_config`].
pub fn save_codebuddy_config(
    paths: &AppPaths,
    port: Option<u16>,
    api_key: String,
    internet_environment: String,
    debug: bool,
) -> Result<AgentSettingsSnapshot> {
    let port = port.unwrap_or(CODEBUDDY_DEFAULT_PORT);
    let mut catalog = read_provider_models_catalog(paths)?;
    let entry = catalog
        .providers
        .entry(CODEBUDDY_PROVIDER_ID.to_string())
        .or_default();
    entry.port = Some(port);
    entry.model_list_url = Some(codebuddy_model_list_url(port));
    catalog.version = PROVIDER_MODELS_VERSION;
    save_provider_models_catalog(paths, &catalog)?;

    let trimmed = api_key.trim();
    let mut secrets = load_provider_secrets(paths);
    if trimmed.is_empty() {
        // Empty key means "unchanged"; keep any previously stored key.
    } else {
        secrets.insert(CODEBUDDY_SECRET_KEY.to_string(), trimmed.to_string());
    }
    let env = match internet_environment.trim() {
        "ioa" => "ioa",
        _ => "internal",
    };
    secrets.insert(CODEBUDDY_INTERNET_ENV_KEY.to_string(), env.to_string());
    secrets.insert(
        CODEBUDDY_DEBUG_KEY.to_string(),
        if debug { "true" } else { "false" }.to_string(),
    );
    save_provider_secrets(paths, &secrets)?;

    Ok(settings_snapshot(paths))
}

/// Clear the CodeBuddy proxy configuration (port + API key).
pub fn clear_codebuddy_config(paths: &AppPaths) -> Result<AgentSettingsSnapshot> {
    let mut catalog = read_provider_models_catalog(paths)?;
    if let Some(entry) = catalog.providers.get_mut(CODEBUDDY_PROVIDER_ID) {
        entry.port = None;
        entry.model_list_url = None;
    }
    catalog.version = PROVIDER_MODELS_VERSION;
    save_provider_models_catalog(paths, &catalog)?;

    let mut secrets = load_provider_secrets(paths);
    secrets.remove(CODEBUDDY_SECRET_KEY);
    secrets.remove(CODEBUDDY_INTERNET_ENV_KEY);
    secrets.remove(CODEBUDDY_DEBUG_KEY);
    save_provider_secrets(paths, &secrets)?;

    Ok(settings_snapshot(paths))
}

pub fn select_claude_fast_model(
    paths: &AppPaths,
    model_id: Option<String>,
) -> Result<AgentSettingsSnapshot> {
    let model_id = model_id.and_then(|model| {
        let trimmed = model.trim().to_string();
        (!trimmed.is_empty()).then_some(trimmed)
    });
    if let Some(model_id) = &model_id {
        let options = claude_fast_model_options(paths);
        if !options.iter().any(|option| &option.id == model_id) {
            anyhow::bail!("Unsupported Claude fast model: {model_id}");
        }
    }

    let mut settings = load_app_settings(paths);
    settings.claude.fast_model = model_id;
    save_app_settings(paths, &settings)?;
    Ok(settings_snapshot(paths))
}

pub fn save_codex_acp_provider_key(
    paths: &AppPaths,
    provider: &str,
    api_key: &str,
) -> Result<AgentSettingsSnapshot> {
    let provider = normalize_codex_provider(provider)?;
    if codex_is_byok_source(&provider) {
        save_codex_byok_source_secret(paths, &provider, api_key)?;
        save_codex_managed_mode_with_profile(paths, BYOK_PROVIDER_ID)?;
        return Ok(settings_snapshot(paths));
    }
    write_codex_acp_provider_config(paths, &provider, api_key)?;
    save_codex_managed_mode_with_profile(paths, &provider)?;
    Ok(settings_snapshot(paths))
}

pub fn select_codex_acp_provider(
    paths: &AppPaths,
    provider: &str,
) -> Result<AgentSettingsSnapshot> {
    let provider = normalize_codex_provider(provider)?;
    let config_path = codex_config_path(paths);
    let Some(api_key) = codex_provider_key(&config_path, &provider)
        .or_else(|| provider_secret(paths, AgentProviderFamily::Codex, &provider))
    else {
        anyhow::bail!("请先填写并保存 {} API key", provider_label(&provider));
    };
    if api_key.trim().is_empty() {
        anyhow::bail!("请先填写并保存 {} API key", provider_label(&provider));
    }

    if codex_is_byok_source(&provider) {
        save_codex_byok_source_secret(paths, &provider, &api_key)?;
        save_codex_managed_mode_with_profile(paths, BYOK_PROVIDER_ID)?;
        return Ok(settings_snapshot(paths));
    }

    write_codex_acp_provider_config(paths, &provider, &api_key)?;
    save_codex_managed_mode_with_profile(
        paths,
        if codex_is_byok_source(&provider) {
            BYOK_PROVIDER_ID
        } else {
            provider.as_str()
        },
    )?;
    Ok(settings_snapshot(paths))
}

fn save_codex_managed_mode_with_profile(paths: &AppPaths, profile_id: &str) -> Result<()> {
    let mut settings = load_app_settings(paths);
    settings.codex_connection_mode = CodexConnectionMode::Managed;
    settings.selected_codex_provider_profile_id = Some(
        if codex_is_byok_source(profile_id) {
            BYOK_PROVIDER_ID
        } else {
            profile_id
        }
        .to_string(),
    );
    save_app_settings(paths, &settings)?;
    Ok(())
}

pub fn refresh_codex_acp_config_for_launch(paths: &AppPaths) -> Result<()> {
    let settings = load_app_settings(paths);

    let selected_profile_id = selected_codex_provider_profile_id(paths, &settings);
    match selected_profile_id.as_str() {
        BYOK_PROVIDER_ID => write_codex_byok_channel_config(paths),
        provider => {
            let Some(api_key) = codex_provider_key(&codex_config_path(paths), provider)
                .or_else(|| provider_secret(paths, AgentProviderFamily::Codex, &provider))
                .filter(|key| !key.trim().is_empty())
            else {
                return Ok(());
            };
            write_codex_acp_provider_config(paths, &provider, &api_key)
        }
    }
}
/// Remove Codex config keys that newer Codex releases ignore. They are kept
/// nowhere else: output limits come from the model catalog, and provider
/// credentials come from `env_key` + the process environment.
fn strip_deprecated_codex_config(paths: &AppPaths, doc: &mut DocumentMut) {
    doc.remove("model_max_output_tokens");
    doc.remove("preferred_auth_method");
    if let Some(providers) = doc
        .get_mut("model_providers")
        .and_then(|item| item.as_table_mut())
    {
        for (name, provider) in providers.iter_mut() {
            if let Some(table) = provider.as_table_mut()
                && let Some(key) = table
                    .remove("api_key")
                    .and_then(|item| item.as_str().map(str::to_string))
            {
                save_codex_provider_key_file(paths, name.get(), &key);
            }
        }
    }
}

fn codex_config_string(config_path: &Path, doc: &mut DocumentMut) -> String {
    let root = config_path
        .parent()
        .map(AppPaths::from_root)
        .unwrap_or_else(|| AppPaths::from_root(config_path));
    strip_deprecated_codex_config(&root, doc);
    doc.to_string()
}

/// Point config.toml at `model_value` and materialize the provider table it
/// needs before a live session switches models.
pub(crate) fn prepare_codex_config_for_model(paths: &AppPaths, model_value: &str) -> Result<()> {
    let path = codex_config_path(paths);
    paths.ensure_root()?;
    let mut doc = std::fs::read_to_string(&path)
        .ok()
        .and_then(|content| content.parse::<DocumentMut>().ok())
        .unwrap_or_else(DocumentMut::new);
    doc["model"] = value(model_value);
    std::fs::write(&path, doc.to_string())
        .with_context(|| format!("failed to write Codex config {}", path.display()))?;
    write_codex_byok_channel_config(paths)
}

fn write_codex_byok_channel_config(paths: &AppPaths) -> Result<()> {
    paths.ensure_root()?;
    let path = codex_config_path(paths);
    let mut doc = if path.exists() {
        let content = std::fs::read_to_string(&path)
            .with_context(|| format!("failed to read Codex config {}", path.display()))?;
        content
            .parse::<DocumentMut>()
            .with_context(|| format!("failed to parse Codex config {}", path.display()))?
    } else {
        DocumentMut::new()
    };

    let (default_model_entry, default_model_provider) =
        catalog_models_for_provider_with_paths(paths, BYOK_PROVIDER_ID)
            .into_iter()
            .next()
            .unwrap_or_else(|| {
                (
                    workspace_model::ModelCatalogEntry::from_slug(TIMIAI_CODEX_MODEL),
                    TIMIAI_PROVIDER_ID.to_string(),
                )
            });
    let default_model = default_model_entry.slug.clone();
    let default_model_slug = byok_encoded_model_slug(&default_model, &default_model_provider);
    let raw_active_model = doc
        .get("model")
        .and_then(|item| item.as_str())
        .map(str::trim)
        .filter(|model| !model.is_empty());
    let active_model_slug = raw_active_model
        .map(|model| repair_byok_model_slug_with_paths(paths, model, None))
        .unwrap_or(default_model_slug);
    let active_model_provider =
        byok_source_provider_for_model_with_paths(paths, &active_model_slug, None);
    let active_upstream_model = byok_upstream_model_for_model_with_hint(&active_model_slug, None);
    let active_provider_key =
        byok_source_secret(paths, AgentProviderFamily::Codex, &active_model_provider);
    let runtime_provider = codex_runtime_provider_for_source(paths, &active_model_provider);
    doc["model"] = value(active_model_slug.as_str());
    doc["model_provider"] = value(runtime_provider);
    doc["preferred_auth_method"] = value(CODEX_AUTH_METHOD_API_KEY);
    // Omit `model_context_window`: it is a global override in Codex that
    // clamps every model's window to this value, so writing the launch
    // model's window would cap a later session-level switch. Letting Codex
    // read each model's `context_window` from `model_catalog_json` makes the
    // window follow the active model. Strip any stale value too.
    let active_entry =
        lookup_model_attributes_for_active(paths, &active_upstream_model, &active_model_provider);
    let active_resolved = resolve_model_attributes(
        active_entry.as_ref(),
        &active_upstream_model,
        &active_model_provider,
    );
    doc.remove("model_context_window");
    doc["model_max_output_tokens"] = value(active_resolved.max_output_tokens);
    doc["model_reasoning_effort"] = value(active_resolved.reasoning_effort.as_codex_str());
    doc["model_catalog_json"] = value(
        codex_model_catalog_path(paths)
            .to_string_lossy()
            .to_string(),
    );
    // Start the local BYOK proxy and register every configured source provider
    // key BEFORE writing the provider table's base_url. The proxy may bind to a
    // non-default port (e.g. 17852 when another Kodex process already holds
    // 17851); `codex_proxy_base_url()` only reflects the actually-bound port
    // after `ensure_codex_api_proxy` has run, so the config must be written
    // afterwards to avoid pointing codex-acp at a stale port — which surfaces as
    // "API key is not configured for <provider>" 401s against the wrong proxy.
    for source_provider in byok_source_provider_ids(paths) {
        if let Some(key) = byok_source_secret(paths, AgentProviderFamily::Codex, &source_provider) {
            acp_core::ensure_codex_api_proxy(&source_provider, &key);
        }
    }
    acp_core::ensure_codex_api_proxy(BYOK_PROVIDER_ID, "byok");
    write_codex_byok_provider_table(&mut doc);
    if let Some(key) = active_provider_key {
        write_codex_provider_table_for_paths(&mut doc, paths, &active_model_provider, &key);
    }
    std::fs::write(&path, codex_config_string(&path, &mut doc))
        .with_context(|| format!("failed to write Codex config {}", path.display()))?;
    write_codex_acp_model_catalog(paths, BYOK_PROVIDER_ID)?;
    sync_codex_api_proxy_model_provider_map_for_paths(paths);
    Ok(())
}

pub fn write_codex_acp_provider_config(
    paths: &AppPaths,
    provider: &str,
    api_key: &str,
) -> Result<()> {
    let provider = normalize_codex_provider(provider)?;
    let key = api_key.trim();
    if key.is_empty() {
        anyhow::bail!("api_key cannot be empty");
    }

    paths.ensure_root()?;
    let path = codex_config_path(paths);
    let mut doc = if path.exists() {
        let content = std::fs::read_to_string(&path)
            .with_context(|| format!("failed to read Codex config {}", path.display()))?;
        content
            .parse::<DocumentMut>()
            .with_context(|| format!("failed to parse Codex config {}", path.display()))?
    } else {
        DocumentMut::new()
    };

    let (default_model_entry, default_model_provider) = if provider == BYOK_PROVIDER_ID {
        catalog_models_for_provider_with_paths(paths, BYOK_PROVIDER_ID)
            .into_iter()
            .next()
            .unwrap_or_else(|| {
                (
                    workspace_model::ModelCatalogEntry::from_slug(TIMIAI_CODEX_MODEL),
                    TIMIAI_PROVIDER_ID.to_string(),
                )
            })
    } else {
        (
            workspace_model::ModelCatalogEntry::from_slug(default_model_for_provider_with_paths(
                paths, &provider,
            )),
            provider.clone(),
        )
    };
    let default_model = default_model_entry.slug.clone();
    let active_provider = codex_runtime_provider_for_source(paths, &default_model_provider);
    doc["model"] = value(byok_encoded_model_slug(
        &default_model,
        &default_model_provider,
    ));
    doc["model_provider"] = value(&active_provider);
    doc["preferred_auth_method"] = value(CODEX_AUTH_METHOD_API_KEY);
    let default_entry =
        lookup_model_attributes_for_active(paths, &default_model, &default_model_provider);
    let default_resolved = resolve_model_attributes(
        default_entry.as_ref(),
        &default_model,
        &default_model_provider,
    );
    // Omit `model_context_window` (global override); resolve per-model from
    // `model_catalog_json`. Strip any stale value too.
    doc.remove("model_context_window");
    doc["model_max_output_tokens"] = value(default_resolved.max_output_tokens);
    doc["model_reasoning_effort"] = value(default_resolved.reasoning_effort.as_codex_str());
    doc["model_catalog_json"] = value(
        codex_model_catalog_path(paths)
            .to_string_lossy()
            .to_string(),
    );
    write_codex_provider_table_for_paths(&mut doc, paths, &provider, key);
    write_codex_byok_provider_table(&mut doc);

    std::fs::write(&path, codex_config_string(&path, &mut doc))
        .with_context(|| format!("failed to write Codex config {}", path.display()))?;
    write_codex_acp_model_catalog(
        paths,
        catalog_provider_for_active_provider(&active_provider),
    )?;
    sync_codex_api_proxy_model_provider_map_for_paths(paths);
    Ok(())
}

fn save_codex_byok_source_secret(paths: &AppPaths, provider: &str, api_key: &str) -> Result<()> {
    let provider = normalize_codex_provider(provider)?;
    if provider == BYOK_PROVIDER_ID {
        anyhow::bail!("{} is not a BYOK model source", provider_label(&provider));
    }
    let key = api_key.trim();
    if key.is_empty() {
        anyhow::bail!("api_key cannot be empty");
    }

    paths.ensure_root()?;
    let path = codex_config_path(paths);
    let mut doc = if path.exists() {
        let content = std::fs::read_to_string(&path)
            .with_context(|| format!("failed to read Codex config {}", path.display()))?;
        content
            .parse::<DocumentMut>()
            .with_context(|| format!("failed to parse Codex config {}", path.display()))?
    } else {
        DocumentMut::new()
    };

    let active_provider = doc
        .get("model_provider")
        .and_then(|item| item.as_str())
        .and_then(|provider| normalize_codex_provider(provider).ok())
        .unwrap_or_else(|| BYOK_PROVIDER_ID.to_string());

    write_codex_provider_table_for_paths(&mut doc, paths, &provider, key);
    write_codex_byok_provider_table(&mut doc);

    if active_provider == BYOK_PROVIDER_ID || codex_is_byok_source(&active_provider) {
        let source_provider_hint =
            codex_is_byok_source(&active_provider).then_some(active_provider.as_str());
        let runtime_provider = BYOK_PROVIDER_ID;
        doc["model_provider"] = value(runtime_provider);
        let active_model = doc
            .get("model")
            .and_then(|item| item.as_str())
            .unwrap_or_else(|| default_model_for_provider(&provider))
            .to_string();
        let active_model_slug =
            repair_byok_model_slug_with_paths(paths, &active_model, source_provider_hint);
        if active_model_slug != active_model {
            doc["model"] = value(active_model_slug.clone());
        }
        let active_source_provider =
            byok_source_provider_for_model_with_hint(&active_model_slug, source_provider_hint);
        let active_upstream_model =
            byok_upstream_model_for_model_with_hint(&active_model_slug, source_provider_hint);
        if doc.get("preferred_auth_method").is_none() {
            doc["preferred_auth_method"] = value(CODEX_AUTH_METHOD_API_KEY);
        }
        // Omit `model_context_window` (global override); let Codex resolve it
        // per-model from `model_catalog_json`.
        let active_entry = lookup_model_attributes_for_active(
            paths,
            &active_upstream_model,
            &active_source_provider,
        );
        let active_resolved = resolve_model_attributes(
            active_entry.as_ref(),
            &active_upstream_model,
            &active_source_provider,
        );
        doc["model_max_output_tokens"] = value(active_resolved.max_output_tokens);
        if doc.get("model_reasoning_effort").is_none() {
            doc["model_reasoning_effort"] = value(active_resolved.reasoning_effort.as_codex_str());
        }
        if doc.get("model_catalog_json").is_none() {
            doc["model_catalog_json"] = value(
                codex_model_catalog_path(paths)
                    .to_string_lossy()
                    .to_string(),
            );
        }
    }

    std::fs::write(&path, codex_config_string(&path, &mut doc))
        .with_context(|| format!("failed to write Codex config {}", path.display()))?;
    if active_provider == BYOK_PROVIDER_ID || codex_is_byok_source(&active_provider) {
        write_codex_acp_model_catalog(paths, BYOK_PROVIDER_ID)?;
        sync_codex_api_proxy_model_provider_map_for_paths(paths);
    }
    Ok(())
}

/// A native Responses custom provider needs no protocol adaptation. Give it
/// its own Codex provider id so switching between it and a proxy-backed BYOK
/// model also switches the upstream connection.
fn codex_runtime_provider_for_source(paths: &AppPaths, source_provider: &str) -> String {
    if codex_direct_responses_base_url(paths, source_provider).is_some() {
        source_provider.to_string()
    } else {
        BYOK_PROVIDER_ID.to_string()
    }
}

fn codex_direct_responses_base_url(paths: &AppPaths, provider: &str) -> Option<String> {
    if !is_custom_provider_id(provider) {
        return None;
    }
    let entry = custom_provider_entry(paths, provider)?;
    if entry.protocol != Some(CustomProviderProtocol::Responses) {
        return None;
    }
    let endpoint = entry.base_url?.trim().trim_end_matches('/').to_string();
    (!endpoint.is_empty()).then(|| {
        endpoint
            .strip_suffix("/responses")
            .unwrap_or(&endpoint)
            .to_string()
    })
}

fn catalog_provider_for_active_provider(provider: &str) -> &str {
    if provider == BYOK_PROVIDER_ID {
        BYOK_PROVIDER_ID
    } else {
        provider
    }
}

fn codex_selected_catalog_provider(paths: &AppPaths) -> String {
    let settings = load_app_settings(paths);
    selected_codex_provider_profile_id(paths, &settings)
}

fn codex_is_byok_source(provider: &str) -> bool {
    BYOK_SOURCE_PROVIDER_IDS.contains(&provider) || is_custom_provider_id(provider)
}

fn claude_is_byok_source(provider: &str) -> bool {
    BYOK_SOURCE_PROVIDER_IDS.contains(&provider) || is_custom_provider_id(provider)
}

fn byok_source_provider_ids(paths: &AppPaths) -> Vec<String> {
    let mut providers = BYOK_SOURCE_PROVIDER_IDS
        .iter()
        .map(|provider| (*provider).to_string())
        .collect::<Vec<_>>();
    // Custom providers come from a BTreeMap (already sorted); append them after
    // the built-in sources so the latter keep their declared precedence (e.g.
    // timiai wins over commandcode for duplicate models). A global sort would
    // reorder the built-ins alphabetically and break that precedence.
    providers.extend(
        custom_provider_entries(paths)
            .into_iter()
            .map(|(provider, _)| provider),
    );
    providers.dedup();
    providers
}

fn custom_catalog_models_for_provider(
    paths: &AppPaths,
    provider: &str,
) -> Option<Vec<workspace_model::ModelCatalogEntry>> {
    let provider = normalize_codex_provider(provider).ok()?;
    let catalog = load_provider_models_catalog(paths);
    let models = catalog.providers.get(&provider)?.models.clone();
    (!models.is_empty()).then_some(models)
}

fn custom_model_list_url_for_provider(paths: &AppPaths, provider: &str) -> Option<String> {
    let provider = normalize_codex_provider(provider).ok()?;
    let catalog = load_provider_models_catalog(paths);
    catalog
        .providers
        .get(&provider)?
        .model_list_url
        .as_ref()
        .map(|url| url.trim())
        .filter(|url| !url.is_empty())
        .map(str::to_string)
}

fn effective_catalog_models_for_provider(
    paths: &AppPaths,
    provider: &str,
) -> Vec<workspace_model::ModelCatalogEntry> {
    if let Some(models) = custom_catalog_models_for_provider(paths, provider) {
        return models;
    }
    default_catalog_models_for_provider(provider)
        .iter()
        .map(|model| workspace_model::ModelCatalogEntry::from_slug(*model))
        .collect()
}

/// Slug-only projection of `effective_catalog_models_for_provider`. Use when
/// a caller only needs the bare slug list (most non-launch consumers).
fn effective_catalog_model_slugs_for_provider(paths: &AppPaths, provider: &str) -> Vec<String> {
    effective_catalog_models_for_provider(paths, provider)
        .into_iter()
        .map(|entry| entry.slug)
        .collect()
}

fn configured_codex_byok_models(paths: &AppPaths) -> Vec<String> {
    let mut models = Vec::new();
    for provider in byok_source_provider_ids(paths) {
        if byok_source_secret(paths, AgentProviderFamily::Codex, &provider).is_none() {
            continue;
        }
        for model in effective_catalog_model_slugs_for_provider(paths, &provider) {
            let display_name = byok_display_model_name(&model, &provider);
            if !models.contains(&display_name) {
                models.push(display_name);
            }
        }
    }
    models
}

fn byok_source_secret(
    paths: &AppPaths,
    family: AgentProviderFamily,
    provider: &str,
) -> Option<String> {
    provider_secret(paths, family, provider)
        .filter(|secret| !secret.trim().is_empty())
        .or_else(|| {
            codex_provider_key(&codex_config_path(paths), provider)
                .filter(|secret| !secret.trim().is_empty())
        })
}

fn codex_deepseek_key_configured(path: &Path) -> bool {
    codex_provider_key(path, DEEPSEEK_PROVIDER_ID)
        .map(|key| !key.trim().is_empty())
        .unwrap_or(false)
}

fn codex_active_provider(path: &Path) -> String {
    let Ok(content) = std::fs::read_to_string(path) else {
        return BYOK_PROVIDER_ID.to_string();
    };
    let Ok(doc) = content.parse::<DocumentMut>() else {
        return BYOK_PROVIDER_ID.to_string();
    };
    doc.get("model_provider")
        .and_then(|item| item.as_str())
        .and_then(|provider| normalize_codex_provider(provider).ok())
        .unwrap_or_else(|| BYOK_PROVIDER_ID.to_string())
}

fn codex_provider_keys(paths: &AppPaths) -> Vec<(String, String)> {
    let path = codex_config_path(paths);
    let mut providers = Vec::new();
    if codex_active_provider(&path) == BYOK_PROVIDER_ID {
        providers.push(BYOK_PROVIDER_ID.to_string());
    }
    providers.extend(byok_source_provider_ids(paths));
    providers
        .into_iter()
        .filter_map(|provider| {
            let key = byok_source_secret(paths, AgentProviderFamily::Codex, &provider)
                .filter(|key| !key.trim().is_empty())
                .or_else(|| {
                    // The proxy wrapper itself is authenticated by Codex with
                    // a fixed placeholder; its upstream credential comes from
                    // the source-provider env vars above.
                    (provider == BYOK_PROVIDER_ID).then(|| BYOK_PROVIDER_ID.to_string())
                })?;
            Some((env_key_for_provider(&provider).to_string(), key))
        })
        .collect()
}

fn codex_model_provider_map_env(paths: &AppPaths) -> Option<(String, String)> {
    let active = codex_selected_catalog_provider(paths);
    if active == CODEX_DEFAULT_PROVIDER_ID {
        return None;
    }
    // Index every configured source provider (not only the currently selected
    // one) so the local codex_api_proxy can route any of them — including the
    // dsh harness, which speaks to whichever provider a session selects and
    // needs the proxy to know that provider's upstream base_url + api_key.
    let mut entries: Vec<(workspace_model::ModelCatalogEntry, String)> = Vec::new();
    for provider in byok_source_provider_ids(paths) {
        // Custom/byok providers need a configured secret to be routable
        // through the proxy; a built-in catalog provider (timiai, deepseek,
        // ...) is always indexed so legacy configs that reference it without
        // a stored secret still surface their model routes — mirroring the
        // previous single-provider behavior that never checked a secret.
        let is_builtin = profile_definition(AgentProviderFamily::Codex, &provider).is_some();
        if !is_builtin && byok_source_secret(paths, AgentProviderFamily::Codex, &provider).is_none()
        {
            continue;
        }
        entries.extend(
            effective_catalog_models_for_provider(paths, &provider)
                .into_iter()
                .map(|entry| (entry, provider.clone())),
        );
    }
    model_provider_map_env_from_entries(paths, &entries)
}

fn claude_model_provider_map_env(paths: &AppPaths) -> Option<(String, String)> {
    let mut entries: Vec<(workspace_model::ModelCatalogEntry, String)> = Vec::new();
    for provider in byok_source_provider_ids(paths) {
        if byok_source_secret(paths, AgentProviderFamily::Claude, &provider).is_none() {
            continue;
        }
        entries.extend(
            effective_catalog_models_for_provider(paths, &provider)
                .into_iter()
                .map(|entry| (entry, provider.clone())),
        );
    }
    model_provider_map_env_from_entries(paths, &entries)
}

fn model_provider_map_env_from_entries(
    paths: &AppPaths,
    entries: &[(workspace_model::ModelCatalogEntry, String)],
) -> Option<(String, String)> {
    if entries.is_empty() {
        return None;
    }
    let entries = entries
        .iter()
        .map(|(model_entry, provider)| {
            let model = model_entry.slug.as_str(); // Encode BYOK/custom source providers with their fully-qualified
            // `kodex-provider/byok/<provider>/<model>` slug (codex-acp and the
            // proxy index routes by that key). Built-in catalog providers keep
            // the bare provider-scoped slug.
            let encode = codex_is_byok_source(provider);
            let model_id = if encode {
                byok_encoded_model_slug(&model, provider)
            } else {
                model_slug_for_provider(&model, provider).to_string()
            };
            let display_name = if encode {
                byok_display_model_name(&model, provider)
            } else {
                model_entry
                    .display_name
                    .clone()
                    .unwrap_or_else(|| model.to_string())
            };
            let mut entry = json!({
                "model": model_id,
                "display_name": display_name,
                "provider": provider,
                "provider_label": provider_label_for_paths(paths, provider),
            });
            if let Some(effort) = model_entry.reasoning_effort {
                entry["reasoning_effort"] = json!(effort.as_codex_str());
            }
            if is_custom_provider_id(provider) {
                if let Some(custom) = custom_provider_entry(paths, provider) {
                    if let Some(base_url) = custom
                        .base_url
                        .as_deref()
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                    {
                        entry["base_url"] = json!(base_url);
                    }
                    if let Some(protocol) = custom.protocol {
                        entry["protocol"] = json!(custom_provider_protocol_id(protocol));
                    }
                    entry["env_key"] = json!(env_key_for_provider(provider));
                }
            }
            entry
        })
        .collect::<Vec<_>>();
    serde_json::to_string(&entries)
        .ok()
        .map(|value| (KODEX_MODEL_PROVIDER_MAP_ENV.to_string(), value))
}

fn sync_codex_api_proxy_model_provider_map(provider_map: Option<&str>) {
    if let Some(value) = provider_map {
        acp_core::configure_codex_api_proxy_model_provider_map(value);
    } else {
        acp_core::clear_codex_api_proxy_model_provider_map();
    }
}

fn sync_codex_api_proxy_model_provider_map_for_paths(paths: &AppPaths) {
    let provider_map = codex_model_provider_map_env(paths);
    sync_codex_api_proxy_model_provider_map(provider_map.as_ref().map(|(_, value)| value.as_str()));
}

/// Ensure the local `codex_api_proxy` is running and knows every configured
/// source provider (upstream base_url + api_key + model routes) before the
/// dsh harness routes its chat/completions traffic through it.
///
/// The dsh harness calls providers by their bare model slug, so the proxy
/// must resolve provider→upstream via its `provider_configs` / `model_providers`
/// maps. `ensure_codex_api_proxy` registers each provider's api_key;
/// `sync_codex_api_proxy_model_provider_map_for_paths` populates the route
/// maps from the full BYOK catalog (every source provider, not just the
/// currently selected one).
pub fn ensure_dsh_proxy_routing(paths: &AppPaths) {
    for source_provider in byok_source_provider_ids(paths) {
        if let Some(key) = byok_source_secret(paths, AgentProviderFamily::Codex, &source_provider) {
            acp_core::ensure_codex_api_proxy(&source_provider, &key);
        }
    }
    sync_codex_api_proxy_model_provider_map_for_paths(paths);
}

fn codex_active_provider_key(path: &Path) -> Option<(String, String)> {
    let provider = codex_active_provider(path);
    if provider == BYOK_PROVIDER_ID {
        return None;
    }
    let env_key = env_key_for_provider(&provider).to_string();
    codex_provider_key(path, &provider).map(|key| (env_key, key))
}

fn codex_provider_keys_file(paths: &AppPaths) -> std::path::PathBuf {
    paths.root().join("provider-keys.json")
}

/// Native Responses providers use `requires_openai_auth`, so Codex reads the
/// credential from `$CODEX_HOME/auth.json` instead of an env var.
fn write_codex_openai_auth(paths: &AppPaths, api_key: &str) -> anyhow::Result<()> {
    paths.ensure_root()?;
    let path = paths.root().join("auth.json");
    let mut auth = std::fs::read_to_string(&path)
        .ok()
        .and_then(|content| {
            serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&content).ok()
        })
        .unwrap_or_default();
    auth.insert(
        "auth_mode".to_string(),
        serde_json::Value::String("apikey".to_string()),
    );
    auth.insert(
        "OPENAI_API_KEY".to_string(),
        serde_json::Value::String(api_key.to_string()),
    );
    std::fs::write(path, serde_json::to_string_pretty(&auth)?)
        .context("failed to write Codex auth.json")
}

fn save_codex_provider_key_file(paths: &AppPaths, provider: &str, api_key: &str) {
    let path = codex_provider_keys_file(paths);
    let mut keys = std::fs::read_to_string(&path)
        .ok()
        .and_then(|content| {
            serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&content).ok()
        })
        .unwrap_or_default();
    keys.insert(
        provider.to_string(),
        serde_json::Value::String(api_key.to_string()),
    );
    let _ = paths.ensure_root();
    if let Ok(content) = serde_json::to_string_pretty(&keys) {
        let _ = std::fs::write(path, content);
    }
}

fn load_codex_provider_key_file(paths: &AppPaths, provider: &str) -> Option<String> {
    let content = std::fs::read_to_string(codex_provider_keys_file(paths)).ok()?;
    let keys: serde_json::Map<String, serde_json::Value> = serde_json::from_str(&content).ok()?;
    keys.get(provider)
        .and_then(|value| value.as_str())
        .map(str::to_string)
}

fn codex_provider_key(path: &Path, provider: &str) -> Option<String> {
    let from_config = std::fs::read_to_string(path)
        .ok()
        .and_then(|content| content.parse::<DocumentMut>().ok())
        .and_then(|doc| {
            doc.get("model_providers")
                .and_then(|item| item.get(&provider))
                .and_then(|item| item.get("api_key"))
                .and_then(|item| item.as_str())
                .map(str::to_string)
        });
    from_config.or_else(|| {
        path.parent()
            .map(|root| load_codex_provider_key_file(&AppPaths::from_root(root), provider))
            .flatten()
    })
}

fn ensure_codex_acp_env_key(path: &Path) -> Result<()> {
    let content = std::fs::read_to_string(path)
        .with_context(|| format!("failed to read Codex config {}", path.display()))?;
    let mut doc = content
        .parse::<DocumentMut>()
        .with_context(|| format!("failed to parse Codex config {}", path.display()))?;

    let raw_provider = doc
        .get("model_provider")
        .and_then(|item| item.as_str())
        .map(str::to_string);
    let normalized_provider = raw_provider
        .as_deref()
        .and_then(|provider| normalize_codex_provider(provider).ok());
    let provider = normalized_provider
        .clone()
        .unwrap_or_else(|| BYOK_PROVIDER_ID.to_string());
    let repaired_provider = normalized_provider.is_none();
    if repaired_provider {
        doc["model_provider"] = value(provider.as_str());
    }
    if provider == BYOK_PROVIDER_ID || codex_is_byok_source(&provider) {
        let mut changed = repaired_provider;
        let source_provider_hint = codex_is_byok_source(&provider).then_some(provider.as_str());
        write_codex_byok_provider_table(&mut doc);
        let active_model = doc
            .get("model")
            .and_then(|item| item.as_str())
            .unwrap_or_else(|| default_model_for_provider(&provider))
            .to_string();
        let paths_for_repair = path.parent().map(AppPaths::from_root);
        let active_model_slug = paths_for_repair
            .as_ref()
            .map(|paths| {
                repair_byok_model_slug_with_paths(paths, &active_model, source_provider_hint)
            })
            .unwrap_or_else(|| byok_model_slug_with_hint(&active_model, source_provider_hint));
        if active_model_slug != active_model {
            doc["model"] = value(active_model_slug.clone());
            changed = true;
        }
        let active_model_provider =
            byok_source_provider_for_model_with_hint(&active_model_slug, source_provider_hint);
        let runtime_provider = paths_for_repair
            .as_ref()
            .map(|paths| codex_runtime_provider_for_source(paths, &active_model_provider))
            .unwrap_or_else(|| BYOK_PROVIDER_ID.to_string());
        if doc.get("model_provider").and_then(|item| item.as_str()) != Some(&runtime_provider) {
            doc["model_provider"] = value(&runtime_provider);
            changed = true;
        }
        let base_url = paths_for_repair
            .as_ref()
            .and_then(|paths| codex_direct_responses_base_url(paths, &active_model_provider))
            .unwrap_or_else(|| base_url_for_provider(&runtime_provider));
        if !provider_field_eq(&doc, &runtime_provider, "base_url", &base_url) {
            doc["model_providers"][runtime_provider.as_str()]["base_url"] = value(base_url);
            changed = true;
        }
        if doc.get("preferred_auth_method").is_none() {
            doc["preferred_auth_method"] = value(CODEX_AUTH_METHOD_API_KEY);
            changed = true;
        }
        let active_upstream_model =
            byok_upstream_model_for_model_with_hint(&active_model_slug, source_provider_hint);
        // Remove any stale `model_context_window` override so Codex resolves the
        // window per-model from `model_catalog_json` (a global override would
        // clamp a session-level model switch to the launch model's window).
        if doc.get("model_context_window").is_some() {
            doc.remove("model_context_window");
            changed = true;
        }
        let (expected_max_output_tokens, expected_reasoning_effort) = paths_for_repair
            .as_ref()
            .map(|paths| {
                let entry = lookup_model_attributes_for_active(
                    paths,
                    &active_upstream_model,
                    &active_model_provider,
                );
                let resolved = resolve_model_attributes(
                    entry.as_ref(),
                    &active_upstream_model,
                    &active_model_provider,
                );
                (
                    resolved.max_output_tokens,
                    resolved.reasoning_effort.as_codex_str().to_string(),
                )
            })
            .unwrap_or_else(|| {
                (
                    model_max_output_tokens_for_provider(
                        &active_upstream_model,
                        &active_model_provider,
                    ),
                    CODEX_REASONING_EFFORT_NONE.to_string(),
                )
            });
        if doc
            .get("model_max_output_tokens")
            .and_then(|item| item.as_integer())
            != Some(expected_max_output_tokens)
        {
            doc["model_max_output_tokens"] = value(expected_max_output_tokens);
            changed = true;
        }
        if doc.get("model_reasoning_effort").is_none() {
            doc["model_reasoning_effort"] = value(expected_reasoning_effort);
            changed = true;
        }
        if let Some(parent) = path.parent() {
            let paths = AppPaths::from_root(parent);
            let _ = write_codex_acp_model_catalog(
                &paths,
                catalog_provider_for_active_provider(&provider),
            );
        }
        if changed {
            std::fs::write(path, codex_config_string(&path, &mut doc))
                .with_context(|| format!("failed to write Codex config {}", path.display()))?;
        }
        return Ok(());
    }
    let Some(api_key) = codex_provider_key_from_doc(&doc, &provider) else {
        return Ok(());
    };
    if api_key.trim().is_empty() {
        return Ok(());
    }
    let proxy_base_url = acp_core::ensure_codex_api_proxy(&provider, &api_key);
    let active_model = doc
        .get("model")
        .and_then(|item| item.as_str())
        .unwrap_or_else(|| default_model_for_provider(&provider))
        .to_string();
    let mut changed = false;

    let provider_is_table = doc
        .get("model_providers")
        .and_then(|item| item.get(&provider))
        .and_then(|item| item.as_table())
        .is_some();
    if !provider_is_table {
        if let Some(paths) = path.parent().map(AppPaths::from_root) {
            write_codex_provider_table_for_paths(&mut doc, &paths, &provider, &api_key);
        } else {
            let proxy_base_url = acp_core::ensure_codex_api_proxy(&provider, &api_key);
            doc["model_providers"][provider.as_str()]["base_url"] = value(proxy_base_url);
        }
        changed = true;
    } else {
        if !provider_field_eq(&doc, &provider, "name", provider_name(&provider)) {
            doc["model_providers"][provider.as_str()]["name"] = value(provider_name(&provider));
            changed = true;
        }
        let base_url = proxy_base_url.clone();
        if !provider_field_eq(&doc, &provider, "base_url", &base_url) {
            doc["model_providers"][provider.as_str()]["base_url"] = value(base_url);
            changed = true;
        }
        if !provider_field_eq(
            &doc,
            &provider,
            "wire_api",
            wire_api_for_provider(&provider),
        ) {
            doc["model_providers"][provider.as_str()]["wire_api"] =
                value(wire_api_for_provider(&provider));
            changed = true;
        }
        if !provider_field_eq(&doc, &provider, "env_key", &env_key_for_provider(&provider)) {
            doc["model_providers"][provider.as_str()]["env_key"] =
                value(env_key_for_provider(&provider));
            changed = true;
        }
    }
    if doc.get("preferred_auth_method").is_none() {
        doc["preferred_auth_method"] = value(CODEX_AUTH_METHOD_API_KEY);
        changed = true;
    }
    if !provider_field_eq(&doc, &provider, "base_url", &proxy_base_url) {
        doc["model_providers"][provider.as_str()]["base_url"] = value(proxy_base_url);
        changed = true;
    }
    // Remove any stale `model_context_window` override so Codex resolves the
    // window per-model from `model_catalog_json`.
    if doc.get("model_context_window").is_some() {
        doc.remove("model_context_window");
        changed = true;
    }
    let expected_max_output_tokens = model_max_output_tokens_for_provider(&active_model, &provider);
    let (expected_max_output_tokens, expected_reasoning_effort) = path
        .parent()
        .map(AppPaths::from_root)
        .map(|paths| {
            let entry = lookup_model_attributes_for_active(&paths, &active_model, &provider);
            let resolved = resolve_model_attributes(entry.as_ref(), &active_model, &provider);
            (
                resolved.max_output_tokens,
                resolved.reasoning_effort.as_codex_str().to_string(),
            )
        })
        .unwrap_or((
            expected_max_output_tokens,
            CODEX_REASONING_EFFORT_NONE.to_string(),
        ));
    if doc
        .get("model_max_output_tokens")
        .and_then(|item| item.as_integer())
        != Some(expected_max_output_tokens)
    {
        doc["model_max_output_tokens"] = value(expected_max_output_tokens);
        changed = true;
    }
    if doc.get("model_reasoning_effort").is_none() {
        doc["model_reasoning_effort"] = value(expected_reasoning_effort);
        changed = true;
    }
    if let Some(parent) = path.parent() {
        let catalog_path = parent.join("model_catalog.json");
        let catalog_path_string = catalog_path.to_string_lossy().to_string();
        if doc.get("model_catalog_json").and_then(|item| item.as_str())
            != Some(catalog_path_string.as_str())
        {
            doc["model_catalog_json"] = value(catalog_path_string);
            changed = true;
        }
        let paths = AppPaths::from_root(parent);
        let _ = write_codex_acp_model_catalog(&paths, &provider);
    }
    if !changed {
        return Ok(());
    }

    std::fs::write(path, codex_config_string(&path, &mut doc))
        .with_context(|| format!("failed to write Codex config {}", path.display()))
}

fn write_codex_provider_table_for_paths(
    doc: &mut DocumentMut,
    paths: &AppPaths,
    provider: &str,
    api_key: &str,
) {
    if doc
        .get("model_providers")
        .and_then(|item| item.as_table())
        .is_none()
    {
        doc.insert("model_providers", Item::Table(Table::new()));
    }
    let providers = doc["model_providers"]
        .as_table_mut()
        .expect("model_providers should be a table");
    providers.insert(provider, Item::Table(Table::new()));
    let provider_table = providers
        .get_mut(provider)
        .and_then(|item| item.as_table_mut())
        .expect("provider should be a table");
    provider_table.insert("name", value(provider_label_for_paths(paths, provider)));
    let direct_responses = codex_direct_responses_base_url(paths, provider);
    let base_url = direct_responses
        .clone()
        .unwrap_or_else(|| base_url_for_provider(provider));
    provider_table.insert("base_url", value(base_url));
    provider_table.insert("wire_api", value(wire_api_for_provider(provider)));
    if direct_responses.is_some() {
        // Native Responses gateways authenticate through Codex's OpenAI auth
        // store. Explicitly disable WebSockets: CCH closes the stream before
        // response.completed, leaving the turn stuck in reconnect loops.
        provider_table.insert("requires_openai_auth", value(true));
        provider_table.insert("supports_websockets", value(false));
        if !api_key.trim().is_empty() {
            let _ = write_codex_openai_auth(paths, api_key);
        }
    } else {
        provider_table.insert("env_key", value(env_key_for_provider(provider)));
    }
    // Codex 0.168 ignores `api_key`; its credential comes from `env_key` plus
    // the process environment. Keep Kodex's copy out of Codex config so newer
    // Codex releases do not warn about a key they no longer read.
    if !api_key.trim().is_empty() {
        save_codex_provider_key_file(paths, provider, api_key);
    }
}

fn write_codex_byok_provider_table(doc: &mut DocumentMut) {
    if doc
        .get("model_providers")
        .and_then(|item| item.as_table())
        .is_none()
    {
        doc.insert("model_providers", Item::Table(Table::new()));
    }
    let providers = doc["model_providers"]
        .as_table_mut()
        .expect("model_providers should be a table");
    providers.insert(BYOK_PROVIDER_ID, Item::Table(Table::new()));
    let provider_table = providers
        .get_mut(BYOK_PROVIDER_ID)
        .and_then(|item| item.as_table_mut())
        .expect("byok provider should be a table");
    provider_table.insert("name", value(BYOK_PROVIDER_NAME));
    provider_table.insert("base_url", value(base_url_for_provider(BYOK_PROVIDER_ID)));
    provider_table.insert("wire_api", value(wire_api_for_provider(BYOK_PROVIDER_ID)));
    provider_table.insert("env_key", value(BYOK_API_KEY_ENV));
}

fn clear_codex_provider_config(paths: &AppPaths, provider: &str) -> Result<()> {
    let path = codex_config_path(paths);
    if !path.exists() {
        return Ok(());
    }

    let content = std::fs::read_to_string(&path)
        .with_context(|| format!("failed to read Codex config {}", path.display()))?;
    let mut doc = content
        .parse::<DocumentMut>()
        .with_context(|| format!("failed to parse Codex config {}", path.display()))?;
    let mut changed = false;

    if let Some(providers) = doc
        .get_mut("model_providers")
        .and_then(|item| item.as_table_mut())
        && providers.remove(provider).is_some()
    {
        changed = true;
    }

    let active_model_provider = doc
        .get("model")
        .and_then(|item| item.as_str())
        .and_then(|model| decode_provider_model_id(model).map(|(provider, _)| provider));
    if active_model_provider.as_deref() == Some(provider) {
        let (default_model_entry, default_model_provider) =
            catalog_models_for_provider_with_paths(paths, BYOK_PROVIDER_ID)
                .into_iter()
                .next()
                .unwrap_or_else(|| {
                    (
                        workspace_model::ModelCatalogEntry::from_slug(TIMIAI_CODEX_MODEL),
                        TIMIAI_PROVIDER_ID.to_string(),
                    )
                });
        let default_model = default_model_entry.slug.clone();
        let default_model_slug = byok_encoded_model_slug(&default_model, &default_model_provider);
        if doc.get("model").and_then(|item| item.as_str()) != Some(default_model_slug.as_str()) {
            doc["model"] = value(default_model_slug);
        }
        // Remove stale `model_context_window` override; resolve per-model.
        if doc.get("model_context_window").is_some() {
            doc.remove("model_context_window");
        }
        let default_resolved = resolve_model_attributes(
            Some(&default_model_entry),
            &default_model,
            &default_model_provider,
        );
        doc["model_max_output_tokens"] = value(default_resolved.max_output_tokens);
        doc["model_reasoning_effort"] = value(default_resolved.reasoning_effort.as_codex_str());
        changed = true;
    }

    if changed {
        std::fs::write(&path, codex_config_string(&path, &mut doc))
            .with_context(|| format!("failed to write Codex config {}", path.display()))?;
    }
    Ok(())
}
fn codex_proxy_base_url() -> String {
    acp_core::codex_api_proxy_base_url()
}

fn codex_proxy_provider_base_url(provider: &str) -> String {
    format!("{}/providers/{provider}", codex_proxy_base_url())
}

fn normalize_codex_provider(provider: &str) -> Result<String> {
    let normalized = provider.trim().to_ascii_lowercase();
    match normalized.as_str() {
        BYOK_PROVIDER_ID => Ok(BYOK_PROVIDER_ID.to_string()),
        TIMIAI_PROVIDER_ID | "timi" | "timi-ai" | "timi_ai" => Ok(TIMIAI_PROVIDER_ID.to_string()),
        COMMANDCODE_PROVIDER_ID | "command-code" | "command_code" => {
            Ok(COMMANDCODE_PROVIDER_ID.to_string())
        }
        DEEPSEEK_PROVIDER_ID => Ok(DEEPSEEK_PROVIDER_ID.to_string()),
        KIMI_PROVIDER_ID | "kimi" | "kimi-code" => Ok(KIMI_PROVIDER_ID.to_string()),
        MIMO_PROVIDER_ID | "mimo" | "xiaomi-mimo" => Ok(MIMO_PROVIDER_ID.to_string()),
        CUSTOM_PROVIDER_ID | "custom-provider" | "custom_provider" => {
            Ok(CUSTOM_PROVIDER_ID.to_string())
        }
        CODEBUDDY_PROVIDER_ID => Ok(CODEBUDDY_PROVIDER_ID.to_string()),
        other if is_custom_provider_id(other) => Ok(other.to_string()),
        other => anyhow::bail!("Unsupported Codex provider: {other}"),
    }
}

fn default_model_for_provider(provider: &str) -> &'static str {
    match provider {
        BYOK_PROVIDER_ID => model_slug_for_provider(TIMIAI_CODEX_MODEL, TIMIAI_PROVIDER_ID),
        TIMIAI_PROVIDER_ID => model_slug_for_provider(TIMIAI_CODEX_MODEL, TIMIAI_PROVIDER_ID),
        COMMANDCODE_PROVIDER_ID => {
            model_slug_for_provider(COMMANDCODE_MODEL, COMMANDCODE_PROVIDER_ID)
        }
        DEEPSEEK_PROVIDER_ID => model_slug_for_provider(DEEPSEEK_MODEL, DEEPSEEK_PROVIDER_ID),
        KIMI_PROVIDER_ID => model_slug_for_provider(KIMI_MODEL, KIMI_PROVIDER_ID),
        MIMO_PROVIDER_ID => model_slug_for_provider(MIMO_MODEL, MIMO_PROVIDER_ID),
        CUSTOM_PROVIDER_ID => "",
        _ => model_slug_for_provider(TIMIAI_CODEX_MODEL, TIMIAI_PROVIDER_ID),
    }
}

fn default_model_for_provider_with_paths(paths: &AppPaths, provider: &str) -> String {
    let default_model = default_model_for_provider(provider);
    let models = effective_catalog_model_slugs_for_provider(paths, &provider);
    if !default_model.is_empty()
        && models.iter().any(|model| {
            model == default_model || model_slug_for_provider(model, provider) == default_model
        })
    {
        return default_model.to_string();
    }
    models
        .into_iter()
        .next()
        .unwrap_or_else(|| default_model.to_string())
}

fn provider_name(provider: &str) -> &'static str {
    match provider {
        BYOK_PROVIDER_ID => BYOK_PROVIDER_NAME,
        TIMIAI_PROVIDER_ID => TIMIAI_PROVIDER_NAME,
        COMMANDCODE_PROVIDER_ID => COMMANDCODE_PROVIDER_NAME,
        DEEPSEEK_PROVIDER_ID => DEEPSEEK_PROVIDER_NAME,
        KIMI_PROVIDER_ID => KIMI_PROVIDER_NAME,
        MIMO_PROVIDER_ID => MIMO_PROVIDER_NAME,
        CUSTOM_PROVIDER_ID => CUSTOM_PROVIDER_NAME,
        _ => TIMIAI_PROVIDER_NAME,
    }
}

fn provider_label(provider: &str) -> &'static str {
    match provider {
        BYOK_PROVIDER_ID => "BYOK",
        TIMIAI_PROVIDER_ID => TIMIAI_PROVIDER_NAME,
        COMMANDCODE_PROVIDER_ID => COMMANDCODE_PROVIDER_NAME,
        DEEPSEEK_PROVIDER_ID => "DeepSeek",
        KIMI_PROVIDER_ID => "Kimi Code",
        MIMO_PROVIDER_ID => MIMO_PROVIDER_NAME,
        CODEBUDDY_PROVIDER_ID => CODEBUDDY_PROVIDER_NAME,
        CUSTOM_PROVIDER_ID => CUSTOM_PROVIDER_NAME,
        _ => TIMIAI_PROVIDER_NAME,
    }
}

pub(crate) fn provider_label_for_paths(paths: &AppPaths, provider: &str) -> String {
    if is_custom_provider_id(provider) {
        if let Some(label) = custom_provider_entry(paths, provider)
            .and_then(|entry| entry.label)
            .map(|label| label.trim().to_string())
            .filter(|label| !label.is_empty())
        {
            return label;
        }
        return CUSTOM_PROVIDER_NAME.to_string();
    }
    provider_label(&provider).to_string()
}

fn wire_api_for_provider(_provider: &str) -> &'static str {
    CODEX_PROXY_WIRE_API
}

fn env_key_for_provider(provider: &str) -> String {
    match provider {
        BYOK_PROVIDER_ID => BYOK_API_KEY_ENV.to_string(),
        TIMIAI_PROVIDER_ID => TIMIAI_API_KEY_ENV.to_string(),
        COMMANDCODE_PROVIDER_ID => COMMANDCODE_API_KEY_ENV.to_string(),
        DEEPSEEK_PROVIDER_ID => DEEPSEEK_API_KEY_ENV.to_string(),
        KIMI_PROVIDER_ID => KIMI_API_KEY_ENV.to_string(),
        MIMO_PROVIDER_ID => MIMO_API_KEY_ENV.to_string(),
        provider if is_custom_provider_id(provider) => custom_provider_env_key(provider),
        _ => TIMIAI_API_KEY_ENV.to_string(),
    }
}

fn base_url_for_provider(provider: &str) -> String {
    match provider {
        BYOK_PROVIDER_ID => codex_proxy_base_url(),
        TIMIAI_PROVIDER_ID => codex_proxy_provider_base_url(TIMIAI_PROVIDER_ID),
        COMMANDCODE_PROVIDER_ID => codex_proxy_provider_base_url(COMMANDCODE_PROVIDER_ID),
        DEEPSEEK_PROVIDER_ID => codex_proxy_provider_base_url(DEEPSEEK_PROVIDER_ID),
        KIMI_PROVIDER_ID => codex_proxy_provider_base_url(KIMI_PROVIDER_ID),
        MIMO_PROVIDER_ID => codex_proxy_provider_base_url(MIMO_PROVIDER_ID),
        CUSTOM_PROVIDER_ID => codex_proxy_provider_base_url(CUSTOM_PROVIDER_ID),
        _ => codex_proxy_base_url(),
    }
}

fn codex_model_catalog_path(paths: &AppPaths) -> PathBuf {
    paths.root().join("model_catalog.json")
}

fn refresh_codex_model_catalog_after_provider_models_change(paths: &AppPaths) -> Result<()> {
    let config_path = codex_config_path(paths);
    if !config_path.exists() {
        return Ok(());
    }
    let provider = codex_selected_catalog_provider(paths);
    if provider == CODEX_DEFAULT_PROVIDER_ID {
        return Ok(());
    }
    write_codex_acp_model_catalog(paths, &provider)
}

pub fn remote_codex_model_catalog_content(paths: &AppPaths) -> Result<Option<String>> {
    if load_app_settings(paths).codex_connection_mode == CodexConnectionMode::Default {
        return Ok(None);
    }
    let provider = codex_selected_catalog_provider(paths);
    if provider == CODEX_DEFAULT_PROVIDER_ID {
        return Ok(None);
    }
    codex_acp_model_catalog_content(paths, &provider).map(Some)
}

fn write_codex_acp_model_catalog(paths: &AppPaths, provider: &str) -> Result<()> {
    let path = codex_model_catalog_path(paths);
    let content = codex_acp_model_catalog_content(paths, provider)?;
    std::fs::write(&path, content)
        .with_context(|| format!("failed to write Codex model catalog {}", path.display()))
}

fn codex_acp_model_catalog_content(paths: &AppPaths, provider: &str) -> Result<String> {
    let catalog_models = catalog_models_for_provider_with_paths(paths, provider);
    // The direct app-server always receives the provider-qualified BYOK slug,
    // regardless of which provider triggered this catalog write. Always emit
    // that form as the primary entry; the bare alias below covers legacy/acp
    // callers that still send a bare slug.
    let encode_provider_models = true;
    let mut bare_slug_counts = std::collections::HashMap::<&str, usize>::new();
    for (entry, _) in &catalog_models {
        *bare_slug_counts.entry(entry.slug.as_str()).or_default() += 1;
    }
    let mut models = Vec::new();
    for (priority, (entry, source_provider)) in catalog_models.iter().enumerate() {
        let source_provider_label = provider_label_for_paths(paths, source_provider);
        let primary = codex_acp_model_catalog_entry(
            entry,
            source_provider,
            &source_provider_label,
            priority,
            encode_provider_models,
        );
        let primary_slug = primary["slug"].as_str().unwrap_or_default().to_string();
        models.push(primary);
        // The direct app-server receives the bare upstream model slug (the
        // bridge strips the provider prefix), so a qualified-only catalog
        // makes Codex warn about missing metadata. The bare alias is always
        // emitted; for a slug shared by several providers its limits are the
        // conservative intersection, while the qualified entries above keep
        // each provider's exact metadata for legacy/UI use.
        if encode_provider_models && primary_slug != entry.slug {
            let duplicates = catalog_models
                .iter()
                .filter(|(candidate, _)| candidate.slug == entry.slug)
                .collect::<Vec<_>>();
            let mut alias = codex_acp_model_catalog_entry(
                entry,
                source_provider,
                &source_provider_label,
                priority,
                false,
            );
            alias["slug"] = json!(entry.slug);
            alias["display_name"] = json!(
                entry
                    .display_name
                    .clone()
                    .unwrap_or_else(|| entry.slug.clone())
            );
            if duplicates.len() > 1 {
                let min_context = duplicates
                    .iter()
                    .filter_map(|(candidate, candidate_provider)| {
                        candidate.context_window.or_else(|| {
                            Some(model_context_window_for_provider(
                                &candidate.slug,
                                candidate_provider,
                            ))
                        })
                    })
                    .min();
                let min_output = duplicates
                    .iter()
                    .filter_map(|(candidate, candidate_provider)| {
                        candidate.max_output_tokens.or_else(|| {
                            Some(model_max_output_tokens_for_provider(
                                &candidate.slug,
                                candidate_provider,
                            ))
                        })
                    })
                    .min();
                let image_input = duplicates.iter().all(|(candidate, _)| {
                    candidate.supports_image_input.unwrap_or_else(|| {
                        crate::image_capability::model_supports_image_input(&candidate.slug)
                    })
                });
                alias["context_window"] = json!(min_context);
                alias["max_context_window"] = json!(min_context);
                alias["max_output_tokens"] = json!(min_output);
                alias["supports_image_detail_original"] = json!(image_input);
                alias["_meta"]["source_provider"] = json!("multiple");
                alias["_meta"]["source_provider_label"] = json!("Multiple providers");
            }
            models.push(alias);
        }
    }
    let catalog = json!({
        "models": models
    });
    serde_json::to_string_pretty(&catalog).map_err(Into::into)
}

fn catalog_models_for_provider_with_paths(
    paths: &AppPaths,
    provider: &str,
) -> Vec<(workspace_model::ModelCatalogEntry, String)> {
    let provider =
        normalize_codex_provider(provider).unwrap_or_else(|_| TIMIAI_PROVIDER_ID.to_string());
    if provider != BYOK_PROVIDER_ID {
        return effective_catalog_models_for_provider(paths, &provider)
            .into_iter()
            .map(|entry| (entry, provider.clone()))
            .collect();
    }
    let mut models = Vec::new();
    for provider in byok_source_provider_ids(paths) {
        if byok_source_secret(paths, AgentProviderFamily::Codex, &provider).is_none() {
            continue;
        }
        models.extend(
            effective_catalog_models_for_provider(paths, &provider)
                .into_iter()
                .map(|entry| (entry, provider.clone())),
        );
    }
    if models.is_empty() {
        models.push((
            workspace_model::ModelCatalogEntry::from_slug(TIMIAI_CODEX_MODEL),
            TIMIAI_PROVIDER_ID.to_string(),
        ));
    }
    models
}

fn default_catalog_models_for_provider(provider: &str) -> &'static [&'static str] {
    match provider {
        TIMIAI_PROVIDER_ID => TIMIAI_CATALOG_MODELS,
        COMMANDCODE_PROVIDER_ID => COMMANDCODE_CATALOG_MODELS,
        DEEPSEEK_PROVIDER_ID => DEEPSEEK_CATALOG_MODELS,
        KIMI_PROVIDER_ID => KIMI_CATALOG_MODELS,
        MIMO_PROVIDER_ID => MIMO_CATALOG_MODELS,
        CUSTOM_PROVIDER_ID => &[],
        _ => TIMIAI_CATALOG_MODELS,
    }
}

fn codex_acp_model_catalog_entry(
    entry: &workspace_model::ModelCatalogEntry,
    provider: &str,
    source_provider_label: &str,
    priority: usize,
    encode_provider_models: bool,
) -> serde_json::Value {
    let model = entry.slug.as_str();
    let slug = if encode_provider_models {
        byok_encoded_model_slug(model, provider)
    } else {
        model_slug_for_provider(model, provider).to_string()
    };
    let display_name = if encode_provider_models {
        byok_display_model_name(model, provider)
    } else {
        entry
            .display_name
            .clone()
            .unwrap_or_else(|| model.to_string())
    };
    let context_window = entry
        .context_window
        .unwrap_or_else(|| model_context_window_for_provider(model, provider));
    let max_output_tokens = entry
        .max_output_tokens
        .unwrap_or_else(|| model_max_output_tokens_for_provider(model, provider));
    let is_deepseek = provider == DEEPSEEK_PROVIDER_ID || model.contains("deepseek");
    // Image input capability defaults to the heuristic in
    // `image_capability::model_supports_image_input`, which the prompt
    // degradation gate also uses. A user-authored `supports_image_input` on
    // the entry overrides the heuristic so providers can correct catalog
    // misclassifications (e.g. plain GLM-5.x text models that share a
    // family prefix with vision variants).
    let supports_image_input = entry
        .supports_image_input
        .unwrap_or_else(|| crate::image_capability::model_supports_image_input(model));
    let apply_patch_tool_type = apply_patch_tool_type_for_provider(provider);
    let catalog_provider = if encode_provider_models {
        BYOK_PROVIDER_ID
    } else {
        provider
    };
    let description = format!("Codex {display_name}");
    // Reasoning effort: a user-authored value on the entry takes precedence;
    // otherwise we keep the historical single-`none` shape so existing
    // providers do not regress. Codex only honors a single effort today, so
    // `supported_reasoning_levels` mirrors the chosen effort rather than
    // listing every level the static tables know about.
    let (default_effort, supported_effort) = match entry.reasoning_effort {
        Some(effort) => {
            let label = effort.as_codex_str();
            (
                label.to_string(),
                vec![json!({
                    "effort": label,
                    "description": reasoning_effort_description(effort)
                })],
            )
        }
        None => (
            CODEX_REASONING_EFFORT_NONE.to_string(),
            vec![json!({
                "effort": CODEX_REASONING_EFFORT_NONE,
                "description": "No reasoning effort"
            })],
        ),
    };
    json!({
        "slug": slug,
        "display_name": display_name,
        "description": description,
        "default_reasoning_level": default_effort,
        "supported_reasoning_levels": supported_effort,
        "shell_type": "shell_command",
        "visibility": "list",
        "supported_in_api": true,
        "priority": priority,
        "additional_speed_tiers": [],
        "availability_nux": null,
        "upgrade": null,
        "base_instructions": CODEX_ACP_BASE_INSTRUCTIONS,
        "model_messages": {
            "instructions_template": format!("{CODEX_ACP_BASE_INSTRUCTIONS}\n\n{{{{ personality }}}}"),
            "instructions_variables": {
                "personality_default": "",
                "personality_friendly": "",
                "personality_pragmatic": ""
            }
        },
        // Codex puts `reasoning.summary` on the Responses request only when
        // this level is not `none` (codex `core::client::build_reasoning`), and
        // the field's own default is `auto`. Writing `none` here silenced the
        // reasoning *text*: the model still burned reasoning tokens, but no
        // summary deltas came back, so `codex-acp` never sent
        // `agent_thought_chunk` and the session showed no thinking block at all
        // (the dsh backend streams reasoning deltas and did show one).
        // `supports_reasoning_summary_parameter` is the field Codex 0.146+
        // reads; the older `supports_reasoning_summaries` key was ignored,
        // which left the parameter allowed but never requested.
        "supports_reasoning_summary_parameter": true,
        "default_reasoning_summary": "auto",
        "support_verbosity": true,
        "default_verbosity": "low",
        "apply_patch_tool_type": apply_patch_tool_type,
        "web_search_tool_type": "text_and_image",
        "truncation_policy": {
            "mode": "tokens",
            "limit": 10000
        },
        "supports_parallel_tool_calls": !is_deepseek,
        "supports_image_detail_original": supports_image_input,
        "provider": catalog_provider,
        "_meta": {
            "provider": catalog_provider,
            "provider_label": provider_label(catalog_provider),
            "source_provider": provider,
            "source_provider_label": source_provider_label
        },
        "context_window": context_window,
        "max_context_window": context_window,
        "max_output_tokens": max_output_tokens,
        "effective_context_window_percent": 95,
        "experimental_supported_tools": ["request_user_input"],
        "input_modalities": if supports_image_input { json!(["text", "image"]) } else { json!(["text"]) },
        "supports_search_tool": !is_deepseek
    })
}

fn apply_patch_tool_type_for_provider(_provider: &str) -> &'static str {
    "freeform"
}

fn reasoning_effort_description(effort: workspace_model::ReasoningEffort) -> &'static str {
    match effort {
        workspace_model::ReasoningEffort::None => "No reasoning effort",
        workspace_model::ReasoningEffort::Minimal => "Minimal reasoning",
        workspace_model::ReasoningEffort::Low => "Light reasoning",
        workspace_model::ReasoningEffort::Medium => "Balanced reasoning",
        workspace_model::ReasoningEffort::High => "Deep reasoning",
        workspace_model::ReasoningEffort::XHigh => "Maximum reasoning",
    }
}

/// Resolve a display model name with the default BYOK slug mapping.
#[cfg(test)]
fn model_slug(display_name: &str) -> &str {
    model_slug_for_provider(display_name, TIMIAI_PROVIDER_ID)
}

fn model_slug_for_provider<'a>(display_name: &'a str, provider: &str) -> &'a str {
    match provider {
        TIMIAI_PROVIDER_ID => lookup_model_slug(display_name, TIMIAI_MODEL_SLUG_MAP),
        MIMO_PROVIDER_ID => lookup_model_slug(display_name, MIMO_MODEL_SLUG_MAP),
        _ => display_name,
    }
}

fn byok_encoded_model_slug(model: &str, provider: &str) -> String {
    let normalized_provider =
        normalize_codex_provider(provider).unwrap_or_else(|_| TIMIAI_PROVIDER_ID.to_string());
    let source_provider = if normalized_provider == BYOK_PROVIDER_ID {
        TIMIAI_PROVIDER_ID.to_string()
    } else {
        normalized_provider
    };
    format!(
        "{PROVIDER_MODEL_ID_PREFIX}{BYOK_PROVIDER_ID}/{source_provider}/{}",
        model_slug_for_provider(model, &source_provider)
    )
}

fn byok_display_model_name(model: &str, provider: &str) -> String {
    let _ = provider;
    model.to_string()
}

fn decode_provider_model_id(model: &str) -> Option<(String, &str)> {
    let rest = model.trim().strip_prefix(PROVIDER_MODEL_ID_PREFIX)?;
    let (provider, upstream_model) = rest.split_once('/')?;
    let provider = normalize_codex_provider(provider).ok()?;
    let upstream_model = upstream_model.trim();
    if upstream_model.is_empty() {
        return None;
    }
    if provider == BYOK_PROVIDER_ID {
        if let Some((source_provider, source_model)) = upstream_model.split_once('/') {
            let source_provider = normalize_codex_provider(source_provider).ok()?;
            let source_model = source_model.trim();
            if codex_is_byok_source(&source_provider) && !source_model.is_empty() {
                return Some((source_provider, source_model));
            }
        }
    }
    Some((provider, upstream_model))
}

fn lookup_model_slug<'a>(
    display_name: &'a str,
    map: &'static [(&'static str, &'static str)],
) -> &'a str {
    map.iter()
        .find_map(|(name, slug)| (*name == display_name).then_some(*slug))
        .unwrap_or(display_name)
}

fn byok_model_slug(model: &str) -> String {
    byok_model_slug_with_hint(model, None)
}

fn byok_model_slug_with_hint(model: &str, provider_hint: Option<&str>) -> String {
    if decode_provider_model_id(model).is_some() {
        return model.to_string();
    }
    if let Some(display_name) = legacy_deepseek_external_slug_display_name(model) {
        return display_name.to_string();
    }
    let provider = byok_source_provider_for_model_with_hint(model, provider_hint);
    byok_encoded_model_slug(model, &provider)
}

fn repair_byok_model_slug_with_paths(
    paths: &AppPaths,
    model: &str,
    provider_hint: Option<&str>,
) -> String {
    let slug = byok_model_slug_with_hint(model, provider_hint);
    let Some((provider, upstream_model)) = decode_provider_model_id(&slug) else {
        return slug;
    };
    if provider_catalog_contains_model(paths, &provider, upstream_model) {
        return byok_encoded_model_slug(upstream_model, &provider);
    }

    let inferred_provider = byok_source_provider_for_model_with_hint(upstream_model, None);
    if inferred_provider != provider
        && provider_catalog_contains_model(paths, &inferred_provider, upstream_model)
    {
        return byok_encoded_model_slug(upstream_model, &inferred_provider);
    }

    if let Some(unique_provider) = unique_catalog_provider_for_model(paths, upstream_model) {
        return byok_encoded_model_slug(upstream_model, &unique_provider);
    }

    slug
}

fn unique_catalog_provider_for_model(paths: &AppPaths, model: &str) -> Option<String> {
    let mut providers = byok_source_provider_ids(paths)
        .into_iter()
        .filter(|provider| provider_catalog_contains_model(paths, provider, model))
        .collect::<Vec<_>>();
    providers.sort();
    providers.dedup();
    (providers.len() == 1).then(|| providers[0].clone())
}

fn provider_catalog_contains_model(paths: &AppPaths, provider: &str, model: &str) -> bool {
    effective_catalog_model_slugs_for_provider(paths, provider)
        .iter()
        .any(|candidate| {
            candidate == model || model_slug_for_provider(candidate, provider) == model
        })
}

fn byok_upstream_model_for_model_with_hint(model: &str, provider_hint: Option<&str>) -> String {
    if let Some((_, upstream_model)) = decode_provider_model_id(model) {
        return upstream_model.to_string();
    }
    if let Some(display_name) = legacy_deepseek_external_slug_display_name(model) {
        return display_name.to_string();
    }
    let provider = byok_source_provider_for_model_with_hint(model, provider_hint);
    model_slug_for_provider(model, &provider).to_string()
}

#[cfg(test)]
fn byok_source_provider_for_model(model: &str) -> String {
    byok_source_provider_for_model_with_hint(model, None)
}

fn byok_source_provider_for_model_with_paths(
    paths: &AppPaths,
    model: &str,
    provider_hint: Option<&str>,
) -> String {
    if let Some((provider, _)) = decode_provider_model_id(model) {
        if provider == BYOK_PROVIDER_ID {
            return catalog_provider_for_encoded_model_slug(paths, model)
                .or_else(|| provider_hint.map(str::to_string))
                .unwrap_or_else(|| TIMIAI_PROVIDER_ID.to_string());
        }
        return provider;
    }
    byok_source_provider_for_model_with_hint(model, provider_hint)
}

fn catalog_provider_for_encoded_model_slug(paths: &AppPaths, model: &str) -> Option<String> {
    catalog_models_for_provider_with_paths(paths, BYOK_PROVIDER_ID)
        .into_iter()
        .find_map(|(entry, provider)| {
            (byok_encoded_model_slug(&entry.slug, &provider) == model).then_some(provider)
        })
}

fn byok_source_provider_for_model_with_hint(model: &str, provider_hint: Option<&str>) -> String {
    if let Some((provider, _)) = decode_provider_model_id(model) {
        return provider;
    }
    if let Some(provider) = provider_hint {
        return provider.to_string();
    }
    let normalized = model.trim().to_ascii_lowercase();
    if normalized.starts_with("qwen/")
        || normalized.starts_with("minimaxai/")
        || normalized.starts_with("moonshotai/")
        || normalized.starts_with("zai-org/")
        || normalized.starts_with("stepfun/")
        || normalized.starts_with("google/")
    {
        COMMANDCODE_PROVIDER_ID.to_string()
    } else if normalized.contains("deepseek") {
        DEEPSEEK_PROVIDER_ID.to_string()
    } else if normalized.contains("kimi") {
        KIMI_PROVIDER_ID.to_string()
    } else if normalized.contains("mimo") {
        MIMO_PROVIDER_ID.to_string()
    } else {
        TIMIAI_PROVIDER_ID.to_string()
    }
}

fn legacy_deepseek_external_slug_display_name(model: &str) -> Option<&'static str> {
    match model {
        "deepseek-v4-pro-external" => Some("deepseek-v4-pro"),
        "deepseek-v4-flash-external" => Some("deepseek-v4-flash"),
        _ => None,
    }
}

pub(crate) fn model_context_window(model: &str) -> i64 {
    model_i64_metadata(model, MODEL_CONTEXT_WINDOWS, DEFAULT_MODEL_CONTEXT_WINDOW)
}

pub(crate) fn model_context_window_for_provider(model: &str, provider: &str) -> i64 {
    if provider == CODEBUDDY_PROVIDER_ID {
        // CodeBuddy runs behind a stateful reverse proxy that reuses a pooled
        // CLI session and only sends incremental turns — the proxy (not codex
        // CLI) owns context continuity. Report an enormous context window so
        // codex CLI never auto-compacts its own transcript: a codex CLI compact
        // would rewrite what it sends to the proxy and desync from the CLI's
        // real (self-managed) history. The CodeBuddy agent compacts its own
        // context when needed and that is transparent to us.
        //
        // TRADE-OFF: with no compact, codex CLI's own transcript grows
        // unbounded and the messages body it POSTs to the (localhost) proxy
        // keeps growing too. Acceptable for a few hundred turns; if it scales
        // poorly, route kodex directly to the proxy (skip codex CLI) instead.
        return 1_000_000_000;
    }
    if provider == COMMANDCODE_PROVIDER_ID {
        return model_i64_metadata(
            model,
            COMMANDCODE_MODEL_CONTEXT_WINDOWS,
            DEFAULT_MODEL_CONTEXT_WINDOW,
        );
    }
    model_context_window(model)
}

/// Returns the model's context window only when it is explicitly listed in a
/// static metadata table (i.e. not the 200k default fallback). Used to override
/// the unreliable `UsageUpdate.size` the agent reports, which reflects the
/// Codex ACP launch config rather than the session's active model.
pub(crate) fn known_model_context_window(model: &str) -> Option<i64> {
    let normalized = normalize_model_for_metadata_lookup(model);
    MODEL_CONTEXT_WINDOWS
        .iter()
        .chain(COMMANDCODE_MODEL_CONTEXT_WINDOWS.iter())
        .find_map(|(candidate, value)| {
            (*candidate == model
                || model_slug_for_provider(candidate, TIMIAI_PROVIDER_ID) == model
                || model_slug_for_provider(candidate, MIMO_PROVIDER_ID) == model
                || normalize_model_for_metadata_lookup(candidate) == normalized)
                .then_some(*value)
        })
}

fn model_max_output_tokens(model: &str) -> i64 {
    model_i64_metadata(
        model,
        MODEL_MAX_OUTPUT_TOKENS,
        DEFAULT_MODEL_MAX_OUTPUT_TOKENS,
    )
}

fn model_max_output_tokens_for_provider(model: &str, provider: &str) -> i64 {
    if provider == COMMANDCODE_PROVIDER_ID {
        return model_i64_metadata(
            model,
            COMMANDCODE_MODEL_MAX_OUTPUT_TOKENS,
            model_max_output_tokens(model),
        );
    }
    model_max_output_tokens(model)
}

/// Resolved runtime attributes for a model, after applying the precedence
/// `custom entry > static table / heuristic > default`. Returned alongside
/// the reasoning effort label that the Codex config writer should emit
/// (always defined: falls back to `none` so the config field is never absent).
pub(crate) struct ResolvedModelAttributes {
    pub context_window: i64,
    pub max_output_tokens: i64,
    pub supports_image_input: bool,
    pub reasoning_effort: workspace_model::ReasoningEffort,
}

impl ResolvedModelAttributes {
    fn fallback() -> Self {
        Self {
            context_window: DEFAULT_MODEL_CONTEXT_WINDOW,
            max_output_tokens: DEFAULT_MODEL_MAX_OUTPUT_TOKENS,
            supports_image_input: true,
            reasoning_effort: workspace_model::ReasoningEffort::None,
        }
    }
}

/// Resolve the runtime attributes for a `(model, provider)` pair, applying
/// user-authored overrides on the rich catalog entry when present. Pass
/// `entry = None` when the catalog has no custom attributes for the model;
/// the static tables and `image_capability` heuristic are used instead.
pub(crate) fn resolve_model_attributes(
    entry: Option<&workspace_model::ModelCatalogEntry>,
    upstream_model: &str,
    provider: &str,
) -> ResolvedModelAttributes {
    let mut resolved = ResolvedModelAttributes {
        context_window: model_context_window_for_provider(upstream_model, provider),
        max_output_tokens: model_max_output_tokens_for_provider(upstream_model, provider),
        supports_image_input: crate::image_capability::model_supports_image_input(upstream_model),
        reasoning_effort: workspace_model::ReasoningEffort::None,
    };
    if let Some(entry) = entry {
        if let Some(window) = entry.context_window {
            resolved.context_window = window;
        }
        if let Some(max_output) = entry.max_output_tokens {
            resolved.max_output_tokens = max_output;
        }
        if let Some(supports) = entry.supports_image_input {
            resolved.supports_image_input = supports;
        }
        if let Some(effort) = entry.reasoning_effort {
            resolved.reasoning_effort = effort;
        }
    }
    if resolved.context_window <= 0 {
        resolved.context_window = ResolvedModelAttributes::fallback().context_window;
    }
    if resolved.max_output_tokens <= 0 {
        resolved.max_output_tokens = ResolvedModelAttributes::fallback().max_output_tokens;
    }
    resolved
}

/// Locate the rich `ModelCatalogEntry` authored by the user for the given
/// `(upstream_model, source_provider)` pair, if any. The lookup matches the
/// upstream model slug against the provider's `effective_catalog_models` and
/// falls back to scanning every configured BYOK source provider as a last
/// resort.
pub(crate) fn lookup_model_attributes_for_active(
    paths: &AppPaths,
    upstream_model: &str,
    source_provider: &str,
) -> Option<workspace_model::ModelCatalogEntry> {
    if let Some(found) = effective_catalog_models_for_provider(paths, source_provider)
        .into_iter()
        .find(|entry| entry.slug == upstream_model)
    {
        return Some(found);
    }
    if codex_is_byok_source(source_provider) {
        for byok_provider in byok_source_provider_ids(paths) {
            if let Some(found) = effective_catalog_models_for_provider(paths, &byok_provider)
                .into_iter()
                .find(|entry| entry.slug == upstream_model)
            {
                return Some(found);
            }
        }
    }
    None
}

fn model_i64_metadata(model: &str, metadata: &[(&str, i64)], fallback: i64) -> i64 {
    metadata
        .iter()
        .find_map(|(candidate, value)| {
            (*candidate == model
                || model_slug_for_provider(candidate, TIMIAI_PROVIDER_ID) == model
                || model_slug_for_provider(candidate, MIMO_PROVIDER_ID) == model)
                .then_some(*value)
        })
        .unwrap_or_else(|| {
            // Custom providers surface upstream model ids verbatim (e.g.
            // `zai-org/GLM-5.2` or `z-ai/glm-5.2`) which the static tables key
            // by their bare slug (`glm-5.2`). Fall back to a normalized
            // comparison that strips the `vendor/` prefix and ignores case so
            // the correct window is resolved instead of the 200k default.
            let normalized = normalize_model_for_metadata_lookup(model);
            metadata
                .iter()
                .find_map(|(candidate, value)| {
                    (normalize_model_for_metadata_lookup(candidate) == normalized).then_some(*value)
                })
                .unwrap_or(fallback)
        })
}

/// Reduce a model id to a comparable form for metadata-table lookups: drop a
/// leading `vendor/` namespace and lowercase the remainder. `gpt-5.4` and
/// `gpt-5.4-mini` stay distinct, so no known catalog entries collide.
fn normalize_model_for_metadata_lookup(model: &str) -> String {
    let trimmed = model.trim();
    let bare = trimmed
        .rsplit_once('/')
        .map(|(_, rest)| rest)
        .unwrap_or(trimmed);
    bare.to_ascii_lowercase()
}

fn codex_provider_key_from_doc(doc: &DocumentMut, provider: &str) -> Option<String> {
    doc.get("model_providers")
        .and_then(|item| item.get(&provider))
        .and_then(|item| item.get("api_key"))
        .and_then(|item| item.as_str())
        .map(|key| key.to_string())
}

fn provider_field_eq(doc: &DocumentMut, provider: &str, field: &str, expected: &str) -> bool {
    doc.get("model_providers")
        .and_then(|item| item.get(&provider))
        .and_then(|item| item.get(field))
        .and_then(|item| item.as_str())
        == Some(expected)
}

fn configured_claude_byok_models(paths: &AppPaths) -> Vec<String> {
    configured_claude_byok_model_entries(paths)
        .into_iter()
        .map(|(model, _)| model)
        .collect()
}

fn configured_claude_byok_model_entries(paths: &AppPaths) -> Vec<(String, String)> {
    let mut models = Vec::new();
    for provider in byok_source_provider_ids(paths) {
        if byok_source_secret(paths, AgentProviderFamily::Claude, &provider).is_none() {
            continue;
        }
        for entry in effective_catalog_models_for_provider(paths, &provider) {
            let display_name = byok_display_model_name(&entry.slug, &provider);
            if !models.iter().any(|(existing, _)| existing == &display_name) {
                models.push((display_name, provider.clone()));
            }
        }
    }
    models
}

fn claude_fast_model_options(paths: &AppPaths) -> Vec<AgentModelOption> {
    configured_claude_byok_model_entries(paths)
        .into_iter()
        .map(|(model, provider)| AgentModelOption {
            id: byok_encoded_model_slug(&model, &provider),
            label: model,
            provider_id: provider.to_string(),
            provider_label: provider_label_for_paths(paths, &provider),
        })
        .collect()
}

fn selected_claude_fast_model_slug(
    settings: &AppSettings,
    model_entries: &[(String, String)],
) -> Option<String> {
    if let Some(model_id) = settings
        .claude
        .fast_model
        .as_deref()
        .filter(|model| !model.trim().is_empty())
    {
        if let Some((model, provider)) = model_entries.iter().find(|(model, provider)| {
            byok_encoded_model_slug(model, provider) == model_id || model == model_id
        }) {
            return Some(byok_encoded_model_slug(model, provider));
        }
    }

    default_claude_fast_model_entry(model_entries)
        .map(|(model, provider)| byok_encoded_model_slug(model, provider))
}

fn default_claude_fast_model_entry<'a>(
    model_entries: &'a [(String, String)],
) -> Option<&'a (String, String)> {
    model_entries
        .iter()
        .find(|(model, _)| model.to_ascii_lowercase().contains("haiku"))
        .or_else(|| {
            model_entries
                .iter()
                .find(|(model, _)| model.to_ascii_lowercase().contains("sonnet"))
        })
        .or_else(|| {
            model_entries
                .iter()
                .find(|(model, _)| model.to_ascii_lowercase().contains("claude"))
        })
        .or_else(|| model_entries.first())
}

fn configured_claude_byok_source_keys(paths: &AppPaths) -> Vec<(String, String)> {
    byok_source_provider_ids(paths)
        .into_iter()
        .filter_map(|provider| {
            byok_source_secret(paths, AgentProviderFamily::Claude, &provider)
                .map(|secret| (provider, secret))
        })
        .collect()
}

fn default_claude_byok_model(available_models: &[String]) -> Option<&str> {
    available_models
        .iter()
        .find(|model| model.to_ascii_lowercase().contains("claude"))
        .or_else(|| available_models.first())
        .map(String::as_str)
}

fn claude_model_config(available_models: &[String]) -> serde_json::Value {
    claude_model_config_for_provider(available_models, BYOK_PROVIDER_ID)
}

fn claude_model_config_for_byok_entries(
    model_entries: &[(String, String)],
    fast_model_slug: Option<&str>,
) -> serde_json::Value {
    let available_models = model_entries
        .iter()
        .map(|(model, _)| model.clone())
        .collect::<Vec<_>>();
    let model_overrides = model_entries
        .iter()
        .filter_map(|(model, provider)| {
            let slug = byok_encoded_model_slug(model, provider);
            (slug != model.as_str()).then(|| (model.clone(), serde_json::Value::String(slug)))
        })
        .collect::<serde_json::Map<_, _>>();
    let mut model_overrides = model_overrides;
    if let Some(fast_model_slug) = fast_model_slug {
        for alias in CLAUDE_FAST_MODEL_ALIASES {
            model_overrides.insert(
                (*alias).to_string(),
                serde_json::Value::String(fast_model_slug.to_string()),
            );
        }
    }
    claude_model_config_with_overrides(available_models, model_overrides)
}

fn claude_model_config_for_provider(
    available_models: &[String],
    provider: &str,
) -> serde_json::Value {
    let model_overrides = available_models
        .iter()
        .filter_map(|model| {
            let slug = if provider == BYOK_PROVIDER_ID {
                byok_model_slug(model)
            } else {
                model_slug_for_provider(model, provider).to_string()
            };
            (slug != model.as_str()).then(|| (model.clone(), serde_json::Value::String(slug)))
        })
        .collect::<serde_json::Map<_, _>>();
    claude_model_config_with_overrides(available_models.to_vec(), model_overrides)
}

fn claude_model_config_with_overrides(
    available_models: Vec<String>,
    model_overrides: serde_json::Map<String, serde_json::Value>,
) -> serde_json::Value {
    let mut config = serde_json::Map::new();
    config.insert("availableModels".to_string(), json!(available_models));
    config.insert("preserveDefaultModel".to_string(), json!(false));
    if !model_overrides.is_empty() {
        config.insert(
            "modelOverrides".to_string(),
            serde_json::Value::Object(model_overrides),
        );
    }
    serde_json::Value::Object(config)
}

fn claude_provider_proxy_base_url() -> String {
    let base_url = acp_core::codex_api_proxy_base_url();
    base_url
        .strip_suffix("/v1")
        .unwrap_or(base_url.as_str())
        .to_string()
}

fn claude_provider_proxy_base_url_for_provider(provider: &str) -> String {
    format!("{}/providers/{provider}", claude_provider_proxy_base_url())
}

fn claude_proxy_kind_env(proxy_kind: AgentProviderProxyKind) -> &'static str {
    match proxy_kind {
        AgentProviderProxyKind::ClaudeNative => "claude_native",
        AgentProviderProxyKind::CompletionToClaude => "completion_to_claude",
        _ => "unsupported",
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_model_attributes;
