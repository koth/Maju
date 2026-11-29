use super::*;
use crate::AppPaths;
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};
use std::process::Command;
use toml_edit::{DocumentMut, Item, value};
use workspace_model::{
    AgentCliId, AgentCliStatus, AgentProviderFamily, AppSettings, CodexConnectionMode,
};

/// npm package backing the DeepSeek Harness `dsh` CLI.
pub const DSH_NPM_PACKAGE: &str = "@deepseek-ai/dsh";
pub const CODEX_BACKEND_ENV: &str = "KODEX_CODEX_BACKEND";
/// Temporarily pinned because npm `0.169.0` did not publish its platform
/// optional dependencies. Switch back to `@latest` once those packages exist.
pub const CODEX_NPM_PACKAGE: &str = "@openai/codex@0.168.0";

/// Select the direct app-server backend only for the built-in Codex identity.
/// The default and explicit `acp` value preserve the legacy adapter. Custom
/// ACP commands never pass an AgentCliId here and therefore cannot opt in by
/// sharing a command-name substring with Codex.
pub fn codex_app_server_config_for_agent(
    agent: AgentCliId,
    binary_path: PathBuf,
    replay_history: bool,
) -> Result<Option<acp_core::CodexAppServerSessionConfig>> {
    let enabled =
        codex_app_server_enabled(agent, std::env::var(CODEX_BACKEND_ENV).ok().as_deref())?;
    if !enabled {
        return Ok(None);
    }
    Ok(Some(direct_codex_config(binary_path, replay_history)))
}

/// Resolve direct Codex config for a local built-in launch. An explicit custom
/// ACP command is preserved unless it exactly matches the current built-in
/// Codex command; substring matching is intentionally not sufficient.
pub fn codex_app_server_config_for_local_launch(
    agent: AgentCliId,
    agent_command: &str,
    paths: &AppPaths,
    replay_history: bool,
) -> Result<Option<acp_core::CodexAppServerSessionConfig>> {
    if agent != AgentCliId::CodexAcp {
        return Ok(None);
    }
    let Some(builtin) = command_for_agent_with_paths(AgentCliId::CodexAcp, paths) else {
        return Ok(None);
    };
    if !codex_builtin_command_matches(agent_command, &builtin) {
        return Ok(None);
    }
    codex_app_server_config_for_agent(agent, super::codex_binary_path(paths), replay_history)
}

/// Remote bootstrap already resolved and verified the remote binary path. The
/// bridge shell-parses the quoted path before building the SSH command.
pub fn codex_app_server_config_for_remote_launch(
    agent: AgentCliId,
    remote_agent_command: &str,
    replay_history: bool,
) -> Result<Option<acp_core::CodexAppServerSessionConfig>> {
    if !codex_app_server_enabled_for_agent(agent)? {
        return Ok(None);
    }
    Ok(Some(direct_codex_config(
        PathBuf::from(remote_agent_command),
        replay_history,
    )))
}

pub fn codex_app_server_config_for_launch(
    agent: AgentCliId,
    agent_command: &str,
    paths: &AppPaths,
    is_remote: bool,
    replay_history: bool,
) -> Result<Option<acp_core::CodexAppServerSessionConfig>> {
    if is_remote {
        codex_app_server_config_for_remote_launch(agent, agent_command, replay_history)
    } else {
        codex_app_server_config_for_local_launch(agent, agent_command, paths, replay_history)
    }
}

pub fn codex_app_server_enabled_for_agent(agent: AgentCliId) -> Result<bool> {
    codex_app_server_enabled(agent, std::env::var(CODEX_BACKEND_ENV).ok().as_deref())
}

fn codex_builtin_command_matches(agent_command: &str, builtin_command: &str) -> bool {
    agent_command.trim() == builtin_command.trim()
}

fn direct_codex_config(
    binary_path: PathBuf,
    replay_history: bool,
) -> acp_core::CodexAppServerSessionConfig {
    acp_core::CodexAppServerSessionConfig {
        binary_path: binary_path.to_string_lossy().into_owned(),
        expected_version: "latest".to_string(),
        expected_revision: codex_app_server_bridge::CODEX_APP_SERVER_REVISION.to_string(),
        replay_history,
        extra_args: Vec::new(),
    }
}

fn codex_app_server_enabled(agent: AgentCliId, value: Option<&str>) -> Result<bool> {
    if agent != AgentCliId::CodexAcp {
        return Ok(false);
    }
    match value.map(str::trim).filter(|value| !value.is_empty()) {
        // app-server is the default Codex backend; the gate remains as an
        // explicit rollback to the bundled legacy adapter.
        None => Ok(true),
        Some(value) if value.eq_ignore_ascii_case("acp") => Ok(false),
        Some(value) if value.eq_ignore_ascii_case("app-server") => Ok(true),
        Some(other) => {
            anyhow::bail!("Unsupported {CODEX_BACKEND_ENV}={other}; expected `acp` or `app-server`")
        }
    }
}

fn npm_program() -> &'static str {
    if cfg!(windows) { "npm.cmd" } else { "npm" }
}

/// Read the installed `dsh` CLI version via `dsh --version`, parsing the first
/// semver-looking token from stdout (e.g. `dsh 1.2.3` → `1.2.3`).
fn dsh_current_version(binary_path: &Path) -> Option<String> {
    let output = dsh_version_command(binary_path).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_version_token(&stdout)
}

/// Build the `dsh --version` command. On Windows, run the real `node` + dsh
/// entry directly (no npm/volta shim) with `CREATE_NO_WINDOW` so the shim chain
/// (`cmd.exe → volta.exe → node.exe`) does not open a visible console window —
/// the "window that flashes by" seen at agent startup. Falls back to the shim
/// path when the direct launch cannot be resolved.
#[cfg(windows)]
fn dsh_version_command(binary_path: &Path) -> Command {
    use std::os::windows::process::CommandExt;
    if let Some((node, entry)) = dsh_bridge::resolve_dsh_launch() {
        let mut command = Command::new(node);
        command.arg(entry).arg("--version");
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW
        command
    } else {
        let mut command = Command::new(binary_path);
        command.arg("--version");
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW
        command
    }
}

