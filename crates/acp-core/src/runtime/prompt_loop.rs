use super::codebuddy::send_codebuddy_interruption_resolution;
use super::permissions::PermissionBroker;
use super::prompt_content::{
    prompt_contains_file, prompt_contains_image, prompt_content_to_acp, prompt_title_text,
};
use super::session_titles::emit_turn_finished;
use super::terminal::TerminalManager;
use super::tool_stop::ToolStopNotification;
use super::tool_stop::{KODEX_TOOL_STOP_METHOD, ToolExecutionRegistry};
use super::{RuntimeCommand, ShutdownSignal};
use crate::events::{ClientEvent, SessionConfig};
use crate::mapping::{
    append_notification_log, append_runtime_event_log, emit_notification, is_session_state_update,
    session_config_from_options,
};
use agent_client_protocol::schema::{
    CancelNotification, ContentBlock, ForkSessionRequest, Meta, PromptRequest, PromptResponse,
    SessionNotification, SetSessionConfigOptionRequest, SetSessionModeRequest,
    SetSessionModelRequest, StopReason,
};
use agent_client_protocol::{ActiveSession, Agent, Dispatch};
use anyhow::anyhow;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};
use workspace_model::{MessageRole, PromptInputCapabilities, UserPromptContent};

const KODEX_PROVIDER_VALUE_PREFIX: &str = "kodex-provider:";
const KODEX_PROVIDER_SLASH_VALUE_PREFIX: &str = "kodex-provider/";
const STALE_PROMPT_COMPLETION_GRACE: Duration = Duration::from_millis(750);
/// Kodex `_meta` extension on `session/fork` (mirrored by codex-acp): the
/// 1-based turn ordinal to keep through — the agent cuts the seed at the end
/// of that turn.
const KODEX_FORK_AT_USER_TURN_META: &str = "kodex.ai/at_user_turn";

struct PromptCompletion {
    generation: u64,
    result: Result<StopReason, String>,
}

