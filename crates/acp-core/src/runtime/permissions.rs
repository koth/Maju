use agent_client_protocol::schema::{
    Meta, PermissionOptionKind, RequestPermissionRequest, ToolKind,
};
use std::path::{Path, PathBuf};

use super::workspace_paths::paths_are_inside_workspace;
use crate::events::AgentEditPolicy;

const KODEX_PERMISSION_INPUT_META_KEY: &str = "kodex.ai/permissionInput";

mod broker;
mod shell;

pub(super) use broker::PermissionPolicyMode;
pub use broker::{PermissionBroker, PermissionResolution};
pub(super) use shell::shell_command_prefers_apply_patch_for_writes;
use shell::{
    collect_shell_commands, extract_write_paths_from_command_text, is_usable_write_path,
    request_shell_write_should_retry_with_apply_patch, resolve_paths_against_workspace,
    shell_command_absolute_paths_stay_inside_workspace, shell_command_directly_mutates_files,
    shell_command_is_plan_read_only,
};

#[derive(Debug, PartialEq, Eq)]
pub(super) enum PermissionDecision {
    Select(String),
    SelectWithGuidance(String, String),
    Cancel,
    Ask,
}

fn reject_permission_option_id(request: &RequestPermissionRequest) -> Option<String> {
    request
        .options
        .iter()
        .find(|option| option.kind == PermissionOptionKind::RejectOnce)
        .or_else(|| {
            request
                .options
                .iter()
                .find(|option| option.kind == PermissionOptionKind::RejectAlways)
        })
        .map(|option| option.option_id.0.to_string())
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum CodeBuddyTerminalPermissionDecision {
    Allow,
    Ask(Vec<PathBuf>),
    Reject,
}

/// Backend-neutral command authorization result used by non-ACP runtimes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellPolicyDecision {
    /// Safe to run without user interaction in the current mode.
    Allow,
    /// The host must ask the user.
    Ask,
    /// Reject the shell write and guide the model to apply_patch.
    GuideApplyPatch,
}

/// Evaluate a shell command against Kodex's Plan/Build/Full Access policy
/// without constructing an ACP request. The direct Codex app-server and any
/// future backend use the same shell mutation and apply-patch rules as ACP.
pub fn evaluate_shell_command_policy(
    mode_id: &str,
    workspace_root: &str,
    command: &str,
) -> ShellPolicyDecision {
    let normalized = mode_id.trim().to_ascii_lowercase();
    let read_only = matches!(normalized.as_str(), "plan" | "readonly" | "read-only");
    if read_only {
        return if shell_command_is_plan_read_only(command) {
            ShellPolicyDecision::Allow
        } else {
            ShellPolicyDecision::Ask
        };
    }
    if shell_command_prefers_apply_patch_for_writes(workspace_root, command) {
        return ShellPolicyDecision::GuideApplyPatch;
    }
    if shell_command_directly_mutates_files(command) {
        ShellPolicyDecision::Ask
    } else {
        ShellPolicyDecision::Allow
    }
}

/// Backend-neutral permission request projection. ACP and app-server requests
/// both reduce to this shape before policy evaluation.
#[derive(Debug, Clone, Copy)]
pub struct PermissionRequestView<'a> {
    pub tool_kind: Option<&'a str>,
    pub title: &'a str,
    pub raw_input: Option<&'a serde_json::Value>,
    pub paths: &'a [String],
}

