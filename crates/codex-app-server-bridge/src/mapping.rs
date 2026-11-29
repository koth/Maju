use acp_core::ClientEvent;
use codex_app_server_protocol::{
    AgentMessageDeltaNotification, CommandExecutionOutputDeltaNotification, CommandExecutionStatus,
    FileChangePatchUpdatedNotification, FileUpdateChange, ItemCompletedNotification,
    ItemStartedNotification, PatchApplyStatus, ReasoningSummaryTextDeltaNotification,
    ReasoningTextDeltaNotification, ThreadItem, ThreadNameUpdatedNotification,
    TurnCompletedNotification, TurnPlanStepStatus, TurnPlanUpdatedNotification, TurnStatus,
    UserInput,
};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use workspace_model::{
    AgentPlanEntry, AgentPlanEntryPriority, AgentPlanEntryStatus, DiffHunk, DiffLine, DiffLineKind,
    MessageRole, TerminalOutput, UsageContextSnapshot, UsageEvent, UsageEventScope,
    UsageTokenBreakdown,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapperMode {
    Live,
    Replay,
}

/// Maps official app-server notifications to the existing Kodex event surface.
/// The mapper owns per-thread incremental state so completed items reconcile
/// with deltas instead of being appended twice.
#[derive(Debug)]
pub struct EventMapper {
    mode: MapperMode,
    agent_text: HashMap<String, String>,
    command_output: HashMap<String, String>,
    file_change_ids: HashMap<String, String>,
    output_capped: HashSet<String>,
    completed_turns: HashSet<String>,
}

impl EventMapper {
    pub fn new(mode: MapperMode) -> Self {
        Self {
            mode,
            agent_text: HashMap::new(),
            command_output: HashMap::new(),
            file_change_ids: HashMap::new(),
            output_capped: HashSet::new(),
            completed_turns: HashSet::new(),
        }
    }

    pub fn map(&mut self, method: &str, params: &Value) -> Vec<ClientEvent> {
        match method {
            "turn/started" => vec![ClientEvent::ThinkingActivity { active: true }],
            "turn/completed" => self.turn_completed(params),
            "turn/plan/updated" => self.plan_updated(params),
            "item/started" => self.item_started(params),
            "item/completed" => self.item_completed(params),
            "item/agentMessage/delta" => self.agent_delta(params),
            "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => {
                self.reasoning_delta(params)
            }
            "item/commandExecution/outputDelta" => self.command_output_delta(params),
            "item/fileChange/patchUpdated" => self.patch_updated(params),
            "turn/diff/updated" => self.turn_diff_updated(params),
            "thread/name/updated" => self.name_updated(params),
            "warning" | "guardianWarning" => params
                .get("message")
                .and_then(Value::as_str)
                .filter(|message| !message.is_empty())
                .and_then(|message| {
                    if message.contains("unrecognized configuration setting") {
                        filter_deprecated_config_warning(message.to_string())
                    } else {
                        Some(message.to_string())
                    }
                })
                .map(|message| system_message(&message))
                .into_iter()
                .collect(),
            "configWarning" => {
                let summary = params
                    .get("summary")
                    .and_then(Value::as_str)
                    .unwrap_or("Codex configuration warning");
                let details = params.get("details").and_then(Value::as_str);
                let path = params.get("path").and_then(Value::as_str);
                let mut message = summary.to_string();
                if let Some(details) = details.filter(|details| !details.is_empty()) {
                    message.push_str(": ");
                    message.push_str(details);
                }
                if let Some(path) = path.filter(|path| !path.is_empty()) {
                    message.push_str(&format!(" ({path})"));
                }
                filter_deprecated_config_warning(message)
                    .map(|content| ClientEvent::MessageChunk {
                        role: MessageRole::System,
                        content,
                    })
                    .into_iter()
                    .collect()
            }
            "model/rerouted" => {
                let from = params
                    .get("fromModel")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown");
                let to = params
                    .get("toModel")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown");
                let reason = params
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("unspecified");
                vec![ClientEvent::MessageChunk {
                    role: MessageRole::System,
                    content: format!("Codex model rerouted from {from} to {to} ({reason})"),
                }]
            }
            other => {
                tracing::debug!(
                    method = %other,
                    params = %crate::redaction::redact_payload(params),
                    "ignored unknown Codex app-server notification"
                );
                Vec::new()
            }
        }
    }

    pub fn forget_item(&mut self, item_id: &str) {
        self.agent_text.remove(item_id);
        self.command_output.remove(item_id);
    }

    fn agent_delta(&mut self, params: &Value) -> Vec<ClientEvent> {
        if self.turn_is_complete(params) {
            return Vec::new();
        }
        let Some(delta) = decode::<AgentMessageDeltaNotification>(params) else {
            return Vec::new();
        };
        if delta.delta.is_empty() {
            return Vec::new();
        }
        self.agent_text
            .entry(delta.item_id)
            .or_default()
            .push_str(&delta.delta);
        vec![ClientEvent::MessageChunk {
            role: MessageRole::Assistant,
            content: delta.delta,
        }]
    }

    fn reasoning_delta(&mut self, params: &Value) -> Vec<ClientEvent> {
        if self.turn_is_complete(params) {
            return Vec::new();
        }
        let delta = decode::<ReasoningSummaryTextDeltaNotification>(params)
            .map(|value| value.delta)
            .or_else(|| decode::<ReasoningTextDeltaNotification>(params).map(|value| value.delta));
        let Some(delta) = delta.filter(|delta| !delta.is_empty()) else {
            return Vec::new();
        };
        vec![
            ClientEvent::ThinkingActivity { active: true },
            ClientEvent::ThinkingChunk { text: delta },
        ]
    }

    fn command_output_delta(&mut self, params: &Value) -> Vec<ClientEvent> {
        if self.turn_is_complete(params) {
            return Vec::new();
        }
        let Some(delta) = decode::<CommandExecutionOutputDeltaNotification>(params) else {
            return Vec::new();
        };
        if delta.delta.is_empty() || self.output_capped.contains(&delta.item_id) {
            return Vec::new();
        }
        let output = self
            .command_output
            .entry(delta.item_id.clone())
            .or_default();
        let remaining = MAX_TOOL_OUTPUT_BYTES.saturating_sub(output.len());
        if remaining == 0 {
            self.output_capped.insert(delta.item_id);
            return Vec::new();
        }
        let mut chunk = delta.delta;
        if chunk.len() > remaining {
            let mut end = remaining;
            while end > 0 && !chunk.is_char_boundary(end) {
                end -= 1;
            }
            chunk.truncate(end);
            chunk.push_str("\n[output truncated]");
            self.output_capped.insert(delta.item_id.clone());
        }
        output.push_str(&chunk);
        vec![ClientEvent::ToolProgress {
            id: delta.item_id,
            content: chunk,
        }]
    }

    fn patch_updated(&mut self, params: &Value) -> Vec<ClientEvent> {
        if self.turn_is_complete(params) {
            return Vec::new();
        }
        let Some(update) = decode::<FileChangePatchUpdatedNotification>(params) else {
            return Vec::new();
        };
        update
            .changes
            .into_iter()
            .map(|change| diff_preview(&update.item_id, change))
            .collect()
    }

    fn turn_diff_updated(&mut self, params: &Value) -> Vec<ClientEvent> {
        if self.turn_is_complete(params) {
            return Vec::new();
        }
        let Some(diff) = params.get("diff").and_then(Value::as_str) else {
            return Vec::new();
        };
        split_turn_diff_files(diff)
            .into_iter()
            .filter_map(|(path, file_diff)| {
                let id = self.find_file_change_id(&path)?;
                Some(ClientEvent::ToolDiffPreview {
                    id,
                    path,
                    hunks: parse_unified_diff(&file_diff),
                })
            })
            .collect()
    }

    fn find_file_change_id(&self, path: &str) -> Option<String> {
        let normalized = normalize_diff_path(path);
        if let Some(id) = self.file_change_ids.get(&normalized) {
            return Some(id.clone());
        }
        self.file_change_ids.iter().find_map(|(known, id)| {
            (known == &normalized || known.ends_with(&format!("/{normalized}"))).then(|| id.clone())
        })
    }

    fn item_started(&mut self, params: &Value) -> Vec<ClientEvent> {
        if self.turn_is_complete(params) {
            return Vec::new();
        }
        let Some(started) = decode::<ItemStartedNotification>(params) else {
            return Vec::new();
        };
        match started.item {
            ThreadItem::AgentMessage { id, .. } => {
                self.agent_text.entry(id).or_default();
                Vec::new()
            }
            ThreadItem::Reasoning { .. } => vec![ClientEvent::ThinkingActivity { active: true }],
            ThreadItem::CommandExecution {
                id,
                command,
                status,
                aggregated_output,
                ..
            } => {
                self.command_output.entry(id.clone()).or_default();
                let mut events = vec![tool_started(
                    &id,
                    "shell",
                    "terminal",
                    &command,
                    &json_string(&serde_json::json!({
                        "command": command,
                        "status": status,
                    })),
                )];
                if let Some(output) = aggregated_output.filter(|output| !output.is_empty()) {
                    events.push(ClientEvent::ToolProgress {
                        id,
                        content: output,
                    });
                }
                events
            }
            ThreadItem::FileChange { id, changes, .. } => {
                let summary = change_summary(&changes);
                for change in &changes {
                    self.file_change_ids
                        .insert(normalize_diff_path(&change.path), id.clone());
                }
                let mut events = vec![tool_started(
                    &id,
                    "apply_patch",
                    "edit",
                    &summary,
                    &json_string(&serde_json::json!({ "changes": changes })),
                )];
                events.extend(changes.into_iter().map(|change| diff_preview(&id, change)));
                events
            }
            ThreadItem::McpToolCall {
                id,
                server,
                tool,
                arguments,
                ..
            } => vec![tool_started(
                &id,
                &format!("MCP: {server}/{tool}"),
                "mcp",
                &format!("{server}/{tool}"),
                &json_string(&arguments),
            )],
            ThreadItem::DynamicToolCall {
                id,
                namespace,
                tool,
                arguments,
                ..
            } => vec![tool_started(
                &id,
                &format!("Tool: {tool}"),
                "tool",
                &namespace
                    .as_deref()
                    .map(|namespace| format!("{namespace}/{tool}"))
                    .unwrap_or_else(|| tool.clone()),
                &json_string(&arguments),
            )],
            ThreadItem::CollabAgentToolCall {
                id, tool, prompt, ..
            } => {
                let summary = prompt.unwrap_or_else(|| format!("{tool:?}"));
                vec![ClientEvent::ToolStarted {
                    id: id.clone(),
                    parent_id: None,
                    name: format!("Sub-agent: {tool:?}"),
                    kind: "subagent".into(),
                    summary,
                    is_subagent: true,
                    raw_input: Some(json_string(&serde_json::json!({ "tool": tool }))),
                }]
            }
            ThreadItem::SubAgentActivity {
                id,
                kind,
                agent_path,
                ..
            } => vec![ClientEvent::ToolStarted {
                id,
                parent_id: None,
                name: "Sub-agent".into(),
                kind: "subagent".into(),
                summary: format!("{kind:?} {agent_path}"),
                is_subagent: true,
                raw_input: None,
            }],
            ThreadItem::WebSearch(item) => vec![tool_started(
                &item.id,
                "Web search",
                "search",
                &item.query,
                &json_string(&serde_json::to_value(&item).unwrap_or(Value::Null)),
            )],
            ThreadItem::ImageView { id, path } => vec![tool_started(
                &id,
                "View image",
                "read",
                &path.to_string(),
                &json_string(&serde_json::json!({ "path": path })),
            )],
            ThreadItem::ImageGeneration(item) => vec![tool_started(
                &item.id,
                "Image generation",
                "image",
                "Image generation",
                &json_string(&serde_json::to_value(&item).unwrap_or(Value::Null)),
            )],
            ThreadItem::ContextCompaction { .. } => vec![ClientEvent::ContextCompactionStarted {
                message: "正在压缩上下文".into(),
            }],
            ThreadItem::UserMessage { .. }
            | ThreadItem::HookPrompt { .. }
            | ThreadItem::Plan { .. }
            | ThreadItem::Sleep(_)
            | ThreadItem::EnteredReviewMode { .. }
            | ThreadItem::ExitedReviewMode { .. } => Vec::new(),
        }
    }

    fn item_completed(&mut self, params: &Value) -> Vec<ClientEvent> {
        if self.turn_is_complete(params) {
            return Vec::new();
        }
        let Some(completed) = decode::<ItemCompletedNotification>(params) else {
            return Vec::new();
        };
        match completed.item {
            ThreadItem::UserMessage { content, .. } => {
                if self.mode != MapperMode::Replay {
                    return Vec::new();
                }
                let text = user_input_text(content);
                if text.is_empty() {
                    Vec::new()
                } else {
                    vec![ClientEvent::MessageChunk {
                        role: MessageRole::User,
                        content: text,
                    }]
                }
            }
            ThreadItem::AgentMessage { id, text, .. } => {
                let accumulated = self.agent_text.remove(&id).unwrap_or_default();
                let suffix = if text.starts_with(&accumulated) {
                    text[accumulated.len()..].to_string()
                } else if accumulated.is_empty() {
                    text
                } else {
                    tracing::warn!(
                        item_id = %id,
                        "Codex completed agent message does not extend its deltas; skipping duplicate full text"
                    );
                    String::new()
                };
                (!suffix.is_empty())
                    .then(|| {
                        vec![ClientEvent::MessageChunk {
                            role: MessageRole::Assistant,
                            content: suffix,
                        }]
                    })
                    .unwrap_or_default()
            }
            ThreadItem::Reasoning { .. } => vec![ClientEvent::ThinkingActivity { active: false }],
            ThreadItem::CommandExecution {
                id,
                command,
                status,
                aggregated_output,
                exit_code,
                ..
            } => {
                let accumulated = self.command_output.remove(&id).unwrap_or_default();
                let output = aggregated_output.unwrap_or(accumulated);
                let terminal_output = TerminalOutput {
                    exit_code,
                    output: output.clone(),
                };
                command_completion(&id, &command, status, output, terminal_output)
            }
            ThreadItem::FileChange {
                id,
                changes,
                status,
            } => {
                let summary = change_summary(&changes);
                let mut events: Vec<ClientEvent> = changes
                    .into_iter()
                    .map(|change| diff_preview(&id, change))
                    .collect();
                events.push(match status {
                    PatchApplyStatus::Failed | PatchApplyStatus::Declined => {
                        ClientEvent::ToolFailed {
                            id,
                            name: Some("apply_patch".into()),
                            error: format!("{status:?}"),
                            raw_output: Some(summary),
                            terminal_output: None,
                        }
                    }
                    PatchApplyStatus::InProgress | PatchApplyStatus::Completed => {
                        ClientEvent::ToolCompleted {
                            id,
                            name: Some("apply_patch".into()),
                            outcome: "Completed".into(),
                            raw_output: Some(summary),
                            terminal_output: None,
                        }
                    }
                });
                events
            }
            ThreadItem::McpToolCall {
                id,
                server,
                tool,
                status,
                result,
                error,
                ..
            } => generic_completion(
                id,
                format!("MCP: {server}/{tool}"),
                format!("{status:?}"),
                status_is_failure(&format!("{status:?}")),
                error
                    .map(|error| json_string(&serde_json::to_value(error).unwrap_or(Value::Null)))
                    .or_else(|| {
                        result.map(|result| {
                            json_string(&serde_json::to_value(result).unwrap_or(Value::Null))
                        })
                    }),
            ),
            ThreadItem::DynamicToolCall {
                id,
                tool,
                status,
                success,
                content_items,
                ..
            } => {
                let failed = success == Some(false) || status_is_failure(&format!("{status:?}"));
                generic_completion(
                    id,
                    tool,
                    format!("{status:?}"),
                    failed,
                    content_items.map(|items| {
                        json_string(&serde_json::to_value(items).unwrap_or(Value::Null))
                    }),
                )
            }
            ThreadItem::CollabAgentToolCall {
                id, tool, status, ..
            } => ClientEvent::ToolCompleted {
                id,
                name: Some(format!("Sub-agent: {tool:?}")),
                outcome: format!("{status:?}"),
                raw_output: None,
                terminal_output: None,
            }
            .pipe_one(),
            ThreadItem::SubAgentActivity { id, kind, .. } => ClientEvent::ToolCompleted {
                id,
                name: Some("Sub-agent".into()),
                outcome: format!("{kind:?}"),
                raw_output: None,
                terminal_output: None,
            }
            .pipe_one(),
            ThreadItem::WebSearch(item) => generic_completion(
                item.id.clone(),
                "Web search".into(),
                "Completed".into(),
                false,
                Some(json_string(
                    &serde_json::to_value(&item).unwrap_or(Value::Null),
                )),
            ),
            ThreadItem::ImageView { id, path } => ClientEvent::ToolCompleted {
                id,
                name: Some("View image".into()),
                outcome: "Completed".into(),
                raw_output: Some(json_string(&serde_json::json!({ "path": path }))),
                terminal_output: None,
            }
            .pipe_one(),
            ThreadItem::ImageGeneration(item) => generic_completion(
                item.id.clone(),
                "Image generation".into(),
                "Completed".into(),
                false,
                Some(json_string(
                    &serde_json::to_value(&item).unwrap_or(Value::Null),
                )),
            ),
            ThreadItem::ContextCompaction { .. } => vec![ClientEvent::ContextCompacted {
                message: "上下文已自动压缩".into(),
            }],
            ThreadItem::HookPrompt { .. }
            | ThreadItem::Plan { .. }
            | ThreadItem::Sleep(_)
            | ThreadItem::EnteredReviewMode { .. }
            | ThreadItem::ExitedReviewMode { .. } => Vec::new(),
        }
    }

    fn turn_completed(&mut self, params: &Value) -> Vec<ClientEvent> {
        let Some(completed) = decode::<TurnCompletedNotification>(params) else {
            return Vec::new();
        };
        if !self.completed_turns.insert(completed.turn.id.clone()) {
            return Vec::new();
        }
        let (stop_reason, detail) = match completed.turn.status {
            TurnStatus::Completed => ("end_turn".to_string(), None),
            TurnStatus::Interrupted => ("cancelled".to_string(), None),
            TurnStatus::Failed => (
                "failed".to_string(),
                completed.turn.error.map(|error| {
                    error
                        .additional_details
                        .filter(|details| !details.trim().is_empty())
                        .map(|details| format!("{} ({details})", error.message))
                        .unwrap_or(error.message)
                }),
            ),
            TurnStatus::InProgress => return Vec::new(),
        };
        vec![
            ClientEvent::ThinkingActivity { active: false },
            ClientEvent::TurnFinished {
                stop_reason,
                detail,
            },
        ]
    }

    fn plan_updated(&mut self, params: &Value) -> Vec<ClientEvent> {
        if self.turn_is_complete(params) {
            return Vec::new();
        }
        let Some(plan) = decode::<TurnPlanUpdatedNotification>(params) else {
            return Vec::new();
        };
        let entries = plan
            .plan
            .into_iter()
            .map(|step| AgentPlanEntry {
                id: None,
                content: step.step,
                priority: AgentPlanEntryPriority::Medium,
                status: match step.status {
                    TurnPlanStepStatus::Pending => AgentPlanEntryStatus::Pending,
                    TurnPlanStepStatus::InProgress => AgentPlanEntryStatus::InProgress,
                    TurnPlanStepStatus::Completed => AgentPlanEntryStatus::Completed,
                },
            })
            .collect();
        vec![ClientEvent::PlanUpdated { entries }]
    }

    fn turn_is_complete(&self, params: &Value) -> bool {
        params
            .get("turnId")
            .and_then(Value::as_str)
            .is_some_and(|turn_id| self.completed_turns.contains(turn_id))
    }

    fn name_updated(&mut self, params: &Value) -> Vec<ClientEvent> {
        let Some(update) = decode::<ThreadNameUpdatedNotification>(params) else {
            return Vec::new();
        };
        update
            .thread_name
            .map(|title| title.trim().to_string())
            .filter(|title| !title.is_empty())
            .map(|title| vec![ClientEvent::SessionTitleUpdated { title }])
            .unwrap_or_default()
    }
}

