use super::prompt_content::prompt_capabilities_from_acp;
use super::session_titles::{
    advertised_session_list_capability, command_implies_codex_session_list,
    supports_session_list_title_sync, sync_session_title_from_list,
};
use crate::events::{ClientEvent, SessionConfig};
use crate::mapping::{
    append_runtime_event_log, emit_notification, is_session_state_update, session_config_from_parts,
};
use agent_client_protocol::schema::{
    ClientCapabilities, FileSystemCapabilities, Implementation, InitializeRequest,
    LoadSessionRequest, NewSessionRequest, NewSessionResponse, ProtocolVersion, SessionId,
    SessionNotification,
};
use agent_client_protocol::{ActiveSession, Agent, ConnectionTo, Dispatch};
use anyhow::anyhow;
use serde_json::json;
use std::path::PathBuf;
use std::sync::mpsc;
use workspace_model::{PromptInputCapabilities, SessionConfigState};

pub(super) struct StartedSession {
    pub(super) session: ActiveSession<'static, Agent>,
    pub(super) supports_session_list: bool,
    pub(super) prompt_capabilities: PromptInputCapabilities,
}

pub(super) async fn start_session(
    connection: &ConnectionTo<Agent>,
    config: &SessionConfig,
    tx_events: &mpsc::Sender<ClientEvent>,
) -> anyhow::Result<StartedSession> {
    let fs_read_text_file = should_advertise_client_fs_read_text_file(config);
    let init = InitializeRequest::new(ProtocolVersion::V1)
        .client_capabilities(
            ClientCapabilities::new()
                .fs(FileSystemCapabilities::new()
                    .read_text_file(fs_read_text_file)
                    .write_text_file(true))
                .terminal(true),
        )
        .client_info(Implementation::new("acp-editor", "0.1.0").title("ACP Editor Prototype"));

    let init_response = connection
        .send_request(init)
        .block_task()
        .await
        .map_err(|err| anyhow!(err.to_string()))?;

    let mut prompt_capabilities =
        prompt_capabilities_from_acp(&init_response.agent_capabilities.prompt_capabilities);
    prompt_capabilities.session_steer = command_implies_session_steer_support(config);
    let supports_load_session = init_response.agent_capabilities.load_session;
    let advertised_session_list =
        advertised_session_list_capability(&init_response.agent_capabilities);
    let codex_session_list_fallback =
        !advertised_session_list && command_implies_codex_session_list(config);
    let supports_session_list = supports_session_list_title_sync(config, advertised_session_list);
    append_runtime_event_log(
        config,
        "session/capabilities",
        &json!({
            "clientFsReadTextFile": fs_read_text_file,
            "clientFsWriteTextFile": true,
            "clientTerminal": true,
            "loadSession": supports_load_session,
            "sessionCapabilities": &init_response.agent_capabilities.session_capabilities,
            "advertisedSessionList": advertised_session_list,
            "codexAcpSessionListFallback": codex_session_list_fallback,
            "supportsSessionList": supports_session_list,
            "sessionSteer": prompt_capabilities.session_steer,
            "mcpServers": config.mcp_servers.len(),
        }),
    )?;
    let (mut session, initial_session_config) =
        if supports_load_session && config.resume_session_id.is_some() {
            match load_existing_session(connection, config).await {
                Ok(loaded) => loaded,
                Err(error) if should_fallback_from_session_load_error(&error) => {
                    let _ = append_runtime_event_log(
                        config,
                        "session/load_missing_fallback",
                        &json!({
                            "resumeSessionId": config.resume_session_id.as_deref(),
                            "error": error.to_string(),
                        }),
                    );
                    start_new_session(connection, config).await?
                }
                Err(error) => return Err(error),
            }
        } else {
            start_new_session(connection, config).await?
        };

    drain_initial_session_updates(&mut session, tx_events, config).await;

    let _ = tx_events.send(ClientEvent::SessionStarted {
        session_id: session.session_id().0.to_string(),
    });
    if supports_session_list {
        if let Err(error) =
            sync_session_title_from_list(config, tx_events, connection, session.session_id()).await
        {
            let _ = append_runtime_event_log(
                config,
                "session/list_title_sync_failed",
                &json!({
                    "phase": "startup",
                    "error": error.to_string(),
                }),
            );
        }
    }
    let _ = tx_events.send(ClientEvent::PromptCapabilitiesUpdated {
        capabilities: prompt_capabilities.clone(),
    });
    if initial_session_config.hydrated {
        let _ = tx_events.send(ClientEvent::SessionConfigUpdated {
            state: initial_session_config,
        });
    }

    Ok(StartedSession {
        session,
        supports_session_list,
        prompt_capabilities,
    })
}