#[cfg(not(windows))]
fn dsh_version_command(binary_path: &Path) -> Command {
    let mut command = Command::new(binary_path);
    command.arg("--version");
    command
}

/// Extract the first semver-looking token (`1.2.3`, `v1.2.3`) from version
/// output; returns the bare version without a leading `v`.
fn parse_version_token(output: &str) -> Option<String> {
    output
        .split_whitespace()
        .find(|token| {
            let t = token.trim_start_matches('v');
            t.chars().next().is_some_and(|c| c.is_ascii_digit()) && t.contains('.')
        })
        .map(|token| token.trim_start_matches('v').to_string())
}

/// Build the `npm view` command used for the latest-version check.
///
/// Resolve npm to an absolute path and inject the augmented search PATH:
/// GUI-launched apps (Finder/Dock) inherit a minimal PATH without
/// /opt/homebrew/bin or version-manager dirs, so a bare `Command::new("npm")`
/// fails to locate npm and the version check silently returns None.
/// On Windows, prefer running the real `node` + `npm-cli.js` directly so the
/// npm command-line wrapper (`.cmd`/Volta shim) does not flash a console
/// window during the settings version check. The shim fallback is also
/// created with `CREATE_NO_WINDOW` for systems where the direct launch cannot
/// be resolved.
fn npm_view_command() -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        if let Some((node, entry)) = dsh_bridge::resolve_npm_launch() {
            let mut command = Command::new(node);
            command.arg(entry);
            if let Ok(joined) = std::env::join_paths(search_paths()) {
                command.env("PATH", joined);
            }
            command.creation_flags(0x08000000); // CREATE_NO_WINDOW
            return command;
        }
    }

    let resolved = search_paths()
        .iter()
        .map(|dir| dir.join(npm_program()))
        .find(|candidate| candidate.is_file())
        .unwrap_or_else(|| PathBuf::from(npm_program()));
    let mut command = Command::new(resolved);
    if let Ok(joined) = std::env::join_paths(search_paths()) {
        command.env("PATH", joined);
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }

    command
}

/// npm global prefix, resolved with the augmented GUI PATH.
pub fn npm_global_prefix() -> Option<PathBuf> {
    let output = npm_view_command().args(["prefix", "-g"]).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let prefix = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (!prefix.is_empty()).then(|| PathBuf::from(prefix))
}

/// Resolve the npm-installed Codex CLI. Prefer a real executable over the
/// npm shim; the app-server bridge cannot spawn a `.cmd` wrapper directly.
pub fn codex_npm_binary_path() -> Option<PathBuf> {
    codex_binary_in_npm_prefix(&npm_global_prefix()?)
}

/// Pure prefix-to-binary resolution used by the live resolver and tests.
/// The npm shim (`codex.cmd` / JS wrapper) is not spawnable by the stdio
/// bridge, so resolve the platform package's native executable.
pub fn codex_binary_in_npm_prefix(prefix: &Path) -> Option<PathBuf> {
    let node_modules = if cfg!(windows) {
        prefix.join("node_modules")
    } else {
        prefix.join("lib").join("node_modules")
    };
    if let Some(binary) = codex_native_binary_in_node_modules(&node_modules) {
        return Some(binary);
    }
    // Volta keeps user-installed packages outside npm's prefix:
    // <volta>/tools/image/packages/@openai/codex/node_modules/@openai/...
    if let Some(volta_packages) = prefix
        .parent()
        .and_then(Path::parent)
        .map(|image| image.join("packages"))
    {
        if let Some(binary) = codex_native_binary_in_node_modules(
            &volta_packages
                .join("@openai")
                .join("codex")
                .join("node_modules"),
        ) {
            return Some(binary);
        }
    }
    if cfg!(windows) {
        None
    } else {
        let shim = prefix.join("bin").join("codex");
        shim.is_file().then_some(shim)
    }
}

fn codex_native_binary_in_node_modules(node_modules: &Path) -> Option<PathBuf> {
    let platform = if cfg!(target_os = "windows") {
        "win32"
    } else if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "linux"
    };
    let arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x64"
    };
    let package = format!("codex-{platform}-{arch}");
    [
        node_modules.join("@openai").join(&package),
        node_modules
            .join("@openai")
            .join("codex")
            .join("node_modules")
            .join("@openai")
            .join(&package),
    ]
    .into_iter()
    .find(|candidate| candidate.is_dir())
    .and_then(|dir| find_native_codex(&dir))
}

fn find_native_codex(dir: &Path) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if let Some(found) = find_native_codex(&path) {
                return Some(found);
            }
            continue;
        }
        let name = path.file_name().and_then(|name| name.to_str())?;
        if name == "codex.exe" || (name == "codex" && !cfg!(windows)) {
            return Some(path);
        }
    }
    None
}

/// Diagnostics-only PATH lookup. Launch/detection still requires the npm
/// global prefix so an unrelated manual `codex` cannot masquerade as the
/// managed install.
pub fn codex_on_path() -> Option<PathBuf> {
    let names: &[&str] = if cfg!(windows) {
        &["codex.exe", "codex.cmd", "codex"]
    } else {
        &["codex"]
    };
    search_paths()
        .iter()
        .flat_map(|dir| names.iter().map(move |name| dir.join(name)))
        .find(|candidate| candidate.is_file())
}

/// Run `npm install -g @openai/codex@latest` and verify the installed binary.
pub fn install_codex_from_npm() -> std::result::Result<String, String> {
    let output = npm_view_command()
        .args(["install", "-g", CODEX_NPM_PACKAGE])
        .output()
        .map_err(|error| {
            format!("Cannot start npm to install Codex. Install Node.js/npm and retry: {error}")
        })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let details = if stderr.is_empty() { stdout } else { stderr };
        return Err(format!(
            "npm install -g {CODEX_NPM_PACKAGE} failed: {}",
            if details.is_empty() {
                "no output".to_string()
            } else {
                details
            }
        ));
    }
    let binary = codex_npm_binary_path().ok_or_else(|| {
        format!(
            "npm reported success but no codex executable was found under the npm global prefix ({}).",
            npm_global_prefix()
                .map(|prefix| prefix.display().to_string())
                .unwrap_or_else(|| "unknown prefix".to_string())
        )
    })?;
    let mut version_command =
        acp_core::runtime::process::spawn_command(&binary, &["--version".to_string()]);
    acp_core::runtime::process::hide_console_window(&mut version_command);
    let version = version_command
        .output()
        .map_err(|error| format!("Installed Codex cannot run --version: {error}"))?;
    if !version.status.success() {
        return Err(format!(
            "Installed Codex at {} failed `--version`.",
            binary.display()
        ));
    }
    Ok(String::from_utf8_lossy(&version.stdout).trim().to_string())
}

