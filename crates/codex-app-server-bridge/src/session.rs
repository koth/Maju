use crate::mapping::{EventMapper, MapperMode};
use crate::process::CodexProcess;
use crate::prompt::prompt_to_user_input;
use crate::redaction::redact_payload;
#[cfg(test)]
use crate::rpc::RpcErrorObject;
use crate::rpc::{IncomingMessage, RequestOptions, RpcFailure, ServerRequest};
use acp_core::{
    ClientEvent, CodexAppServerSessionConfig, PermissionBroker, RuntimeCommand, SessionConfig,
    ShutdownSignal,
};
use anyhow::{Context, anyhow};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use workspace_model::{
    MessageRole, PermissionOption, PromptInputCapabilities, SessionConfigCategory,
    SessionConfigChoice, SessionConfigControl, SessionConfigSource, SessionConfigState,
};

const INITIALIZE_TIMEOUT: Duration = Duration::from_secs(20);
const THREAD_TIMEOUT: Duration = Duration::from_secs(120);
const TURN_TIMEOUT: Duration = Duration::from_secs(30);
const MODEL_TIMEOUT: Duration = Duration::from_secs(20);
const LOOP_IDLE: Duration = Duration::from_millis(25);
const TITLE_INSTRUCTIONS: &str = r#"Generate or evaluate a concise title for this coding session.
Rules:
- Return only the title text.
- Return the title in Simplified Chinese, even if the user wrote in another language.
- Use a short Chinese phrase, roughly 6 to 12 Chinese characters when possible.
- Do not quote the title.
- Do not copy the user's request verbatim.
- Keep technical identifiers such as API, ACP, session/list, and file names unchanged when clearer."#;

pub fn run_codex_session(
    config: SessionConfig,
    tx_events: mpsc::Sender<ClientEvent>,
    rx_commands: mpsc::Receiver<RuntimeCommand>,
    permission_broker: PermissionBroker,
    shutdown_signal: ShutdownSignal,
) -> anyhow::Result<()> {
    let launch = config
        .codex_app_server
        .clone()
        .ok_or_else(|| anyhow!("Codex app-server launch configuration is missing"))?;
    if shutdown_signal.is_requested() {
        return Ok(());
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("failed to build Codex app-server runtime")?;
    let process = if let Some(remote) = config.remote_ssh.as_ref() {
        // Remote bootstrap verifies the installed compatible binary before the
        // session starts; a local `--version` probe would inspect the wrong
        // filesystem.
        CodexProcess::spawn_remote(
            remote,
            &launch.binary_path,
            &config.agent_env,
            &launch.extra_args,
            shutdown_signal.clone(),
        )?
    } else {
        let mut process = CodexProcess::spawn(
            Path::new(&launch.binary_path),
            &config.workspace_root,
            &config.agent_env,
            &launch.extra_args,
            shutdown_signal.clone(),
        )?;
        process.verify_version(&launch.expected_version)?;
        process
    };

    let initialized = initialize(&runtime, &process)?;
    tracing::info!(
        user_agent = %initialized,
        pid = process.pid().unwrap_or_default(),
        "Codex app-server initialized"
    );

    let mut session = SessionState::new(
        config,
        launch,
        process,
        permission_broker,
        shutdown_signal.clone(),
    );
    let start = session.start_thread(&runtime)?;
    emit(
        &tx_events,
        ClientEvent::SessionStarted {
            session_id: start.thread_id.clone(),
        },
    );
    let _ = tx_events.send(ClientEvent::PromptCapabilitiesUpdated {
        capabilities: PromptInputCapabilities {
            image: true,
            embedded_context: true,
            session_steer: true,
        },
    });
    let _ = tx_events.send(ClientEvent::AvailableCommandsUpdated {
        commands: codex_commands(),
    });
    if !start.replayed.is_empty() {
        for event in start.replayed {
            let _ = tx_events.send(event);
        }
    }
    if let Some(title) = start.title {
        let _ = tx_events.send(ClientEvent::SessionTitleUpdated { title });
    }
    session.model = start.model;
    session.effort = start.effort;
    session.runtime_provider = start.provider;
    session.models = start.models;
    let _ = tx_events.send(ClientEvent::SessionConfigUpdated {
        state: session.config_state(),
    });

    let mut mapper = EventMapper::new(MapperMode::Live);
    let exit_rx = session.process.exit_receiver();

    loop {
        while let Ok(command) = rx_commands.try_recv() {
            if !session.handle_command(&runtime, command, &tx_events)? {
                session.shutdown();
                return Ok(());
            }
        }
        session.timeout_title_helper();
        if let Some(exit) = exit_rx.borrow().clone() {
            let stderr = session.process.try_stderr().unwrap_or_default();
            let reason = if stderr.trim().is_empty() {
                exit.detail
            } else {
                format!("{}: {}", exit.detail, stderr.trim())
            };
            let _ = tx_events.send(ClientEvent::Interrupted { reason });
            return Ok(());
        }

        match session.process.next_incoming_timeout(LOOP_IDLE) {
            Ok(IncomingMessage::Notification(notification)) => {
                if notification.method == "serverRequest/resolved" {
                    session.resolve_external_approval(&notification.params, &tx_events);
                    continue;
                }
                if session.is_title_notification(&notification.method, &notification.params) {
                    if let Some(event) = session.complete_title_notification(
                        &runtime,
                        &notification.method,
                        &notification.params,
                    ) {
                        let _ = tx_events.send(event);
                    }
                    session.maybe_start_title(&runtime, &tx_events);
                    continue;
                }
                session.track_notification(&notification.method, &notification.params);
                let mut events = if notification.method == "thread/tokenUsage/updated" {
                    crate::mapping::map_token_usage(
                        &notification.params,
                        &session.model,
                        &session.runtime_provider,
                    )
                } else {
                    mapper.map(&notification.method, &notification.params)
                };
                let turn_completed = notification.method == "turn/completed"
                    && completed_turn_matches_active(
                        &notification.params,
                        session.active_turn.as_deref(),
                    );
                if notification.method == "turn/completed" && !turn_completed {
                    tracing::debug!(
                        turn_id = ?notification.params.get("turn").and_then(|turn| turn.get("id")),
                        "ignored stale Codex turn/completed"
                    );
                    continue;
                }
                if turn_completed {
                    // Clear the active turn before publishing TurnFinished so a
                    // prompt sent immediately after the terminal event starts a
                    // new turn instead of racing into turn/steer for the old one.
                    session.active_turn = None;
                }
                session.note_output(&events);
                session.enrich_usage_timing(&mut events);
                if !events.is_empty() {
                    if tx_events.send(events[0].clone()).is_err() {
                        return Ok(());
                    }
                    for event in events.iter().skip(1) {
                        if tx_events.send(event.clone()).is_err() {
                            return Ok(());
                        }
                    }
                }
                if turn_completed {
                    session.maybe_start_title(&runtime, &tx_events);
                }
                if notification.method == "error" {
                    tracing::warn!(
                        params = %redact_payload(&notification.params),
                        "Codex app-server error notification"
                    );
                }
            }
            Ok(IncomingMessage::ServerRequest(request)) => {
                session.handle_server_request(&request, &tx_events);
            }
            Ok(IncomingMessage::OrphanResponse(id)) => {
                tracing::debug!(request_id = %id, "ignored orphan Codex RPC response");
            }
            Ok(IncomingMessage::Malformed(error)) => {
                tracing::warn!(%error, "ignored malformed Codex app-server message");
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                let _ = tx_events.send(ClientEvent::Interrupted {
                    reason: "Codex app-server event stream closed".into(),
                });
                return Ok(());
            }
        }
        if shutdown_signal.is_requested() {
            session.shutdown();
            return Ok(());
        }
    }
}

fn initialize(runtime: &tokio::runtime::Runtime, process: &CodexProcess) -> anyhow::Result<String> {
    let response = runtime
        .block_on(process.rpc().request(
            "initialize",
            json!({
                "clientInfo": {
                    // CCH and other Codex-aware gateways route on the official
                    // Codex CLI originator. "kodex" and the shorter "codex"
                    // are not recognized by the CCH provider router.
                    "name": "codex_cli_rs",
                    "title": "Codex",
                    "version": if process.codex_version().is_empty() {
                        env!("CARGO_PKG_VERSION")
                    } else {
                        process.codex_version()
                    }
                },
                "capabilities": {
                    "experimentalApi": true,
                    "requestAttestation": false,
                    "mcpServerOpenaiFormElicitation": false
                }
            }),
            RequestOptions::new(INITIALIZE_TIMEOUT),
        ))
        .map_err(|error| anyhow!("Codex initialize failed: {error}"))?;
    process
        .rpc()
        .send_notification("initialized", None)
        .map_err(|error| anyhow!("failed to confirm Codex initialization: {error}"))?;
    Ok(response
        .get("userAgent")
        .and_then(Value::as_str)
        .unwrap_or("codex")
        .to_string())
}

fn merge_thread_config(params: &mut Value, thread_config: &Value) {
    let Some(config) = thread_config.as_object() else {
        return;
    };
    for (key, target) in [
        ("base_instructions", "baseInstructions"),
        ("baseInstructions", "baseInstructions"),
        ("developer_instructions", "developerInstructions"),
        ("developerInstructions", "developerInstructions"),
    ] {
        if let Some(value) = config.get(key) {
            params[target] = value.clone();
        }
    }
    if let Some(overrides) = config.get("config").and_then(Value::as_object)
        && let Some(config_map) = params.get_mut("config").and_then(Value::as_object_mut)
    {
        for (key, value) in overrides {
            config_map.insert(key.clone(), value.clone());
        }
    }
}

fn thread_config_from_env(agent_env: &[(String, String)]) -> Value {
    const KEY: &str = "KODEX_CODEX_THREAD_CONFIG";
    agent_env
        .iter()
        .find(|(name, _)| name == KEY)
        .and_then(|(_, value)| serde_json::from_str(value).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}))
}

#[derive(Debug, Clone)]
struct TitleHelper {
    thread_id: String,
    generation: u64,
}

#[derive(Debug, Clone)]
struct PendingApproval {
    permission_id: String,
    thread_id: Option<String>,
    turn_id: Option<String>,
    item_id: Option<String>,
    approval_id: Option<String>,
    response_kind: String,
}