pub(super) async fn run_command_loop(
    session: &mut ActiveSession<'static, Agent>,
    config: &SessionConfig,
    tx_events: &mpsc::Sender<ClientEvent>,
    rx_commands: mpsc::Receiver<RuntimeCommand>,
    permission_broker: PermissionBroker,
    terminal_manager: Arc<TerminalManager>,
    tool_execution_registry: ToolExecutionRegistry,
    shutdown_signal: ShutdownSignal,
    supports_session_list: bool,
    prompt_capabilities: PromptInputCapabilities,
) -> anyhow::Result<()> {
    loop {
        let command = loop {
            match rx_commands.recv_timeout(std::time::Duration::from_millis(50)) {
                Ok(command) => break command,
                Err(RecvTimeoutError::Timeout) => {
                    drain_idle_session_state_update(
                        session,
                        config,
                        tx_events,
                        &tool_execution_registry,
                    )
                    .await?;
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(anyhow!("ACP command channel closed"));
                }
            }
        };

        match command {
            RuntimeCommand::SendPrompt {
                prompt,
                accepted_tx,
            } => {
                if let Some(accepted_tx) = accepted_tx {
                    acknowledge_prompt_acceptance(
                        Some(accepted_tx),
                        Err(anyhow!("当前轮次已经结束，追加指令未发送")),
                    );
                    emit_steer_feedback(tx_events, "当前轮次已经结束，追加指令未发送");
                    continue;
                }
                let accepted_tx = None;

                if prompt_contains_image(&prompt) && !prompt_capabilities.image {
                    acknowledge_prompt_acceptance(
                        accepted_tx,
                        Err(anyhow!("Active agent does not support image prompts")),
                    );
                    let _ = tx_events.send(ClientEvent::Interrupted {
                        reason: "Active agent does not support image prompts".into(),
                    });
                    continue;
                }
                if prompt_contains_file(&prompt) && !prompt_capabilities.embedded_context {
                    acknowledge_prompt_acceptance(
                        accepted_tx,
                        Err(anyhow!("Active agent does not support file attachments")),
                    );
                    let _ = tx_events.send(ClientEvent::Interrupted {
                        reason: "Active agent does not support file attachments".into(),
                    });
                    continue;
                }

                let title_source = prompt_title_text(&prompt);
                let content_blocks = match prompt_to_content_blocks(prompt, &config.workspace_root)
                {
                    Ok(blocks) => blocks,
                    Err(error) => {
                        acknowledge_prompt_acceptance(accepted_tx, Err(anyhow!(error.to_string())));
                        let _ = tx_events.send(ClientEvent::Interrupted {
                            reason: error.to_string(),
                        });
                        continue;
                    }
                };
                if content_blocks.is_empty() {
                    acknowledge_prompt_acceptance(
                        accepted_tx,
                        Err(anyhow!("Prompt cannot be empty")),
                    );
                    let _ = tx_events.send(ClientEvent::Interrupted {
                        reason: "Prompt cannot be empty".into(),
                    });
                    continue;
                }

                let (stop_tx, stop_rx) = mpsc::channel();
                let mut pending_prompt_generations = BTreeSet::new();
                pending_prompt_generations.insert(0);
                let mut latest_prompt_generation = 0_u64;
                let mut next_prompt_generation = 1_u64;
                let mut stale_successful_completion: Option<(u64, StopReason)> = None;
                let mut stale_completion_deadline: Option<Instant> = None;
                if let Err(error) = send_prompt_request(session, content_blocks, 0, stop_tx.clone())
                {
                    acknowledge_prompt_acceptance(accepted_tx, Err(anyhow!(error.to_string())));
                    let _ = tx_events.send(ClientEvent::Interrupted {
                        reason: error.to_string(),
                    });
                    continue;
                }
                acknowledge_prompt_acceptance(accepted_tx, Ok(()));

                let mut cancel_sent = false;
                'active_prompt: loop {
                    let next_message = tokio::time::timeout(
                        std::time::Duration::from_millis(50),
                        session.read_update(),
                    )
                    .await;

                    let message = match next_message {
                        Ok(Ok(message)) => Some(message),
                        Ok(Err(err)) => {
                            if let Some(completion) =
                                recv_prompt_completion_with_grace(&stop_rx).await
                                && let Ok(reason) = completion.result
                            {
                                append_runtime_event_log(
                                    &config,
                                    "session/read_update_closed_after_stop",
                                    &json!({ "error": err.to_string() }),
                                )?;
                                emit_turn_finished(
                                    &config,
                                    &tx_events,
                                    &session.connection(),
                                    session.session_id(),
                                    supports_session_list,
                                    title_source.as_deref(),
                                    reason,
                                )
                                .await?;
                                tool_execution_registry.clear();
                                return Ok(());
                            }
                            append_runtime_event_log(
                                &config,
                                "session/read_update_error",
                                &json!({ "error": err.to_string() }),
                            )?;
                            return Err(anyhow!(err.to_string()));
                        }
                        Err(_) => None,
                    };

                    while let Ok(command) = rx_commands.try_recv() {
                        match command {
                            RuntimeCommand::CancelPrompt { reply_tx } => {
                                let result = (|| -> anyhow::Result<()> {
                                    if cancel_sent {
                                        return Ok(());
                                    }
                                    permission_broker.cancel_all()?;
                                    session
                                        .connection()
                                        .send_notification_to(
                                            Agent,
                                            CancelNotification::new(session.session_id().clone()),
                                        )
                                        .map_err(|err| anyhow!(err.to_string()))?;
                                    append_runtime_event_log(
                                        &config,
                                        "session/cancel",
                                        &json!({
                                            "sessionId": session.session_id().0
                                        }),
                                    )?;
                                    cancel_sent = true;
                                    Ok(())
                                })();
                                match result {
                                    Ok(()) => {
                                        append_runtime_event_log(
                                            &config,
                                            "session/stop_reason",
                                            &json!({ "stopReason": "cancelled" }),
                                        )?;
                                        let _ = tx_events.send(ClientEvent::TurnFinished {
                                            stop_reason: "cancelled".into(),
                                            detail: None,
                                        });
                                        tool_execution_registry.clear();
                                        if let Some(reply_tx) = reply_tx {
                                            let _ = reply_tx.send(Ok(()));
                                        }
                                        break 'active_prompt;
                                    }
                                    Err(error) => {
                                        if let Some(reply_tx) = reply_tx {
                                            let _ = reply_tx.send(Err(error));
                                        }
                                    }
                                }
                            }
                            RuntimeCommand::StopTool {
                                tool_call_id,
                                reply_tx,
                            } => {
                                handle_stop_tool_command(
                                    tx_events,
                                    tool_call_id,
                                    reply_tx,
                                    &tool_execution_registry,
                                    &terminal_manager,
                                    &permission_broker,
                                    |tool_call_id| {
                                        send_agent_owned_stop(config, session, tool_call_id)
                                    },
                                );
                            }
                            RuntimeCommand::Shutdown => {
                                shutdown_signal.request_shutdown();
                                tool_execution_registry.clear();
                                return Ok(());
                            }
                            // Harness approvals are answered by the dsh-bridge
                            // session loop, not the ACP prompt loop; unreachable
                            // for ACP sessions.
                            RuntimeCommand::ResolveHarnessApproval { reply_tx, .. } => {
                                let _ = reply_tx.send(Err(anyhow::anyhow!(
                                    "ResolveHarnessApproval is not supported by the ACP backend"
                                )));
                            }
                            // Manual compaction is a DeepSeek Harness surface;
                            // the ACP backend rejects it (see the outer loop arm).
                            RuntimeCommand::ForceCompact { reply_tx } => {
                                let _ = reply_tx
                                    .send(Err(anyhow::anyhow!("当前会话后端不支持强制压缩")));
                            }
                            // Forking requires an idle turn boundary; a queued
                            // prompt would only race the seed cut.
                            RuntimeCommand::ForkSession {
                                at_user_turn: _,
                                user_message_text: _,
                                user_message_occurrence: _,
                                reply_tx,
                            } => {
                                let _ = reply_tx.send(Err(anyhow::anyhow!(
                                    "会话运行中无法分叉，请等当前轮次结束"
                                )));
                            }
                            RuntimeCommand::ResolveCodeBuddyInterruption {
                                session_id,
                                tool_call_id,
                                decision,
                                reply_tx,
                            } => {
                                let connection = session.connection();
                                let result = send_codebuddy_interruption_resolution(
                                    &config,
                                    &connection,
                                    &session_id,
                                    &tool_call_id,
                                    &decision,
                                    None,
                                    None,
                                );
                                let _ = reply_tx.send(result);
                            }
                            RuntimeCommand::SendPrompt {
                                prompt,
                                accepted_tx,
                            } => {
                                if prompt_contains_image(&prompt) && !prompt_capabilities.image {
                                    let error = anyhow!("当前智能体不支持图片提示");
                                    acknowledge_prompt_acceptance(
                                        accepted_tx,
                                        Err(anyhow!(error.to_string())),
                                    );
                                    emit_steer_feedback(tx_events, error.to_string());
                                    continue;
                                }
                                if prompt_contains_file(&prompt)
                                    && !prompt_capabilities.embedded_context
                                {
                                    let error = anyhow!("当前智能体不支持文件附件");
                                    acknowledge_prompt_acceptance(
                                        accepted_tx,
                                        Err(anyhow!(error.to_string())),
                                    );
                                    emit_steer_feedback(tx_events, error.to_string());
                                    continue;
                                }

                                let content_blocks = match prompt_to_content_blocks(
                                    prompt,
                                    &config.workspace_root,
                                ) {
                                    Ok(blocks) => blocks,
                                    Err(error) => {
                                        acknowledge_prompt_acceptance(
                                            accepted_tx,
                                            Err(anyhow!(error.to_string())),
                                        );
                                        emit_steer_feedback(tx_events, error.to_string());
                                        continue;
                                    }
                                };
                                if content_blocks.is_empty() {
                                    acknowledge_prompt_acceptance(
                                        accepted_tx,
                                        Err(anyhow!("提示内容不能为空")),
                                    );
                                    emit_steer_feedback(tx_events, "提示内容不能为空");
                                    continue;
                                }

                                let generation = next_prompt_generation;
                                next_prompt_generation = next_prompt_generation.saturating_add(1);
                                match send_prompt_request(
                                    session,
                                    content_blocks,
                                    generation,
                                    stop_tx.clone(),
                                ) {
                                    Ok(()) => {
                                        pending_prompt_generations.insert(generation);
                                        latest_prompt_generation = generation;
                                        acknowledge_prompt_acceptance(accepted_tx, Ok(()));
                                    }
                                    Err(error) => {
                                        acknowledge_prompt_acceptance(
                                            accepted_tx,
                                            Err(anyhow!(error.to_string())),
                                        );
                                        emit_steer_feedback(
                                            tx_events,
                                            format!("追加指令发送失败：{error}"),
                                        );
                                    }
                                }
                            }
                            RuntimeCommand::SetConfigOption { .. }
                            | RuntimeCommand::SetMode { .. }
                            | RuntimeCommand::SetModel { .. } => {}
                        }
                    }

                    let Some(message) = message else {
                        let mut finished_reason = None;
                        while let Ok(completion) = stop_rx.try_recv() {
                            pending_prompt_generations.remove(&completion.generation);
                            match completion.result {
                                Ok(reason) if completion.generation == latest_prompt_generation => {
                                    finished_reason = Some(reason);
                                    break;
                                }
                                Ok(reason) => {
                                    stale_successful_completion =
                                        Some((completion.generation, reason));
                                    if stale_completion_deadline.is_none() {
                                        stale_completion_deadline =
                                            Some(Instant::now() + STALE_PROMPT_COMPLETION_GRACE);
                                    }
                                }
                                Err(error) => {
                                    emit_steer_feedback(tx_events, error);
                                    if completion.generation == latest_prompt_generation {
                                        if let Some(new_latest) =
                                            pending_prompt_generations.iter().next_back().copied()
                                        {
                                            latest_prompt_generation = new_latest;
                                        } else if let Some((_, reason)) =
                                            stale_successful_completion.take()
                                        {
                                            finished_reason = Some(reason);
                                            break;
                                        } else {
                                            // The latest in-flight generation failed with no
                                            // other pending generations and no stale completion
                                            // to recover. End the turn (refusal = upstream
                                            // failure/limit such as 429) so the app-core clears
                                            // its in-flight prompt state instead of hanging in
                                            // Streaming forever waiting for a StopReason that
                                            // will never arrive.
                                            finished_reason = Some(StopReason::Refusal);
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                        if finished_reason.is_none()
                            && !pending_prompt_generations.contains(&latest_prompt_generation)
                            && pending_prompt_generations.is_empty()
                        {
                            if let Some((_, reason)) = stale_successful_completion.take() {
                                finished_reason = Some(reason);
                            }
                        }
                        if finished_reason.is_none()
                            && stale_completion_deadline
                                .is_some_and(|deadline| Instant::now() >= deadline)
                        {
                            if let Some((_, reason)) = stale_successful_completion.take() {
                                append_runtime_event_log(
                                    &config,
                                    "session/stale_prompt_completion_grace_elapsed",
                                    &json!({
                                        "pendingGenerations": pending_prompt_generations
                                            .iter()
                                            .copied()
                                            .collect::<Vec<_>>(),
                                        "latestGeneration": latest_prompt_generation,
                                    }),
                                )?;
                                finished_reason = Some(reason);
                            }
                        }
                        if let Some(reason) = finished_reason {
                            emit_turn_finished(
                                &config,
                                &tx_events,
                                &session.connection(),
                                session.session_id(),
                                supports_session_list,
                                title_source.as_deref(),
                                reason,
                            )
                            .await?;
                            tool_execution_registry.clear();
                            break;
                        }
                        continue;
                    };

                    match message {
                        agent_client_protocol::SessionMessage::SessionMessage(dispatch) => {
                            handle_session_dispatch(
                                &config,
                                &tx_events,
                                &tool_execution_registry,
                                dispatch,
                                false,
                            )?;
                        }
                        agent_client_protocol::SessionMessage::StopReason(reason) => {
                            emit_turn_finished(
                                &config,
                                &tx_events,
                                &session.connection(),
                                session.session_id(),
                                supports_session_list,
                                title_source.as_deref(),
                                reason,
                            )
                            .await?;
                            tool_execution_registry.clear();
                            break;
                        }
                        other => {
                            let payload = json!({
                                "message": format!("{other:?}")
                            });
                            append_runtime_event_log(&config, "session/message_other", &payload)?;
                        }
                    }
                }
            }
            RuntimeCommand::SetConfigOption {
                config_id,
                value_id,
                provider,
                reply_tx,
            } => {
                let request_value_id = encode_model_value_with_provider(
                    config_id.as_str(),
                    value_id.clone(),
                    provider,
                );
                let result = async {
                    let response = session
                        .connection()
                        .send_request_to(
                            Agent,
                            SetSessionConfigOptionRequest::new(
                                session.session_id().clone(),
                                config_id,
                                request_value_id,
                            ),
                        )
                        .block_task()
                        .await
                        .map_err(|err| anyhow!(err.to_string()))?;
                    Ok(vec![ClientEvent::SessionConfigUpdated {
                        state: session_config_from_options(response.config_options),
                    }])
                }
                .await;
                if let Some(reply_tx) = reply_tx {
                    let _ = reply_tx.send(result);
                } else {
                    match result {
                        Ok(events) => {
                            for event in events {
                                let _ = tx_events.send(event);
                            }
                        }
                        Err(error) => {
                            append_runtime_event_log(
                                &config,
                                "session/set_config_option_queued_error",
                                &json!({ "error": error.to_string() }),
                            )?;
                        }
                    }
                }
            }
            RuntimeCommand::SetMode { mode_id, reply_tx } => {
                let result = async {
                    session
                        .connection()
                        .send_request_to(
                            Agent,
                            SetSessionModeRequest::new(
                                session.session_id().clone(),
                                mode_id.clone(),
                            ),
                        )
                        .block_task()
                        .await
                        .map_err(|err| anyhow!(err.to_string()))?;
                    Ok(vec![ClientEvent::SessionConfigValueChanged {
                        control_id: "mode".into(),
                        value_id: mode_id,
                        value_label: None,
                    }])
                }
                .await;
                let _ = reply_tx.send(result);
            }
            RuntimeCommand::SetModel {
                model_id,
                provider,
                reply_tx,
            } => {
                let request_model_id = encode_provider_value(model_id.clone(), provider);
                let result = async {
                    session
                        .connection()
                        .send_request_to(
                            Agent,
                            SetSessionModelRequest::new(
                                session.session_id().clone(),
                                request_model_id,
                            ),
                        )
                        .block_task()
                        .await
                        .map_err(|err| anyhow!(err.to_string()))?;
                    Ok(vec![ClientEvent::SessionConfigValueChanged {
                        control_id: "model".into(),
                        value_id: model_id,
                        value_label: None,
                    }])
                }
                .await;
                let _ = reply_tx.send(result);
            }
            RuntimeCommand::ResolveCodeBuddyInterruption {
                session_id,
                tool_call_id,
                decision,
                reply_tx,
            } => {
                let connection = session.connection();
                let result = send_codebuddy_interruption_resolution(
                    &config,
                    &connection,
                    &session_id,
                    &tool_call_id,
                    &decision,
                    None,
                    None,
                );
                let _ = reply_tx.send(result);
            }
            RuntimeCommand::CancelPrompt { reply_tx } => {
                let _ = permission_broker.cancel_all();
                if let Some(reply_tx) = reply_tx {
                    let _ = reply_tx.send(Ok(()));
                }
            }
            RuntimeCommand::StopTool {
                tool_call_id,
                reply_tx,
            } => {
                handle_stop_tool_command(
                    tx_events,
                    tool_call_id,
                    reply_tx,
                    &tool_execution_registry,
                    &terminal_manager,
                    &permission_broker,
                    |tool_call_id| send_agent_owned_stop(config, session, tool_call_id),
                );
            }
            RuntimeCommand::Shutdown => {
                shutdown_signal.request_shutdown();
                tool_execution_registry.clear();
                break;
            }
            // Harness approvals are answered by the dsh-bridge session loop,
            // not the ACP prompt loop; this arm is unreachable for ACP sessions.
            RuntimeCommand::ResolveHarnessApproval { reply_tx, .. } => {
                let _ = reply_tx.send(Err(anyhow::anyhow!(
                    "ResolveHarnessApproval is not supported by the ACP backend"
                )));
            }
            // Manual compaction is a DeepSeek Harness surface (`/compact` over
            // the harness host RPC). ACP sessions compact via their own
            // agent-side flows (e.g. codex `/compact`), so this backend
            // rejects the command.
            RuntimeCommand::ForceCompact { reply_tx } => {
                let _ = reply_tx.send(Err(anyhow::anyhow!("当前会话后端不支持强制压缩")));
            }
            // Conversation fork (`session/fork`, ACP unstable extension): ask
            // the agent to seed a new session with the source's committed
            // history through the end of `at_user_turn`, then return the
            // child's agent-side session id. app-core mirrors it locally and
            // resumes the child (session/load) as a fresh session — the
            // child's replayed history rebuilds the branch transcript.
            RuntimeCommand::ForkSession {
                at_user_turn,
                user_message_text: _,
                user_message_occurrence: _,
                reply_tx,
            } => {
                let result = async {
                    let mut request = ForkSessionRequest::new(
                        session.session_id().clone(),
                        std::path::PathBuf::from(&config.workspace_root),
                    )
                    .mcp_servers(crate::to_acp_servers(&config.mcp_servers));
                    request.meta = Some(Meta::from_iter([(
                        KODEX_FORK_AT_USER_TURN_META.to_string(),
                        json!(at_user_turn),
                    )]));
                    let response = session
                        .connection()
                        .send_request_to(Agent, request)
                        .block_task()
                        .await
                        .map_err(|err| anyhow!(err.to_string()))?;
                    Ok(response.session_id.0.to_string())
                }
                .await;
                let _ = reply_tx.send(result);
            }
        }
    }

    Ok(())
}

fn encode_model_value_with_provider(
    config_id: &str,
    value_id: String,
    provider: Option<String>,
) -> String {
    if config_id == "model" {
        encode_provider_value(value_id, provider)
    } else {
        value_id
    }
}

fn encode_provider_value(value_id: String, provider: Option<String>) -> String {
    if value_id.starts_with(KODEX_PROVIDER_VALUE_PREFIX)
        || value_id.starts_with(KODEX_PROVIDER_SLASH_VALUE_PREFIX)
    {
        return value_id;
    }
    let Some(provider) = provider.map(|provider| provider.trim().to_string()) else {
        return value_id;
    };
    if provider.is_empty() {
        return value_id;
    }
    format!("{KODEX_PROVIDER_VALUE_PREFIX}{provider}:{value_id}")
}

fn prompt_to_content_blocks(
    prompt: Vec<UserPromptContent>,
    workspace_root: &str,
) -> anyhow::Result<Vec<ContentBlock>> {
    let mut content_blocks = Vec::new();
    for content in prompt {
        content_blocks.extend(prompt_content_to_acp(content, workspace_root)?);
    }
    Ok(content_blocks)
}

fn send_prompt_request(
    session: &ActiveSession<'static, Agent>,
    content_blocks: Vec<ContentBlock>,
    generation: u64,
    stop_tx: mpsc::Sender<PromptCompletion>,
) -> anyhow::Result<()> {
    session
        .connection()
        .send_request_to(
            Agent,
            PromptRequest::new(session.session_id().clone(), content_blocks),
        )
        .on_receiving_result(async move |result| {
            let result = result
                .map(|PromptResponse { stop_reason, .. }| stop_reason)
                .map_err(|error| error.to_string());
            let _ = stop_tx.send(PromptCompletion { generation, result });
            Ok(())
        })
        .map_err(|err| anyhow!(err.to_string()))
}

fn emit_steer_feedback(tx_events: &mpsc::Sender<ClientEvent>, reason: impl Into<String>) {
    let _ = tx_events.send(ClientEvent::MessageChunk {
        role: MessageRole::System,
        content: format!("追加指令未生效：{}", reason.into()),
    });
}

fn acknowledge_prompt_acceptance(
    accepted_tx: Option<mpsc::Sender<anyhow::Result<()>>>,
    result: anyhow::Result<()>,
) {
    if let Some(accepted_tx) = accepted_tx {
        let _ = accepted_tx.send(result);
    }
}

async fn drain_idle_session_state_update(
    session: &mut ActiveSession<'static, Agent>,
    config: &SessionConfig,
    tx_events: &mpsc::Sender<ClientEvent>,
    tool_execution_registry: &ToolExecutionRegistry,
) -> anyhow::Result<()> {
    let next_message =
        tokio::time::timeout(std::time::Duration::from_millis(1), session.read_update()).await;

    let message = match next_message {
        Ok(Ok(message)) => message,
        Ok(Err(err)) => return Err(anyhow!(err.to_string())),
        Err(_) => return Ok(()),
    };

    if let agent_client_protocol::SessionMessage::SessionMessage(dispatch) = message {
        handle_session_dispatch(config, tx_events, tool_execution_registry, dispatch, true)?;
    }

    Ok(())
}

fn handle_stop_tool_command<F>(
    tx_events: &mpsc::Sender<ClientEvent>,
    tool_call_id: String,
    reply_tx: mpsc::Sender<anyhow::Result<Vec<ClientEvent>>>,
    tool_execution_registry: &ToolExecutionRegistry,
    terminal_manager: &TerminalManager,
    permission_broker: &PermissionBroker,
    stop_agent_owned: F,
) where
    F: FnMut(&str) -> anyhow::Result<bool>,
{
    let result = stop_tool_events_with_agent_owned(
        &tool_call_id,
        tool_execution_registry,
        terminal_manager,
        permission_broker,
        stop_agent_owned,
    );
    if let Ok(events) = &result {
        for event in events {
            let _ = tx_events.send(event.clone());
        }
    }
    let _ = reply_tx.send(result);
}

fn stop_tool_events_with_agent_owned<F>(
    tool_call_id: &str,
    tool_execution_registry: &ToolExecutionRegistry,
    terminal_manager: &TerminalManager,
    permission_broker: &PermissionBroker,
    stop_agent_owned: F,
) -> anyhow::Result<Vec<ClientEvent>>
where
    F: FnMut(&str) -> anyhow::Result<bool>,
{
    tool_execution_registry.stop_tool(
        tool_call_id,
        terminal_manager,
        permission_broker,
        stop_agent_owned,
    )
}

fn send_agent_owned_stop(
    config: &SessionConfig,
    session: &ActiveSession<'static, Agent>,
    tool_call_id: &str,
) -> anyhow::Result<bool> {
    session
        .connection()
        .send_notification_to(
            Agent,
            ToolStopNotification::new(session.session_id().0.as_ref(), tool_call_id),
        )
        .map_err(|err| anyhow!(err.to_string()))?;
    append_runtime_event_log(
        config,
        KODEX_TOOL_STOP_METHOD,
        &json!({
            "sessionId": session.session_id().0.as_ref(),
            "toolCallId": tool_call_id,
        }),
    )
    .ok();
    Ok(true)
}

fn handle_session_dispatch(
    config: &SessionConfig,
    tx_events: &mpsc::Sender<ClientEvent>,
    tool_execution_registry: &ToolExecutionRegistry,
    dispatch: Dispatch,
    state_only: bool,
) -> anyhow::Result<()> {
    let Dispatch::Notification(untyped) = dispatch else {
        return Ok(());
    };
    let (method, payload) = untyped.into_parts();
    append_notification_log(config, &method, &payload)?;

    if method != "session/update" {
        return Ok(());
    }
    if is_codebuddy_session_end_update(&payload) {
        append_runtime_event_log(config, "session/session_end_ignored", &payload)?;
        return Ok(());
    }

    let stop_events = tool_execution_registry.events_from_session_payload(&payload)?;
    let notification: SessionNotification =
        serde_json::from_value(payload).map_err(|err| anyhow!(err.to_string()))?;
    if !state_only || is_session_state_update(&notification.update) {
        emit_notification(tx_events, &config.workspace_root, notification)?;
        for event in stop_events {
            let _ = tx_events.send(event);
        }
    }
    Ok(())
}

fn is_codebuddy_session_end_update(payload: &Value) -> bool {
    payload
        .get("update")
        .and_then(|update| update.get("sessionUpdate"))
        .and_then(Value::as_str)
        .is_some_and(|kind| kind == "session_end")
}

async fn recv_prompt_completion_with_grace(
    stop_rx: &mpsc::Receiver<PromptCompletion>,
) -> Option<PromptCompletion> {
    for attempt in 0..5 {
        match stop_rx.try_recv() {
            Ok(completion) => return Some(completion),
            Err(mpsc::TryRecvError::Disconnected) => return None,
            Err(mpsc::TryRecvError::Empty) if attempt < 4 => {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            Err(mpsc::TryRecvError::Empty) => return None,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn codebuddy_session_end_update_is_ignored() {
        let payload = json!({
            "sessionId": "session-1",
            "update": {
                "sessionUpdate": "session_end",
                "stopReason": "end_turn"
            }
        });

        assert!(is_codebuddy_session_end_update(&payload));
    }

    #[test]
    fn slash_provider_model_values_are_not_encoded_again() {
        assert_eq!(
            encode_provider_value(
                "kodex-provider/kimi_code/kimi-for-coding".to_string(),
                Some("kimi_code".to_string()),
            ),
            "kodex-provider/kimi_code/kimi-for-coding"
        );
    }

    #[test]
    fn in_flight_stop_tool_command_reaches_agent_owned_stop_path() {
        let (event_tx, event_rx) = mpsc::channel();
        let (reply_tx, reply_rx) = mpsc::channel();
        let registry = ToolExecutionRegistry::default();
        registry
            .register_agent_owned("tool-agent-1")
            .expect("agent-owned handle should register");
        let terminal_manager = TerminalManager::default();
        let permission_broker = PermissionBroker::default();
        let mut stopped = Vec::new();

        handle_stop_tool_command(
            &event_tx,
            "tool-agent-1".into(),
            reply_tx,
            &registry,
            &terminal_manager,
            &permission_broker,
            |tool_call_id| {
                stopped.push(tool_call_id.to_string());
                Ok(true)
            },
        );

        let events = reply_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("stop reply should be sent")
            .expect("stop should succeed");
        assert_eq!(stopped, vec!["tool-agent-1"]);
        assert!(events.iter().any(|event| {
            matches!(
                event,
                ClientEvent::ToolStopped { id, .. } if id == "tool-agent-1"
            )
        }));
        assert!(events.iter().any(|event| {
            matches!(
                event,
                ClientEvent::ToolStopAvailability { id, can_stop: false, .. }
                    if id == "tool-agent-1"
            )
        }));

        let emitted: Vec<_> = event_rx.try_iter().collect();
        assert_eq!(emitted, events);
    }
}