/// Map official cumulative/last token usage into the three scopes Kodex
/// persists. A zero-valued TurnDelta is intentionally emitted so a response
/// that omitted token details still increments the request counter once.
pub fn map_token_usage(params: &Value, model: &str, provider: &str) -> Vec<ClientEvent> {
    let usage = params.get("tokenUsage").unwrap_or(params);
    let total = usage.get("total").cloned().unwrap_or(Value::Null);
    let last = usage.get("last").cloned().unwrap_or(Value::Null);
    let window = usage.get("modelContextWindow").and_then(Value::as_u64);
    let total_tokens = token_breakdown(&total);
    let last_tokens = token_breakdown(&last);
    let context_used = last_tokens.total_tokens.or_else(|| {
        Some(last_tokens.input_tokens.unwrap_or(0) + last_tokens.output_tokens.unwrap_or(0))
    });
    let base = |scope, tokens, context| UsageEvent {
        scope,
        model: (!model.is_empty()).then(|| model.to_string()),
        provider: (!provider.is_empty()).then(|| provider.to_string()),
        // Preserve the historical usage bucket so Settings → Usage keeps
        // grouping migrated Codex sessions with pre-migration ones.
        agent_cli: Some("codex-acp".into()),
        tokens,
        context,
        timestamp: None,
        raw_json: None,
    };
    vec![
        ClientEvent::UsageUpdated {
            usage: base(
                UsageEventScope::ContextSnapshot,
                UsageTokenBreakdown::default(),
                UsageContextSnapshot {
                    used_tokens: context_used,
                    window_tokens: window,
                    updated_at: None,
                },
            ),
        },
        ClientEvent::UsageUpdated {
            usage: base(
                UsageEventScope::SessionTotal,
                total_tokens,
                UsageContextSnapshot::default(),
            ),
        },
        ClientEvent::UsageUpdated {
            usage: base(
                UsageEventScope::TurnDelta,
                last_tokens,
                UsageContextSnapshot::default(),
            ),
        },
    ]
}

