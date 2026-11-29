use crate::mcp_spec::McpServerSpec;
use serde::{Deserialize, Serialize};
use workspace_model::{
    AgentPlanEntry, AvailableCommand, DiffHunk, MessageRole, PermissionInputRequest,
    PermissionOption, PromptInputCapabilities, SessionConfigState, TerminalOutput, UsageEvent,
};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum AgentEditPolicy {
    None,
    PreferApplyPatch,
}

impl Default for AgentEditPolicy {
    fn default() -> Self {
        Self::PreferApplyPatch
    }
}

pub fn agent_edit_policy_for_command(_agent_command: &str) -> AgentEditPolicy {
    // Uniform per-write apply_patch guidance. The redirect logic
    // (`shell_command_prefers_apply_patch_for_writes` for shell/terminal,
    // `path_prefers_apply_patch` for fs_write) already excludes lockfiles,
    // binaries, media, and tooling pipelines (cargo/npm/...), so a per-agent
    // opt-out was redundant and too coarse — it let scripted source-file
    // writes (e.g. `python3 - <<'PY' … Path('…').write_text(…)`) reach a plain
    // approval prompt instead of being redirected to apply_patch.
    AgentEditPolicy::PreferApplyPatch
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CodexAppServerSessionConfig {
    /// Resolved native `codex` executable. Kodex appends `app-server --stdio`.
    pub binary_path: String,
    /// Expected CLI package version, for example `0.146.0`.
    pub expected_version: String,
    /// Full OpenAI Codex source revision shared by the binary and protocol types.
    pub expected_revision: String,
    /// Whether this resume must replay the backend transcript into an empty
    /// local fork row. Normal SQLite-backed restores leave this false.
    #[serde(default)]
    pub replay_history: bool,
    /// Additional args appended after `app-server --stdio`. Empty in
    /// production; test harnesses use this to select a scripted server.
    #[serde(default)]
    pub extra_args: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionConfig {
    pub workspace_root: String,
    pub app_data_root: String,
    pub model: String,
    pub agent_command: String,
    #[serde(default, skip_serializing, skip_deserializing)]
    pub agent_env: Vec<(String, String)>,
    /// ACP session ID from a previous agent-side session.
    /// When set and the agent advertises load-session support, the runtime
    /// sends ACP `session/load`; otherwise it starts a fresh `session/new`.
    pub resume_session_id: Option<String>,
    /// Unique identifier for this session's log file (timestamp-based).
    pub log_id: String,
    /// TCP port for agents that use TCP transport.
    /// When set to 0, stdio transport is used.
    #[serde(default)]
    pub acp_port: u16,
    #[serde(default)]
    pub remote_ssh: Option<RemoteSshSessionConfig>,
    #[serde(default, skip_serializing, skip_deserializing)]
    pub mcp_servers: Vec<McpServerSpec>,
    /// DeepSeek Harness host RPC endpoint (loopback URL). When set, the runtime
    /// delegates to the registered `HarnessBackend` (`dsh-bridge`) instead of
    /// spawning an ACP agent subprocess. Transient — never persisted in ACP logs.
    #[serde(default, skip_serializing, skip_deserializing)]
    pub harness_endpoint: Option<String>,
    /// DeepSeek Harness agent preset for a NEW session (maps to
    /// `session.create`'s `agentPreset`). `None` uses the deployment default.
    /// Transient — comes from the Kodex dsh default-mode setting.
    #[serde(default, skip_serializing, skip_deserializing)]
    pub agent_preset: Option<String>,
    /// Direct official Codex app-server launch configuration. `Some` selects
    /// the registered Codex backend instead of ACP; `None` preserves ACP.
    /// Transient runtime configuration, never persisted in protocol logs.
    #[serde(default, skip_serializing, skip_deserializing)]
    pub codex_app_server: Option<CodexAppServerSessionConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RemoteSshSessionConfig {
    pub ssh_target: String,
    #[serde(default)]
    pub ssh_port: Option<u16>,
    pub remote_workspace_root: String,
    pub local_port: u16,
    pub remote_port: u16,
    #[serde(default)]
    pub reverse_forwards: Vec<RemoteSshReverseForward>,
    #[serde(default, skip_serializing, skip_deserializing)]
    pub ssh_command: Option<String>,
    #[serde(default, skip_serializing, skip_deserializing)]
    pub ssh_password: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RemoteSshReverseForward {
    pub remote_port: u16,
    pub local_port: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum ClientEvent {
    SessionStarted {
        session_id: String,
    },
    MessageChunk {
        role: MessageRole,
        content: String,
    },
    ContextCompactionStarted {
        message: String,
    },
    ContextCompacted {
        message: String,
    },
    ToolMessageChunk {
        id: String,
        content: String,
    },
    ToolStarted {
        id: String,
        parent_id: Option<String>,
        name: String,
        kind: String,
        summary: String,
        is_subagent: bool,
        raw_input: Option<String>,
    },
    ToolUpdated {
        id: String,
        parent_id: Option<String>,
        name: Option<String>,
        kind: Option<String>,
        summary: Option<String>,
        is_subagent: bool,
        raw_input: Option<String>,
        raw_output: Option<String>,
        terminal_output: Option<TerminalOutput>,
        is_partial: bool,
    },
    ToolProgress {
        id: String,
        content: String,
    },
    ToolCompleted {
        id: String,
        name: Option<String>,
        outcome: String,
        raw_output: Option<String>,
        terminal_output: Option<TerminalOutput>,
    },
    ToolFailed {
        id: String,
        name: Option<String>,
        error: String,
        raw_output: Option<String>,
        terminal_output: Option<TerminalOutput>,
    },
    ToolDiff {
        id: String,
        path: String,
        old_text: Option<String>,
        new_text: String,
    },
    ToolDiffPreview {
        id: String,
        path: String,
        hunks: Vec<DiffHunk>,
    },
    ToolPermissionRequest {
        id: String,
        name: String,
        options: Vec<PermissionOption>,
        details: Option<String>,
        input: Option<PermissionInputRequest>,
    },
    ToolPermissionResolved {
        id: String,
        outcome: String,
    },
    ToolStopAvailability {
        id: String,
        can_stop: bool,
        stop_kind: Option<String>,
    },
    ToolStopped {
        id: String,
        outcome: String,
    },
    SessionConfigUpdated {
        state: SessionConfigState,
    },
    PromptCapabilitiesUpdated {
        capabilities: PromptInputCapabilities,
    },
    AvailableCommandsUpdated {
        commands: Vec<AvailableCommand>,
    },
    SessionTitleUpdated {
        title: String,
    },
    SessionConfigValueChanged {
        control_id: String,
        value_id: String,
        value_label: Option<String>,
    },
    PlanUpdated {
        entries: Vec<AgentPlanEntry>,
    },
    ThinkingActivity {
        active: bool,
    },
    /// A streamed reasoning/thinking text delta. Transient: never persisted
    /// and never reconstructed on session resume — thinking text is a live
    /// view only, so a restored session shows no past reasoning.
    ThinkingChunk {
        text: String,
    },
    UsageUpdated {
        usage: UsageEvent,
    },
    TurnFinished {
        stop_reason: String,
        /// Upstream-specific detail carried alongside the stop reason, when
        /// available. For a harness `turn/end` of kind `error`, this holds the
        /// normalized `LlmFailure` (message / code / HTTP status) so the UI can
        /// surface the real cause (e.g. `429 rate limited`) instead of only the
        /// generic refusal wording. `None` when the backend provided none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    Interrupted {
        reason: String,
    },
}