impl PendingApproval {
    fn from_request(request: &ServerRequest, permission_id: String, response_kind: &str) -> Self {
        let text = |key: &str| {
            request
                .params
                .get(key)
                .and_then(Value::as_str)
                .map(str::to_string)
        };
        Self {
            permission_id,
            thread_id: text("threadId"),
            turn_id: text("turnId"),
            item_id: text("itemId"),
            approval_id: text("approvalId"),
            response_kind: response_kind.to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum RequestedProvider {
    Unchanged,
    Default,
    Explicit(String),
}

struct StartedThread {
    thread_id: String,
    model: String,
    provider: String,
    effort: Option<String>,
    title: Option<String>,
    models: Vec<Value>,
    replayed: Vec<ClientEvent>,
}

struct SessionState {
    config: SessionConfig,
    launch: CodexAppServerSessionConfig,
    thread_config: Value,
    process: CodexProcess,
    broker: PermissionBroker,
    shutdown_signal: ShutdownSignal,
    thread_id: Option<String>,
    active_turn: Option<String>,
    turn_started_at: Option<Instant>,
    first_output_at: Option<Instant>,
    turn_usage_timed: bool,
    model: String,
    effort: Option<String>,
    mode: String,
    models: Vec<Value>,
    runtime_provider: String,
    file_change_paths: std::collections::HashMap<String, Vec<String>>,
    pending_approvals:
        std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, PendingApproval>>>,
    title_helper: Option<TitleHelper>,
    title_prompt: Option<String>,
    title_generation: u64,
    title_completed_generation: u64,
    title_started_at: Option<Instant>,
}

impl SessionState {
    fn new(
        config: SessionConfig,
        launch: CodexAppServerSessionConfig,
        process: CodexProcess,
        broker: PermissionBroker,
        shutdown_signal: ShutdownSignal,
    ) -> Self {
        let thread_config = thread_config_from_env(&config.agent_env);
        Self {
            config,
            launch,
            thread_config,
            process,
            broker,
            shutdown_signal,
            thread_id: None,
            active_turn: None,
            turn_started_at: None,
            first_output_at: None,
            turn_usage_timed: false,
            model: String::new(),
            effort: None,
            mode: "Build".into(),
            models: Vec::new(),
            runtime_provider: String::new(),
            file_change_paths: std::collections::HashMap::new(),
            pending_approvals: std::sync::Arc::new(std::sync::Mutex::new(
                std::collections::HashMap::new(),
            )),
            title_helper: None,
            title_prompt: None,
            title_generation: 0,
            title_completed_generation: 0,
            title_started_at: None,
        }
    }

    fn resolve_external_approval(&self, params: &Value, tx_events: &mpsc::Sender<ClientEvent>) {
        let Some(request_id) = params.get("requestId") else {
            return;
        };
        let key = match request_id {
            Value::String(value) => value.clone(),
            Value::Number(value) => value.to_string(),
            _ => return,
        };
        let pending = self
            .pending_approvals
            .lock()
            .ok()
            .and_then(|mut pending| pending.remove(&key));
        let Some(pending) = pending else {
            return;
        };
        tracing::debug!(
            thread_id = ?pending.thread_id,
            turn_id = ?pending.turn_id,
            item_id = ?pending.item_id,
            approval_id = ?pending.approval_id,
            kind = %pending.response_kind,
            "resolved external Codex approval"
        );
        let _ = self.broker.cancel(&pending.permission_id);
        let _ = tx_events.send(ClientEvent::ToolPermissionResolved {
            id: pending.permission_id,
            outcome: "resolved".into(),
        });
    }

    fn is_title_notification(&self, _method: &str, params: &Value) -> bool {
        self.title_helper.as_ref().is_some_and(|helper| {
            params.get("threadId").and_then(Value::as_str) == Some(helper.thread_id.as_str())
        })
    }

    fn note_output(&mut self, events: &[ClientEvent]) {
        if self.first_output_at.is_some() {
            return;
        }
        if events.iter().any(|event| {
            matches!(
                event,
                ClientEvent::MessageChunk {
                    role: MessageRole::Assistant,
                    content,
                } if !content.is_empty()
            ) || matches!(event, ClientEvent::ThinkingActivity { active: true })
        }) {
            self.first_output_at = Some(Instant::now());
        }
    }

    fn enrich_usage_timing(&mut self, events: &mut [ClientEvent]) {
        if self.turn_usage_timed {
            return;
        }
        let Some(started) = self.turn_started_at else {
            return;
        };
        for event in events {
            let ClientEvent::UsageUpdated { usage } = event else {
                continue;
            };
            if usage.scope != workspace_model::UsageEventScope::TurnDelta {
                continue;
            }
            let now = Instant::now();
            let latency = now.duration_since(started).as_millis() as u64;
            usage.tokens.latency_ms = Some(latency);
            if let Some(first) = self.first_output_at {
                let ttft = first.duration_since(started).as_millis() as u64;
                usage.tokens.ttft_ms = Some(ttft);
                if let Some(output) = usage.tokens.output_tokens
                    && latency > ttft
                {
                    usage.tokens.tokens_per_second =
                        Some(output as f64 / ((latency - ttft) as f64 / 1000.0));
                }
            }
            self.turn_usage_timed = true;
            break;
        }
    }

    fn timeout_title_helper(&mut self) {
        let Some(helper) = self.title_helper.as_ref() else {
            return;
        };
        if self
            .title_started_at
            .is_some_and(|started| started.elapsed() > Duration::from_secs(30))
        {
            let generation = helper.generation;
            tracing::debug!("Codex title helper timed out");
            self.title_helper = None;
            self.title_started_at = None;
            self.title_completed_generation = generation;
        }
    }

    fn complete_title_notification(
        &mut self,
        runtime: &tokio::runtime::Runtime,
        method: &str,
        params: &Value,
    ) -> Option<ClientEvent> {
        let item = params.get("item");
        let is_agent = item
            .and_then(|item| item.get("type"))
            .and_then(Value::as_str)
            == Some("agentMessage");
        let generation = self.title_helper.as_ref().map(|helper| helper.generation);
        if method == "item/completed" && is_agent {
            let title = item
                .and_then(|item| item.get("text"))
                .and_then(Value::as_str)
                .map(sanitize_title)
                .filter(|title| !title.is_empty());
            self.title_helper = None;
            self.title_started_at = None;
            if let Some(generation) = generation {
                self.title_completed_generation = generation;
            }
            if let Some(title) = title
                && generation == Some(self.title_generation)
            {
                if let Some(thread_id) = self.thread_id.clone() {
                    let _ = self.request(
                        runtime,
                        "thread/name/set",
                        json!({"threadId": thread_id, "name": title}),
                        TURN_TIMEOUT,
                    );
                }
                return Some(ClientEvent::SessionTitleUpdated { title });
            }
        }
        if method == "turn/completed" || method == "error" {
            self.title_helper = None;
            self.title_started_at = None;
            if let Some(generation) = generation {
                self.title_completed_generation = generation;
            }
        }
        None
    }

    fn maybe_start_title(
        &mut self,
        runtime: &tokio::runtime::Runtime,
        _tx_events: &mpsc::Sender<ClientEvent>,
    ) {
        if self.title_helper.is_some() || self.title_completed_generation >= self.title_generation {
            return;
        }
        let Some(prompt) = self.title_prompt.clone() else {
            return;
        };
        let generation = self.title_generation;
        let result = (|| -> anyhow::Result<()> {
            let mut start = json!({
                "cwd": self.config.workspace_root,
                "ephemeral": true,
                "approvalPolicy": "untrusted",
                "sandbox": "read-only",
                "developerInstructions": TITLE_INSTRUCTIONS,
                "config": {"mcp_servers": {}}
            });
            if !self.model.is_empty() {
                start["model"] = json!(self.wire_model(&self.model));
            }
            let started = self.request(runtime, "thread/start", start, THREAD_TIMEOUT)?;
            let helper_id = thread_id(&started)?;
            let title_prompt = format!("用户第一条消息：{prompt}\n\n请生成这个会话的标题。");
            self.request(
                runtime,
                "turn/start",
                json!({
                    "threadId": helper_id,
                    "input": [{"type": "text", "text": title_prompt}]
                }),
                TURN_TIMEOUT,
            )?;
            self.title_helper = Some(TitleHelper {
                thread_id: helper_id,
                generation,
            });
            self.title_started_at = Some(Instant::now());
            Ok(())
        })();
        if let Err(error) = result {
            self.title_completed_generation = generation;
            tracing::debug!(%error, "Codex title helper was not started");
        }
    }

    fn track_notification(&mut self, method: &str, params: &Value) {
        if method != "item/started" && method != "item/completed" {
            return;
        }
        let Some(item) = params.get("item") else {
            return;
        };
        if item.get("type").and_then(Value::as_str) != Some("fileChange") {
            return;
        }
        let Some(item_id) = item.get("id").and_then(Value::as_str) else {
            return;
        };
        let paths = item
            .get("changes")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|change| {
                change
                    .get("path")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .collect::<Vec<_>>();
        if !paths.is_empty() {
            self.file_change_paths.insert(item_id.to_string(), paths);
        }
    }

    fn apply_thread_config(&self, params: &mut Value) {
        merge_thread_config(params, &self.thread_config);
    }

    fn start_thread(&mut self, runtime: &tokio::runtime::Runtime) -> anyhow::Result<StartedThread> {
        let model = self.wire_model(&self.config.model);
        let sandbox = sandbox_mode(&self.mode);
        let config_override = mcp_config_for(&self.config.mcp_servers);
        let mut params = json!({
            "cwd": self.config.workspace_root,
            "approvalPolicy": approval_policy(&self.mode),
            "sandbox": sandbox,
            "config": config_override,
        });
        if !model.is_empty() {
            params["model"] = json!(model);
        }
        self.apply_thread_config(&mut params);

        let (thread_id, response, replayed) = if let Some(resume_id) =
            self.config.resume_session_id.clone()
        {
            let mut resume = params.clone();
            resume["threadId"] = json!(resume_id);
            resume["excludeTurns"] = json!(!self.launch.replay_history);
            match self.request(runtime, "thread/resume", resume, THREAD_TIMEOUT) {
                Ok(response) => {
                    let replay = if self.launch.replay_history {
                        replay_turns(&response)
                    } else {
                        Vec::new()
                    };
                    (resume_id, response, replay)
                }
                Err(error) if resume_missing(&error) => {
                    let response = self.request(runtime, "thread/start", params, THREAD_TIMEOUT)?;
                    let id = thread_id(&response)?;
                    (id, response, Vec::new())
                }
                Err(error) => return Err(anyhow!("Codex thread/resume failed: {error}")),
            }
        } else {
            let response = self.request(runtime, "thread/start", params, THREAD_TIMEOUT)?;
            let id = thread_id(&response)?;
            (id, response, Vec::new())
        };
        self.thread_id = Some(thread_id.clone());
        self.active_turn = None;

        let effective_model = response
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or(&model)
            .to_string();
        let provider = response
            .get("modelProvider")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let effort = response
            .get("reasoningEffort")
            .and_then(Value::as_str)
            .map(str::to_string);
        let title = response
            .get("thread")
            .and_then(|thread| thread.get("name"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_string);
        let models = self.fetch_models(runtime);
        Ok(StartedThread {
            thread_id,
            model: effective_model,
            provider,
            effort,
            title,
            models,
            replayed,
        })
    }

    fn fetch_models(&self, runtime: &tokio::runtime::Runtime) -> Vec<Value> {
        let mut models = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..50 {
            let params = match cursor.as_deref() {
                Some(cursor) => json!({"cursor": cursor, "limit": 100}),
                None => json!({"limit": 100}),
            };
            let response = match self.request(runtime, "model/list", params, MODEL_TIMEOUT) {
                Ok(response) => response,
                Err(error) => {
                    tracing::warn!(%error, "failed to load Codex model list");
                    break;
                }
            };
            if let Some(page) = response.get("data").and_then(Value::as_array) {
                models.extend(page.iter().cloned());
            }
            cursor = response
                .get("nextCursor")
                .and_then(Value::as_str)
                .map(str::to_string);
            if cursor.is_none() {
                break;
            }
        }
        models
    }

    fn config_state(&self) -> SessionConfigState {
        let mut controls = Vec::new();
        let provider_map = model_provider_map_from_env(&self.config.agent_env);
        let mut seen_models = std::collections::HashSet::new();
        let choices = self
            .models
            .iter()
            .filter(|model| {
                !model
                    .get("hidden")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
            })
            .filter_map(|model| {
                let id = model.get("model").and_then(Value::as_str)?;
                let metadata = provider_map.get(id).or_else(|| {
                    let decoded = model_id_from_value(id);
                    provider_map.get(&decoded)
                });
                let label = metadata
                    .and_then(|metadata| metadata.get("display_name"))
                    .and_then(Value::as_str)
                    .filter(|label| !label.is_empty())
                    .or_else(|| {
                        model
                            .get("displayName")
                            .and_then(Value::as_str)
                            .filter(|label| !label.is_empty())
                    })
                    .unwrap_or(id);
                let provider_label = metadata
                    .and_then(|metadata| metadata.get("provider_label"))
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                // The catalog carries both the qualified BYOK slug and a bare
                // alias for the same upstream model. They are one model in the
                // picker, not two choices.
                let upstream = acp_core::model_codec::model_from_model_value(id).unwrap_or(id);
                if !seen_models.insert((upstream.to_string(), provider_label.to_string())) {
                    return None;
                }
                Some(SessionConfigChoice {
                    id: id.to_string(),
                    label: label.to_string(),
                    description: model
                        .get("description")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    provider: metadata
                        .and_then(|metadata| metadata.get("provider"))
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    provider_label: metadata
                        .and_then(|metadata| metadata.get("provider_label"))
                        .and_then(Value::as_str)
                        .map(str::to_string),
                })
            })
            .collect::<Vec<_>>();
        if !self.model.is_empty() {
            let label = choices
                .iter()
                .find(|choice| choice.id == self.model)
                .map(|choice| choice.label.clone())
                .unwrap_or_else(|| self.model.clone());
            controls.push(SessionConfigControl {
                id: "model".into(),
                label: "Model".into(),
                description: None,
                category: SessionConfigCategory::Model,
                source: SessionConfigSource::SessionModel,
                current_value_id: self.model.clone(),
                current_value_label: label,
                choices,
                enabled: true,
            });
        }
        if let Some(current_effort) = self.effort.as_deref() {
            let effort_choices = self
                .models
                .iter()
                .find(|model| {
                    model.get("model").and_then(Value::as_str) == Some(self.model.as_str())
                })
                .and_then(|model| model.get("supportedReasoningEfforts"))
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|effort| {
                    let id = effort.get("reasoningEffort").and_then(Value::as_str)?;
                    let description = effort
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    Some(choice(id, &effort_label(id), description))
                })
                .collect::<Vec<_>>();
            if !effort_choices.is_empty() {
                let label = effort_choices
                    .iter()
                    .find(|choice| choice.id == current_effort)
                    .map(|choice| choice.label.clone())
                    .unwrap_or_else(|| effort_label(current_effort));
                controls.push(SessionConfigControl {
                    id: "reasoning_effort".into(),
                    label: "Reasoning effort".into(),
                    description: None,
                    category: SessionConfigCategory::ThoughtLevel,
                    source: SessionConfigSource::ConfigOption,
                    current_value_id: current_effort.to_string(),
                    current_value_label: label,
                    choices: effort_choices,
                    enabled: true,
                });
            }
        }
        controls.push(SessionConfigControl {
            id: "mode".into(),
            label: "Mode".into(),
            description: None,
            category: SessionConfigCategory::Mode,
            source: SessionConfigSource::LocalMode,
            current_value_id: self.mode.clone(),
            current_value_label: self.mode.clone(),
            choices: vec![
                choice("Plan", "Plan", "Read-only investigation"),
                choice("Build", "Build", "Edit the workspace with approvals"),
                choice(
                    "full-access",
                    "Full access",
                    "Run without sandbox restrictions",
                ),
            ],
            enabled: true,
        });
        SessionConfigState {
            hydrated: true,
            controls,
        }
    }

    fn handle_command(
        &mut self,
        runtime: &tokio::runtime::Runtime,
        command: RuntimeCommand,
        tx_events: &mpsc::Sender<ClientEvent>,
    ) -> anyhow::Result<bool> {
        match command {
            RuntimeCommand::SendPrompt {
                prompt,
                accepted_tx,
            } => {
                let result = if let Some(slash) = slash_command(&prompt) {
                    self.send_slash_command(runtime, slash, tx_events)
                } else {
                    self.send_prompt(runtime, prompt)
                };
                let failed = result.as_ref().err().map(ToString::to_string);
                if let Some(accepted_tx) = accepted_tx {
                    let _ = accepted_tx.send(result);
                }
                if let Some(reason) = failed {
                    let _ = tx_events.send(ClientEvent::TurnFinished {
                        stop_reason: "failed".into(),
                        detail: Some(reason),
                    });
                }
            }
            RuntimeCommand::SetMode { mode_id, reply_tx } => {
                let previous = self.mode.clone();
                self.mode = mode_id.clone();
                let _ = self.broker.set_mode(&mode_id);
                let result = self.update_thread_settings(runtime);
                if let Err(error) = result {
                    self.mode = previous;
                    let _ = self.broker.set_mode(&self.mode);
                    let _ = reply_tx.send(Err(anyhow!(error)));
                } else {
                    let _ = reply_tx.send(Ok(vec![ClientEvent::SessionConfigUpdated {
                        state: self.config_state(),
                    }]));
                }
            }
            RuntimeCommand::SetModel {
                model_id,
                provider,
                reply_tx,
            } => {
                let previous = self.model.clone();
                let requested = self.requested_provider(provider.as_deref(), &model_id);
                self.model = model_id_from_value(&model_id);
                let result = if self.provider_requires_reconnect(&requested) {
                    self.reconnect_for_provider(runtime, &requested)
                } else {
                    self.update_thread_settings(runtime)
                };
                if let Err(error) = result {
                    self.model = previous;
                    let _ = reply_tx.send(Err(anyhow!(error)));
                } else {
                    let _ = reply_tx.send(Ok(vec![ClientEvent::SessionConfigUpdated {
                        state: self.config_state(),
                    }]));
                }
            }
            RuntimeCommand::SetConfigOption {
                config_id,
                value_id,
                provider,
                reply_tx,
            } => {
                let previous_model = self.model.clone();
                let previous_effort = self.effort.clone();
                let previous_mode = self.mode.clone();
                let requested = self.requested_provider(provider.as_deref(), &value_id);
                if config_id == "model" {
                    self.model = model_id_from_value(&value_id);
                } else if config_id.contains("reason") || config_id == "effort" {
                    self.effort =
                        (!value_id.trim().is_empty()).then(|| value_id.trim().to_ascii_lowercase());
                } else if config_id == "mode" {
                    self.mode = value_id.clone();
                    let _ = self.broker.set_mode(&value_id);
                }
                let result = if self.provider_requires_reconnect(&requested) {
                    self.reconnect_for_provider(runtime, &requested)
                } else {
                    self.update_thread_settings(runtime)
                };
                if let Err(error) = result {
                    self.model = previous_model;
                    self.effort = previous_effort;
                    self.mode = previous_mode;
                    if let Some(reply_tx) = reply_tx {
                        let _ = reply_tx.send(Err(anyhow!(error)));
                    }
                } else if let Some(reply_tx) = reply_tx {
                    let _ = reply_tx.send(Ok(vec![ClientEvent::SessionConfigUpdated {
                        state: self.config_state(),
                    }]));
                }
            }
            RuntimeCommand::CancelPrompt { reply_tx } => {
                let result = self.interrupt_active(runtime);
                if let Some(reply_tx) = reply_tx {
                    let _ = reply_tx.send(result.map(|_| ()));
                }
            }
            RuntimeCommand::StopTool {
                tool_call_id,
                reply_tx,
            } => {
                let events = match self.interrupt_active(runtime) {
                    Ok(()) => vec![ClientEvent::ToolStopped {
                        id: tool_call_id,
                        outcome: "Turn interrupted".into(),
                    }],
                    Err(error) => {
                        tracing::warn!(%error, "failed to stop Codex tool via turn interrupt");
                        Vec::new()
                    }
                };
                let _ = reply_tx.send(Ok(events));
            }
            RuntimeCommand::ForceCompact { reply_tx } => {
                let thread_id = self
                    .thread_id
                    .clone()
                    .ok_or_else(|| anyhow!("Codex thread is not initialized"))?;
                let result = self
                    .request(
                        runtime,
                        "thread/compact/start",
                        json!({ "threadId": thread_id }),
                        TURN_TIMEOUT,
                    )
                    .map(|_| ());
                let _ = reply_tx.send(result.map_err(|error| anyhow!(error)));
            }
            RuntimeCommand::ForkSession {
                at_user_turn,
                user_message_text,
                user_message_occurrence,
                reply_tx,
            } => {
                let result = self.fork_session(
                    runtime,
                    at_user_turn,
                    user_message_text.as_deref(),
                    user_message_occurrence,
                );
                let _ = reply_tx.send(result);
            }
            RuntimeCommand::ResolveCodeBuddyInterruption { reply_tx, .. } => {
                let _ = reply_tx.send(Ok(()));
            }
            RuntimeCommand::ResolveHarnessApproval { reply_tx, .. } => {
                let _ = reply_tx.send(Err(anyhow!("not a DeepSeek Harness session")));
            }
            RuntimeCommand::Shutdown => return Ok(false),
        }
        Ok(true)
    }

    fn send_slash_command(
        &mut self,
        runtime: &tokio::runtime::Runtime,
        (name, args): (String, String),
        tx_events: &mpsc::Sender<ClientEvent>,
    ) -> anyhow::Result<()> {
        let thread_id = self
            .thread_id
            .clone()
            .ok_or_else(|| anyhow!("Codex thread is not initialized"))?;
        match name.as_str() {
            "compact" => {
                self.request(
                    runtime,
                    "thread/compact/start",
                    json!({"threadId": thread_id}),
                    THREAD_TIMEOUT,
                )
                .map_err(|error| anyhow!("Codex compact failed: {error}"))?;
                let _ = tx_events.send(ClientEvent::TurnFinished {
                    stop_reason: "end_turn".into(),
                    detail: None,
                });
                Ok(())
            }
            "review" | "review-branch" | "review-commit" => {
                let target = match name.as_str() {
                    "review-branch" => {
                        let branch = args.trim();
                        if branch.is_empty() {
                            return Err(anyhow!("usage: /review-branch <branch>"));
                        }
                        json!({"type": "baseBranch", "branch": branch})
                    }
                    "review-commit" => {
                        let sha = args.trim();
                        if sha.is_empty() {
                            return Err(anyhow!("usage: /review-commit <sha>"));
                        }
                        json!({"type": "commit", "sha": sha, "title": null})
                    }
                    _ => json!({
                        "type": "custom",
                        "instructions": if args.trim().is_empty() {
                            "Review my current changes and find issues".to_string()
                        } else {
                            args.trim().to_string()
                        }
                    }),
                };
                let response = self
                    .request(
                        runtime,
                        "review/start",
                        json!({"threadId": thread_id, "target": target, "delivery": "inline"}),
                        THREAD_TIMEOUT,
                    )
                    .map_err(|error| anyhow!("Codex review failed: {error}"))?;
                self.active_turn = response
                    .get("turn")
                    .and_then(|turn| turn.get("id"))
                    .and_then(Value::as_str)
                    .map(str::to_string);
                Ok(())
            }
            "logout" => {
                self.request(runtime, "account/logout", json!({}), TURN_TIMEOUT)
                    .map_err(|error| anyhow!("Codex logout failed: {error}"))?;
                let _ = tx_events.send(ClientEvent::TurnFinished {
                    stop_reason: "end_turn".into(),
                    detail: None,
                });
                Ok(())
            }
            "init" => {
                let prompt = format!(
                    "Create an AGENTS.md file with instructions for Codex.\n{}",
                    args
                );
                self.send_prompt(
                    runtime,
                    vec![workspace_model::UserPromptContent::text(prompt)],
                )
            }
            _ => self.send_prompt(
                runtime,
                vec![workspace_model::UserPromptContent::text(format!(
                    "/{name}{}{}",
                    if args.is_empty() { "" } else { " " },
                    args
                ))],
            ),
        }
    }

    fn send_prompt(
        &mut self,
        runtime: &tokio::runtime::Runtime,
        prompt: Vec<workspace_model::UserPromptContent>,
    ) -> anyhow::Result<()> {
        let thread_id = self
            .thread_id
            .clone()
            .ok_or_else(|| anyhow!("Codex thread is not initialized"))?;
        if let Some(text) = prompt.iter().find_map(|content| match content {
            workspace_model::UserPromptContent::Text { text } => {
                let text = text.trim();
                (!text.is_empty()).then(|| text.chars().take(4_000).collect::<String>())
            }
            _ => None,
        }) {
            self.title_generation = self.title_generation.saturating_add(1);
            self.title_prompt = Some(text);
        }
        let input = prompt_to_user_input(prompt, &self.config.workspace_root)?;
        if input.is_empty() {
            return Err(anyhow!("prompt contains no supported content"));
        }
        if let Some(active_turn) = self.active_turn.clone() {
            self.request(
                runtime,
                "turn/steer",
                json!({
                    "threadId": thread_id,
                    "expectedTurnId": active_turn,
                    "input": input,
                }),
                TURN_TIMEOUT,
            )
            .map_err(|error| anyhow!("Codex turn/steer failed: {error}"))?;
            return Ok(());
        }

        let mut params = json!({
            "threadId": thread_id,
            "input": input,
            // Per-turn overrides are authoritative even if
            // thread/settings/update rejected/ignored the mode change.
            "approvalPolicy": approval_policy(&self.mode),
            "sandboxPolicy": sandbox_policy(&self.mode, &self.config.workspace_root),
        });
        if !self.model.is_empty() {
            params["model"] = json!(self.wire_model(&self.model));
        }
        if let Some(effort) = self.effort.as_deref() {
            params["effort"] = json!(effort);
        }
        self.turn_started_at = Some(Instant::now());
        self.first_output_at = None;
        self.turn_usage_timed = false;
        let response = self
            .request(runtime, "turn/start", params, TURN_TIMEOUT)
            .map_err(|error| anyhow!("Codex turn/start failed: {error}"))?;
        self.active_turn = response
            .get("turn")
            .and_then(|turn| turn.get("id"))
            .and_then(Value::as_str)
            .map(str::to_string);
        if self.active_turn.is_none() {
            return Err(anyhow!("Codex turn/start returned no turn id"));
        }
        Ok(())
    }

    fn fork_session(
        &mut self,
        runtime: &tokio::runtime::Runtime,
        at_user_turn: u64,
        user_message_text: Option<&str>,
        user_message_occurrence: u64,
    ) -> anyhow::Result<String> {
        let thread_id = self
            .thread_id
            .clone()
            .ok_or_else(|| anyhow!("Codex thread is not initialized"))?;
        let read = self.request(
            runtime,
            "thread/read",
            json!({"threadId": thread_id, "includeTurns": true}),
            THREAD_TIMEOUT,
        )?;
        let turns = read
            .get("thread")
            .and_then(|thread| thread.get("turns"))
            .and_then(Value::as_array)
            .ok_or_else(|| anyhow!("Codex thread/read returned no turns"))?;
        let last_turn_id = resolve_fork_turn(
            turns,
            at_user_turn,
            user_message_text,
            user_message_occurrence,
        )?;
        let mut params = json!({
            "threadId": thread_id,
            "lastTurnId": last_turn_id,
            "cwd": self.config.workspace_root,
            "approvalPolicy": approval_policy(&self.mode),
            "sandbox": sandbox_mode(&self.mode),
            "config": mcp_config_for(&self.config.mcp_servers),
            "ephemeral": false,
        });
        if !self.model.is_empty() {
            params["model"] = json!(self.wire_model(&self.model));
        }
        self.apply_thread_config(&mut params);
        let response = self.request(runtime, "thread/fork", params, THREAD_TIMEOUT)?;
        thread_id_from_response(&response)
            .ok_or_else(|| anyhow!("Codex thread/fork returned no child thread id"))
    }

    fn interrupt_active(&mut self, runtime: &tokio::runtime::Runtime) -> anyhow::Result<()> {
        let (Some(thread_id), Some(turn_id)) = (self.thread_id.clone(), self.active_turn.clone())
        else {
            return Ok(());
        };
        self.request(
            runtime,
            "turn/interrupt",
            json!({ "threadId": thread_id, "turnId": turn_id }),
            TURN_TIMEOUT,
        )
        .map(|_| ())
        .map_err(|error| anyhow!("Codex turn/interrupt failed: {error}"))
    }

    fn requested_provider(&self, provider: Option<&str>, value: &str) -> RequestedProvider {
        let provider_map = model_provider_map_from_env(&self.config.agent_env);
        requested_provider(provider, value, &provider_map)
    }

    fn wire_model(&self, value: &str) -> String {
        let provider_map = model_provider_map_from_env(&self.config.agent_env);
        wire_model(value, &provider_map, &self.config.agent_env)
    }

    fn full_access(&self) -> bool {
        self.broker.is_full_access() || sandbox_mode(&self.mode) == "danger-full-access"
    }

    fn provider_requires_reconnect(&self, requested: &RequestedProvider) -> bool {
        provider_requires_reconnect(&self.runtime_provider, requested)
    }

    fn spawn_current_process(&self) -> anyhow::Result<CodexProcess> {
        if let Some(remote) = self.config.remote_ssh.as_ref() {
            CodexProcess::spawn_remote(
                remote,
                &self.launch.binary_path,
                &self.config.agent_env,
                &self.launch.extra_args,
                self.shutdown_signal.clone(),
            )
        } else {
            let mut process = CodexProcess::spawn(
                Path::new(&self.launch.binary_path),
                &self.config.workspace_root,
                &self.config.agent_env,
                &self.launch.extra_args,
                self.shutdown_signal.clone(),
            )?;
            process.verify_version(&self.launch.expected_version)?;
            Ok(process)
        }
    }

    fn reconnect_for_provider(
        &mut self,
        runtime: &tokio::runtime::Runtime,
        requested: &RequestedProvider,
    ) -> anyhow::Result<()> {
        if self.active_turn.is_some() {
            return Err(anyhow!(
                "cannot change Codex runtime provider while a turn is active"
            ));
        }
        let old_provider = self.runtime_provider.clone();
        let old_model = self.model.clone();
        let provider_arg = match requested {
            RequestedProvider::Explicit(provider) => Some(provider.as_str()),
            RequestedProvider::Default => None,
            RequestedProvider::Unchanged => None,
        };

        self.process.shutdown();
        let replacement = self.spawn_current_process()?;
        initialize(runtime, &replacement)?;
        self.process = replacement;
        match self.resume_with_provider(runtime, provider_arg) {
            Ok(()) => Ok(()),
            Err(error) => {
                self.process.shutdown();
                self.model = old_model;
                self.runtime_provider = old_provider.clone();
                let rollback = self.spawn_current_process()?;
                initialize(runtime, &rollback)?;
                self.process = rollback;
                let old_arg = (!old_provider.is_empty()).then_some(old_provider.as_str());
                let _ = self.resume_with_provider(runtime, old_arg);
                Err(error)
            }
        }
    }

    fn resume_with_provider(
        &mut self,
        runtime: &tokio::runtime::Runtime,
        provider: Option<&str>,
    ) -> anyhow::Result<()> {
        let existing_thread_id = self
            .thread_id
            .clone()
            .ok_or_else(|| anyhow!("Codex thread is not initialized"))?;
        let mut params = json!({
            "threadId": existing_thread_id,
            "excludeTurns": true,
            "cwd": self.config.workspace_root,
            "approvalPolicy": approval_policy(&self.mode),
            "sandbox": sandbox_mode(&self.mode),
            "config": mcp_config_for(&self.config.mcp_servers),
        });
        if !self.model.is_empty() {
            params["model"] = json!(self.wire_model(&self.model));
        }
        if let Some(provider) = provider {
            params["modelProvider"] = json!(provider);
        }
        self.apply_thread_config(&mut params);
        let response = match self.request(runtime, "thread/resume", params.clone(), THREAD_TIMEOUT)
        {
            Ok(response) => response,
            Err(error) if resume_missing(&error) => {
                // A thread with no turns has no rollout to resume. Switching
                // its provider starts a fresh thread under the new provider;
                // there is no transcript to lose.
                let mut start = params;
                if let Some(object) = start.as_object_mut() {
                    object.remove("threadId");
                    object.remove("excludeTurns");
                }
                let codex_home = self
                    .config
                    .agent_env
                    .iter()
                    .find(|(name, _)| name == "CODEX_HOME")
                    .map(|(_, value)| value.as_str())
                    .unwrap_or("<unset>");
                let response = self
                    .request(runtime, "thread/start", start, THREAD_TIMEOUT)
                    .map_err(|error| {
                        anyhow!(
                            "Codex provider reconnect start failed: {error} (CODEX_HOME={codex_home})"
                        )
                    })?;
                if let Ok(thread_id) = thread_id(&response) {
                    self.thread_id = Some(thread_id);
                }
                response
            }
            Err(error) => {
                return Err(anyhow!("Codex provider reconnect failed: {error}"));
            }
        };
        let effective_provider = response
            .get("modelProvider")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if let Some(expected) = provider
            && effective_provider != expected
        {
            return Err(anyhow!(
                "Codex provider reconnect requested {expected}, server reported {effective_provider}"
            ));
        }
        self.runtime_provider = effective_provider.to_string();
        if let Some(model) = response.get("model").and_then(Value::as_str)
            && !model.is_empty()
        {
            self.model = model.to_string();
        }
        Ok(())
    }

    fn update_thread_settings(&self, runtime: &tokio::runtime::Runtime) -> anyhow::Result<()> {
        let Some(thread_id) = self.thread_id.as_ref() else {
            return Ok(());
        };
        let mut params = json!({
            "threadId": thread_id,
            "approvalPolicy": approval_policy(&self.mode),
            "sandboxPolicy": sandbox_policy(&self.mode, &self.config.workspace_root),
        });
        if !self.model.is_empty() {
            params["model"] = json!(self.wire_model(&self.model));
        }
        if let Some(effort) = self.effort.as_deref() {
            params["effort"] = json!(effort);
        }
        self.request(runtime, "thread/settings/update", params, TURN_TIMEOUT)
            .map(|_| ())
            .map_err(|error| anyhow!("Codex thread settings update failed: {error}"))
    }

    fn request(
        &self,
        runtime: &tokio::runtime::Runtime,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, RpcFailure> {
        runtime.block_on(
            self.process
                .rpc()
                .request(method, params, RequestOptions::new(timeout)),
        )
    }

    fn handle_server_request(
        &self,
        request: &ServerRequest,
        tx_events: &mpsc::Sender<ClientEvent>,
    ) {
        match request.method.as_str() {
            "item/commandExecution/requestApproval" => {
                if self.full_access() {
                    // Full access is an explicit user grant. Even if Codex
                    // still asks (execpolicy amendment, outside-workspace
                    // command), auto-accept instead of showing a prompt.
                    self.respond_decision(request, "accept");
                } else {
                    let command = request
                        .params
                        .get("command")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    let raw_input = json!({ "command": command });
                    let view = acp_core::runtime::PermissionRequestView {
                        tool_kind: Some("execute"),
                        title: command,
                        raw_input: Some(&raw_input),
                        paths: &[],
                    };
                    match acp_core::runtime::evaluate_permission_view(
                        &self.mode,
                        &self.config.workspace_root,
                        &view,
                    ) {
                        acp_core::runtime::ShellPolicyDecision::Allow => {
                            self.respond_decision(request, "accept");
                        }
                        acp_core::runtime::ShellPolicyDecision::GuideApplyPatch => {
                            self.respond_decision(request, "decline");
                            let guidance =
                                acp_core::runtime::apply_patch_retry_guidance().to_string();
                            let _ = tx_events.send(ClientEvent::MessageChunk {
                                role: MessageRole::System,
                                content: guidance.clone(),
                            });
                            self.steer_guidance(guidance);
                        }
                        acp_core::runtime::ShellPolicyDecision::Ask => {
                            self.approval_request(request, tx_events, "shell", "command execution");
                        }
                    }
                }
            }
            "item/fileChange/requestApproval" => {
                if self.full_access() {
                    self.respond_decision(request, "accept");
                } else {
                    let paths = request
                        .params
                        .get("itemId")
                        .and_then(Value::as_str)
                        .and_then(|item_id| self.file_change_paths.get(item_id))
                        .cloned()
                        .unwrap_or_default();
                    let view = acp_core::runtime::PermissionRequestView {
                        tool_kind: Some("edit"),
                        title: "file change",
                        raw_input: None,
                        paths: &paths,
                    };
                    if matches!(
                        acp_core::runtime::evaluate_permission_view(
                            &self.mode,
                            &self.config.workspace_root,
                            &view,
                        ),
                        acp_core::runtime::ShellPolicyDecision::Allow
                    ) {
                        self.respond_decision(request, "accept");
                    } else {
                        self.approval_request(request, tx_events, "apply_patch", "file change");
                    }
                }
            }
            "item/permissions/requestApproval" => {
                if self.full_access() {
                    let _ = self
                        .process
                        .rpc()
                        .respond_result(request.id.clone(), json!({}));
                } else {
                    self.permissions_request(request, tx_events);
                }
            }
            "item/tool/requestUserInput" => {
                self.user_input_request(request, tx_events);
            }
            "mcpServer/elicitation/request" => {
                if let Err(error) = self.process.rpc().respond_result(
                    request.id.clone(),
                    json!({"action": "cancel", "content": null, "_meta": null}),
                ) {
                    tracing::warn!(%error, "failed to cancel Codex MCP elicitation");
                }
            }
            other => {
                tracing::warn!(
                    method = %other,
                    request_id = %request.id,
                    params = %redact_payload(&request.params),
                    "unsupported Codex server request"
                );
                let _ = self
                    .process
                    .rpc()
                    .method_not_found(request.id.clone(), other);
            }
        }
    }

    fn respond_decision(&self, request: &ServerRequest, decision: &str) {
        if let Err(error) = self
            .process
            .rpc()
            .respond_result(request.id.clone(), json!({ "decision": decision }))
        {
            tracing::warn!(%error, "failed to answer Codex policy approval");
        }
    }

    fn steer_guidance(&self, guidance: String) {
        let (Some(thread_id), Some(turn_id)) = (self.thread_id.clone(), self.active_turn.clone())
        else {
            return;
        };
        let rpc = self.process.rpc().clone();
        std::thread::spawn(move || {
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            let _ = runtime.block_on(rpc.request(
                "turn/steer",
                json!({
                    "threadId": thread_id,
                    "expectedTurnId": turn_id,
                    "input": [{"type": "text", "text": guidance}]
                }),
                RequestOptions::new(TURN_TIMEOUT),
            ));
        });
    }

    fn permissions_request(&self, request: &ServerRequest, tx_events: &mpsc::Sender<ClientEvent>) {
        let item_id = request
            .params
            .get("itemId")
            .and_then(Value::as_str)
            .unwrap_or("codex-permissions")
            .to_string();
        let options = vec![
            PermissionOption {
                id: "accept".into(),
                label: "Allow once".into(),
                kind: "AllowOnce".into(),
            },
            PermissionOption {
                id: "decline".into(),
                label: "Reject".into(),
                kind: "RejectOnce".into(),
            },
        ];
        let details = serde_json::to_string_pretty(&request.params).unwrap_or_default();
        let _ = tx_events.send(ClientEvent::ToolPermissionRequest {
            id: item_id.clone(),
            name: "additional permissions".into(),
            options,
            details: Some(details),
            input: None,
        });
        let Ok(resolutions) = self.broker.register(item_id.clone()) else {
            self.respond_decision(request, "cancel");
            return;
        };
        let approval_key = request.id.to_string();
        if let Ok(mut pending) = self.pending_approvals.lock() {
            pending.insert(
                approval_key.clone(),
                PendingApproval::from_request(request, item_id.clone(), "permissions"),
            );
        }
        let pending_approvals = self.pending_approvals.clone();
        let rpc = self.process.rpc().clone();
        let request_id = request.id.clone();
        let requested = request
            .params
            .get("permissions")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let tx_events = tx_events.clone();
        std::thread::spawn(move || {
            let resolution = resolutions.recv().unwrap_or_default();
            let allowed = matches!(
                resolution.option_id.as_deref(),
                Some("accept" | "allow" | "allowOnce")
            );
            let response = if allowed {
                json!({"permissions": requested, "scope": "turn"})
            } else {
                json!({"permissions": {}, "scope": "turn"})
            };
            if let Ok(mut pending) = pending_approvals.lock() {
                pending.remove(&approval_key);
            }
            if let Err(error) = rpc.respond_result(request_id, response) {
                tracing::warn!(%error, "failed to answer Codex permissions request");
            }
            let _ = tx_events.send(ClientEvent::ToolPermissionResolved {
                id: item_id,
                outcome: if allowed { "accept" } else { "decline" }.into(),
            });
        });
    }

    fn user_input_request(&self, request: &ServerRequest, tx_events: &mpsc::Sender<ClientEvent>) {
        let item_id = request
            .params
            .get("itemId")
            .and_then(Value::as_str)
            .unwrap_or("codex-user-input")
            .to_string();
        let questions = request
            .params
            .get("questions")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|question| {
                let id = question.get("id").and_then(Value::as_str)?;
                let options = question
                    .get("options")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|option| {
                        Some(workspace_model::PermissionInputOption {
                            label: option.get("label").and_then(Value::as_str)?.to_string(),
                            description: option
                                .get("description")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string(),
                        })
                    })
                    .collect();
                Some(workspace_model::PermissionInputQuestion {
                    id: id.to_string(),
                    header: question
                        .get("header")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    question: question
                        .get("question")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    is_other: question
                        .get("isOther")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    is_secret: question
                        .get("isSecret")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    multi_select: false,
                    options,
                })
            })
            .collect::<Vec<_>>();
        let input = workspace_model::PermissionInputRequest { questions };
        let _ = tx_events.send(ClientEvent::ToolPermissionRequest {
            id: item_id.clone(),
            name: "question".into(),
            options: Vec::new(),
            details: None,
            input: Some(input),
        });
        let Ok(resolutions) = self.broker.register(item_id.clone()) else {
            if let Err(error) = self
                .process
                .rpc()
                .respond_result(request.id.clone(), json!({ "answers": {} }))
            {
                tracing::warn!(%error, "failed to cancel Codex user input request");
            }
            return;
        };
        let approval_key = request.id.to_string();
        if let Ok(mut pending) = self.pending_approvals.lock() {
            pending.insert(
                approval_key.clone(),
                PendingApproval::from_request(request, item_id.clone(), "user_input"),
            );
        }
        let pending_approvals = self.pending_approvals.clone();
        let rpc = self.process.rpc().clone();
        let request_id = request.id.clone();
        let tx_events = tx_events.clone();
        std::thread::spawn(move || {
            let resolution = resolutions.recv().unwrap_or_default();
            if let Ok(mut pending) = pending_approvals.lock() {
                pending.remove(&approval_key);
            }
            let answers = resolution
                .input_response
                .map(|response| {
                    response
                        .answers
                        .into_iter()
                        .map(|(id, values)| (id, json!({ "answers": values })))
                        .collect::<serde_json::Map<_, _>>()
                })
                .unwrap_or_default();
            if let Err(error) = rpc.respond_result(request_id, json!({ "answers": answers })) {
                tracing::warn!(%error, "failed to answer Codex user input request");
            }
            let _ = tx_events.send(ClientEvent::ToolPermissionResolved {
                id: item_id,
                outcome: "answered".into(),
            });
        });
    }

    fn approval_request(
        &self,
        request: &ServerRequest,
        tx_events: &mpsc::Sender<ClientEvent>,
        name: &str,
        fallback_summary: &str,
    ) {
        let item_id = request
            .params
            .get("itemId")
            .and_then(Value::as_str)
            .unwrap_or("codex-approval")
            .to_string();
        let approval_id = request
            .params
            .get("approvalId")
            .and_then(Value::as_str)
            .filter(|approval| *approval != item_id)
            .map(str::to_string);
        let permission_id = approval_id
            .as_ref()
            .map(|approval| format!("{item_id}:approval:{approval}"))
            .unwrap_or_else(|| item_id.clone());
        let options = vec![
            PermissionOption {
                id: "accept".into(),
                label: "Allow once".into(),
                kind: "AllowOnce".into(),
            },
            PermissionOption {
                id: "acceptForSession".into(),
                label: "Allow for session".into(),
                kind: "AllowAlways".into(),
            },
            PermissionOption {
                id: "decline".into(),
                label: "Reject".into(),
                kind: "RejectOnce".into(),
            },
        ];
        let details = serde_json::to_string_pretty(&request.params).unwrap_or_default();
        let _ = fallback_summary;
        let _ = tx_events.send(ClientEvent::ToolPermissionRequest {
            id: permission_id.clone(),
            name: name.into(),
            options,
            details: Some(details),
            input: None,
        });
        let Ok(resolutions) = self.broker.register(permission_id.clone()) else {
            let _ = self
                .process
                .rpc()
                .respond_result(request.id.clone(), json!({"decision": "cancel"}));
            return;
        };
        let approval_key = request.id.to_string();
        if let Ok(mut pending) = self.pending_approvals.lock() {
            pending.insert(
                approval_key.clone(),
                PendingApproval::from_request(request, permission_id.clone(), "command_or_file"),
            );
        }
        let pending_approvals = self.pending_approvals.clone();
        let rpc = self.process.rpc().clone();
        let request_id = request.id.clone();
        let tx_events = tx_events.clone();
        let method = request.method.clone();
        std::thread::spawn(move || {
            let resolution = resolutions.recv().unwrap_or_default();
            let decision = native_approval_decision(resolution.option_id.as_deref());
            let response = if method == "item/permissions/requestApproval" {
                json!({})
            } else {
                json!({ "decision": decision })
            };
            if let Ok(mut pending) = pending_approvals.lock() {
                pending.remove(&approval_key);
            }
            if let Err(error) = rpc.respond_result(request_id, response) {
                tracing::warn!(%error, "failed to answer Codex approval request");
            }
            let _ = tx_events.send(ClientEvent::ToolPermissionResolved {
                id: permission_id,
                outcome: decision.to_string(),
            });
        });
    }

    fn shutdown(&mut self) {
        self.process.shutdown();
    }
}

fn replay_turns(response: &Value) -> Vec<ClientEvent> {
    let Some(turns) = response
        .get("thread")
        .and_then(|thread| thread.get("turns"))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    let mut mapper = EventMapper::new(MapperMode::Replay);
    let mut events = Vec::new();
    for turn in turns {
        let turn_id = turn.get("id").and_then(Value::as_str).unwrap_or_default();
        if let Some(items) = turn.get("items").and_then(Value::as_array) {
            for item in items {
                events.extend(mapper.map(
                    "item/completed",
                    &json!({
                        "threadId": "",
                        "turnId": turn_id,
                        "completedAtMs": 0,
                        "item": item
                    }),
                ));
            }
        }
        events.extend(mapper.map("turn/completed", &json!({ "threadId": "", "turn": turn })));
    }
    events
}

fn thread_id(response: &Value) -> anyhow::Result<String> {
    thread_id_from_response(response)
        .ok_or_else(|| anyhow!("Codex thread response did not include thread.id"))
}

fn thread_id_from_response(response: &Value) -> Option<String> {
    response
        .get("thread")
        .and_then(|thread| thread.get("id"))
        .and_then(Value::as_str)
        .map(str::to_string)
}

fn resolve_fork_turn(
    turns: &[Value],
    at_user_turn: u64,
    user_message_text: Option<&str>,
    user_message_occurrence: u64,
) -> anyhow::Result<String> {
    let candidates = turns
        .iter()
        .filter_map(|turn| {
            let id = turn.get("id").and_then(Value::as_str)?;
            let user_text = turn_user_text(turn);
            Some((id, user_text))
        })
        .collect::<Vec<_>>();
    let anchor = user_message_text
        .map(str::trim)
        .filter(|text| !text.is_empty());
    let selected = if let Some(anchor) = anchor {
        candidates
            .iter()
            .filter(|(_, text)| text.contains(anchor))
            .nth(user_message_occurrence.saturating_sub(1) as usize)
            .map(|(id, _)| *id)
    } else {
        candidates
            .get(at_user_turn.saturating_sub(1) as usize)
            .map(|(id, _)| *id)
    };
    selected
        .map(str::to_string)
        .ok_or_else(|| anyhow!("could not resolve the selected Codex fork turn"))
}

fn turn_user_text(turn: &Value) -> String {
    turn.get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|item| item.get("type").and_then(Value::as_str) == Some("userMessage"))
        .flat_map(|item| {
            item.get("content")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
        })
        .filter_map(|input| input.get("text").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("\n")
}

fn resume_missing(error: &RpcFailure) -> bool {
    match error {
        RpcFailure::Server(error) => {
            let message = error.message.to_ascii_lowercase();
            message.contains("not found")
                || message.contains("no rollout")
                || message.contains("does not exist")
        }
        _ => false,
    }
}

fn sandbox_mode(mode: &str) -> &'static str {
    // The UI label is "Full access"; normalize spaces/underscores as well as
    // case so it reaches the same mode as the canonical "full-access".
    let normalized = mode.trim().to_ascii_lowercase().replace([' ', '_'], "-");
    match normalized.as_str() {
        "plan" | "readonly" | "read-only" => "read-only",
        "full-access" | "fullaccess" | "danger-full-access" => "danger-full-access",
        _ => "workspace-write",
    }
}

fn approval_policy(mode: &str) -> &'static str {
    match sandbox_mode(mode) {
        // Full access means the user already granted the sandbox exemption;
        // asking for per-command approval contradicts that choice.
        "danger-full-access" => "never",
        _ => "untrusted",
    }
}

fn sandbox_policy(mode: &str, workspace_root: &str) -> Value {
    match sandbox_mode(mode) {
        "read-only" => json!({"type": "readOnly", "networkAccess": false}),
        "danger-full-access" => json!({"type": "dangerFullAccess"}),
        _ => json!({
            "type": "workspaceWrite",
            "writableRoots": [workspace_root],
            "networkAccess": true,
            "excludeTmpdirEnvVar": false,
            "excludeSlashTmp": false
        }),
    }
}

fn mcp_config_for(servers: &[acp_core::McpServerSpec]) -> Value {
    let mut configured = serde_json::Map::new();
    for server in servers {
        let name = server.name().to_string();
        let value = match server {
            acp_core::McpServerSpec::Http { url, headers, .. }
            | acp_core::McpServerSpec::Sse { url, headers, .. } => {
                let headers = headers
                    .iter()
                    .map(|header| (header.name.clone(), Value::String(header.value.clone())))
                    .collect::<serde_json::Map<_, _>>();
                json!({
                    "url": url,
                    "http_headers": headers,
                    "required": required_mcp(&name),
                    "enabled": true
                })
            }
            acp_core::McpServerSpec::Stdio {
                command, args, env, ..
            } => {
                let env = env
                    .iter()
                    .map(|env| (env.name.clone(), Value::String(env.value.clone())))
                    .collect::<serde_json::Map<_, _>>();
                json!({
                    "command": command.display().to_string(),
                    "args": args,
                    "env": env,
                    "required": required_mcp(&name),
                    "enabled": true
                })
            }
        };
        configured.insert(name, value);
    }
    json!({ "mcp_servers": configured })
}

fn required_mcp(name: &str) -> bool {
    matches!(name, "kodex-web-tools" | "kodex-browser")
}

fn completed_turn_matches_active(params: &Value, active_turn: Option<&str>) -> bool {
    // If the bridge lost track of the active turn there is nothing a later
    // turn could be confused with; accepting the completion clears the UI
    // instead of leaving it running forever. With an active turn, strict id
    // matching still rejects late completions from an older turn.
    match active_turn {
        None => true,
        Some(active) => {
            params
                .get("turn")
                .and_then(|turn| turn.get("id"))
                .and_then(Value::as_str)
                == Some(active)
        }
    }
}

fn native_approval_decision(option_id: Option<&str>) -> &'static str {
    match option_id.unwrap_or("cancel") {
        "accept" | "allow" | "allow_once" | "allowOnce" => "accept",
        "acceptForSession" | "always" | "allow_always" => "acceptForSession",
        "decline" | "reject" | "deny" => "decline",
        _ => "cancel",
    }
}