/// Evaluate command/file permissions without depending on ACP request types.
/// This is the single policy used by the direct Codex bridge.
pub fn evaluate_permission_view(
    mode_id: &str,
    workspace_root: &str,
    view: &PermissionRequestView<'_>,
) -> ShellPolicyDecision {
    let mut commands = Vec::new();
    if let Some(raw_input) = view.raw_input {
        collect_shell_commands(raw_input, &mut commands);
    }
    let command_kind = view
        .tool_kind
        .is_some_and(|kind| matches!(kind, "execute" | "shell" | "terminal"));
    if commands.is_empty() && command_kind && !view.title.trim().is_empty() {
        commands.push(view.title.trim().to_string());
    }
    if !commands.is_empty() {
        let mut worst = ShellPolicyDecision::Allow;
        for command in &commands {
            match evaluate_shell_command_policy(mode_id, workspace_root, command) {
                ShellPolicyDecision::Ask => return ShellPolicyDecision::Ask,
                ShellPolicyDecision::GuideApplyPatch => {
                    worst = ShellPolicyDecision::GuideApplyPatch
                }
                ShellPolicyDecision::Allow => {}
            }
        }
        return worst;
    }
    if !view.paths.is_empty() {
        let normalized = mode_id.trim().to_ascii_lowercase();
        if matches!(
            normalized.as_str(),
            "plan" | "readonly" | "read-only" | "full-access" | "fullaccess" | "full_access"
        ) {
            return ShellPolicyDecision::Ask;
        }
        let root = Path::new(workspace_root);
        return if view.paths.iter().all(|path| {
            let path = Path::new(path);
            path.is_absolute() && path.starts_with(root)
        }) {
            ShellPolicyDecision::Allow
        } else {
            ShellPolicyDecision::Ask
        };
    }
    ShellPolicyDecision::Ask
}

#[cfg(test)]
pub(super) fn decide_permission(
    mode: PermissionPolicyMode,
    workspace_root: &str,
    request: &RequestPermissionRequest,
) -> PermissionDecision {
    decide_permission_with_edit_policy(mode, AgentEditPolicy::None, workspace_root, request)
}

pub(super) fn decide_permission_with_edit_policy(
    mode: PermissionPolicyMode,
    edit_policy: AgentEditPolicy,
    workspace_root: &str,
    request: &RequestPermissionRequest,
) -> PermissionDecision {
    if request_has_user_input_questions(request) {
        return PermissionDecision::Ask;
    }

    // Build / ReadOnly modes: shell writes that affect patchable workspace
    // files should be guided toward apply_patch so changes stay reviewable.
    if mode != PermissionPolicyMode::FullAccess
        && edit_policy == AgentEditPolicy::PreferApplyPatch
        && request_should_retry_with_apply_patch(workspace_root, request)
    {
        return reject_with_apply_patch_guidance(request);
    }

    if is_codebuddy_bash_request(request) {
        return decide_codebuddy_bash_permission(mode, workspace_root, request);
    }

    if let Some(decision) = decide_mcp_read_only_tool_permission(request) {
        return decision;
    }

    match mode {
        PermissionPolicyMode::ReadOnly => decide_read_only_permission(workspace_root, request),
        PermissionPolicyMode::Build => decide_build_permission(workspace_root, request),
        PermissionPolicyMode::FullAccess => decide_full_access_permission(workspace_root, request),
    }
}

const APPLY_PATCH_RETRY_GUIDANCE: &str = "Do not edit ordinary text/source files with shell, Python, Node, redirection, or in-place sed/perl. Use the apply_patch tool (or Edit/MultiEdit/Write when available) and retry this change as a patch. Direct filesystem writes are reserved for formatters, generators, package managers, lockfiles, and binary or media files.";

pub fn apply_patch_retry_guidance() -> &'static str {
    APPLY_PATCH_RETRY_GUIDANCE
}

fn reject_with_apply_patch_guidance(request: &RequestPermissionRequest) -> PermissionDecision {
    reject_permission_option_id(request)
        .map(|option_id| {
            PermissionDecision::SelectWithGuidance(
                option_id,
                APPLY_PATCH_RETRY_GUIDANCE.to_string(),
            )
        })
        .unwrap_or(PermissionDecision::Cancel)
}

