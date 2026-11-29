use super::{make_log_id, sessions::PreparedSessionRuntime};
use crate::paths::AppPaths;
use acp_core::{
    CodexAppServerSessionConfig, McpServerSpec, RemoteSshSessionConfig, SessionConfig,
    SessionHandle,
};

/// App-core's session-specific launch inputs, with the `SessionConfig` field
/// list kept in one place so every lifecycle path selects the same shape.
pub(super) struct SessionLaunchSpec {
    pub(super) workspace_root: String,
    pub(super) model: String,
    pub(super) agent_command: String,
    pub(super) agent_env: Vec<(String, String)>,
    pub(super) resume_session_id: Option<String>,
    pub(super) acp_port: u16,
    pub(super) remote_ssh: Option<RemoteSshSessionConfig>,
    pub(super) mcp_servers: Vec<McpServerSpec>,
    pub(super) harness_endpoint: Option<String>,
    pub(super) agent_preset: Option<String>,
    pub(super) codex_app_server: Option<CodexAppServerSessionConfig>,
}

impl SessionLaunchSpec {
    pub(super) fn new(workspace_root: String, model: String, agent_command: String) -> Self {
        Self {
            workspace_root,
            model,
            agent_command,
            agent_env: Vec::new(),
            resume_session_id: None,
            acp_port: 0,
            remote_ssh: None,
            mcp_servers: Vec::new(),
            harness_endpoint: None,
            agent_preset: None,
            codex_app_server: None,
        }
    }

    /// Create, reconnect, stored-session resume, and background-runtime paths
    /// all launch from the same prepared transport/runtime inputs.
    pub(super) fn from_prepared(
        model: String,
        agent_command: String,
        prepared: &PreparedSessionRuntime,
        resume_session_id: Option<String>,
        codex_app_server: Option<CodexAppServerSessionConfig>,
    ) -> Self {
        Self {
            agent_env: prepared.agent_env.clone(),
            resume_session_id,
            acp_port: prepared.acp_port,
            remote_ssh: prepared.remote_ssh.clone(),
            mcp_servers: prepared.mcp_servers.clone(),
            harness_endpoint: prepared.harness_endpoint.clone(),
            agent_preset: prepared.agent_preset.clone(),
            codex_app_server,
            ..Self::new(prepared.workspace_root.clone(), model, agent_command)
        }
    }

    pub(super) fn start(self, app_paths: &AppPaths) -> anyhow::Result<SessionHandle> {
        SessionHandle::start(self.into_config(app_paths))
    }

    fn into_config(self, app_paths: &AppPaths) -> SessionConfig {
        SessionConfig {
            workspace_root: self.workspace_root,
            app_data_root: app_paths.root().display().to_string(),
            model: self.model,
            agent_command: self.agent_command,
            agent_env: self.agent_env,
            resume_session_id: self.resume_session_id,
            log_id: make_log_id(),
            acp_port: self.acp_port,
            remote_ssh: self.remote_ssh,
            mcp_servers: self.mcp_servers,
            harness_endpoint: self.harness_endpoint,
            agent_preset: self.agent_preset,
            codex_app_server: self.codex_app_server,
        }
    }
}