const KODEX_MODEL_PROVIDER_MAP_ENV: &str = "KODEX_MODEL_PROVIDER_MAP";

fn model_provider_map_from_env(
    env: &[(String, String)],
) -> std::collections::HashMap<String, Value> {
    let mut map = std::collections::HashMap::new();
    let Some((_, raw)) = env
        .iter()
        .find(|(name, _)| name == KODEX_MODEL_PROVIDER_MAP_ENV)
    else {
        return map;
    };
    let Ok(entries) = serde_json::from_str::<Vec<Value>>(raw) else {
        return map;
    };
    for entry in entries {
        let Some(model) = entry.get("model").and_then(Value::as_str) else {
            continue;
        };
        map.insert(model.to_string(), entry.clone());
        if let Some(bare) = acp_core::model_codec::model_from_model_value(model)
            && bare != model
        {
            map.entry(bare.to_string()).or_insert(entry);
        }
    }
    map
}

fn provider_requires_reconnect(current: &str, requested: &RequestedProvider) -> bool {
    match requested {
        RequestedProvider::Unchanged => false,
        RequestedProvider::Explicit(provider) => provider != current,
        RequestedProvider::Default => !current.is_empty() && current != "openai",
    }
}

fn requested_provider(
    provider: Option<&str>,
    value: &str,
    provider_map: &std::collections::HashMap<String, Value>,
) -> RequestedProvider {
    let source_provider = acp_core::model_codec::decode_model_value(value)
        .map(|parts| parts.provider().to_string())
        .or_else(|| provider.map(str::to_string));
    if let Some(source_provider) = source_provider
        && provider_map.values().any(|entry| {
            entry.get("provider").and_then(Value::as_str) == Some(source_provider.as_str())
                && entry.get("protocol").and_then(Value::as_str) == Some("responses")
        })
    {
        // Native Responses needs no conversion. Its provider table points at
        // the upstream directly rather than at the shared BYOK proxy.
        return RequestedProvider::Explicit(source_provider);
    }
    if value.starts_with("kodex-provider/byok/") {
        return RequestedProvider::Explicit("byok".into());
    }
    let Some(provider) = provider
        .map(str::trim)
        .filter(|provider| !provider.is_empty())
    else {
        return RequestedProvider::Unchanged;
    };
    if provider == "byok"
        || matches!(
            provider,
            "deepseek"
                | "kimi_code"
                | "xiaomi_mimo"
                | "custom"
                | "codebuddy"
                | "timiai"
                | "commandcode"
        )
        || provider.starts_with("custom_")
    {
        RequestedProvider::Explicit("byok".into())
    } else if provider == "default" {
        RequestedProvider::Default
    } else {
        RequestedProvider::Explicit(provider.to_string())
    }
}