/// Query the npm registry for the latest published `dsh` version.
fn dsh_latest_version() -> Option<String> {
    let output = npm_view_command()
        .args(["view", DSH_NPM_PACKAGE, "version"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let version = stdout.trim();
    (!version.is_empty()).then(|| version.to_string())
}

/// Check for a DeepSeek Harness update: returns `(current, latest)` versions.
/// `current` comes from `dsh --version` (None when the CLI is missing or its
/// version cannot be parsed); `latest` comes from the npm registry (None when
/// the query fails or dsh is not installed).
pub fn dsh_version_info() -> (Option<String>, Option<String>) {
    let definition = definition(AgentCliId::DeepSeekHarness).expect("dsh agent id");
    let detected_path = find_binary(definition.binary);
    let current = detected_path.as_deref().and_then(dsh_current_version);
    let latest = detected_path
        .is_some()
        .then(|| dsh_latest_version())
        .flatten();
    (current, latest)
}

#[derive(Debug, Clone, Copy)]
pub(super) struct AgentCliDefinition {
    pub(super) id: AgentCliId,
    pub(super) label: &'static str,
    pub(super) binary: &'static str,
    pub(super) acp_arg: &'static str,
}

pub(super) const AGENTS: &[AgentCliDefinition] = &[
    AgentCliDefinition {
        id: AgentCliId::CodexAcp,
        label: "Codex",
        binary: "codex-acp",
        acp_arg: "",
    },
    AgentCliDefinition {
        id: AgentCliId::ClaudeAgentAcp,
        label: "Claude",
        binary: "claude-agent-acp",
        acp_arg: "",
    },
    AgentCliDefinition {
        id: AgentCliId::Codebuddy,
        label: "CodeBuddy",
        binary: "codebuddy",
        acp_arg: "--acp",
    },
    /// DeepSeek Harness — not an ACP agent. `binary` is the `dsh` CLI (installed
    /// via `npm i -g @deepseek-ai/dsh`); `acp_arg` is unused (harness backend
    /// takes a different path, see `is_deepseek_harness_agent`).
    AgentCliDefinition {
        id: AgentCliId::DeepSeekHarness,
        label: "DeepSeek Harness",
        binary: "dsh",
        acp_arg: "",
    },
];

pub fn resolve_agent_command_with_settings(paths: &AppPaths) -> String {
    if let Ok(command) = std::env::var("ACP_AGENT_COMMAND") {
        return command;
    }

    command_for_agent_with_paths(default_agent_for_new_work(paths), paths)
        .unwrap_or_else(acp_core::platform_default_agent_command)
}

pub fn default_agent_for_new_work(paths: &AppPaths) -> AgentCliId {
    let settings = load_app_settings(paths);
    if settings.selected_agent == AgentCliId::ClaudeAgentAcp
        && !claude_agent_configured_for_settings(paths, &settings)
    {
        if codex_agent_configured_for_settings(paths, &settings)
            && detect_agent_with_paths(paths, AgentCliId::CodexAcp).installed
        {
            return AgentCliId::CodexAcp;
        }
        return settings.selected_agent;
    }
    settings.selected_agent
}

pub fn command_for_agent(agent: AgentCliId) -> Option<String> {
    let def = definition(agent)?;
    let status = detect_agent(agent);
    if let Some(path) = status.detected_path {
        return Some(command_from_binary(&shell_quote_path(&path), def.acp_arg));
    }
    Some(command_from_binary(&binary_name(def.binary), def.acp_arg))
}

pub fn remote_linux_command_for_agent(agent: AgentCliId) -> Option<String> {
    let def = definition(agent)?;
    Some(command_from_binary(def.binary, def.acp_arg))
}

pub fn is_deepseek_harness_agent(agent: AgentCliId) -> bool {
    agent == AgentCliId::DeepSeekHarness
}

/// Whether an agent command string selects the DeepSeek Harness backend.
/// `command_for_agent_with_paths` returns the `dsh` binary name for
/// `AgentCliId::DeepSeekHarness`, so a command whose basename is `dsh` selects
/// the harness backend (which runs `dsh web` instead of an ACP subprocess).
pub fn is_deepseek_harness_command(command: &str) -> bool {
    let command = command.trim();
    let basename = command
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(command)
        .trim()
        .trim_end_matches(".exe")
        .trim_end_matches(".cmd")
        .trim_end_matches(".bat");
    basename.eq_ignore_ascii_case("dsh")
}

pub fn command_for_agent_with_paths(agent: AgentCliId, paths: &AppPaths) -> Option<String> {
    // DeepSeek Harness is not an ACP subprocess — `harness_endpoint` selects
    // the backend — but `agent_command` still carries the `dsh` binary name so
    // label inference (`agent_label_for_command`) and session persistence see
    // "DeepSeek Harness" instead of falling back to the default.
    if is_deepseek_harness_agent(agent) {
        return Some(binary_name("dsh"));
    }
    if agent == AgentCliId::CodexAcp {
        let def = definition(agent)?;
        let command = command_from_binary(
            &shell_quote_path(&codex_acp_binary_path(paths)),
            def.acp_arg,
        );
        if load_app_settings(paths).codex_connection_mode == CodexConnectionMode::Default {
            return Some(command);
        }
        Some(format!(
            "{}={} {}",
            CODEX_HOME_ENV,
            shell_words::quote(&paths.root().to_string_lossy()),
            command
        ))
    } else if agent == AgentCliId::ClaudeAgentAcp {
        Some(claude_agent_acp_command(paths))
    } else {
        command_for_agent(agent)
    }
}

pub fn detect_agent(agent: AgentCliId) -> AgentCliStatus {
    let definition = definition(agent).expect("supported agent id");
    let detected_path = find_binary(definition.binary);
    // DeepSeek Harness: do NOT spawn `dsh --version` here. The settings page
    // fetches the installed version on demand (when the dsh tab is opened) via
    // `dsh_version_info`, so a plain settings snapshot / app startup does not
    // pay for an extra subprocess + npm registry round-trip.
    AgentCliStatus {
        id: definition.id,
        label: definition.label.to_string(),
        binary: binary_name(definition.binary),
        installed: detected_path.is_some(),
        detected_path,
        selected: false,
        current_version: None,
        latest_version: None,
        error: None,
    }
}

pub fn detect_agent_with_paths(paths: &AppPaths, agent: AgentCliId) -> AgentCliStatus {
    if agent == AgentCliId::ClaudeAgentAcp {
        let definition = definition(agent).expect("supported agent id");
        let detected_path = claude_agent_acp_detected_path(paths);
        return AgentCliStatus {
            id: definition.id,
            label: definition.label.to_string(),
            binary: binary_name(definition.binary),
            installed: detected_path.is_some(),
            detected_path,
            selected: false,
            current_version: None,
            latest_version: None,
            error: None,
        };
    }
    if agent != AgentCliId::CodexAcp {
        return detect_agent(agent);
    }

    let definition = definition(agent).expect("supported agent id");
    let direct = codex_app_server_enabled(agent, std::env::var(CODEX_BACKEND_ENV).ok().as_deref())
        .unwrap_or(false);
    if !direct {
        let binary_path = codex_acp_binary_path(paths);
        let detected_path = binary_path.is_file().then_some(binary_path);
        return AgentCliStatus {
            id: definition.id,
            label: definition.label.to_string(),
            binary: binary_name(definition.binary),
            installed: detected_path.is_some(),
            detected_path,
            selected: false,
            current_version: None,
            latest_version: None,
            error: None,
        };
    }

    let (detected_path, current_version, error) = match npm_global_prefix() {
        None => (
            None,
            None,
            Some(
                "Node.js/npm was not found. Install Node.js, then run `npm install -g @openai/codex@latest`."
                    .to_string(),
            ),
        ),
        Some(prefix) => match codex_binary_in_npm_prefix(&prefix) {
            None => (
                None,
                None,
                Some(format!(
                    "Codex is not installed in the npm global prefix ({}). Run `npm install -g @openai/codex@latest`.",
                    prefix.display()
                )),
            ),
            Some(binary) => match codex_version_at(&binary) {
                Some(version) => (Some(binary), Some(version), None),
                None => (
                    Some(binary.clone()),
                    None,
                    Some(format!(
                        "Codex at {} is installed but did not answer `--version`; reinstall with `npm install -g @openai/codex@latest`.",
                        binary.display()
                    )),
                ),
            },
        },
    };
    AgentCliStatus {
        id: definition.id,
        label: definition.label.to_string(),
        binary: binary_name("codex"),
        installed: detected_path.is_some(),
        detected_path,
        selected: false,
        current_version,
        latest_version: None,
        error,
    }
}

fn codex_version_at(binary: &Path) -> Option<String> {
    // Do not use a bare Command here: this probe runs from desktop startup /
    // settings snapshots and a console-subsystem executable can otherwise
    // flash a window even though it is the native Codex binary.
    let mut command = acp_core::runtime::process::spawn_command(binary, &["--version".to_string()]);
    acp_core::runtime::process::hide_console_window(&mut command);
    let output = command.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (!text.is_empty()).then_some(text)
}

pub(super) fn agent_statuses(paths: &AppPaths, selected_agent: AgentCliId) -> Vec<AgentCliStatus> {
    AGENTS
        .iter()
        .filter(|definition| definition.id != AgentCliId::Codebuddy)
        .map(|definition| {
            let mut status = detect_agent_with_paths(paths, definition.id);
            status.selected = definition.id == selected_agent;
            status
        })
        .collect()
}

fn definition(agent: AgentCliId) -> Option<&'static AgentCliDefinition> {
    AGENTS.iter().find(|definition| definition.id == agent)
}

pub fn agent_label_for_id(agent: AgentCliId) -> Option<&'static str> {
    definition(agent).map(|definition| definition.label)
}