fn system_message(message: &str) -> ClientEvent {
    ClientEvent::MessageChunk {
        role: MessageRole::System,
        content: message.to_string(),
    }
}

fn token_breakdown(value: &Value) -> UsageTokenBreakdown {
    UsageTokenBreakdown {
        input_tokens: value.get("inputTokens").and_then(Value::as_u64),
        output_tokens: value.get("outputTokens").and_then(Value::as_u64),
        cache_read_tokens: value.get("cachedInputTokens").and_then(Value::as_u64),
        cache_write_tokens: value.get("cacheWriteInputTokens").and_then(Value::as_u64),
        reasoning_tokens: value.get("reasoningOutputTokens").and_then(Value::as_u64),
        total_tokens: value.get("totalTokens").and_then(Value::as_u64),
        latency_ms: None,
        ttft_ms: None,
        tokens_per_second: None,
    }
}

fn decode<T: DeserializeOwned>(params: &Value) -> Option<T> {
    serde_json::from_value(params.clone())
        .map_err(|error| {
            tracing::warn!(
                %error,
                payload = %crate::redaction::redact_payload(params),
                "failed to decode known Codex app-server payload"
            );
            error
        })
        .ok()
}

fn tool_started(id: &str, name: &str, kind: &str, summary: &str, raw_input: &str) -> ClientEvent {
    ClientEvent::ToolStarted {
        id: id.to_string(),
        parent_id: None,
        name: name.to_string(),
        kind: kind.to_string(),
        summary: summary.to_string(),
        is_subagent: false,
        raw_input: (!raw_input.is_empty()).then(|| cap_tool_output(raw_input.to_string())),
    }
}