fn sanitize_title(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .trim_matches(|character| matches!(character, '"' | '\'' | '`' | '“' | '”' | '‘' | '’'))
        .trim()
        .chars()
        .take(60)
        .collect()
}

/// Native Responses providers receive the bare upstream model id; only the
/// BYOK proxy understands the provider-qualified slug.
fn wire_model(
    value: &str,
    provider_map: &std::collections::HashMap<String, Value>,
    agent_env: &[(String, String)],
) -> String {
    if let Some(parts) = acp_core::model_codec::decode_model_value(value) {
        let source = parts.provider();
        let native_responses = provider_map.values().any(|entry| {
            entry.get("provider").and_then(Value::as_str) == Some(source)
                && entry.get("protocol").and_then(Value::as_str) == Some("responses")
        }) || provider_uses_openai_auth(agent_env, source);
        if native_responses {
            return parts.model().to_string();
        }
    }
    model_id_from_value(value)
}

/// Fallback for sessions whose provider map is unavailable: a native Responses
/// provider table marked `requires_openai_auth` expects Codex's bare model id.
fn provider_uses_openai_auth(agent_env: &[(String, String)], provider: &str) -> bool {
    let Some(home) = agent_env
        .iter()
        .find(|(name, _)| name == "CODEX_HOME")
        .map(|(_, value)| value.clone())
    else {
        return false;
    };
    let Ok(config) = std::fs::read_to_string(std::path::Path::new(&home).join("config.toml"))
    else {
        return false;
    };
    let header = format!("[model_providers.{provider}]");
    let Some(start) = config.find(&header) else {
        return false;
    };
    let section = &config[start + header.len()..];
    let section = section.split("\n[").next().unwrap_or(section);
    section
        .lines()
        .any(|line| line.trim() == "requires_openai_auth = true")
}