pub fn agent_id_for_label(label: &str) -> Option<AgentCliId> {
    definition_for_label(label).map(|definition| definition.id)
}

/// Given an agent command string, derive a human-friendly label.
pub fn agent_label_for_command(command: &str) -> String {
    let lower = command.to_lowercase();
    for agent in AGENTS {
        if lower.contains(agent.binary) {
            return agent.label.to_string();
        }
    }
    "CodeBuddy".to_string()
}

/// Resolve a previously persisted human-friendly agent label back to an ACP command.
pub fn command_for_agent_label(label: &str) -> Option<String> {
    definition_for_label(label).and_then(|agent| command_for_agent(agent.id))
}

pub fn command_for_agent_label_with_paths(label: &str, paths: &AppPaths) -> Option<String> {
    definition_for_label(label).and_then(|agent| command_for_agent_with_paths(agent.id, paths))
}

pub fn remote_linux_command_for_agent_label(label: &str) -> Option<String> {
    definition_for_label(label).and_then(|agent| remote_linux_command_for_agent(agent.id))
}

fn definition_for_label(label: &str) -> Option<&'static AgentCliDefinition> {
    let normalized = label.trim().to_lowercase();
    AGENTS.iter().find(|agent| {
        normalized == agent.label.to_lowercase() || normalized == agent.binary.to_lowercase()
    })
}

fn codex_thread_config_env() -> (String, String) {
    let mut config = serde_json::json!({
        "base_instructions": super::CODEX_ACP_BASE_INSTRUCTIONS,
        "config": {
            "tools": {
                "experimental_request_user_input": { "enabled": true }
            },
            "memories": {
                "generate_memories": false,
                "use_memories": false
            }
        }
    });
    if let Ok(developer) = std::env::var("KODEX_CODEX_DEVELOPER_INSTRUCTIONS")
        && !developer.trim().is_empty()
    {
        config["developer_instructions"] = serde_json::Value::String(developer);
    }
    ("KODEX_CODEX_THREAD_CONFIG".to_string(), config.to_string())
}