const MAX_TOOL_OUTPUT_BYTES: usize = 512 * 1024;

fn cap_tool_output(mut text: String) -> String {
    if text.len() <= MAX_TOOL_OUTPUT_BYTES {
        return text;
    }
    let mut end = MAX_TOOL_OUTPUT_BYTES;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    text.push_str("\n[output truncated]");
    text
}

fn command_completion(
    id: &str,
    command: &str,
    status: CommandExecutionStatus,
    output: String,
    mut terminal_output: TerminalOutput,
) -> Vec<ClientEvent> {
    let output = cap_tool_output(output);
    terminal_output.output = cap_tool_output(terminal_output.output);
    match status {
        CommandExecutionStatus::Completed => vec![ClientEvent::ToolCompleted {
            id: id.to_string(),
            name: Some(command.to_string()),
            outcome: "Completed".into(),
            raw_output: (!output.is_empty()).then_some(output),
            terminal_output: Some(terminal_output),
        }],
        CommandExecutionStatus::Failed | CommandExecutionStatus::Declined => {
            vec![ClientEvent::ToolFailed {
                id: id.to_string(),
                name: Some(command.to_string()),
                error: format!("{status:?}"),
                raw_output: (!output.is_empty()).then_some(output),
                terminal_output: Some(terminal_output),
            }]
        }
        CommandExecutionStatus::InProgress => Vec::new(),
    }
}