fn should_advertise_client_fs_read_text_file(config: &SessionConfig) -> bool {
    if config.remote_ssh.is_none() {
        return true;
    }

    !config
        .agent_command
        .to_ascii_lowercase()
        .contains("codebuddy")
}

fn command_implies_session_steer_support(config: &SessionConfig) -> bool {
    let normalized = config.agent_command.to_ascii_lowercase();
    let basename = normalized
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(&normalized)
        .trim_matches(['"', '\'', '`']);

    basename.contains("codex-acp")
        || basename.contains("kodex-acp")
        || basename.contains("claude-agent-acp")
}

async fn load_existing_session(
    connection: &ConnectionTo<Agent>,
    config: &SessionConfig,
) -> anyhow::Result<(ActiveSession<'static, Agent>, SessionConfigState)> {
    let session_id_str = config
        .resume_session_id
        .as_ref()
        .ok_or_else(|| anyhow!("missing ACP session id for session/load"))?;
    let session_id: SessionId = session_id_str.clone().into();

    let load_req =
        LoadSessionRequest::new(session_id.clone(), PathBuf::from(&config.workspace_root))
            .mcp_servers(crate::to_acp_servers(&config.mcp_servers));
    let load_response = connection
        .send_request(load_req)
        .block_task()
        .await
        .map_err(|err| anyhow!(err.to_string()))?;
    let initial_session_config = session_config_from_parts(
        load_response.config_options,
        load_response.modes.as_ref(),
        load_response.models.as_ref(),
    );

    let fake_response = NewSessionResponse::new(session_id);
    let session = connection
        .attach_session(fake_response, Default::default())
        .map_err(|err| anyhow!(err.to_string()))?;
    Ok((session, initial_session_config))
}

async fn start_new_session(
    connection: &ConnectionTo<Agent>,
    config: &SessionConfig,
) -> anyhow::Result<(ActiveSession<'static, Agent>, SessionConfigState)> {
    let new_request = NewSessionRequest::new(PathBuf::from(&config.workspace_root))
        .mcp_servers(crate::to_acp_servers(&config.mcp_servers));
    let new_response = connection
        .send_request_to(Agent, new_request)
        .block_task()
        .await
        .map_err(|err| anyhow!(err.to_string()))?;
    let initial_session_config = session_config_from_parts(
        new_response.config_options.clone(),
        new_response.modes.as_ref(),
        new_response.models.as_ref(),
    );
    let session = connection
        .attach_session(new_response, Default::default())
        .map_err(|err| anyhow!(err.to_string()))?;
    Ok((session, initial_session_config))
}

fn should_fallback_from_session_load_error(error: &anyhow::Error) -> bool {
    is_missing_session_resource_error(&error.to_string())
}