fn codex_home_env(paths: &AppPaths) -> (String, String) {
    (
        CODEX_HOME_ENV.to_string(),
        paths.root().to_string_lossy().into_owned(),
    )
}

pub fn agent_env_for_command(command: &str, paths: &AppPaths) -> Vec<(String, String)> {
    if is_claude_agent_acp_command(command) {
        return claude_agent_acp_env(paths);
    }

    if !is_codex_acp_command(command) {
        return Vec::new();
    }
    if load_app_settings(paths).codex_connection_mode == CodexConnectionMode::Default {
        let mut env = vec![codex_home_env(paths), codex_thread_config_env()];
        // The bridge needs each provider's protocol to decide whether the
        // app-server should receive a bare native model or a qualified BYOK
        // slug. New sessions in Default mode previously omitted this map.
        if let Some(provider_map) = super::codex_model_provider_map_env(paths) {
            env.push(provider_map);
        }
        return env;
    }

    let _ = refresh_codex_acp_config_for_launch(paths);
    let config_path = codex_config_path(paths);
    let _ = ensure_codex_acp_env_key(&config_path);
    let provider_keys = codex_provider_keys(paths);
    let mut env = if provider_keys.is_empty() {
        codex_active_provider_key(&config_path)
            .map(|(env_key, api_key)| vec![(env_key, api_key)])
            .unwrap_or_default()
    } else {
        provider_keys
    };
    let provider_map = codex_model_provider_map_env(paths);
    sync_codex_api_proxy_model_provider_map(provider_map.as_ref().map(|(_, value)| value.as_str()));
    if let Some(provider_map) = provider_map {
        env.push(provider_map);
    }
    env.push(codex_home_env(paths));
    env.push(codex_thread_config_env());
    env
}

pub fn remote_agent_env_for_command(
    command: &str,
    paths: &AppPaths,
    remote_home: Option<&str>,
) -> Vec<(String, String)> {
    let mut env = agent_env_for_command(command, paths);
    if is_codex_acp_command(command) {
        env.retain(|(name, _)| name != CODEX_HOME_ENV);
        if let Some(codex_home) = remote_home.and_then(remote_codex_home) {
            env.push((CODEX_HOME_ENV.to_string(), codex_home));
        }
        if load_app_settings(paths).codex_connection_mode != CodexConnectionMode::Default {
            ensure_codex_proxy_from_provider_key_env(&env);
            scrub_remote_codex_provider_key_env(&mut env, paths);
        }
    }
    env
}

pub fn remote_codex_home(remote_home: &str) -> Option<String> {
    let home = remote_home.trim();
    (!home.is_empty()).then(|| format!("{}/.kodex", home.trim_end_matches('/')))
}

pub fn remote_codex_proxy_config(
    paths: &AppPaths,
    remote_codex_home: Option<&str>,
) -> Result<Option<String>> {
    if load_app_settings(paths).codex_connection_mode == CodexConnectionMode::Default {
        return Ok(None);
    }
    let path = codex_config_path(paths);
    if !path.exists() {
        return Ok(None);
    }
    let content = std::fs::read_to_string(&path)
        .with_context(|| format!("failed to read Codex config {}", path.display()))?;
    let mut doc = content
        .parse::<DocumentMut>()
        .with_context(|| format!("failed to parse Codex config {}", path.display()))?;
    scrub_codex_config_api_keys(&mut doc);
    scrub_remote_codex_local_paths(&mut doc);
    if let Some(remote_codex_home) = remote_codex_home {
        doc["model_catalog_json"] = value(format!(
            "{}/model_catalog.json",
            remote_codex_home.trim_end_matches('/')
        ));
    }
    Ok(Some(doc.to_string()))
}

pub fn ensure_agent_ready_for_command(command: &str, paths: &AppPaths) -> Result<()> {
    let settings = load_app_settings(paths);
    if is_codex_acp_command(command) {
        refresh_codex_acp_config_for_launch(paths)?;
        return Ok(());
    }
    if !is_claude_agent_acp_command(command) {
        return Ok(());
    }
    let selected_profile_id = selected_claude_provider_profile_id(&settings);
    if selected_profile_id == BYOK_PROVIDER_ID {
        if !configured_claude_byok_source_keys(paths).is_empty() {
            return Ok(());
        }
        anyhow::bail!("请先在 BYOK 模型池中保存至少一个 API key");
    }
    if provider_secret(paths, AgentProviderFamily::Claude, &selected_profile_id)
        .map(|secret| !secret.trim().is_empty())
        .unwrap_or(false)
    {
        return Ok(());
    }
    anyhow::bail!(
        "请先填写并保存 {} API key",
        profile_definition(AgentProviderFamily::Claude, &selected_profile_id)
            .map(|profile| profile.label)
            .unwrap_or("Claude provider")
    );
}

pub fn is_claude_agent_acp_command(command: &str) -> bool {
    command.to_ascii_lowercase().contains("claude-agent-acp")
}

pub fn is_codex_acp_command(command: &str) -> bool {
    let command = command.to_ascii_lowercase();
    command.contains("codex-acp") || command.contains("kodex-acp")
}

/// Structured built-in Codex identity for already-launched sessions. Unlike
/// the legacy substring helper, an arbitrary custom ACP command named
/// `codex-acp-custom` is not treated as Kodex's built-in Codex backend.
pub fn is_builtin_codex_command(command: &str, paths: &AppPaths) -> bool {
    let command = command.trim();
    command_for_agent_with_paths(AgentCliId::CodexAcp, paths)
        .is_some_and(|builtin| command == builtin.trim())
        || command == codex_binary_path(paths).to_string_lossy()
}

fn scrub_remote_codex_provider_key_env(env: &mut [(String, String)], paths: &AppPaths) {
    for (name, value) in env {
        // Native Responses providers connect from the remote Codex process
        // directly to their upstream, so their real key must remain in env_key.
        if custom_provider_entries(paths)
            .into_iter()
            .any(|(provider, entry)| {
                entry.protocol == Some(CustomProviderProtocol::Responses)
                    && env_key_for_provider(&provider) == *name
            })
        {
            continue;
        }
        if matches!(
            name.as_str(),
            BYOK_API_KEY_ENV
                | TIMIAI_API_KEY_ENV
                | COMMANDCODE_API_KEY_ENV
                | DEEPSEEK_API_KEY_ENV
                | KIMI_API_KEY_ENV
                | MIMO_API_KEY_ENV
        ) {
            *value = "kodex-proxy".to_string();
        }
    }
}