fn generic_completion(
    id: String,
    name: String,
    outcome: String,
    failed: bool,
    raw_output: Option<String>,
) -> Vec<ClientEvent> {
    let raw_output = raw_output.map(cap_tool_output);
    if failed {
        vec![ClientEvent::ToolFailed {
            id,
            name: Some(name),
            error: cap_tool_output(outcome),
            raw_output,
            terminal_output: None,
        }]
    } else {
        vec![ClientEvent::ToolCompleted {
            id,
            name: Some(name),
            outcome: cap_tool_output(outcome),
            raw_output,
            terminal_output: None,
        }]
    }
}

fn status_is_failure(status: &str) -> bool {
    let status = status.to_ascii_lowercase();
    status.contains("failed") || status.contains("declined")
}

/// Codex 0.168 ignores a few keys Kodex still writes for legacy compatibility
/// (provider api_key for settings snapshots, and old auth/output keys). Do not
/// surface those known deprecations as transcript warnings; unknown config
/// warnings still reach the user.
fn filter_deprecated_config_warning(message: String) -> Option<String> {
    const DEPRECATED: &[&str] = &[
        "model_max_output_tokens",
        "preferred_auth_method",
        ".api_key`",
        "`api_key`",
    ];
    let mut lines = message.lines();
    let header = lines.next()?.to_string();
    let body = lines
        .filter(|line| {
            !DEPRECATED
                .iter()
                .any(|key| line.contains(key) && line.contains("is ignored"))
        })
        .collect::<Vec<_>>();
    if body.is_empty() {
        return None;
    }
    let body = body.join("\n");
    if body.lines().count() == message.lines().count().saturating_sub(1) {
        return Some(format!("{header}\n{body}"));
    }
    Some(format!(
        "Codex is ignoring {} unrecognized configuration setting{}.\n{body}",
        body.lines().count(),
        if body.lines().count() == 1 { "" } else { "s" }
    ))
}