pub(super) fn path_prefers_apply_patch(path: &Path) -> bool {
    let file_name = path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if matches!(
        file_name.as_str(),
        "cargo.lock" | "package-lock.json" | "pnpm-lock.yaml" | "yarn.lock" | "bun.lockb"
    ) {
        return false;
    }

    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if extension.is_empty() {
        return true;
    }

    !matches!(
        extension.as_str(),
        "7z" | "a"
            | "avi"
            | "avif"
            | "bin"
            | "bmp"
            | "class"
            | "dll"
            | "dmg"
            | "doc"
            | "docx"
            | "dylib"
            | "eot"
            | "exe"
            | "gif"
            | "gz"
            | "ico"
            | "jar"
            | "jpeg"
            | "jpg"
            | "lock"
            | "mov"
            | "mp3"
            | "mp4"
            | "o"
            | "otf"
            | "pdf"
            | "png"
            | "ppt"
            | "pptx"
            | "pyc"
            | "rar"
            | "so"
            | "sqlite"
            | "tar"
            | "tgz"
            | "ttf"
            | "wasm"
            | "webm"
            | "webp"
            | "woff"
            | "woff2"
            | "xls"
            | "xlsx"
            | "zip"
    )
}

fn request_should_retry_with_apply_patch(
    workspace_root: &str,
    request: &RequestPermissionRequest,
) -> bool {
    if request_is_codex_apply_patch_approval(request) {
        return false;
    }

    // Shell-like filesystem writers should prefer apply_patch even when the
    // agent labels the tool as Other/Bash instead of Execute.
    if request_shell_write_should_retry_with_apply_patch(workspace_root, request) {
        return true;
    }

    match request.tool_call.fields.kind.unwrap_or(ToolKind::Other) {
        ToolKind::Edit | ToolKind::Delete | ToolKind::Move => {
            let paths = resolve_paths_against_workspace(workspace_root, permission_paths(request));
            !paths.is_empty()
                && paths_are_inside_workspace(workspace_root, &paths)
                && paths.iter().any(|path| path_prefers_apply_patch(path))
        }
        _ => false,
    }
}

fn request_has_user_input_questions(request: &RequestPermissionRequest) -> bool {
    request
        .meta
        .as_ref()
        .is_some_and(meta_has_user_input_questions)
        || request
            .tool_call
            .meta
            .as_ref()
            .is_some_and(meta_has_user_input_questions)
        || request
            .tool_call
            .fields
            .raw_input
            .as_ref()
            .is_some_and(value_has_user_input_questions)
}

fn meta_has_user_input_questions(meta: &Meta) -> bool {
    meta.get(KODEX_PERMISSION_INPUT_META_KEY)
        .is_some_and(value_has_user_input_questions)
        || meta
            .get("input")
            .is_some_and(value_has_user_input_questions)
        || meta
            .get("questions")
            .and_then(serde_json::Value::as_array)
            .is_some_and(|questions| !questions.is_empty())
}

fn value_has_user_input_questions(value: &serde_json::Value) -> bool {
    value
        .get("questions")
        .and_then(serde_json::Value::as_array)
        .is_some_and(|questions| !questions.is_empty())
}

fn decide_codebuddy_bash_permission(
    mode: PermissionPolicyMode,
    workspace_root: &str,
    request: &RequestPermissionRequest,
) -> PermissionDecision {
    let mut commands = Vec::new();
    if let Some(raw_input) = &request.tool_call.fields.raw_input {
        collect_shell_commands(raw_input, &mut commands);
    }

    if !commands.is_empty()
        && commands.iter().all(|command| {
            shell_command_is_plan_read_only(command)
                && shell_command_absolute_paths_stay_inside_workspace(workspace_root, command)
        })
    {
        return select_permission_option(request, true);
    }

    let write_hint_paths = codebuddy_bash_write_hint_paths(request);
    if !write_hint_paths.is_empty() {
        return PermissionDecision::Ask;
    }

    if commands
        .iter()
        .any(|command| shell_command_directly_mutates_files(command))
    {
        return PermissionDecision::Ask;
    }

    if !commands.is_empty() {
        return PermissionDecision::Ask;
    }

    match mode {
        PermissionPolicyMode::FullAccess => PermissionDecision::Ask,
        _ => select_permission_option(request, false),
    }
}