fn model_id_from_value(value: &str) -> String {
    let value = value.trim();
    if value.is_empty() || value.eq_ignore_ascii_case("Agent default") {
        return String::new();
    }
    // BYOK models keep the provider-qualified slug: the app-server catalog is
    // keyed by it, and the local proxy decodes it to both the upstream model
    // and the source provider. Stripping it would make duplicate bare model
    // names ambiguous and lose per-provider metadata.
    if acp_core::model_codec::decode_model_value(value).is_some_and(|parts| parts.is_byok()) {
        return value.to_string();
    }
    acp_core::model_codec::model_from_model_value(value)
        .map(str::to_string)
        .unwrap_or_else(|| value.to_string())
}

fn slash_command(prompt: &[workspace_model::UserPromptContent]) -> Option<(String, String)> {
    let text = prompt.iter().find_map(|content| match content {
        workspace_model::UserPromptContent::Text { text } => Some(text.trim()),
        _ => None,
    })?;
    let text = text.strip_prefix('/')?;
    let (name, args) = text
        .split_once(char::is_whitespace)
        .map(|(name, args)| (name, args.trim()))
        .unwrap_or((text, ""));
    (!name.is_empty()).then(|| (name.to_string(), args.to_string()))
}

fn codex_commands() -> Vec<workspace_model::AvailableCommand> {
    [
        (
            "review",
            "Review my current changes and find issues",
            Some("optional instructions"),
        ),
        (
            "review-branch",
            "Review changes against a branch",
            Some("branch name"),
        ),
        (
            "review-commit",
            "Review changes introduced by a commit",
            Some("commit sha"),
        ),
        ("init", "Create an AGENTS.md file", None),
        ("compact", "Summarize the conversation", None),
        ("logout", "Log out of Codex", None),
    ]
    .into_iter()
    .map(
        |(name, description, input_hint)| workspace_model::AvailableCommand {
            name: name.into(),
            description: description.into(),
            input_hint: input_hint.map(str::to_string),
        },
    )
    .collect()
}