fn normalize_diff_path(path: &str) -> String {
    path.trim()
        .trim_start_matches("a/")
        .trim_start_matches("b/")
        .replace('\\', "/")
        .trim_start_matches("./")
        .to_string()
}

/// Split an aggregated turn diff into `(path, file-diff)` sections so each
/// preview can attach to the existing file-change tool item.
fn split_turn_diff_files(diff: &str) -> Vec<(String, String)> {
    let mut files = Vec::new();
    let mut current: Option<(String, Vec<&str>)> = None;
    for line in diff.lines() {
        if line.starts_with("diff --git ") {
            if let Some((path, lines)) = current.take() {
                files.push((path, lines.join("\n")));
            }
            let path = line
                .split_whitespace()
                .last()
                .map(normalize_diff_path)
                .unwrap_or_default();
            current = Some((path, vec![line]));
            continue;
        }
        if let Some((current_path, lines)) = current.as_mut() {
            if let Some(path) = line.strip_prefix("+++ ") {
                let path = normalize_diff_path(path.split('\t').next().unwrap_or(path));
                if !path.is_empty() && path != "/dev/null" {
                    *current_path = path;
                }
            }
            lines.push(line);
        }
    }
    if let Some((path, lines)) = current {
        files.push((path, lines.join("\n")));
    }
    files
        .into_iter()
        .filter(|(path, _)| !path.is_empty())
        .collect()
}

fn change_summary(changes: &[FileUpdateChange]) -> String {
    match changes {
        [] => "Edit".into(),
        [change] => format!("Edit {}", change.path),
        changes => format!("Edit {} files", changes.len()),
    }
}

fn diff_preview(id: &str, change: FileUpdateChange) -> ClientEvent {
    ClientEvent::ToolDiffPreview {
        id: id.to_string(),
        path: change.path,
        hunks: parse_unified_diff(&change.diff),
    }
}

/// Convert a unified diff into Kodex's structured preview hunks. Codex may
/// omit file headers; hunk headers and content are the only required input.
pub fn parse_unified_diff(diff: &str) -> Vec<DiffHunk> {
    let mut hunks: Vec<DiffHunk> = Vec::new();
    let mut current: Option<DiffHunk> = None;
    for line in diff.lines() {
        if line.starts_with("@@") {
            if let Some(hunk) = current.take() {
                hunks.push(hunk);
            }
            current = Some(DiffHunk {
                heading: line.trim().to_string(),
                lines: Vec::new(),
            });
            continue;
        }
        if line.starts_with("diff --git")
            || line.starts_with("index ")
            || line.starts_with("--- ")
            || line.starts_with("+++ ")
            || line.starts_with('\\')
        {
            continue;
        }
        let (kind, content) = if let Some(content) = line.strip_prefix('+') {
            (DiffLineKind::Added, content)
        } else if let Some(content) = line.strip_prefix('-') {
            (DiffLineKind::Removed, content)
        } else if let Some(content) = line.strip_prefix(' ') {
            (DiffLineKind::Context, content)
        } else if line.is_empty() {
            continue;
        } else {
            // Some Codex diffs omit the leading space for context lines.
            (DiffLineKind::Context, line)
        };
        let hunk = current.get_or_insert_with(|| DiffHunk {
            heading: "Codex diff".into(),
            lines: Vec::new(),
        });
        hunk.lines.push(DiffLine {
            kind,
            content: content.to_string(),
        });
    }
    if let Some(hunk) = current {
        hunks.push(hunk);
    }
    hunks
}