fn ensure_codex_proxy_from_provider_key_env(env: &[(String, String)]) {
    for (env_key, provider) in [
        (TIMIAI_API_KEY_ENV, TIMIAI_PROVIDER_ID),
        (COMMANDCODE_API_KEY_ENV, COMMANDCODE_PROVIDER_ID),
        (DEEPSEEK_API_KEY_ENV, DEEPSEEK_PROVIDER_ID),
        (KIMI_API_KEY_ENV, KIMI_PROVIDER_ID),
        (MIMO_API_KEY_ENV, MIMO_PROVIDER_ID),
    ] {
        let Some((_, api_key)) = env.iter().find(|(name, _)| name == env_key) else {
            continue;
        };
        let api_key = api_key.trim();
        if api_key.is_empty() || api_key == "kodex-proxy" {
            continue;
        }
        acp_core::ensure_codex_api_proxy(provider, api_key);
    }
}

fn scrub_codex_config_api_keys(doc: &mut DocumentMut) {
    let Some(providers) = doc
        .get_mut("model_providers")
        .and_then(Item::as_table_like_mut)
    else {
        return;
    };
    for (_, provider) in providers.iter_mut() {
        if let Some(table) = provider.as_table_like_mut() {
            table.remove("api_key");
        }
    }
}

fn scrub_remote_codex_local_paths(doc: &mut DocumentMut) {
    for key in [
        "model_catalog_json",
        "model_instructions_file",
        "experimental_instructions_file",
    ] {
        doc.remove(key);
    }

    let Some(profiles) = doc.get_mut("profiles").and_then(Item::as_table_like_mut) else {
        return;
    };
    for (_, profile) in profiles.iter_mut() {
        if let Some(table) = profile.as_table_like_mut() {
            table.remove("model_instructions_file");
            table.remove("experimental_instructions_file");
        }
    }
}

pub(super) fn claude_agent_configured_for_settings(
    paths: &AppPaths,
    settings: &AppSettings,
) -> bool {
    let selected_profile_id = selected_claude_provider_profile_id(settings);
    if selected_profile_id == BYOK_PROVIDER_ID {
        return !configured_claude_byok_source_keys(paths).is_empty();
    }
    provider_secret(paths, AgentProviderFamily::Claude, &selected_profile_id)
        .map(|secret| !secret.trim().is_empty())
        .unwrap_or(false)
}

pub(super) fn codex_agent_configured_for_settings(
    paths: &AppPaths,
    settings: &AppSettings,
) -> bool {
    if settings.codex_connection_mode == CodexConnectionMode::Default {
        return false;
    }
    let selected_profile_id = selected_codex_provider_profile_id(paths, settings);
    if selected_profile_id == CODEX_DEFAULT_PROVIDER_ID {
        return false;
    }
    if selected_profile_id == BYOK_PROVIDER_ID {
        return !configured_codex_byok_models(paths).is_empty();
    }
    provider_secret(paths, AgentProviderFamily::Codex, &selected_profile_id)
        .map(|secret| !secret.trim().is_empty())
        .unwrap_or(false)
}

fn command_from_binary(binary: &str, acp_arg: &str) -> String {
    if acp_arg.is_empty() {
        binary.to_string()
    } else {
        format!("{binary} {acp_arg}")
    }
}

fn claude_agent_acp_command(paths: &AppPaths) -> String {
    claude_agent_acp_detected_path(paths)
        .map(|path| shell_quote_path(&path))
        .unwrap_or_else(|| binary_name("claude-agent-acp"))
}