fn effort_label(id: &str) -> String {
    match id {
        "low" => "Low".into(),
        "medium" => "Medium".into(),
        "high" => "High".into(),
        "xhigh" => "Extra high".into(),
        other => other.to_string(),
    }
}

fn choice(id: &str, label: &str, description: &str) -> SessionConfigChoice {
    SessionConfigChoice {
        id: id.into(),
        label: label.into(),
        description: Some(description.into()),
        provider: None,
        provider_label: None,
    }
}

fn emit(tx: &mpsc::Sender<ClientEvent>, event: ClientEvent) {
    let _ = tx.send(event);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn thread_config_merges_instructions_and_config_overrides() {
        let mut params = json!({"config": {"mcp_servers": {"web": {"url": "x"}}}});
        merge_thread_config(
            &mut params,
            &json!({
                "base_instructions": "base",
                "developer_instructions": "dev",
                "config": {
                    "experimental_request_user_input": {"enabled": true},
                    "memories": {"use_memories": false}
                }
            }),
        );
        assert_eq!(params["baseInstructions"], "base");
        assert_eq!(params["developerInstructions"], "dev");
        assert_eq!(params["config"]["mcp_servers"]["web"]["url"], "x");
        assert_eq!(
            params["config"]["experimental_request_user_input"]["enabled"],
            true
        );
        assert_eq!(params["config"]["memories"]["use_memories"], false);
    }

    #[test]
    fn model_values_and_sandbox_modes_are_normalized() {
        assert_eq!(model_id_from_value("Agent default"), "");
        assert_eq!(
            model_id_from_value("kodex-provider/byok/deepseek/deepseek-chat"),
            "kodex-provider/byok/deepseek/deepseek-chat"
        );
        assert_eq!(
            model_id_from_value("kodex-provider:venus:gpt-5.1"),
            "gpt-5.1"
        );
        assert_eq!(
            model_id_from_value("kodex-provider/byok/legacy-model"),
            "legacy-model"
        );
        assert_eq!(sandbox_mode("Plan"), "read-only");
        assert_eq!(sandbox_mode("Build"), "workspace-write");
        assert_eq!(sandbox_mode("full-access"), "danger-full-access");
        assert_eq!(sandbox_mode("Full access"), "danger-full-access");
        assert_eq!(approval_policy("Full access"), "never");
        assert_eq!(approval_policy("full-access"), "never");
        assert_eq!(approval_policy("Build"), "untrusted");
    }

    #[test]
    fn missing_rollout_is_the_only_resume_fallback() {
        for code in [-32000, -32600] {
            assert!(resume_missing(&RpcFailure::Server(RpcErrorObject {
                code,
                message: "no rollout found for thread".into(),
                data: None,
            })));
        }
        assert!(!resume_missing(&RpcFailure::Server(RpcErrorObject {
            code: -32000,
            message: "authentication required".into(),
            data: None,
        })));
    }

    #[test]
    fn provider_map_metadata_uses_encoded_and_decoded_keys() {
        let env = vec![(
            "KODEX_MODEL_PROVIDER_MAP".into(),
            json!([{
                "model": "kodex-provider/byok/deepseek/deepseek-chat",
                "display_name": "DeepSeek Chat",
                "provider": "byok",
                "provider_label": "BYOK"
            }])
            .to_string(),
        )];
        let map = model_provider_map_from_env(&env);
        assert_eq!(
            map.get("kodex-provider/byok/deepseek/deepseek-chat")
                .and_then(|entry| entry.get("provider"))
                .and_then(Value::as_str),
            Some("byok")
        );
        assert_eq!(
            map.get("deepseek-chat")
                .and_then(|entry| entry.get("display_name"))
                .and_then(Value::as_str),
            Some("DeepSeek Chat")
        );
    }

    #[test]
    fn only_cross_provider_switches_require_reconnect() {
        let byok = RequestedProvider::Explicit("byok".into());
        assert!(!provider_requires_reconnect("byok", &byok));
        assert!(provider_requires_reconnect(
            "byok",
            &RequestedProvider::Explicit("venus".into())
        ));
        assert!(provider_requires_reconnect(
            "byok",
            &RequestedProvider::Default
        ));
        assert!(!provider_requires_reconnect(
            "openai",
            &RequestedProvider::Default
        ));
        assert!(!provider_requires_reconnect(
            "venus",
            &RequestedProvider::Unchanged
        ));
    }

    #[test]
    fn pending_approval_captures_correlation_metadata() {
        let request = ServerRequest {
            id: crate::rpc::RequestId::Number(7),
            method: "item/commandExecution/requestApproval".into(),
            params: json!({
                "threadId": "thr-1", "turnId": "turn-1", "itemId": "cmd-1",
                "approvalId": "approval-1"
            }),
            raw: Value::Null,
        };
        let pending = PendingApproval::from_request(&request, "cmd-1".into(), "command_or_file");
        assert_eq!(pending.permission_id, "cmd-1");
        assert_eq!(pending.thread_id.as_deref(), Some("thr-1"));
        assert_eq!(pending.turn_id.as_deref(), Some("turn-1"));
        assert_eq!(pending.item_id.as_deref(), Some("cmd-1"));
        assert_eq!(pending.approval_id.as_deref(), Some("approval-1"));
        assert_eq!(pending.response_kind, "command_or_file");
    }

    #[test]
    fn stale_turn_completion_cannot_clear_a_newer_turn() {
        let completed = json!({"turn": {"id": "turn-old"}});
        assert!(completed_turn_matches_active(&completed, Some("turn-old")));
        assert!(!completed_turn_matches_active(&completed, Some("turn-new")));
        // No tracked active turn: accepting the completion prevents a stuck
        // running state after a lost turn/start response.
        assert!(completed_turn_matches_active(&completed, None));
    }

    #[test]
    fn native_approval_decisions_cover_all_ui_outcomes() {
        assert_eq!(native_approval_decision(Some("accept")), "accept");
        assert_eq!(
            native_approval_decision(Some("acceptForSession")),
            "acceptForSession"
        );
        assert_eq!(native_approval_decision(Some("decline")), "decline");
        assert_eq!(native_approval_decision(Some("dismiss")), "cancel");
        assert_eq!(native_approval_decision(None), "cancel");
    }

    #[test]
    fn provider_requests_map_byok_source_ids_and_defaults() {
        assert_eq!(
            requested_provider(Some("deepseek"), "deepseek-chat", &Default::default()),
            RequestedProvider::Explicit("byok".into())
        );
        assert_eq!(
            requested_provider(
                None,
                "kodex-provider/byok/kimi_code/kimi-for-coding",
                &Default::default()
            ),
            RequestedProvider::Explicit("byok".into())
        );
        assert_eq!(
            requested_provider(Some("venus"), "gpt-5.1-codex", &Default::default()),
            RequestedProvider::Explicit("venus".into())
        );
        assert_eq!(
            requested_provider(Some("default"), "gpt-5.1-codex", &Default::default()),
            RequestedProvider::Default
        );
        assert_eq!(
            requested_provider(None, "gpt-5.1-codex", &Default::default()),
            RequestedProvider::Unchanged
        );
    }

    #[test]
    fn native_responses_custom_models_bypass_byok_proxy() {
        let map = [
            (
                "kodex-provider/byok/custom_lab/lab-model".into(),
                json!({"provider": "custom_lab", "protocol": "responses"}),
            ),
            (
                "kodex-provider/byok/custom_chat/chat-model".into(),
                json!({"provider": "custom_chat", "protocol": "chat_completions"}),
            ),
        ]
        .into_iter()
        .collect();
        assert_eq!(
            requested_provider(None, "kodex-provider/byok/custom_lab/lab-model", &map),
            RequestedProvider::Explicit("custom_lab".into())
        );
        assert_eq!(
            requested_provider(None, "kodex-provider/byok/custom_chat/chat-model", &map),
            RequestedProvider::Explicit("byok".into())
        );
        assert_eq!(
            wire_model("kodex-provider/byok/custom_lab/lab-model", &map, &[]),
            "lab-model"
        );
        assert_eq!(
            wire_model("kodex-provider/byok/custom_chat/chat-model", &map, &[]),
            "kodex-provider/byok/custom_chat/chat-model"
        );

        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("config.toml"),
            "[model_providers.custom_lab]\nrequires_openai_auth = true\n",
        )
        .unwrap();
        let env = vec![("CODEX_HOME".to_string(), dir.path().display().to_string())];
        assert_eq!(
            wire_model(
                "kodex-provider/byok/custom_lab/lab-model",
                &std::collections::HashMap::new(),
                &env,
            ),
            "lab-model"
        );
    }

    #[test]
    fn slash_commands_are_parsed_without_swallowing_normal_prompts() {
        let prompt = vec![workspace_model::UserPromptContent::text(
            " /review-branch main ",
        )];
        assert_eq!(
            slash_command(&prompt),
            Some(("review-branch".into(), "main".into()))
        );
        assert_eq!(
            slash_command(&[workspace_model::UserPromptContent::text("normal")]),
            None
        );
    }

    #[test]
    fn title_sanitizer_returns_one_short_line() {
        assert_eq!(
            sanitize_title("\n  \"重构认证流程\"  \nextra"),
            "重构认证流程"
        );
    }

    #[test]
    fn fork_anchor_resolves_ordinal_text_and_occurrence() {
        let turns = vec![
            json!({"id":"turn-1","items":[{"type":"userMessage","content":[{"type":"text","text":"fix parser"}]}]}),
            json!({"id":"turn-2","items":[{"type":"userMessage","content":[{"type":"text","text":"run tests"}]}]}),
            json!({"id":"turn-3","items":[{"type":"userMessage","content":[{"type":"text","text":"fix parser again"}]}]}),
        ];
        assert_eq!(resolve_fork_turn(&turns, 2, None, 1).unwrap(), "turn-2");
        assert_eq!(
            resolve_fork_turn(&turns, 99, Some("fix parser"), 2).unwrap(),
            "turn-3"
        );
        assert!(resolve_fork_turn(&turns, 99, Some("missing"), 1).is_err());
    }

    #[test]
    fn replay_maps_user_and_agent_items() {
        let events = replay_turns(&json!({
            "thread": {"turns": [{
                "id": "turn-1",
                "items": [
                    {"type":"userMessage","id":"u","clientId":null,"content":[{"type":"text","text":"hi","textElements":[]}]},
                    {"type":"agentMessage","id":"a","text":"hello","phase":null,"memoryCitation":null}
                ],
                "status": "completed",
                "error": null
            }]}
        }));
        assert!(events.iter().any(|event| matches!(
            event,
            ClientEvent::MessageChunk {
                role: MessageRole::User,
                ..
            }
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            ClientEvent::MessageChunk {
                role: MessageRole::Assistant,
                ..
            }
        )));
        assert!(
            events
                .iter()
                .any(|event| matches!(event, ClientEvent::TurnFinished { .. }))
        );
    }

    #[test]
    fn mcp_config_preserves_headers_and_required_servers() {
        let config = mcp_config_for(&[acp_core::http_mcp_server(
            "kodex-web-tools",
            "http://127.0.0.1:1234/mcp",
            [("x-token", "secret")],
        )]);
        assert_eq!(
            config["mcp_servers"]["kodex-web-tools"]["http_headers"]["x-token"],
            "secret"
        );
        assert_eq!(config["mcp_servers"]["kodex-web-tools"]["required"], true);
    }
}