fn user_input_text(content: Vec<UserInput>) -> String {
    content
        .into_iter()
        .filter_map(|input| match input {
            UserInput::Text { text, .. } => Some(text),
            UserInput::Image { .. } | UserInput::LocalImage { .. } => Some("[image]".into()),
            UserInput::Audio { .. } | UserInput::LocalAudio { .. } => Some("[audio]".into()),
            UserInput::Skill { name, .. } => Some(format!("@{name}")),
            UserInput::Mention { name, .. } => Some(format!("@{name}")),
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn json_string(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

trait PipeOne {
    fn pipe_one(self) -> Vec<ClientEvent>;
}

impl PipeOne for ClientEvent {
    fn pipe_one(self) -> Vec<ClientEvent> {
        vec![self]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn agent_delta_and_completed_do_not_duplicate_text() {
        let mut mapper = EventMapper::new(MapperMode::Live);
        let delta = mapper.map(
            "item/agentMessage/delta",
            &json!({"threadId":"t","turnId":"u","itemId":"a","delta":"Hello, "}),
        );
        assert!(matches!(delta[0], ClientEvent::MessageChunk { .. }));
        mapper.map(
            "item/agentMessage/delta",
            &json!({"threadId":"t","turnId":"u","itemId":"a","delta":"world."}),
        );
        let completed = mapper.map(
            "item/completed",
            &json!({
                "threadId":"t","turnId":"u","completedAtMs":1,
                "item":{"type":"agentMessage","id":"a","text":"Hello, world.","phase":null,"memoryCitation":null}
            }),
        );
        assert!(completed.is_empty());
    }

    #[test]
    fn completed_message_without_deltas_is_emitted_once() {
        let mut mapper = EventMapper::new(MapperMode::Live);
        let events = mapper.map(
            "item/completed",
            &json!({
                "threadId":"t","turnId":"u","completedAtMs":1,
                "item":{"type":"agentMessage","id":"a","text":"full","phase":null,"memoryCitation":null}
            }),
        );
        assert_eq!(events.len(), 1);
        assert!(matches!(
            &events[0],
            ClientEvent::MessageChunk { content, .. } if content == "full"
        ));
    }

    #[test]
    fn live_user_echo_is_suppressed_but_replay_is_kept() {
        let item = json!({
            "threadId":"t","turnId":"u","completedAtMs":1,
            "item":{"type":"userMessage","id":"u1","clientId":null,"content":[{"type":"text","text":"hello","textElements":[]}]}
        });
        assert!(
            EventMapper::new(MapperMode::Live)
                .map("item/completed", &item)
                .is_empty()
        );
        let replay = EventMapper::new(MapperMode::Replay).map("item/completed", &item);
        assert!(matches!(
            &replay[0],
            ClientEvent::MessageChunk { role: MessageRole::User, content } if content == "hello"
        ));
    }

    #[test]
    fn turn_completion_is_emitted_once_with_failure_detail() {
        let mut mapper = EventMapper::new(MapperMode::Live);
        let params = json!({
            "threadId":"t","turn":{"id":"turn-1","items":[],"itemsView":"full","status":"failed",
            "error":{"message":"upstream failed","codexErrorInfo":null,"additionalDetails":"429"},
            "startedAt":1,"completedAt":2,"durationMs":1000}
        });
        let first = mapper.map("turn/completed", &params);
        assert!(matches!(
            &first[1],
            ClientEvent::TurnFinished { stop_reason, detail: Some(detail) }
                if stop_reason == "failed" && detail.contains("429")
        ));
        assert!(mapper.map("turn/completed", &params).is_empty());
    }

    #[test]
    fn command_output_delta_and_completed_reconcile() {
        let mut mapper = EventMapper::new(MapperMode::Live);
        mapper.map(
            "item/commandExecution/outputDelta",
            &json!({"threadId":"t","turnId":"u","itemId":"c","delta":"line 1\n"}),
        );
        let events = mapper.map(
            "item/completed",
            &json!({
                "threadId":"t","turnId":"u","completedAtMs":1,
                "item":{"type":"commandExecution","id":"c","pluginId":null,"scriptPath":null,
                "command":"echo hi","cwd":"/w","processId":null,"source":"agent","status":"completed",
                "commandActions":[],"aggregatedOutput":"line 1\nline 2\n","exitCode":0,"durationMs":5}
            }),
        );
        let completed = events
            .iter()
            .find_map(|event| match event {
                ClientEvent::ToolCompleted {
                    terminal_output, ..
                } => terminal_output.clone(),
                _ => None,
            })
            .unwrap();
        assert_eq!(completed.output, "line 1\nline 2\n");
        assert_eq!(completed.exit_code, Some(0));
    }

    #[test]
    fn aggregated_turn_diff_attaches_to_the_existing_file_change_item() {
        let mut mapper = EventMapper::new(MapperMode::Live);
        mapper.map(
            "item/started",
            &json!({
                "threadId": "t", "turnId": "turn-1", "startedAtMs": 1,
                "item": {
                    "type": "fileChange", "id": "patch-1", "status": "inProgress",
                    "changes": [{
                        "path": "/workspace/src/main.rs",
                        "kind": {"type": "update", "movePath": null},
                        "diff": "@@ -1 +1 @@\n-a\n+b\n"
                    }]
                }
            }),
        );
        let previews = mapper.map(
            "turn/diff/updated",
            &json!({
                "threadId": "t", "turnId": "turn-1",
                "diff": "diff --git a/src/main.rs b/src/main.rs\n--- a/src/main.rs\n+++ b/src/main.rs\n@@ -1 +1 @@\n-a\n+b\n"
            }),
        );
        assert!(matches!(
            &previews[0],
            ClientEvent::ToolDiffPreview { id, path, hunks }
                if id == "patch-1" && path == "src/main.rs" && hunks.len() == 1
        ));
    }

    #[test]
    fn tool_outputs_are_capped_with_a_marker() {
        let text = "汉".repeat(MAX_TOOL_OUTPUT_BYTES);
        let capped = cap_tool_output(text);
        assert!(capped.ends_with("[output truncated]"));
        assert!(capped.len() <= MAX_TOOL_OUTPUT_BYTES + 32);
    }

    #[test]
    fn late_deltas_after_turn_completion_are_dropped() {
        let mut mapper = EventMapper::new(MapperMode::Live);
        let delta = |turn: &str, text: &str| {
            json!({
                "threadId": "t", "turnId": turn, "itemId": "item", "delta": text
            })
        };
        assert!(
            !mapper
                .map("item/agentMessage/delta", &delta("turn-1", "first"))
                .is_empty()
        );
        let completed = mapper.map(
            "turn/completed",
            &json!({
                "threadId": "t",
                "turn": {
                    "id": "turn-1", "items": [], "itemsView": "full",
                    "status": "completed", "error": null,
                    "startedAt": 1, "completedAt": 2, "durationMs": 1
                }
            }),
        );
        assert!(
            completed
                .iter()
                .any(|event| matches!(event, ClientEvent::TurnFinished { .. }))
        );
        assert!(
            mapper
                .map("item/agentMessage/delta", &delta("turn-1", "late"))
                .is_empty()
        );
        assert!(
            !mapper
                .map("item/agentMessage/delta", &delta("turn-2", "next"))
                .is_empty()
        );
    }

    #[test]
    fn warnings_and_model_reroutes_become_system_messages() {
        let mut mapper = EventMapper::new(MapperMode::Live);
        let warning = mapper.map("warning", &json!({"message": "sandbox degraded"}));
        assert!(matches!(
            &warning[0],
            ClientEvent::MessageChunk { role: MessageRole::System, content }
                if content == "sandbox degraded"
        ));
        let deprecated = mapper.map(
            "configWarning",
            &json!({"summary": "Codex is ignoring 1 unrecognized configuration setting. Check for typos or deprecated settings.\n  user: `preferred_auth_method` is ignored."}),
        );
        assert!(deprecated.is_empty());
        let deprecated_warning = mapper.map(
            "warning",
            &json!({"message": "Codex is ignoring 2 unrecognized configuration settings. Check for typos or deprecated settings.\n  user: `model_providers.byok.api_key` is ignored.\n  user: `model_providers.timiai.api_key` is ignored."}),
        );
        assert!(deprecated_warning.is_empty());
        let unknown = mapper.map(
            "configWarning",
            &json!({"summary": "Codex is ignoring 1 unrecognized configuration setting. Check for typos or deprecated settings.\n  user: `typo_key` is ignored."}),
        );
        assert!(matches!(
            &unknown[0],
            ClientEvent::MessageChunk { content, .. } if content.contains("typo_key")
        ));
        let reroute = mapper.map(
            "model/rerouted",
            &json!({"fromModel":"a","toModel":"b","reason":"quota"}),
        );
        assert!(matches!(
            &reroute[0],
            ClientEvent::MessageChunk { content, .. }
                if content.contains("from a to b") && content.contains("quota")
        ));
    }

    #[test]
    fn maps_total_last_and_context_usage_without_double_counting() {
        let events = map_token_usage(
            &json!({
                "threadId":"t","turnId":"u",
                "tokenUsage":{
                    "total":{"totalTokens":100,"inputTokens":70,"cachedInputTokens":40,
                             "cacheWriteInputTokens":5,"outputTokens":30,"reasoningOutputTokens":10},
                    "last":{"totalTokens":25,"inputTokens":20,"cachedInputTokens":10,
                            "cacheWriteInputTokens":0,"outputTokens":5,"reasoningOutputTokens":2},
                    "modelContextWindow":200000
                }
            }),
            "gpt-5.1-codex",
            "openai",
        );
        assert_eq!(events.len(), 3);
        match &events[0] {
            ClientEvent::UsageUpdated { usage } => {
                assert_eq!(usage.scope, UsageEventScope::ContextSnapshot);
                assert_eq!(usage.context.used_tokens, Some(25));
                assert_eq!(usage.context.window_tokens, Some(200000));
            }
            other => panic!("expected context usage, got {other:?}"),
        }
        match &events[1] {
            ClientEvent::UsageUpdated { usage } => {
                assert_eq!(usage.scope, UsageEventScope::SessionTotal);
                assert_eq!(usage.tokens.total_tokens, Some(100));
            }
            other => panic!("expected session total, got {other:?}"),
        }
        match &events[2] {
            ClientEvent::UsageUpdated { usage } => {
                assert_eq!(usage.scope, UsageEventScope::TurnDelta);
                assert_eq!(usage.tokens.input_tokens, Some(20));
                assert_eq!(usage.tokens.output_tokens, Some(5));
            }
            other => panic!("expected turn delta, got {other:?}"),
        }
    }

    #[test]
    fn zero_missing_usage_still_emits_one_turn_delta() {
        let events = map_token_usage(&json!({"tokenUsage":{}}), "", "");
        let delta = events
            .iter()
            .find(|event| matches!(event, ClientEvent::UsageUpdated { usage } if usage.scope == UsageEventScope::TurnDelta))
            .expect("turn delta must be emitted");
        assert!(
            matches!(delta, ClientEvent::UsageUpdated { usage } if usage.tokens.total_tokens.is_none())
        );
    }

    #[test]
    fn parses_unified_diff_hunks_without_file_headers() {
        let hunks = parse_unified_diff(
            "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@\n-old\n+new\n same\n",
        );
        assert_eq!(hunks.len(), 1);
        assert_eq!(hunks[0].heading, "@@ -1,2 +1,2 @@");
        assert_eq!(hunks[0].lines.len(), 3);
        assert!(matches!(hunks[0].lines[0].kind, DiffLineKind::Removed));
        assert!(matches!(hunks[0].lines[1].kind, DiffLineKind::Added));
        assert!(matches!(hunks[0].lines[2].kind, DiffLineKind::Context));
    }

    #[test]
    fn plan_and_unknown_notifications_are_safe() {
        let mut mapper = EventMapper::new(MapperMode::Live);
        let events = mapper.map(
            "turn/plan/updated",
            &json!({"threadId":"t","turnId":"u","explanation":null,"plan":[{"step":"one","status":"inProgress"}]}),
        );
        assert!(
            matches!(&events[0], ClientEvent::PlanUpdated { entries } if entries[0].content == "one")
        );
        assert!(
            mapper
                .map("future/notification", &json!({"x":1}))
                .is_empty()
        );
    }
}