pub(super) fn decide_codebuddy_terminal_permission(
    workspace_root: &str,
    command: &str,
) -> CodeBuddyTerminalPermissionDecision {
    if shell_command_is_plan_read_only(command)
        && shell_command_absolute_paths_stay_inside_workspace(workspace_root, command)
    {
        return CodeBuddyTerminalPermissionDecision::Allow;
    }

    let mut paths = extract_write_paths_from_command_text(command)
        .into_iter()
        .map(PathBuf::from)
        .collect::<Vec<_>>();
    paths.sort();
    paths.dedup();
    if !paths.is_empty() {
        return CodeBuddyTerminalPermissionDecision::Ask(paths);
    }

    if shell_command_directly_mutates_files(command) {
        return CodeBuddyTerminalPermissionDecision::Ask(Vec::new());
    }

    if !command.trim().is_empty() {
        return CodeBuddyTerminalPermissionDecision::Ask(Vec::new());
    }

    CodeBuddyTerminalPermissionDecision::Reject
}

fn is_codebuddy_bash_request(request: &RequestPermissionRequest) -> bool {
    codebuddy_permission_tool_name(request)
        .as_deref()
        .is_some_and(|tool_name| tool_name.eq_ignore_ascii_case("Bash"))
}

fn codebuddy_permission_tool_name(request: &RequestPermissionRequest) -> Option<String> {
    let payload = serde_json::to_value(request).ok()?;
    find_codebuddy_tool_name(&payload).map(str::to_string)
}

fn find_codebuddy_tool_name(value: &serde_json::Value) -> Option<&str> {
    match value {
        serde_json::Value::Object(object) => {
            if let Some(meta) = object.get("_meta").and_then(|value| value.as_object())
                && let Some(tool_name) = meta
                    .get("codebuddy.ai/toolName")
                    .and_then(serde_json::Value::as_str)
            {
                return Some(tool_name);
            }
            object.values().find_map(find_codebuddy_tool_name)
        }
        serde_json::Value::Array(items) => items.iter().find_map(find_codebuddy_tool_name),
        _ => None,
    }
}

/// Namespaces used by the MCP servers Kodex injects for browser-use and
/// computer-use: the standard `mcp__<server>__<tool>` convention, and the
/// Cua Driver native prefix, which already carries its own separator.
const MCP_TOOL_NAMESPACES: [&str; 2] = ["mcp__", "cua_driver_native__"];

/// Browser and computer-use tools reach `decide_permission` with
/// `ToolKind::Other`, which cannot tell a screenshot from a click. They arrive
/// namespaced by provider, so the leaf tool name is enough to classify the
/// read-only ones in every mode. Anything not recognised as a read stays in the
/// write class and falls through to the normal per-mode policy.
fn decide_mcp_read_only_tool_permission(
    request: &RequestPermissionRequest,
) -> Option<PermissionDecision> {
    let leaf = mcp_leaf_tool_name(request.tool_call.fields.title.as_deref()?)?;
    mcp_leaf_tool_name_is_read_only(leaf).then(|| select_permission_option(request, true))
}

/// Extracts the un-namespaced tool name from an MCP-namespaced tool call.
fn mcp_leaf_tool_name(title: &str) -> Option<&str> {
    let title = title.trim();
    let rest = MCP_TOOL_NAMESPACES
        .iter()
        .find_map(|namespace| title.strip_prefix(namespace))?;
    // `mcp__<server>__<tool>` leaves a server segment behind; the Cua Driver
    // prefix does not.
    let leaf = rest.rsplit_once("__").map_or(rest, |(_, leaf)| leaf).trim();
    (!leaf.is_empty()).then_some(leaf)
}

/// Read-only tools are the ones whose name ends in a capture verb, so a
/// provider that renames or extends them (`browser_take_screenshot`,
/// `browser_snapshot`, `computer_screenshot`) still classifies correctly,
/// while anything that merely contains a capture verb (`screenshot_and_edit`)
/// stays in the write class. `observe` is Kodex's own accessibility capture: it
/// reads the page, so it stays in the read class too.
fn mcp_leaf_tool_name_is_read_only(leaf: &str) -> bool {
    let leaf = leaf.to_ascii_lowercase();
    leaf.ends_with("screenshot") || leaf.ends_with("snapshot") || leaf.ends_with("observe")
}