fn is_missing_session_resource_error(message: &str) -> bool {
    let normalized = message.to_ascii_lowercase();
    normalized.contains("resource not found")
        || normalized.contains("session not found")
        || (normalized.contains("session") && normalized.contains("not found"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::RemoteSshSessionConfig;

    fn config(agent_command: &str, remote_ssh: bool) -> SessionConfig {
        SessionConfig {
            workspace_root: if remote_ssh {
                "/srv/project"
            } else {
                "/tmp/project"
            }
            .into(),
            app_data_root: "/tmp/kodex".into(),
            model: String::new(),
            agent_command: agent_command.into(),
            agent_env: Vec::new(),
            resume_session_id: None,
            log_id: String::new(),
            acp_port: 0,
            remote_ssh: remote_ssh.then(|| RemoteSshSessionConfig {
                ssh_target: "alice@example.com".into(),
                ssh_port: None,
                remote_workspace_root: "/srv/project".into(),
                local_port: 12345,
                remote_port: 23456,
                reverse_forwards: Vec::new(),
                ssh_command: None,
                ssh_password: None,
            }),
            mcp_servers: Vec::new(),
            harness_endpoint: None,
            agent_preset: None,
            codex_app_server: None,
        }
    }

    #[test]
    fn advertises_client_fs_read_for_local_agents() {
        assert!(should_advertise_client_fs_read_text_file(&config(
            "codebuddy --acp",
            false,
        )));
    }

    #[test]
    fn suppresses_client_fs_read_for_remote_codebuddy() {
        assert!(!should_advertise_client_fs_read_text_file(&config(
            "/home/alice/.kodex/remote-agents/codebuddy/current/bin/codebuddy --acp",
            true,
        )));
    }

    #[test]
    fn advertises_client_fs_read_for_other_remote_agents() {
        assert!(should_advertise_client_fs_read_text_file(&config(
            "codex-acp --acp",
            true,
        )));
    }

    #[test]
    fn mcp_servers_are_attached_to_new_and_load_requests() {
        let mcp_server = crate::http_mcp_server(
            "kodex-web-tools",
            "http://127.0.0.1:12345/mcp",
            [("x-kodex-web-tools-token", "token")],
        );
        let mut config = config("codex-acp --acp", false);
        config.resume_session_id = Some("session-1".to_string());
        config.mcp_servers = vec![mcp_server];

        let new_request = NewSessionRequest::new(PathBuf::from(&config.workspace_root))
            .mcp_servers(crate::to_acp_servers(&config.mcp_servers));
        let load_request = LoadSessionRequest::new(
            config.resume_session_id.clone().unwrap(),
            PathBuf::from(&config.workspace_root),
        )
        .mcp_servers(crate::to_acp_servers(&config.mcp_servers));

        let new_request_json = serde_json::to_value(new_request).unwrap();
        let load_request_json = serde_json::to_value(load_request).unwrap();

        assert_eq!(new_request_json["mcpServers"].as_array().unwrap().len(), 1);
        assert_eq!(load_request_json["mcpServers"].as_array().unwrap().len(), 1);
        assert!(new_request_json.to_string().contains("kodex-web-tools"));
        assert!(load_request_json.to_string().contains("kodex-web-tools"));
    }

    #[test]
    fn missing_session_resource_errors_can_fallback_to_new_session() {
        assert!(is_missing_session_resource_error(
            r#"Internal error: "Resource not found""#
        ));
        assert!(is_missing_session_resource_error(
            "failed to load session: session not found"
        ));
    }

    #[test]
    fn unrelated_session_load_errors_do_not_fallback() {
        assert!(!is_missing_session_resource_error(
            "failed to load config: No such file or directory"
        ));
        assert!(!is_missing_session_resource_error(
            "streamable-http ACP request failed with status 409 Conflict"
        ));
    }
}

async fn drain_initial_session_updates(
    session: &mut ActiveSession<'static, Agent>,
    tx_events: &mpsc::Sender<ClientEvent>,
    config: &SessionConfig,
) {
    // Some agents publish startup-only state, including slash commands, before
    // the first user prompt. The command loop is idle until a command arrives,
    // so drain a short initialization window and forward only state-like updates.
    loop {
        match tokio::time::timeout(std::time::Duration::from_millis(100), session.read_update())
            .await
        {
            Ok(Ok(update)) => {
                if let agent_client_protocol::SessionMessage::SessionMessage(dispatch) = update {
                    let _ = agent_client_protocol::util::MatchDispatch::new(dispatch)
                        .if_notification(async |notification: SessionNotification| {
                            if is_session_state_update(&notification.update) {
                                let _ = emit_notification(
                                    tx_events,
                                    &config.workspace_root,
                                    notification,
                                );
                            }
                            Ok(())
                        })
                        .await
                        .otherwise(|_dispatch: Dispatch| async { Ok(()) })
                        .await;
                }
            }
            Ok(Err(_)) | Err(_) => break,
        }
    }
}
