use crate::lsp::{LanguageServerRegistry, probe_command};
use crate::state::AppState;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Manager, State};
use workspace_model::{
    AgentCliId, AgentInstallResult, AgentProviderFamily, AgentSettingsSnapshot, AppTheme,
    CustomProviderInput, DshVersionInfo, ImageGenerateProtocol, LspProbeResult,
    LspServerConfigInput, LspServerSettingsEntry, LspSettingsSnapshot, ModelAttributesInput,
    RemoteMachineProfile, RemoteMachineProfileInput, RemoteMachineProfilesSnapshot,
    RemoteMachineValidationRequest,
};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

const CLAUDE_AGENT_ACP_NPM_PACKAGE: &str = "@agentclientprotocol/claude-agent-acp@latest";
const BUNDLED_CODEX_ACP_RESOURCE_DIR: &str = "bundled-codex-acp";
const BUNDLED_CLAUDE_AGENT_ACP_RESOURCE_DIR: &str = "bundled-claude-agent-acp";
#[tauri::command]
pub fn settings_get_agent_snapshot(
    state: State<'_, AppState>,
    remote_profile_id: Option<uuid::Uuid>,
) -> Result<AgentSettingsSnapshot, String> {
    let paths = app_core::AppPaths::resolve().map_err(|e| e.to_string())?;
    if let Some(scope) = remote_settings_scope(state.inner(), &paths, remote_profile_id)? {
        return app_core::settings::remote_settings_snapshot(
            &scope.profile,
            scope.ssh_password.as_deref(),
        )
        .map_err(|e| e.to_string());
    }
    Ok(app_core::settings::settings_snapshot(&paths))
}

#[tauri::command]
pub fn settings_detect_agents(
    state: State<'_, AppState>,
    remote_profile_id: Option<uuid::Uuid>,
) -> Result<AgentSettingsSnapshot, String> {
    settings_get_agent_snapshot(state, remote_profile_id)
}