fn decide_read_only_permission(
    workspace_root: &str,
    request: &RequestPermissionRequest,
) -> PermissionDecision {
    match request.tool_call.fields.kind.unwrap_or(ToolKind::Other) {
        ToolKind::SwitchMode => PermissionDecision::Ask,
        ToolKind::Read | ToolKind::Search => {
            if paths_are_inside_workspace(workspace_root, &permission_paths(request)) {
                select_permission_option(request, true)
            } else {
                PermissionDecision::Ask
            }
        }
        ToolKind::Execute => {
            if request_is_plan_read_only_shell(workspace_root, request) {
                select_permission_option(request, true)
            } else {
                PermissionDecision::Ask
            }
        }
        ToolKind::Edit | ToolKind::Delete | ToolKind::Move => PermissionDecision::Ask,
        _ => PermissionDecision::Ask,
    }
}

fn decide_build_permission(
    workspace_root: &str,
    request: &RequestPermissionRequest,
) -> PermissionDecision {
    if request_has_direct_shell_file_mutation(request) {
        return PermissionDecision::Ask;
    }
    match request.tool_call.fields.kind.unwrap_or(ToolKind::Other) {
        ToolKind::SwitchMode => PermissionDecision::Ask,
        ToolKind::Read | ToolKind::Search => {
            let paths = permission_paths(request);
            if paths_are_inside_workspace(workspace_root, &paths) {
                select_permission_option(request, true)
            } else {
                PermissionDecision::Ask
            }
        }
        ToolKind::Edit | ToolKind::Delete | ToolKind::Move => {
            let paths = resolve_paths_against_workspace(workspace_root, permission_paths(request));
            if !paths.is_empty() && paths_are_inside_workspace(workspace_root, &paths) {
                select_permission_option(request, true)
            } else {
                PermissionDecision::Ask
            }
        }
        _ => select_permission_option(request, true),
    }
}

fn decide_full_access_permission(
    workspace_root: &str,
    request: &RequestPermissionRequest,
) -> PermissionDecision {
    if request_has_direct_shell_file_mutation(request) {
        return PermissionDecision::Ask;
    }
    match request.tool_call.fields.kind.unwrap_or(ToolKind::Other) {
        ToolKind::SwitchMode => PermissionDecision::Ask,
        ToolKind::Read | ToolKind::Search => {
            let paths = permission_paths(request);
            if paths_are_inside_workspace(workspace_root, &paths) {
                select_permission_option(request, true)
            } else {
                PermissionDecision::Ask
            }
        }
        ToolKind::Edit | ToolKind::Delete | ToolKind::Move => PermissionDecision::Ask,
        _ => select_permission_option(request, true),
    }
}

fn select_permission_option(request: &RequestPermissionRequest, allow: bool) -> PermissionDecision {
    let preferred_kind = if allow {
        PermissionOptionKind::AllowOnce
    } else {
        PermissionOptionKind::RejectOnce
    };
    let fallback_kind = if allow {
        PermissionOptionKind::AllowAlways
    } else {
        PermissionOptionKind::RejectAlways
    };
    let option = request
        .options
        .iter()
        .find(|option| option.kind == preferred_kind)
        .or_else(|| {
            request
                .options
                .iter()
                .find(|option| option.kind == fallback_kind)
        });

    option
        .map(|option| PermissionDecision::Select(option.option_id.0.to_string()))
        .unwrap_or(PermissionDecision::Cancel)
}