fn claude_agent_acp_env(paths: &AppPaths) -> Vec<(String, String)> {
    let settings = load_app_settings(paths);
    let selected_profile_id = selected_claude_provider_profile_id(&settings);
    let selected_profile = profile_definition(AgentProviderFamily::Claude, &selected_profile_id);
    let byok_model_entries = (selected_profile_id == BYOK_PROVIDER_ID)
        .then(|| configured_claude_byok_model_entries(paths));
    let available_models = if let Some(entries) = &byok_model_entries {
        entries.iter().map(|(model, _)| model.clone()).collect()
    } else {
        selected_profile
            .map(|profile| {
                profile
                    .models
                    .iter()
                    .map(|model| (*model).to_string())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    };
    let mut env = Vec::new();
    let fast_model_slug = byok_model_entries
        .as_ref()
        .and_then(|entries| selected_claude_fast_model_slug(&settings, entries));
    if available_models.is_empty() {
    } else {
        let model_config = if let Some(entries) = &byok_model_entries {
            claude_model_config_for_byok_entries(entries, fast_model_slug.as_deref())
        } else if selected_profile_id == TIMIAI_PROVIDER_ID {
            claude_model_config_for_provider(&available_models, TIMIAI_PROVIDER_ID)
        } else {
            claude_model_config(&available_models)
        };
        if let Ok(value) = serde_json::to_string(&model_config) {
            env.push(("CLAUDE_MODEL_CONFIG".to_string(), value));
        }
    }

    if selected_profile_id == BYOK_PROVIDER_ID {
        let configured_sources = configured_claude_byok_source_keys(paths);
        for (provider, key) in &configured_sources {
            acp_core::ensure_codex_api_proxy(provider, key);
        }
        let provider_map = claude_model_provider_map_env(paths);
        sync_codex_api_proxy_model_provider_map(
            provider_map.as_ref().map(|(_, value)| value.as_str()),
        );
        if let Some((name, value)) = provider_map {
            env.push((name, value));
        }
        if let Some(default_model) = default_claude_byok_model(&available_models) {
            env.push(("ANTHROPIC_MODEL".to_string(), default_model.to_string()));
        }
        if let Some(fast_model_slug) = fast_model_slug {
            env.push(("ANTHROPIC_DEFAULT_HAIKU_MODEL".to_string(), fast_model_slug));
        }
        env.push(("ANTHROPIC_API_KEY".to_string(), "byok".to_string()));
        env.push(("ANTHROPIC_AUTH_TOKEN".to_string(), "byok".to_string()));
        env.push(("AUTH_TOKEN".to_string(), "byok".to_string()));
        env.push((
            "ANTHROPIC_BASE_URL".to_string(),
            claude_provider_proxy_base_url(),
        ));
        env.push((
            "CLAUDE_PROVIDER_PROXY_KIND".to_string(),
            "byok_proxy".to_string(),
        ));
        return env;
    }

    let Some(profile) = selected_profile else {
        return env;
    };
    if let Some(secret) = provider_secret(paths, AgentProviderFamily::Claude, profile.id) {
        acp_core::ensure_codex_api_proxy(profile.id, &secret);
        env.push(("ANTHROPIC_API_KEY".to_string(), profile.id.to_string()));
        env.push(("ANTHROPIC_AUTH_TOKEN".to_string(), profile.id.to_string()));
        env.push(("AUTH_TOKEN".to_string(), profile.id.to_string()));
    }
    env.push((
        "ANTHROPIC_BASE_URL".to_string(),
        claude_provider_proxy_base_url_for_provider(profile.id),
    ));
    if let Some(model) = profile.default_model {
        env.push(("ANTHROPIC_MODEL".to_string(), model.to_string()));
    }
    env.push((
        "CLAUDE_PROVIDER_PROXY_KIND".to_string(),
        claude_proxy_kind_env(profile.proxy_kind).to_string(),
    ));
    env
}

fn claude_agent_acp_detected_path(paths: &AppPaths) -> Option<PathBuf> {
    let managed = claude_agent_acp_binary_path(paths);
    if managed.is_file() {
        return Some(managed);
    }
    if cfg!(windows) {
        let cmd = codex_acp_bin_dir(paths).join("claude-agent-acp.cmd");
        if cmd.is_file() {
            return Some(cmd);
        }
    }
    let package_dir = claude_agent_acp_package_dir(paths);
    if package_dir.is_dir() {
        let launcher = codex_acp_bin_dir(paths).join(if cfg!(windows) {
            "claude-agent-acp.cmd"
        } else {
            "claude-agent-acp"
        });
        if launcher.is_file() {
            return Some(launcher);
        }
    }
    find_binary("claude-agent-acp")
}

pub(super) fn binary_name(binary: &str) -> String {
    if cfg!(windows) {
        format!("{binary}.exe")
    } else {
        binary.to_string()
    }
}

/// Directories searched to locate bundled CLIs (and their runtimes).
///
/// Starts with the current process `PATH`, then adds common user-local and
/// platform locations that GUI-launched apps (Finder/Dock on macOS, or a
/// Tauri child process) do not inherit. Exposed so callers that spawn child
/// processes (e.g. the codebuddy proxy) can build a `PATH` that lets the
/// child resolve `node` / the CLI the same way [`find_binary`] does.
pub fn search_paths() -> Vec<PathBuf> {
    let mut search_paths: Vec<PathBuf> = Vec::new();

    // Start with the current process PATH
    if let Some(paths) = std::env::var_os("PATH") {
        search_paths.extend(std::env::split_paths(&paths));
    }

    // GUI apps launched from Finder/Dock often do not inherit the user's
    // interactive shell PATH. Include common user-local and system locations
    // so CLIs installed by scripts (e.g. goose in ~/.local/bin) are detected.
    if let Some(home) = dirs_next::home_dir() {
        for suffix in [".local/bin", "bin"] {
            let p = home.join(suffix);
            if !search_paths.contains(&p) {
                search_paths.push(p);
            }
        }
    }

    // Windows: `npm install -g <pkg>` puts the binary under
    // `%LOCALAPPDATA%\<pkg>\bin\` and adds that directory to the user's
    // interactive shell PATH, but Tauri-spawned children do not always
    // inherit the modified PATH. Look up the npm-global roots explicitly
    // so `find_binary("codebuddy")` still resolves when launching the
    // bundled proxy as a child process.
    #[cfg(target_os = "windows")]
    {
        if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
            for suffix in ["codebuddy/bin", "Programs/codebuddy/bin"] {
                let p = PathBuf::from(&local_app_data).join(suffix);
                if !search_paths.contains(&p) {
                    search_paths.push(p);
                }
            }
        }
        if let Some(app_data) = std::env::var_os("APPDATA") {
            for suffix in ["npm"] {
                let p = PathBuf::from(&app_data).join(suffix);
                if !search_paths.contains(&p) {
                    search_paths.push(p);
                }
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        for extra in [
            "/opt/homebrew/bin",
            "/usr/local/bin",
            "/usr/bin",
            "/bin",
            "/opt/homebrew/sbin",
            "/usr/local/sbin",
            "/usr/sbin",
            "/sbin",
        ] {
            let p = PathBuf::from(extra);
            if !search_paths.contains(&p) {
                search_paths.push(p);
            }
        }
        // Common version-manager install roots; GUI-launched apps do not
        // inherit the shell hooks that put these on PATH.
        if let Some(home) = dirs_next::home_dir() {
            for suffix in [".volta/bin", ".local/share/mise/shims", ".asdf/shims"] {
                let p = home.join(suffix);
                if !search_paths.contains(&p) {
                    search_paths.push(p);
                }
            }
            // nvm installs each Node version under its own bin directory.
            if let Some(entries) = nvm_version_bin_dirs(&home) {
                for p in entries {
                    if !search_paths.contains(&p) {
                        search_paths.push(p);
                    }
                }
            }
        }
    }

    search_paths
}

/// nvm keeps each installed Node version at `~/.nvm/versions/node/vX.Y.Z/bin`.
/// Return those bin directories, newest version first, so a GUI-launched app
/// can find `node`/`npm`/shims installed through nvm without the shell hook.
#[cfg(target_os = "macos")]
fn nvm_version_bin_dirs(home: &Path) -> Option<Vec<PathBuf>> {
    let versions_dir = home.join(".nvm/versions/node");
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(&versions_dir)
        .ok()?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path().join("bin"))
        .filter(|path| path.is_dir())
        .collect();
    dirs.sort();
    dirs.reverse();
    if dirs.is_empty() { None } else { Some(dirs) }
}

fn find_binary(binary: &str) -> Option<PathBuf> {
    let names: Vec<String> = if cfg!(windows) {
        vec![
            format!("{binary}.exe"),
            format!("{binary}.cmd"),
            format!("{binary}.bat"),
        ]
    } else {
        vec![binary.to_string()]
    };

    search_paths()
        .into_iter()
        .flat_map(|dir| names.iter().map(move |name| dir.join(name)))
        .find(|path| path.is_file())
}

fn shell_quote_path(path: &Path) -> String {
    shell_words::quote(&path.to_string_lossy()).to_string()
}

#[cfg(test)]
mod tests {
    use super::{
        AgentCliId, agent_env_for_command, codex_app_server_enabled, codex_binary_in_npm_prefix,
        codex_builtin_command_matches, command_for_agent_with_paths, direct_codex_config,
        is_builtin_codex_command, parse_version_token,
    };
    use crate::AppPaths;
    use std::path::PathBuf;

    #[test]
    fn npm_prefix_resolves_codex_without_bundled_resources() {
        let root =
            std::env::temp_dir().join(format!("kodex-codex-npm-prefix-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let node_modules = if cfg!(windows) {
            root.join("node_modules")
        } else {
            root.join("lib").join("node_modules")
        };
        let platform = if cfg!(target_os = "windows") {
            "win32"
        } else if cfg!(target_os = "macos") {
            "darwin"
        } else {
            "linux"
        };
        let arch = if cfg!(target_arch = "aarch64") {
            "arm64"
        } else {
            "x64"
        };
        let bin = node_modules
            .join("@openai")
            .join(format!("codex-{platform}-{arch}"))
            .join("vendor")
            .join("test-triple")
            .join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let binary = bin.join(if cfg!(windows) { "codex.exe" } else { "codex" });
        std::fs::write(&binary, b"codex").unwrap();
        assert_eq!(codex_binary_in_npm_prefix(&root), Some(binary));
        assert_eq!(codex_binary_in_npm_prefix(&root.join("missing")), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn codex_launch_env_carries_thread_scoped_instructions_and_features() {
        let root =
            std::env::temp_dir().join(format!("kodex-codex-thread-config-{}", std::process::id()));
        let paths = AppPaths::from_root(root);
        let env = agent_env_for_command("codex-acp", &paths);
        let (_, home) = env
            .iter()
            .find(|(name, _)| name == "CODEX_HOME")
            .expect("CODEX_HOME env");
        assert_eq!(home, &paths.root().to_string_lossy());
        let (_, raw) = env
            .iter()
            .find(|(name, _)| name == "KODEX_CODEX_THREAD_CONFIG")
            .expect("thread config env");
        let config: serde_json::Value = serde_json::from_str(raw).unwrap();
        assert!(
            config["base_instructions"]
                .as_str()
                .is_some_and(|value| !value.is_empty())
        );
        assert_eq!(
            config["config"]["tools"]["experimental_request_user_input"]["enabled"],
            true
        );
        assert_eq!(config["config"]["memories"]["use_memories"], false);
        assert_eq!(config["config"]["memories"]["generate_memories"], false);
    }

    #[test]
    fn builtin_codex_identity_does_not_match_custom_substrings() {
        let root =
            std::env::temp_dir().join(format!("kodex-codex-identity-{}", std::process::id()));
        let paths = AppPaths::from_root(root);
        let builtin = command_for_agent_with_paths(AgentCliId::CodexAcp, &paths).unwrap();
        assert!(is_builtin_codex_command(&builtin, &paths));
        assert!(!is_builtin_codex_command(
            "/custom/bin/codex-acp-custom --acp",
            &paths
        ));
        assert!(!is_builtin_codex_command("codex-acp", &paths));
    }

    #[test]
    fn codex_backend_defaults_to_app_server_and_keeps_acp_rollback() {
        assert!(codex_app_server_enabled(AgentCliId::CodexAcp, None).unwrap());
        assert!(!codex_app_server_enabled(AgentCliId::CodexAcp, Some("acp")).unwrap());
        assert!(codex_app_server_enabled(AgentCliId::CodexAcp, Some("app-server")).unwrap());
        assert!(!codex_app_server_enabled(AgentCliId::ClaudeAgentAcp, Some("app-server")).unwrap());
        assert!(codex_app_server_enabled(AgentCliId::CodexAcp, Some("unknown")).is_err());
    }

    #[test]
    fn app_server_config_uses_latest_version_contract_and_pinned_protocol_revision() {
        let expected = if cfg!(windows) {
            "C:\\Kodex\\codex.exe"
        } else {
            "/opt/kodex/codex"
        };
        let config = direct_codex_config(PathBuf::from(expected), true);
        assert_eq!(config.binary_path, expected);
        assert_eq!(config.expected_version, "latest");
        assert_eq!(
            config.expected_revision,
            "e363b08c9175ac1cbe5893615dd2cb9ddf95043b"
        );
        assert!(config.replay_history);
    }

    #[test]
    fn custom_acp_command_does_not_match_builtin_codex_launch() {
        assert!(codex_builtin_command_matches(
            " CODEX_HOME=/tmp/kodex /tmp/kodex/bin/codex-acp ",
            "CODEX_HOME=/tmp/kodex /tmp/kodex/bin/codex-acp"
        ));
        assert!(!codex_builtin_command_matches(
            "/custom/codex-acp",
            "/tmp/kodex/bin/codex-acp"
        ));
    }

    #[test]
    fn parses_bare_and_prefixed_versions() {
        assert_eq!(parse_version_token("1.2.3"), Some("1.2.3".to_string()));
        assert_eq!(parse_version_token("dsh 1.2.3"), Some("1.2.3".to_string()));
        assert_eq!(parse_version_token("dsh v0.4.0"), Some("0.4.0".to_string()));
        assert_eq!(
            parse_version_token("dsh, version 0.5.1-beta.2"),
            Some("0.5.1-beta.2".to_string())
        );
        assert_eq!(parse_version_token("dsh"), None);
        assert_eq!(parse_version_token(""), None);
    }
}