#[tauri::command]
pub fn settings_select_agent(
    state: State<'_, AppState>,
    agent: AgentCliId,
    remote_profile_id: Option<uuid::Uuid>,
) -> Result<AgentSettingsSnapshot, String> {
    let paths = app_core::AppPaths::resolve().map_err(|e| e.to_string())?;
    if let Some(scope) = remote_settings_scope(state.inner(), &paths, remote_profile_id)? {
        return app_core::settings::remote_select_agent(
            &scope.profile,
            scope.ssh_password.as_deref(),
            agent,
        )
        .map_err(|e| e.to_string());
    }
    app_core::settings::select_agent(&paths, agent).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn settings_select_theme(
    state: State<'_, AppState>,
    theme: AppTheme,
    remote_profile_id: Option<uuid::Uuid>,
) -> Result<AgentSettingsSnapshot, String> {
    let paths = app_core::AppPaths::resolve().map_err(|e| e.to_string())?;
    if let Some(scope) = remote_settings_scope(state.inner(), &paths, remote_profile_id)? {
        return app_core::settings::remote_select_theme(
            &scope.profile,
            scope.ssh_password.as_deref(),
            theme,
        )
        .map_err(|e| e.to_string());
    }
    app_core::settings::select_theme(&paths, theme).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn settings_save_web_tools_settings(
    enabled: bool,
    provider: String,
) -> Result<AgentSettingsSnapshot, String> {
    let paths = app_core::AppPaths::resolve().map_err(|e| e.to_string())?;
    app_core::settings::save_web_tools_settings(&paths, enabled, &provider)
        .map_err(|e| e.to_string())
}

/// Persist browser-use settings. Validation happens here, so an unusable
/// configuration is refused where the user made the change.
///
/// Turning browser-use on also brings the panel's browser up: it is the browser
/// the tools drive, and a user who has just enabled them is about to ask for
/// one. Nothing is started when browser-use is off, so a user who never wanted
/// a browser never pays for one.
#[tauri::command]
pub async fn settings_save_browser_settings(
    app: tauri::AppHandle,
    settings: workspace_model::BrowserSettings,
) -> Result<AgentSettingsSnapshot, String> {
    let paths = app_core::AppPaths::resolve().map_err(|e| e.to_string())?;
    let enabled = settings.enabled;
    let snapshot =
        app_core::settings::save_browser_settings(&paths, settings).map_err(|e| e.to_string())?;
    if enabled {
        let host = app.state::<crate::browser_panel::BrowserPanelHost>();
        if let Err(error) = crate::browser_panel::warm(&app, &host).await {
            // The settings are saved either way; the panel starts its browser
            // on the first tab, and the agent gets a browser of its own until
            // then. Losing that optimisation is not a failed save.
            tracing::warn!(target: "browser_panel", "could not warm the panel browser: {error}");
        }
    }
    Ok(snapshot)
}

/// Re-run browser preflight without saving, for the settings pane's status line.
#[tauri::command]
pub fn settings_browser_preflight() -> Result<workspace_model::BrowserPreflight, String> {
    let paths = app_core::AppPaths::resolve().map_err(|e| e.to_string())?;
    Ok(app_core::settings::browser_preflight(&paths).into())
}

#[tauri::command]
pub fn settings_save_web_tools_provider_key(
    provider: String,
    api_key: String,
) -> Result<AgentSettingsSnapshot, String> {
    let paths = app_core::AppPaths::resolve().map_err(|e| e.to_string())?;
    app_core::settings::save_web_tools_provider_key(&paths, &provider, &api_key)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn settings_save_image_view_settings(
    enabled: bool,
    provider: String,
    model: String,
) -> Result<AgentSettingsSnapshot, String> {
    let paths = app_core::AppPaths::resolve().map_err(|e| e.to_string())?;
    app_core::settings::save_image_view_settings(&paths, enabled, &provider, &model)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn settings_save_image_generate_settings(
    protocol: ImageGenerateProtocol,
    base_url: String,
    model: String,
    default_size: String,
    api_key_env: String,
    timeout_seconds: u64,
) -> Result<AgentSettingsSnapshot, String> {
    let paths = app_core::AppPaths::resolve().map_err(|e| e.to_string())?;
    app_core::settings::save_image_generate_settings(
        &paths,
        protocol,
        &base_url,
        &model,
        &default_size,
        &api_key_env,
        timeout_seconds,
    )
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn settings_save_image_generate_api_key(
    api_key: String,
) -> Result<AgentSettingsSnapshot, String> {
    let paths = app_core::AppPaths::resolve().map_err(|e| e.to_string())?;
    app_core::settings::save_image_generate_api_key(&paths, &api_key).map_err(|e| e.to_string())
}

/// Persist the commit-assistant model selection (provider + model from the
/// configured BYOK catalog). Empty provider+model clears the override so the
/// assistant falls back to the visible session's model. Local-only: the
/// commit assistant does not run against remote workspaces.
#[tauri::command]
pub fn settings_save_commit_assistant_settings(
    provider: String,
    model: String,
) -> Result<AgentSettingsSnapshot, String> {
    let paths = app_core::AppPaths::resolve().map_err(|e| e.to_string())?;
    app_core::settings::save_commit_assistant_settings(&paths, &provider, &model)
        .map_err(|e| e.to_string())
}

/// Persist the session-title model selection (provider + model from the
/// configured BYOK catalog). dsh uses it to pin the model that generates each
/// session's title instead of inheriting the session's own route, which fails
/// on models that cannot answer inside the title budget.
///
/// The pair is all-or-nothing — dsh rejects a half-configured route — so an
/// empty provider AND an empty model clears the override and restores dsh's
/// default. Passing only one is an error.
#[tauri::command]
pub fn settings_save_session_title_settings(
    provider: String,
    model: String,
) -> Result<AgentSettingsSnapshot, String> {
    let paths = app_core::AppPaths::resolve().map_err(|e| e.to_string())?;
    app_core::settings::save_session_title_settings(&paths, &provider, &model)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn settings_get_remote_profiles() -> Result<RemoteMachineProfilesSnapshot, String> {
    let paths = app_core::AppPaths::resolve().map_err(|e| e.to_string())?;
    Ok(app_core::remote_profiles::load_remote_machine_profiles(
        &paths,
    ))
}

#[tauri::command]
pub fn settings_save_remote_profile(
    input: RemoteMachineProfileInput,
) -> Result<RemoteMachineProfilesSnapshot, String> {
    let paths = app_core::AppPaths::resolve().map_err(|e| e.to_string())?;
    app_core::remote_profiles::save_remote_machine_profile(&paths, input).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn settings_delete_remote_profile(
    profile_id: uuid::Uuid,
) -> Result<RemoteMachineProfilesSnapshot, String> {
    let paths = app_core::AppPaths::resolve().map_err(|e| e.to_string())?;
    app_core::remote_profiles::delete_remote_machine_profile(&paths, profile_id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn settings_validate_remote_profile(
    request: RemoteMachineValidationRequest,
) -> Result<RemoteMachineProfilesSnapshot, String> {
    let paths = app_core::AppPaths::resolve().map_err(|e| e.to_string())?;
    app_core::remote_profiles::validate_remote_machine_profile(&paths, request)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn settings_save_codex_acp_provider_key(
    state: State<'_, AppState>,
    provider: String,
    api_key: String,
    remote_profile_id: Option<uuid::Uuid>,
) -> Result<AgentSettingsSnapshot, String> {
    let paths = app_core::AppPaths::resolve().map_err(|e| e.to_string())?;
    if let Some(scope) = remote_settings_scope(state.inner(), &paths, remote_profile_id)? {
        return app_core::settings::remote_save_agent_provider_secret(
            &scope.profile,
            scope.ssh_password.as_deref(),
            AgentProviderFamily::Codex,
            &provider,
            &api_key,
        )
        .map_err(|e| e.to_string());
    }
    app_core::settings::save_codex_acp_provider_key(&paths, &provider, &api_key)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn settings_select_codex_acp_provider(
    state: State<'_, AppState>,
    provider: String,
    remote_profile_id: Option<uuid::Uuid>,
) -> Result<AgentSettingsSnapshot, String> {
    let paths = app_core::AppPaths::resolve().map_err(|e| e.to_string())?;
    if let Some(scope) = remote_settings_scope(state.inner(), &paths, remote_profile_id)? {
        return app_core::settings::remote_select_agent_provider_profile(
            &scope.profile,
            scope.ssh_password.as_deref(),
            AgentProviderFamily::Codex,
            &provider,
        )
        .map_err(|e| e.to_string());
    }
    app_core::settings::select_codex_acp_provider(&paths, &provider).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn settings_select_agent_provider_profile(
    state: State<'_, AppState>,
    family: AgentProviderFamily,
    profile_id: String,
    remote_profile_id: Option<uuid::Uuid>,
) -> Result<AgentSettingsSnapshot, String> {
    let paths = app_core::AppPaths::resolve().map_err(|e| e.to_string())?;
    if let Some(scope) = remote_settings_scope(state.inner(), &paths, remote_profile_id)? {
        return app_core::settings::remote_select_agent_provider_profile(
            &scope.profile,
            scope.ssh_password.as_deref(),
            family,
            &profile_id,
        )
        .map_err(|e| e.to_string());
    }
    app_core::settings::select_agent_provider_profile(&paths, family, &profile_id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn settings_save_agent_provider_secret(
    state: State<'_, AppState>,
    family: AgentProviderFamily,
    profile_id: String,
    secret: String,
    remote_profile_id: Option<uuid::Uuid>,
) -> Result<AgentSettingsSnapshot, String> {
    let paths = app_core::AppPaths::resolve().map_err(|e| e.to_string())?;
    if let Some(scope) = remote_settings_scope(state.inner(), &paths, remote_profile_id)? {
        return app_core::settings::remote_save_agent_provider_secret(
            &scope.profile,
            scope.ssh_password.as_deref(),
            family,
            &profile_id,
            &secret,
        )
        .map_err(|e| e.to_string());
    }
    app_core::settings::save_agent_provider_secret(&paths, family, &profile_id, &secret)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn settings_clear_provider_configuration(
    state: State<'_, AppState>,
    provider: String,
    remote_profile_id: Option<uuid::Uuid>,
) -> Result<AgentSettingsSnapshot, String> {
    let paths = app_core::AppPaths::resolve().map_err(|e| e.to_string())?;
    if let Some(scope) = remote_settings_scope(state.inner(), &paths, remote_profile_id)? {
        return app_core::settings::remote_clear_provider_configuration(
            &scope.profile,
            scope.ssh_password.as_deref(),
            &provider,
        )
        .map_err(|e| e.to_string());
    }
    app_core::settings::clear_provider_configuration(&paths, &provider).map_err(|e| e.to_string())
}
#[tauri::command]
pub fn settings_save_custom_provider(
    state: State<'_, AppState>,
    input: CustomProviderInput,
    remote_profile_id: Option<uuid::Uuid>,
) -> Result<AgentSettingsSnapshot, String> {
    let paths = app_core::AppPaths::resolve().map_err(|e| e.to_string())?;
    if remote_settings_scope(state.inner(), &paths, remote_profile_id)?.is_some() {
        return Err("远程机器暂不支持保存自定义 BYOK provider".to_string());
    }
    app_core::settings::save_custom_provider(&paths, input).map_err(|e| e.to_string())
}
#[tauri::command]
pub fn settings_remove_custom_provider(
    state: State<'_, AppState>,
    provider: String,
    remote_profile_id: Option<uuid::Uuid>,
) -> Result<AgentSettingsSnapshot, String> {
    let paths = app_core::AppPaths::resolve().map_err(|e| e.to_string())?;
    if remote_settings_scope(state.inner(), &paths, remote_profile_id)?.is_some() {
        return Err("远程机器暂不支持移除自定义 BYOK provider".to_string());
    }
    app_core::settings::remove_custom_provider(&paths, &provider).map_err(|e| e.to_string())
}
#[tauri::command]
pub fn settings_save_provider_models(
    state: State<'_, AppState>,
    provider: String,
    models: Vec<ModelAttributesInput>,
    remote_profile_id: Option<uuid::Uuid>,
) -> Result<AgentSettingsSnapshot, String> {
    let paths = app_core::AppPaths::resolve().map_err(|e| e.to_string())?;
    if let Some(scope) = remote_settings_scope(state.inner(), &paths, remote_profile_id)? {
        return app_core::settings::remote_save_provider_models(
            &scope.profile,
            scope.ssh_password.as_deref(),
            &provider,
            models,
        )
        .map_err(|e| e.to_string());
    }
    app_core::settings::save_provider_models(&paths, &provider, models).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn settings_sync_provider_models_from_url(
    state: State<'_, AppState>,
    provider: String,
    model_list_url: String,
    remote_profile_id: Option<uuid::Uuid>,
) -> Result<AgentSettingsSnapshot, String> {
    let paths = app_core::AppPaths::resolve().map_err(|e| e.to_string())?;
    // For the codebuddy managed proxy, ensure the proxy is running before
    // fetching the model list from its /v1/models endpoint.
    if provider.trim().eq_ignore_ascii_case("codebuddy") {
        let port = app_core::settings::codebuddy_port(&paths);
        let api_key = app_core::settings::codebuddy_secret(&paths).unwrap_or_default();
        let default_model = app_core::settings::codebuddy_default_model(&paths);
        let internet_env = app_core::settings::codebuddy_internet_environment(&paths);
        let debug = app_core::settings::codebuddy_debug(&paths);
        state.codebuddy_proxy().ensure_running(
            &paths,
            port,
            &api_key,
            &default_model,
            &internet_env,
            debug,
        )?;
    }
    let models =
        app_core::settings::fetch_provider_models_from_url(&paths, &provider, &model_list_url)
            .await
            .map_err(|e| e.to_string())?;
    let entries: Vec<ModelAttributesInput> = models
        .into_iter()
        .map(ModelAttributesInput::from_slug)
        .collect();
    if let Some(scope) = remote_settings_scope(state.inner(), &paths, remote_profile_id)? {
        return app_core::settings::remote_save_provider_models_with_model_list_url(
            &scope.profile,
            scope.ssh_password.as_deref(),
            &provider,
            entries,
            model_list_url,
        )
        .map_err(|e| e.to_string());
    }
    app_core::settings::save_provider_models_with_model_list_url(
        &paths,
        &provider,
        entries,
        Some(model_list_url),
    )
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn settings_reset_provider_models(
    state: State<'_, AppState>,
    provider: String,
    remote_profile_id: Option<uuid::Uuid>,
) -> Result<AgentSettingsSnapshot, String> {
    let paths = app_core::AppPaths::resolve().map_err(|e| e.to_string())?;
    if let Some(scope) = remote_settings_scope(state.inner(), &paths, remote_profile_id)? {
        return app_core::settings::remote_reset_provider_models(
            &scope.profile,
            scope.ssh_password.as_deref(),
            &provider,
        )
        .map_err(|e| e.to_string());
    }
    app_core::settings::reset_provider_models(&paths, &provider).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn settings_select_claude_fast_model(
    state: State<'_, AppState>,
    model_id: Option<String>,
    remote_profile_id: Option<uuid::Uuid>,
) -> Result<AgentSettingsSnapshot, String> {
    let paths = app_core::AppPaths::resolve().map_err(|e| e.to_string())?;
    if let Some(scope) = remote_settings_scope(state.inner(), &paths, remote_profile_id)? {
        return app_core::settings::remote_select_claude_fast_model(
            &scope.profile,
            scope.ssh_password.as_deref(),
            model_id,
        )
        .map_err(|e| e.to_string());
    }
    app_core::settings::select_claude_fast_model(&paths, model_id).map_err(|e| e.to_string())
}

struct RemoteSettingsScope {
    profile: RemoteMachineProfile,
    ssh_password: Option<String>,
}

fn remote_settings_scope(
    state: &AppState,
    paths: &app_core::AppPaths,
    remote_profile_id: Option<uuid::Uuid>,
) -> Result<Option<RemoteSettingsScope>, String> {
    let Some(profile_id) = remote_profile_id else {
        return Ok(None);
    };
    let profile = app_core::remote_profiles::get_remote_machine_profile(paths, profile_id)
        .map_err(|e| e.to_string())?;
    let active_remote = state.active_remote_linux_workspace()?;
    let ssh_password = active_remote
        .filter(|remote| remote.profile_id == Some(profile_id))
        .and_then(|remote| remote.ssh_password);
    Ok(Some(RemoteSettingsScope {
        profile,
        ssh_password,
    }))
}

#[tauri::command]
pub async fn settings_install_agent(
    app: AppHandle,
    agent: AgentCliId,
) -> Result<AgentInstallResult, String> {
    let paths = app_core::AppPaths::resolve().map_err(|e| e.to_string())?;
    if agent == AgentCliId::CodexAcp
        && app_core::settings::codex_app_server_enabled_for_agent(agent).unwrap_or(false)
    {
        let result = tokio::task::spawn_blocking(app_core::settings::install_codex_from_npm)
            .await
            .map_err(|e| format!("Codex npm installer task failed: {e}"))?
            .map(|version| format!("Codex npm 安装完成：{version}"));
        let snapshot =
            tokio::task::spawn_blocking(move || app_core::settings::settings_snapshot(&paths))
                .await
                .map_err(|e| format!("Settings refresh failed: {e}"))?;
        return Ok(AgentInstallResult {
            agent,
            success: result.is_ok(),
            message: result.unwrap_or_else(|error| error),
            manual_instruction: manual_instruction(agent),
            snapshot,
        });
    }
    let install_paths = paths.clone();
    let bundled_codex_acp = if agent == AgentCliId::CodexAcp {
        bundled_codex_acp_binary(&app)
    } else {
        None
    };
    let bundled_claude_agent_acp = if agent == AgentCliId::ClaudeAgentAcp {
        bundled_claude_agent_acp_resource(&app)
    } else {
        None
    };
    let result = tokio::task::spawn_blocking(move || {
        install_agent(
            &install_paths,
            agent,
            bundled_codex_acp.as_deref(),
            bundled_claude_agent_acp.as_deref(),
        )
    })
    .await
    .map_err(|e| format!("Installer task failed: {e}"))?;
    let snapshot =
        tokio::task::spawn_blocking(move || app_core::settings::settings_snapshot(&paths))
            .await
            .map_err(|e| format!("Settings refresh failed: {e}"))?;
    Ok(AgentInstallResult {
        agent,
        success: result.is_ok(),
        message: result.unwrap_or_else(|e| e),
        manual_instruction: manual_instruction(agent),
        snapshot,
    })
}

/// Explicit update check for the DeepSeek Harness `dsh` CLI: queries the npm
/// registry for the latest version and compares against the installed one.
#[tauri::command]
pub async fn settings_check_dsh_update() -> Result<DshVersionInfo, String> {
    let (current_version, latest_version) =
        tokio::task::spawn_blocking(app_core::settings::dsh_version_info)
            .await
            .map_err(|e| format!("Update check task failed: {e}"))?;
    let update_available = match (&current_version, &latest_version) {
        (Some(current), Some(latest)) => current != latest,
        _ => false,
    };
    Ok(DshVersionInfo {
        current_version,
        latest_version,
        update_available,
    })
}

/// List the DeepSeek Harness agent presets (modes) for the settings picker.
/// Requires the managed `dsh web` host; spawns it if not already running.
#[tauri::command]
pub async fn settings_list_dsh_presets() -> Result<Vec<workspace_model::DshPresetOption>, String> {
    let paths = app_core::AppPaths::resolve().map_err(|e| e.to_string())?;
    tokio::task::spawn_blocking(move || {
        let host = app_core::dsh_bringup::dsh_bringup().ensure_harness_host(&paths)?;
        let client = host.client().clone();
        let value = host
            .runtime()
            .block_on(client.agent_preset_list(uuid::Uuid::new_v4().to_string()))
            .map_err(|e| format!("agentPreset.list failed: {e}"))?;
        Ok(value
            .presets
            .iter()
            .map(|p| workspace_model::DshPresetOption {
                id: p.id.clone(),
                label: p.name.clone().unwrap_or_else(|| p.id.clone()),
                description: p.description.clone(),
            })
            .collect())
    })
    .await
    .map_err(|e| format!("list presets task failed: {e}"))?
}

/// Set the DeepSeek Harness default agent preset (mode) for new sessions.
#[tauri::command]
pub async fn settings_set_dsh_preset(
    preset: Option<String>,
) -> Result<AgentSettingsSnapshot, String> {
    let paths = app_core::AppPaths::resolve().map_err(|e| e.to_string())?;
    tokio::task::spawn_blocking(move || {
        app_core::settings::set_dsh_default_preset(&paths, preset).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("set preset task failed: {e}"))?
}

// There is deliberately no `settings_upgrade_dsh` alongside the update check.
// `dsh` is a global npm package that Maju itself keeps running as the `dsh web`
// host, so `npm install -g @deepseek-ai/dsh@latest` would rewrite the package
// tree under a live host — on Windows the file replacement can fail outright and
// leave a half-updated package that cannot start next launch. The settings page
// only *checks* for updates and hands the user the npm command to run after
// quitting Maju (see the guidance in the dsh settings tab).
#[tauri::command]
pub fn settings_get_lsp_snapshot(
    state: State<'_, AppState>,
    remote_profile_id: Option<uuid::Uuid>,
) -> Result<LspSettingsSnapshot, String> {
    let paths = app_core::AppPaths::resolve().map_err(|e| e.to_string())?;
    if let Some(scope) = remote_settings_scope(state.inner(), &paths, remote_profile_id)? {
        return app_core::settings::remote_lsp_settings_snapshot(
            &scope.profile,
            scope.ssh_password.as_deref(),
        )
        .map_err(|e| e.to_string());
    }
    lsp_snapshot_with_paths(state.inner(), &paths)
}

#[tauri::command]
pub fn settings_save_lsp_server(
    state: State<'_, AppState>,
    config: LspServerConfigInput,
    remote_profile_id: Option<uuid::Uuid>,
) -> Result<LspSettingsSnapshot, String> {
    let paths = app_core::AppPaths::resolve().map_err(|e| e.to_string())?;
    if let Some(scope) = remote_settings_scope(state.inner(), &paths, remote_profile_id)? {
        return app_core::settings::remote_save_lsp_server_config(
            &scope.profile,
            scope.ssh_password.as_deref(),
            config,
        )
        .map_err(|e| e.to_string());
    }
    save_lsp_server_with_paths(state.inner(), &paths, config)
}

#[tauri::command]
pub fn settings_reset_lsp_server(
    state: State<'_, AppState>,
    language_id: String,
    remote_profile_id: Option<uuid::Uuid>,
) -> Result<LspSettingsSnapshot, String> {
    let paths = app_core::AppPaths::resolve().map_err(|e| e.to_string())?;
    if let Some(scope) = remote_settings_scope(state.inner(), &paths, remote_profile_id)? {
        return app_core::settings::remote_reset_lsp_server_config(
            &scope.profile,
            scope.ssh_password.as_deref(),
            &language_id,
        )
        .map_err(|e| e.to_string());
    }
    reset_lsp_server_with_paths(state.inner(), &paths, &language_id)
}

#[tauri::command]
pub fn settings_probe_lsp_server(
    state: State<'_, AppState>,
    command: String,
    remote_profile_id: Option<uuid::Uuid>,
) -> Result<LspProbeResult, String> {
    let paths = app_core::AppPaths::resolve().map_err(|e| e.to_string())?;
    if let Some(scope) = remote_settings_scope(state.inner(), &paths, remote_profile_id)? {
        return app_core::settings::remote_probe_lsp_server(
            &scope.profile,
            scope.ssh_password.as_deref(),
            &command,
        )
        .map_err(|e| e.to_string());
    }
    Ok(probe_command(&command))
}

fn save_lsp_server_with_paths(
    state: &AppState,
    paths: &app_core::AppPaths,
    config: LspServerConfigInput,
) -> Result<LspSettingsSnapshot, String> {
    let language_id = config.language_id.clone();
    let settings =
        app_core::settings::save_lsp_server_config(paths, config).map_err(|e| e.to_string())?;
    apply_lsp_settings_to_state(state, &settings, Some(&language_id));
    lsp_snapshot_with_paths(state, paths)
}

fn reset_lsp_server_with_paths(
    state: &AppState,
    paths: &app_core::AppPaths,
    language_id: &str,
) -> Result<LspSettingsSnapshot, String> {
    let settings = app_core::settings::reset_lsp_server_config(paths, language_id)
        .map_err(|e| e.to_string())?;
    apply_lsp_settings_to_state(state, &settings, Some(language_id));
    lsp_snapshot_with_paths(state, paths)
}

fn apply_lsp_settings_to_state(
    state: &AppState,
    settings: &workspace_model::AppSettings,
    restart_language_id: Option<&str>,
) {
    state
        .lsp_service()
        .configure_registry(LanguageServerRegistry::from_settings(settings));
    if let Some(language_id) = restart_language_id {
        state.lsp_service().shutdown_language(language_id);
    }
}

fn lsp_snapshot_with_paths(
    state: &AppState,
    paths: &app_core::AppPaths,
) -> Result<LspSettingsSnapshot, String> {
    let settings = app_core::settings::load_app_settings(&paths);
    apply_lsp_settings_to_state(state, &settings, None);
    let service = state.lsp_service();
    let servers = app_core::settings::all_effective_lsp_servers(&settings)
        .into_iter()
        .map(|server| {
            let probe = if server.enabled {
                probe_command(&server.command)
            } else {
                LspProbeResult {
                    available: false,
                    resolved_path: None,
                    message: Some("Language server disabled".into()),
                }
            };
            LspServerSettingsEntry {
                language_id: server.language_id.clone(),
                display_name: server.display_name,
                enabled: server.enabled,
                command: server.command,
                args: server.args,
                default_command: server.default_command,
                default_args: server.default_args,
                available: probe.available,
                resolved_path: probe.resolved_path,
                running: service.is_language_running(&server.language_id),
                message: probe.message,
                customized: server.customized,
            }
        })
        .collect();
    Ok(LspSettingsSnapshot { servers })
}

/// Build a `Command` for an npm-family installer (`npm`, `sh`, ...).
///
/// A GUI-launched app may not inherit the user's interactive shell PATH, so
/// the program is resolved to an absolute path through the augmented
/// `search_paths()` (current PATH + homebrew/nvm/volta/etc. install roots).
/// The child also receives that augmented PATH because `npm` is itself a
/// `#!/usr/bin/env node` script — without it, spawning npm fails with
/// `env: node: No such file or directory` even when npm was found.
fn npm_command_with_augmented_path(program: &str) -> Command {
    let search_paths = app_core::settings::search_paths();
    let resolved_program = search_paths
        .iter()
        .map(|dir| dir.join(program))
        .find(|candidate| candidate.is_file())
        .unwrap_or_else(|| PathBuf::from(program));
    let mut command = Command::new(resolved_program);
    if let Ok(joined) = std::env::join_paths(&search_paths) {
        command.env("PATH", joined);
    }
    command
}

fn install_agent(
    paths: &app_core::AppPaths,
    agent: AgentCliId,
    bundled_codex_acp: Option<&Path>,
    bundled_claude_agent_acp: Option<&Path>,
) -> Result<String, String> {
    if agent == AgentCliId::CodexAcp {
        return install_codex_acp(paths, bundled_codex_acp);
    }
    if agent == AgentCliId::ClaudeAgentAcp {
        return install_claude_agent_acp(paths, bundled_claude_agent_acp);
    }

    let (program, args) = install_command(agent);
    let mut command = npm_command_with_augmented_path(program);
    command
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(windows)]
    command.creation_flags(0x08000000); // CREATE_NO_WINDOW

    let output = command.output().map_err(|e| {
        format!("Failed to start installer. Make sure npm is installed and on PATH: {e}")
    })?;

    if output.status.success() {
        Ok("Installation completed. Re-detecting CLI availability.".to_string())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let details = if !stderr.is_empty() { stderr } else { stdout };
        Err(if details.is_empty() {
            "Installer failed without output".to_string()
        } else {
            details
        })
    }
}

fn install_command(agent: AgentCliId) -> (&'static str, Vec<&'static str>) {
    let npm = if cfg!(windows) { "npm.cmd" } else { "npm" };
    match agent {
        AgentCliId::Codebuddy => (npm, vec!["install", "-g", "@tencent-ai/codebuddy-code"]),
        AgentCliId::DeepSeekHarness => (npm, vec!["install", "-g", "@deepseek-ai/dsh"]),
        AgentCliId::Goose => {
            if cfg!(windows) {
                (
                    "powershell.exe",
                    vec![
                        "-NoProfile",
                        "-Command",
                        "Invoke-WebRequest -Uri \"https://raw.githubusercontent.com/aaif-goose/goose/main/download_cli.ps1\" -OutFile \"download_cli.ps1\"; .\\download_cli.ps1",
                    ],
                )
            } else {
                (
                    "sh",
                    vec![
                        "-c",
                        "curl -fsSL https://github.com/aaif-goose/goose/releases/download/stable/download_cli.sh | bash",
                    ],
                )
            }
        }
        AgentCliId::CodexAcp | AgentCliId::ClaudeAgentAcp => {
            unreachable!("managed agents are handled separately")
        }
        AgentCliId::DeepSeekHarness => {
            unreachable!("dsh install is handled by the npm branch above")
        }
    }
}

// ---------------------------------------------------------------------------
// CodeBuddy proxy lifecycle commands
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn codebuddy_proxy_status(
    state: State<'_, AppState>,
) -> Result<crate::codebuddy_proxy::CodebuddyProxyStatus, String> {
    let paths = app_core::AppPaths::resolve().map_err(|e| e.to_string())?;
    let internet_env = app_core::settings::codebuddy_internet_environment(&paths);
    let debug = app_core::settings::codebuddy_debug(&paths);
    Ok(state.codebuddy_proxy().status(&internet_env, debug))
}

#[tauri::command]
pub async fn codebuddy_proxy_start(state: State<'_, AppState>) -> Result<(), String> {
    let paths = app_core::AppPaths::resolve().map_err(|e| e.to_string())?;
    let port = app_core::settings::codebuddy_port(&paths);
    let api_key = app_core::settings::codebuddy_secret(&paths).unwrap_or_default();
    let default_model = app_core::settings::codebuddy_default_model(&paths);
    let internet_env = app_core::settings::codebuddy_internet_environment(&paths);
    let debug = app_core::settings::codebuddy_debug(&paths);
    let manager = state.inner().codebuddy_proxy().clone();
    // spawn_inline launches a tokio task (no child process); wait_until_healthy
    // does a blocking TCP probe. Run on the blocking pool so the Tauri IPC
    // worker and the UI stay responsive while the proxy boots.
    tokio::task::spawn_blocking(move || {
        manager.ensure_running(&paths, port, &api_key, &default_model, &internet_env, debug)
    })
    .await
    .map_err(|e| format!("proxy start task panicked: {e}"))?
}

#[tauri::command]
pub async fn codebuddy_proxy_stop(state: State<'_, AppState>) -> Result<(), String> {
    let manager = state.inner().codebuddy_proxy().clone();
    tokio::task::spawn_blocking(move || manager.stop())
        .await
        .map_err(|e| format!("proxy stop task panicked: {e}"))?;
    Ok(())
}

/// Save CodeBuddy proxy config (port + key) and restart the proxy if running.
#[tauri::command]
pub fn settings_save_codebuddy_config(
    state: State<'_, AppState>,
    port: Option<u16>,
    api_key: String,
    internet_environment: String,
    debug: bool,
) -> Result<AgentSettingsSnapshot, String> {
    let paths = app_core::AppPaths::resolve().map_err(|e| e.to_string())?;
    let snapshot = app_core::settings::save_codebuddy_config(
        &paths,
        port,
        api_key,
        internet_environment,
        debug,
    )
    .map_err(|e| e.to_string())?;
    // Restart if already running so it picks up the new port/key.
    let _ = state.codebuddy_proxy().restart_if_changed(
        &paths,
        app_core::settings::codebuddy_port(&paths),
        &app_core::settings::codebuddy_secret(&paths).unwrap_or_default(),
        &app_core::settings::codebuddy_default_model(&paths),
        &app_core::settings::codebuddy_internet_environment(&paths),
        app_core::settings::codebuddy_debug(&paths),
    );
    Ok(snapshot)
}

/// Clear CodeBuddy proxy config and stop the proxy.
#[tauri::command]
pub fn settings_clear_codebuddy_config(
    state: State<'_, AppState>,
) -> Result<AgentSettingsSnapshot, String> {
    let paths = app_core::AppPaths::resolve().map_err(|e| e.to_string())?;
    state.codebuddy_proxy().stop();
    app_core::settings::clear_codebuddy_config(&paths).map_err(|e| e.to_string())
}

fn install_codex_acp(
    paths: &app_core::AppPaths,
    bundled_binary: Option<&Path>,
) -> Result<String, String> {
    let source = bundled_binary
        .filter(|path| path.is_file())
        .ok_or_else(|| {
            "No bundled codex-acp binary in the Maju app package. Rebuild \
             the app with `npm --prefix apps/desktop/ui run desktop:build` \
             (which vendors the patched codex-acp into the bundle) and \
             reinstall Maju. Falling back to the upstream npm package is \
             disabled because it does not contain the Kodex patches (shell \
             file-write permission routing), so it would let scripted shell \
             writes bypass the host permission broker."
                .to_string()
        })?;
    install_codex_acp_from_bundled_binary(paths, source)
}

fn install_claude_agent_acp(
    paths: &app_core::AppPaths,
    bundled_resource: Option<&Path>,
) -> Result<String, String> {
    if let Some(resource) = bundled_resource {
        if resource.is_file() {
            let target = install_managed_binary(
                paths,
                resource,
                &app_core::settings::claude_agent_acp_binary_path(paths),
            )?;
            return Ok(format!(
                "Claude Agent ACP 已从安装包安装到 {}",
                target.display()
            ));
        }
        if resource.join("package").is_dir() {
            install_claude_agent_acp_package(paths, &resource.join("package"))?;
            return Ok(format!(
                "Claude Agent ACP 已从安装包安装到 {}",
                app_core::settings::codex_acp_bin_dir(paths).display()
            ));
        }
    }
    install_claude_agent_acp_from_npm(paths)
}

pub(crate) fn install_bundled_claude_agent_acp_if_missing(app: &AppHandle) -> Result<(), String> {
    let Some(resource) = bundled_claude_agent_acp_resource(app) else {
        return Ok(());
    };
    let paths = app_core::AppPaths::resolve().map_err(|e| e.to_string())?;
    install_bundled_claude_agent_acp_if_missing_with_paths(&paths, &resource)
}

pub(crate) fn install_bundled_codex_acp_if_missing(app: &AppHandle) -> Result<(), String> {
    let Some(resource) = bundled_codex_acp_binary(app) else {
        return Ok(());
    };
    let paths = app_core::AppPaths::resolve().map_err(|e| e.to_string())?;
    install_bundled_codex_acp_if_missing_with_paths(&paths, &resource)
}

fn replace_managed_binary_atomically(source: &Path, target: &Path) -> Result<(), String> {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    let temp = target.with_file_name(format!(
        ".{}.installing-{}-{stamp}",
        target
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("codex"),
        std::process::id()
    ));
    let backup = target.with_file_name(format!(
        ".{}.previous-{}-{stamp}",
        target
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("codex"),
        std::process::id()
    ));
    let cleanup = |path: &Path| {
        let _ = fs::remove_file(path);
    };

    if let Err(error) = fs::copy(source, &temp) {
        cleanup(&temp);
        return Err(format!(
            "Failed to stage native Codex from {} to {}: {error}. The previous installation was left intact.",
            source.display(),
            temp.display()
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let permissions = fs::metadata(&temp)
            .map_err(|e| format!("Failed to read staged native Codex permissions: {e}"))?
            .permissions();
        let mut permissions = permissions;
        permissions.set_mode(0o755);
        fs::set_permissions(&temp, permissions)
            .map_err(|e| format!("Failed to mark staged native Codex executable: {e}"))?;
    }
    if let Err(error) = ad_hoc_sign_macos_executable(&temp, "staged native Codex") {
        cleanup(&temp);
        return Err(error);
    }

    let had_previous = target.is_file();
    if had_previous {
        if let Err(error) = fs::rename(target, &backup) {
            cleanup(&temp);
            return Err(format!(
                "Cannot replace native Codex at {} while it may be in use: {error}. \
                 Close active Codex sessions and retry; the previous installation was left intact.",
                target.display()
            ));
        }
    }
    if let Err(error) = fs::rename(&temp, target) {
        if had_previous {
            let _ = fs::rename(&backup, target);
        }
        cleanup(&temp);
        return Err(format!(
            "Failed to activate native Codex at {}: {error}. The previous installation was restored.",
            target.display()
        ));
    }
    if had_previous {
        cleanup(&backup);
    }
    Ok(())
}

fn install_bundled_codex_acp_if_missing_with_paths(
    paths: &app_core::AppPaths,
    resource: &Path,
) -> Result<(), String> {
    if managed_binary_matches_resource(&app_core::settings::codex_acp_binary_path(paths), resource)
    {
        return Ok(());
    }
    install_codex_acp(paths, Some(resource)).map(|_| ())
}

fn install_bundled_claude_agent_acp_if_missing_with_paths(
    paths: &app_core::AppPaths,
    resource: &Path,
) -> Result<(), String> {
    if claude_agent_acp_managed_install_matches_resource(paths, resource) {
        return Ok(());
    }
    install_claude_agent_acp(paths, Some(resource)).map(|_| ())
}

fn claude_agent_acp_managed_install_matches_resource(
    paths: &app_core::AppPaths,
    resource: &Path,
) -> bool {
    if resource.is_file() {
        return managed_binary_matches_resource(
            &app_core::settings::claude_agent_acp_binary_path(paths),
            resource,
        );
    }
    claude_agent_acp_managed_install_exists(paths)
}

fn managed_binary_matches_resource(target: &Path, source: &Path) -> bool {
    let Ok(target_meta) = fs::metadata(target) else {
        return false;
    };
    let Ok(source_meta) = fs::metadata(source) else {
        return false;
    };
    if !target_meta.is_file() || !source_meta.is_file() || target_meta.len() != source_meta.len() {
        return false;
    }
    let Ok(target_modified) = target_meta.modified() else {
        return false;
    };
    let Ok(source_modified) = source_meta.modified() else {
        return false;
    };
    target_modified >= source_modified
}

fn claude_agent_acp_managed_install_exists(paths: &app_core::AppPaths) -> bool {
    let package_dir = app_core::settings::claude_agent_acp_package_dir(paths);
    let launcher = app_core::settings::codex_acp_bin_dir(paths).join(if cfg!(windows) {
        "claude-agent-acp.cmd"
    } else {
        "claude-agent-acp"
    });
    if package_dir.exists() {
        return launcher.is_file() && claude_agent_acp_package_is_runnable(&package_dir);
    }
    app_core::settings::claude_agent_acp_binary_path(paths).is_file()
}

fn claude_agent_acp_package_is_runnable(package_dir: &Path) -> bool {
    package_dir.join("dist").join("index.js").is_file()
        && package_dir.join("package.json").is_file()
        && package_dir
            .join("node_modules")
            .join("@agentclientprotocol")
            .join("sdk")
            .join("package.json")
            .is_file()
        && package_dir
            .join("node_modules")
            .join("@anthropic-ai")
            .join("claude-agent-sdk")
            .join("package.json")
            .is_file()
        && package_dir
            .join("node_modules")
            .join("zod")
            .join("package.json")
            .is_file()
}

fn install_claude_agent_acp_from_npm(paths: &app_core::AppPaths) -> Result<String, String> {
    let temp_dir = unique_install_temp_dir_named("kodex-claude-agent-acp-install");
    fs::create_dir_all(&temp_dir).map_err(|e| {
        format!(
            "Failed to create temporary installer directory {}: {e}",
            temp_dir.display()
        )
    })?;

    let npm = if cfg!(windows) { "npm.cmd" } else { "npm" };
    let temp_prefix = temp_dir.to_string_lossy().to_string();
    let mut npm_command = npm_command_with_augmented_path(npm);
    let output = npm_command
        .args([
            "install",
            "--prefix",
            &temp_prefix,
            "--no-save",
            "--omit=dev",
            CLAUDE_AGENT_ACP_NPM_PACKAGE,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .no_window()
        .output()
        .map_err(|e| format!("Failed to start npm installer for claude-agent-acp: {e}"))?;

    if !output.status.success() {
        let _ = fs::remove_dir_all(&temp_dir);
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let details = if !stderr.is_empty() { stderr } else { stdout };
        return Err(if details.is_empty() {
            "claude-agent-acp installer failed without output".to_string()
        } else {
            details
        });
    }

    let package = temp_dir
        .join("node_modules")
        .join("@agentclientprotocol")
        .join("claude-agent-acp");
    if !package.is_dir() {
        let _ = fs::remove_dir_all(&temp_dir);
        return Err(
            "Downloaded package did not contain @agentclientprotocol/claude-agent-acp".into(),
        );
    }
    let result = install_claude_agent_acp_package(paths, &package);
    let _ = fs::remove_dir_all(&temp_dir);
    result.map(|_| {
        format!(
            "Claude Agent ACP 已安装到 {}",
            app_core::settings::codex_acp_bin_dir(paths).display()
        )
    })
}

fn install_claude_agent_acp_package(
    paths: &app_core::AppPaths,
    package_source: &Path,
) -> Result<(), String> {
    let bin_dir = app_core::settings::codex_acp_bin_dir(paths);
    fs::create_dir_all(&bin_dir).map_err(|e| {
        format!(
            "Failed to create Claude Agent ACP install directory {}: {e}",
            bin_dir.display()
        )
    })?;
    let target_package = app_core::settings::claude_agent_acp_package_dir(paths);
    if target_package.exists() {
        fs::remove_dir_all(&target_package).map_err(|e| {
            format!(
                "Failed to remove previous Claude Agent ACP package {}: {e}",
                target_package.display()
            )
        })?;
    }
    copy_dir(package_source, &target_package).map_err(|e| {
        format!(
            "Failed to install Claude Agent ACP package from {} to {}: {e}",
            package_source.display(),
            target_package.display()
        )
    })?;
    if !claude_agent_acp_package_is_runnable(&target_package) {
        return Err(format!(
            "Claude Agent ACP package at {} is missing runtime dependencies; rebuild the bundle with node_modules included.",
            target_package.display()
        ));
    }
    write_claude_agent_acp_launcher(paths)
}

fn write_claude_agent_acp_launcher(paths: &app_core::AppPaths) -> Result<(), String> {
    let bin_dir = app_core::settings::codex_acp_bin_dir(paths);
    let package_dir = app_core::settings::claude_agent_acp_package_dir(paths);
    let entry = package_dir.join("dist").join("index.js");
    if cfg!(windows) {
        let launcher = bin_dir.join("claude-agent-acp.cmd");
        fs::write(
            &launcher,
            format!(
                "@echo off\r\nwhere node >nul 2>nul\r\nif errorlevel 1 (\r\n  echo Claude Agent ACP requires Node.js to run the bundled package launcher. Please install Node.js or install a native claude-agent-acp binary.\r\n  exit /b 1\r\n)\r\nif not exist \"{}\" (\r\n  echo Claude Agent ACP launcher is missing bundled entrypoint: {}\r\n  exit /b 1\r\n)\r\nnode \"{}\" %*\r\n",
                entry.to_string_lossy(),
                entry.to_string_lossy(),
                entry.to_string_lossy()
            ),
        )
        .map_err(|e| format!("Failed to write Claude Agent ACP launcher {}: {e}", launcher.display()))?;
    } else {
        let launcher = bin_dir.join("claude-agent-acp");
        fs::write(
            &launcher,
            format!(
                "#!/usr/bin/env sh\nif ! command -v node >/dev/null 2>&1; then\n  echo \"Claude Agent ACP requires Node.js to run the bundled package launcher. Please install Node.js or install a native claude-agent-acp binary.\" >&2\n  exit 1\nfi\nif [ ! -f \"{}\" ]; then\n  echo \"Claude Agent ACP launcher is missing bundled entrypoint: {}\" >&2\n  exit 1\nfi\nexec node \"{}\" \"$@\"\n",
                entry.to_string_lossy(),
                entry.to_string_lossy(),
                entry.to_string_lossy()
            ),
        )
        .map_err(|e| format!("Failed to write Claude Agent ACP launcher {}: {e}", launcher.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut permissions = fs::metadata(&launcher)
                .map_err(|e| format!("Failed to read launcher permissions: {e}"))?
                .permissions();
            permissions.set_mode(0o755);
            fs::set_permissions(&launcher, permissions)
                .map_err(|e| format!("Failed to mark launcher executable: {e}"))?;
        }
    }
    Ok(())
}

fn install_codex_acp_from_bundled_binary(
    paths: &app_core::AppPaths,
    source: &Path,
) -> Result<String, String> {
    let target = install_codex_acp_binary(paths, source)?;
    Ok(format!("Codex 已从安装包安装到 {}", target.display()))
}

fn install_codex_acp_binary(paths: &app_core::AppPaths, source: &Path) -> Result<PathBuf, String> {
    let target = app_core::settings::codex_acp_binary_path(paths);
    install_managed_binary(paths, source, &target)
}

fn install_managed_binary(
    paths: &app_core::AppPaths,
    source: &Path,
    target: &Path,
) -> Result<PathBuf, String> {
    let bin_dir = app_core::settings::codex_acp_bin_dir(paths);
    fs::create_dir_all(&bin_dir).map_err(|e| {
        format!(
            "Failed to create managed agent install directory {}: {e}",
            bin_dir.display()
        )
    })?;
    if let Err(first_error) = fs::copy(source, target) {
        terminate_processes_using_executable(target).map_err(|terminate_error| {
            format!(
                "Failed to install managed agent from {} to {}: {first_error}; also failed to stop the running target process: {terminate_error}",
                source.display(),
                target.display(),
            )
        })?;
        copy_with_retry(source, target).map_err(|retry_error| {
            format!(
                "Failed to install managed agent from {} to {} after stopping the running target process: {retry_error}",
                source.display(),
                target.display()
            )
        })?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = fs::metadata(target)
            .map_err(|e| format!("Failed to read managed agent permissions: {e}"))?
            .permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(target, permissions)
            .map_err(|e| format!("Failed to mark managed agent executable: {e}"))?;
    }
    ad_hoc_sign_macos_executable(target, "managed agent")?;
    Ok(target.to_path_buf())
}

#[cfg(all(target_os = "macos", not(test)))]
fn ad_hoc_sign_macos_executable(target: &Path, label: &str) -> Result<(), String> {
    let target_arg = target.to_string_lossy().to_string();
    let output = Command::new("codesign")
        .args(["--force", "--sign", "-", target_arg.as_str()])
        .output()
        .map_err(|e| format!("Failed to ad-hoc sign {label} {}: {e}", target.display()))?;
    if output.status.success() {
        return Ok(());
    }

    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let detail = if stderr.is_empty() {
        output.status.to_string()
    } else {
        stderr
    };
    Err(format!(
        "Failed to ad-hoc sign {label} {}: {detail}",
        target.display()
    ))
}

#[cfg(any(not(target_os = "macos"), test))]
fn ad_hoc_sign_macos_executable(_target: &Path, _label: &str) -> Result<(), String> {
    Ok(())
}

fn copy_with_retry(source: &Path, target: &Path) -> Result<(), std::io::Error> {
    let mut last_error = None;
    for _ in 0..20 {
        match fs::copy(source, target) {
            Ok(_) => return Ok(()),
            Err(error) => {
                last_error = Some(error);
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        }
    }
    Err(last_error.unwrap_or_else(|| std::io::Error::other("copy retry failed")))
}

#[cfg(windows)]
fn terminate_processes_using_executable(target: &Path) -> Result<(), String> {
    let target = target
        .canonicalize()
        .unwrap_or_else(|_| target.to_path_buf());
    let target = target.to_string_lossy().replace('\'', "''");
    let script = format!(
        "$target = '{}'; Get-CimInstance Win32_Process | Where-Object {{ $_.ExecutablePath -eq $target }} | ForEach-Object {{ Stop-Process -Id $_.ProcessId -Force }}",
        target
    );
    let output = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            &script,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .no_window()
        .output()
        .map_err(|e| format!("Failed to start PowerShell to stop running agent: {e}"))?;

    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let details = if !stderr.is_empty() { stderr } else { stdout };
        Err(if details.is_empty() {
            "PowerShell failed without output".into()
        } else {
            details
        })
    }
}

#[cfg(target_os = "macos")]
fn terminate_processes_using_executable(target: &Path) -> Result<(), String> {
    terminate_processes_using_executable_unix(target, "lsof")
}

#[cfg(target_os = "linux")]
fn terminate_processes_using_executable(target: &Path) -> Result<(), String> {
    terminate_processes_using_executable_unix(target, "fuser")
}

/// Stop any process holding `target` open so a `fs::copy` into that path can
/// succeed. On macOS `lsof -t <path>` lists the PIDs with the file open (txt
/// or any fd); on Linux `fuser <path>` does the same. We SIGTERM first and
/// escalate to SIGKILL after a short grace period so a stuck agent does not
/// prevent Maju from installing a patched bundled binary on startup. Uses
/// the external `kill` utility to avoid pulling a signal crate dependency.
#[cfg(unix)]
fn terminate_processes_using_executable_unix(target: &Path, lister: &str) -> Result<(), String> {
    let target_arg = target
        .canonicalize()
        .unwrap_or_else(|_| target.to_path_buf())
        .to_string_lossy()
        .to_string();

    let pids = list_pids_holding_path(lister, &target_arg)?;
    if pids.is_empty() {
        return Ok(());
    }

    send_signal(&pids, "TERM")?;
    std::thread::sleep(std::time::Duration::from_millis(200));
    let _ = send_signal(&pids, "KILL");
    std::thread::sleep(std::time::Duration::from_millis(100));

    let remaining = list_pids_holding_path(lister, &target_arg)?;
    if remaining.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "Processes still holding {} after SIGKILL: {:?}",
            target.display(),
            remaining
        ))
    }
}

#[cfg(unix)]
fn send_signal(pids: &[i32], signal: &str) -> Result<(), String> {
    let mut failures = Vec::new();
    for pid in pids {
        let status = Command::new("kill")
            .args(["-s", signal, &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .no_window()
            .status();
        if let Err(error) = status {
            failures.push(format!("kill -s {signal} {pid}: {error}"));
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("; "))
    }
}

#[cfg(unix)]
fn list_pids_holding_path(lister: &str, path: &str) -> Result<Vec<i32>, String> {
    let (program, args): (&str, Vec<&str>) = if lister == "lsof" {
        ("lsof", vec!["-t", path])
    } else {
        ("fuser", vec![path])
    };
    let output = Command::new(program)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .no_window()
        .output()
        .map_err(|e| format!("Failed to start {program} to find processes holding {path}: {e}"))?;

    let text = String::from_utf8_lossy(&output.stdout);
    let pids = text
        .split_whitespace()
        .filter_map(|token| token.parse::<i32>().ok())
        .collect::<Vec<_>>();
    Ok(pids)
}

fn bundled_codex_acp_binary(app: &AppHandle) -> Option<PathBuf> {
    let candidate = app
        .path()
        .resource_dir()
        .ok()?
        .join(BUNDLED_CODEX_ACP_RESOURCE_DIR)
        .join(codex_acp_binary_name());
    candidate.is_file().then_some(candidate)
}

fn bundled_claude_agent_acp_resource(app: &AppHandle) -> Option<PathBuf> {
    let root = app
        .path()
        .resource_dir()
        .ok()?
        .join(BUNDLED_CLAUDE_AGENT_ACP_RESOURCE_DIR);
    let binary = root.join(claude_agent_acp_binary_name());
    if binary.is_file() {
        return Some(binary);
    }
    root.is_dir().then_some(root)
}

fn codex_acp_binary_name() -> &'static str {
    if cfg!(windows) {
        "codex-acp.exe"
    } else {
        "codex-acp"
    }
}

fn claude_agent_acp_binary_name() -> &'static str {
    if cfg!(windows) {
        "claude-agent-acp.exe"
    } else {
        "claude-agent-acp"
    }
}

fn unique_install_temp_dir_named(prefix: &str) -> PathBuf {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    std::env::temp_dir().join(format!("{prefix}-{}-{now}", std::process::id()))
}

fn copy_dir(source: &Path, target: &Path) -> std::io::Result<()> {
    if target.exists() {
        fs::remove_dir_all(target)?;
    }
    fs::create_dir_all(target)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let source_path = entry.path();
        let target_path = target.join(entry.file_name());
        if source_path.is_dir() {
            copy_dir(&source_path, &target_path)?;
        } else {
            fs::copy(&source_path, &target_path)?;
        }
    }
    Ok(())
}

trait CommandNoWindow {
    fn no_window(&mut self) -> &mut Self;
}

impl CommandNoWindow for Command {
    fn no_window(&mut self) -> &mut Self {
        #[cfg(windows)]
        self.creation_flags(0x08000000);
        self
    }
}

fn manual_instruction(agent: AgentCliId) -> Option<String> {
    match agent {
        AgentCliId::Codebuddy => Some(
            "Run `npm install -g @tencent-ai/codebuddy-code`, then ensure `codebuddy` is on PATH."
                .to_string(),
        ),
        AgentCliId::Goose => Some(
            "Run `curl -fsSL https://github.com/aaif-goose/goose/releases/download/stable/download_cli.sh | bash`, then ensure `goose` is on PATH. On Windows PowerShell, download and run `download_cli.ps1` from https://raw.githubusercontent.com/aaif-goose/goose/main/download_cli.ps1."
                .to_string(),
        ),
        AgentCliId::CodexAcp => Some(
            if app_core::settings::codex_app_server_enabled_for_agent(agent).unwrap_or(false) {
                "Run `npm install -g @openai/codex@0.168.0` (temporary pin; 0.169.0 platform packages are missing), then ensure the npm global `codex` is available. Node.js/npm is required; offline installs are not supported. Configure BYOK credentials on this page before use."
                    .to_string()
            } else {
                "点击下载会优先把安装包内置的 codex-acp 安装到 `~/.kodex/bin`，未内置时再在线下载；Maju 只检测并启动这个目录下的二进制。"
                    .to_string()
            },
        ),
        AgentCliId::ClaudeAgentAcp => Some(
            "点击下载会优先把安装包内置的 Claude Agent ACP 安装到 `~/.kodex/bin`，未内置时再在线下载；默认使用 BYOK 通道，请先保存至少一个 BYOK 模型 API key。"
                .to_string(),
        ),
        AgentCliId::DeepSeekHarness => Some(
            "点击下载会通过 `npm install -g @deepseek-ai/dsh` 安装 `dsh` CLI；使用前请在本页配置 DeepSeek API key（会传给 `dsh web` 的 `DEEPSEEK_API_KEY`）。"
                .to_string(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn native_codex_resource_is_not_packaged() {
        let config = include_str!("../../tauri.conf.json");
        assert!(!config.contains("resources/codex/"));
        assert!(config.contains("resources/codex-acp/*"));
    }

    #[test]
    fn codex_install_uses_the_temporary_npm_pin() {
        assert_eq!(
            app_core::settings::CODEX_NPM_PACKAGE,
            "@openai/codex@0.168.0"
        );
    }

    #[test]
    fn atomic_native_codex_replace_keeps_previous_on_failure() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("kodex-atomic-install-{unique}"));
        fs::create_dir_all(&root).unwrap();
        let source = root.join("source");
        let target = root.join("codex");
        fs::write(&source, b"new").unwrap();
        fs::write(&target, b"old").unwrap();

        let fresh = root.join("codex-fresh");
        replace_managed_binary_atomically(&source, &fresh).unwrap();
        assert_eq!(fs::read(&fresh).unwrap(), b"new");

        replace_managed_binary_atomically(&source, &target).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"new");

        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let lock = fs::OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(&target)
                .unwrap();
            let error = replace_managed_binary_atomically(&source, &target).unwrap_err();
            assert!(error.contains("in use"), "{error}");
            drop(lock);
            assert_eq!(fs::read(&target).unwrap(), b"new");
        }

        let missing = root.join("missing");
        assert!(replace_managed_binary_atomically(&missing, &target).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"new");

        let leftovers = fs::read_dir(&root)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                name.contains(".installing-") || name.contains(".previous-")
            })
            .count();
        assert_eq!(leftovers, 0);
        let _ = fs::remove_dir_all(root);
    }

    fn temp_paths() -> app_core::AppPaths {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("kodex-lsp-settings-{unique}"));
        fs::create_dir_all(&root).unwrap();
        app_core::AppPaths::from_root(root.join(".kodex"))
    }

    fn server<'a>(
        snapshot: &'a LspSettingsSnapshot,
        language_id: &str,
    ) -> &'a LspServerSettingsEntry {
        snapshot
            .servers
            .iter()
            .find(|entry| entry.language_id == language_id)
            .expect("server entry should exist")
    }

    #[test]
    fn lsp_snapshot_reports_default_servers() {
        let state = AppState::new();
        let paths = temp_paths();

        let snapshot = lsp_snapshot_with_paths(&state, &paths).unwrap();

        let rust = server(&snapshot, "rust");
        assert_eq!(rust.display_name, "Rust");
        assert_eq!(rust.command, "rust-analyzer");
        assert!(rust.enabled);
        assert!(!rust.customized);
    }

    #[test]
    fn lsp_save_updates_snapshot_and_disables_runtime_server() {
        let state = AppState::new();
        let paths = temp_paths();

        let snapshot = save_lsp_server_with_paths(
            &state,
            &paths,
            LspServerConfigInput {
                language_id: "typescript".into(),
                enabled: false,
                command: "custom-typescript-language-server".into(),
                args: vec!["--stdio".into(), "--log-level".into(), "4".into()],
            },
        )
        .unwrap();

        let typescript = server(&snapshot, "typescript");
        assert!(!typescript.enabled);
        assert_eq!(typescript.command, "custom-typescript-language-server");
        assert_eq!(typescript.args, vec!["--stdio", "--log-level", "4"]);
        assert!(typescript.customized);
        assert_eq!(
            typescript.message.as_deref(),
            Some("Language server disabled")
        );
    }

    #[test]
    fn lsp_reset_restores_default_snapshot() {
        let state = AppState::new();
        let paths = temp_paths();
        save_lsp_server_with_paths(
            &state,
            &paths,
            LspServerConfigInput {
                language_id: "python".into(),
                enabled: false,
                command: "custom-pyright".into(),
                args: vec![],
            },
        )
        .unwrap();

        let snapshot = reset_lsp_server_with_paths(&state, &paths, "python").unwrap();

        let python = server(&snapshot, "python");
        assert!(python.enabled);
        assert_eq!(python.command, "pyright-langserver");
        assert_eq!(python.args, vec!["--stdio"]);
        assert!(!python.customized);
    }

    #[test]
    fn lsp_probe_command_reports_missing_command() {
        let result = probe_command("definitely-not-a-kodex-lsp");

        assert!(!result.available);
        assert!(result.resolved_path.is_none());
        assert!(
            result
                .message
                .as_deref()
                .unwrap_or_default()
                .contains("not found")
        );
    }

    #[test]
    fn codex_acp_install_can_use_bundled_binary() {
        let paths = temp_paths();
        let source_dir = std::env::temp_dir().join(format!(
            "kodex-bundled-codex-acp-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&source_dir).unwrap();
        let source = source_dir.join(codex_acp_binary_name());
        fs::write(&source, b"bundled-codex-acp").unwrap();

        let message = install_codex_acp_from_bundled_binary(&paths, &source).unwrap();

        let target = app_core::settings::codex_acp_binary_path(&paths);
        assert_eq!(fs::read(&target).unwrap(), b"bundled-codex-acp");
        assert!(message.contains("安装包"));
        let _ = fs::remove_dir_all(source_dir);
    }

    #[test]
    fn codex_acp_startup_seed_installs_bundled_binary_when_missing() {
        let paths = temp_paths();
        let source_dir = std::env::temp_dir().join(format!(
            "kodex-startup-bundled-codex-acp-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&source_dir).unwrap();
        let source = source_dir.join(codex_acp_binary_name());
        fs::write(&source, b"bundled-codex-acp").unwrap();

        install_bundled_codex_acp_if_missing_with_paths(&paths, &source).unwrap();

        let target = app_core::settings::codex_acp_binary_path(&paths);
        assert_eq!(fs::read(&target).unwrap(), b"bundled-codex-acp");
        let _ = fs::remove_dir_all(source_dir);
    }

    #[test]
    fn codex_acp_startup_seed_replaces_stale_bundled_binary() {
        let paths = temp_paths();
        let target = app_core::settings::codex_acp_binary_path(&paths);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(&target, b"old").unwrap();

        let source_dir = std::env::temp_dir().join(format!(
            "kodex-startup-refresh-codex-acp-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&source_dir).unwrap();
        let source = source_dir.join(codex_acp_binary_name());
        fs::write(&source, b"new bundled codex-acp").unwrap();

        install_bundled_codex_acp_if_missing_with_paths(&paths, &source).unwrap();

        assert_eq!(fs::read(&target).unwrap(), b"new bundled codex-acp");
        assert!(managed_binary_matches_resource(&target, &source));
        let _ = fs::remove_dir_all(source_dir);
    }

    #[test]
    fn claude_agent_acp_install_can_use_bundled_package() {
        let paths = temp_paths();
        let source_dir = std::env::temp_dir().join(format!(
            "kodex-bundled-claude-agent-acp-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let package = source_dir.join("package");
        write_test_claude_agent_acp_package(&package);

        let message = install_claude_agent_acp(&paths, Some(&source_dir)).unwrap();

        assert!(message.contains("安装包"));
        assert!(app_core::settings::claude_agent_acp_package_dir(&paths).is_dir());
        let launcher = app_core::settings::codex_acp_bin_dir(&paths).join(if cfg!(windows) {
            "claude-agent-acp.cmd"
        } else {
            "claude-agent-acp"
        });
        assert!(launcher.is_file());
        let launcher_text = fs::read_to_string(&launcher).unwrap();
        assert!(launcher_text.contains("requires Node.js"));
        assert!(launcher_text.contains("dist"));
        let _ = fs::remove_dir_all(source_dir);
    }

    #[test]
    fn claude_agent_acp_install_can_use_bundled_binary() {
        let paths = temp_paths();
        let source_dir = std::env::temp_dir().join(format!(
            "kodex-bundled-claude-agent-acp-binary-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&source_dir).unwrap();
        let source = source_dir.join(claude_agent_acp_binary_name());
        fs::write(&source, b"bundled-claude-agent-acp").unwrap();

        let message = install_claude_agent_acp(&paths, Some(&source)).unwrap();

        let target = app_core::settings::claude_agent_acp_binary_path(&paths);
        assert_eq!(fs::read(&target).unwrap(), b"bundled-claude-agent-acp");
        assert!(message.contains("安装包"));
        assert!(!app_core::settings::claude_agent_acp_package_dir(&paths).exists());
        let _ = fs::remove_dir_all(source_dir);
    }

    #[test]
    fn claude_agent_acp_startup_seed_installs_bundled_package_when_missing() {
        let paths = temp_paths();
        let source_dir = std::env::temp_dir().join(format!(
            "kodex-startup-bundled-claude-agent-acp-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let package = source_dir.join("package");
        write_test_claude_agent_acp_package(&package);

        install_bundled_claude_agent_acp_if_missing_with_paths(&paths, &source_dir).unwrap();

        let launcher = app_core::settings::codex_acp_bin_dir(&paths).join(if cfg!(windows) {
            "claude-agent-acp.cmd"
        } else {
            "claude-agent-acp"
        });
        assert!(launcher.is_file());
        assert!(
            app_core::settings::claude_agent_acp_package_dir(&paths)
                .join("dist")
                .join("index.js")
                .is_file()
        );
        assert!(claude_agent_acp_managed_install_exists(&paths));
        let _ = fs::remove_dir_all(source_dir);
    }

    #[test]
    fn claude_agent_acp_startup_seed_installs_bundled_binary_when_missing() {
        let paths = temp_paths();
        let source_dir = std::env::temp_dir().join(format!(
            "kodex-startup-bundled-claude-agent-acp-binary-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&source_dir).unwrap();
        let source = source_dir.join(claude_agent_acp_binary_name());
        fs::write(&source, b"bundled-claude-agent-acp").unwrap();

        install_bundled_claude_agent_acp_if_missing_with_paths(&paths, &source).unwrap();

        let target = app_core::settings::claude_agent_acp_binary_path(&paths);
        assert_eq!(fs::read(&target).unwrap(), b"bundled-claude-agent-acp");
        assert!(claude_agent_acp_managed_install_exists(&paths));
        let _ = fs::remove_dir_all(source_dir);
    }

    #[test]
    fn claude_agent_acp_startup_seed_replaces_stale_bundled_binary() {
        let paths = temp_paths();
        let target = app_core::settings::claude_agent_acp_binary_path(&paths);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(&target, b"old").unwrap();

        let source_dir = std::env::temp_dir().join(format!(
            "kodex-startup-refresh-claude-agent-acp-binary-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&source_dir).unwrap();
        let source = source_dir.join(claude_agent_acp_binary_name());
        fs::write(&source, b"new bundled binary").unwrap();

        install_bundled_claude_agent_acp_if_missing_with_paths(&paths, &source).unwrap();

        assert_eq!(fs::read(&target).unwrap(), b"new bundled binary");
        assert!(claude_agent_acp_managed_install_matches_resource(
            &paths, &source
        ));
        let _ = fs::remove_dir_all(source_dir);
    }

    #[test]
    fn claude_agent_acp_startup_seed_reinstalls_incomplete_package() {
        let paths = temp_paths();
        let bin_dir = app_core::settings::codex_acp_bin_dir(&paths);
        let target_package = app_core::settings::claude_agent_acp_package_dir(&paths);
        fs::create_dir_all(target_package.join("dist")).unwrap();
        fs::write(
            target_package.join("dist").join("index.js"),
            "console.log('old')",
        )
        .unwrap();
        fs::create_dir_all(&bin_dir).unwrap();
        fs::write(
            bin_dir.join(if cfg!(windows) {
                "claude-agent-acp.cmd"
            } else {
                "claude-agent-acp"
            }),
            "node old",
        )
        .unwrap();
        assert!(!claude_agent_acp_managed_install_exists(&paths));

        let source_dir = std::env::temp_dir().join(format!(
            "kodex-repair-bundled-claude-agent-acp-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        write_test_claude_agent_acp_package(&source_dir.join("package"));

        install_bundled_claude_agent_acp_if_missing_with_paths(&paths, &source_dir).unwrap();

        assert!(claude_agent_acp_managed_install_exists(&paths));
        assert!(
            target_package
                .join("node_modules")
                .join("@anthropic-ai")
                .join("claude-agent-sdk")
                .join("package.json")
                .is_file()
        );
        let _ = fs::remove_dir_all(source_dir);
    }

    fn write_test_claude_agent_acp_package(package: &Path) {
        fs::create_dir_all(package.join("dist")).unwrap();
        fs::write(package.join("dist").join("index.js"), "console.log('ok')").unwrap();
        fs::write(package.join("package.json"), "{\"type\":\"module\"}").unwrap();
        for package_dir in [
            package
                .join("node_modules")
                .join("@agentclientprotocol")
                .join("sdk"),
            package
                .join("node_modules")
                .join("@anthropic-ai")
                .join("claude-agent-sdk"),
            package.join("node_modules").join("zod"),
        ] {
            fs::create_dir_all(&package_dir).unwrap();
            fs::write(package_dir.join("package.json"), "{}").unwrap();
        }
    }
}