fn request_is_codex_apply_patch_approval(request: &RequestPermissionRequest) -> bool {
    let has_apply_patch_approval_options = request.options.iter().any(|option| {
        option.option_id.0.as_ref() == "approved"
            && option.kind == PermissionOptionKind::AllowOnce
            && option.name.trim().eq_ignore_ascii_case("Yes")
    }) && request.options.iter().any(|option| {
        option.option_id.0.as_ref() == "abort"
            && option.kind == PermissionOptionKind::RejectOnce
            && option
                .name
                .trim()
                .eq_ignore_ascii_case("No, provide feedback")
    });

    has_apply_patch_approval_options
        && request
            .tool_call
            .fields
            .raw_input
            .as_ref()
            .is_some_and(|raw_input| {
                raw_input.get("call_id").is_some() && raw_input.get("changes").is_some()
            })
}

fn permission_paths(request: &RequestPermissionRequest) -> Vec<PathBuf> {
    let mut paths = request
        .tool_call
        .fields
        .locations
        .as_ref()
        .map(|locations| {
            locations
                .iter()
                .map(|location| location.path.clone())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    if let Some(raw_input) = &request.tool_call.fields.raw_input {
        collect_path_like_values(raw_input, &mut paths);
    }

    paths
}

pub(super) fn codebuddy_bash_write_hint_paths(request: &RequestPermissionRequest) -> Vec<PathBuf> {
    let mut paths = Vec::<String>::new();
    if let Some(raw_input) = &request.tool_call.fields.raw_input {
        collect_explicit_target_path_values(raw_input, &mut paths);
        let mut commands = Vec::new();
        collect_shell_commands(raw_input, &mut commands);
        for command in commands {
            paths.extend(extract_write_paths_from_command_text(&command));
        }
    }

    let mut paths = paths
        .into_iter()
        .map(|path| path.trim().to_string())
        .filter(|path| is_usable_write_path(path))
        .map(PathBuf::from)
        .collect::<Vec<_>>();
    paths.sort();
    paths.dedup();
    paths
}

fn collect_explicit_target_path_values(value: &serde_json::Value, paths: &mut Vec<String>) {
    match value {
        serde_json::Value::Object(object) => {
            for (key, value) in object {
                let key = key.to_ascii_lowercase();
                let key = key.trim_matches('"');
                if matches!(key, "path" | "file" | "file_path" | "filepath")
                    || key.ends_with("path")
                    || key.ends_with("file")
                {
                    if let Some(path) = value.as_str() {
                        paths.push(path.to_string());
                        continue;
                    }
                }
                collect_explicit_target_path_values(value, paths);
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                collect_explicit_target_path_values(item, paths);
            }
        }
        _ => {}
    }
}

fn collect_path_like_values(value: &serde_json::Value, paths: &mut Vec<PathBuf>) {
    match value {
        serde_json::Value::Object(object) => {
            for (key, value) in object {
                let key = key.to_ascii_lowercase();
                if key.contains("path") || key == "file" || key == "cwd" || key.ends_with("file") {
                    if let Some(path) = value.as_str() {
                        paths.push(PathBuf::from(path));
                        continue;
                    }
                }
                collect_path_like_values(value, paths);
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                collect_path_like_values(item, paths);
            }
        }
        _ => {}
    }
}

pub(super) fn request_has_direct_shell_file_mutation(request: &RequestPermissionRequest) -> bool {
    let mut commands = Vec::new();
    if let Some(raw_input) = &request.tool_call.fields.raw_input {
        collect_shell_commands(raw_input, &mut commands);
    }
    if let Some(title) = &request.tool_call.fields.title {
        let title = title.trim();
        if !title.is_empty() {
            commands.push(title.to_string());
        }
    }
    commands
        .iter()
        .any(|command| shell_command_directly_mutates_files(command))
}

fn request_is_plan_read_only_shell(
    workspace_root: &str,
    request: &RequestPermissionRequest,
) -> bool {
    let mut commands = Vec::new();
    if let Some(raw_input) = &request.tool_call.fields.raw_input {
        collect_shell_commands(raw_input, &mut commands);
    }

    !commands.is_empty()
        && commands.iter().all(|command| {
            shell_command_is_plan_read_only(command)
                && shell_command_absolute_paths_stay_inside_workspace(workspace_root, command)
        })
}

#[cfg(test)]
mod tests;
