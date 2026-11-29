use acp_core::{ClientEvent, CodexAppServerSessionConfig, SessionConfig, SessionHandle};
use codex_app_server_bridge::CodexAppServerBridge;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[test]
fn scripted_app_server_streams_one_prompt_turn_without_duplicate_text() {
    let Some(binary) = std::env::var_os("KODEX_MOCK_CODEX_BINARY") else {
        eprintln!("skipping scripted bridge test: KODEX_MOCK_CODEX_BINARY is not set");
        return;
    };
    let scenario = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tools/mock-codex-app-server/fixtures/scenarios/bridge-basic-turn.json"
    );
    let root = tempfile::tempdir().unwrap();
    let workspace = root.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();

    acp_core::set_codex_session_backend(Arc::new(CodexAppServerBridge::new()));
    let mut handle = SessionHandle::start(SessionConfig {
        workspace_root: workspace.display().to_string(),
        app_data_root: root.path().display().to_string(),
        model: "gpt-5.1-codex".into(),
        agent_command: "codex".into(),
        agent_env: Vec::new(),
        resume_session_id: None,
        log_id: "bridge-prompt".into(),
        acp_port: 0,
        remote_ssh: None,
        mcp_servers: Vec::new(),
        harness_endpoint: None,
        agent_preset: None,
        codex_app_server: Some(CodexAppServerSessionConfig {
            binary_path: binary.to_string_lossy().into_owned(),
            expected_version: "0.146.0".into(),
            expected_revision: codex_app_server_bridge::CODEX_APP_SERVER_REVISION.into(),
            replay_history: false,
            extra_args: vec!["--scenario".into(), scenario.into()],
        }),
    })
    .unwrap();

    let deadline = Instant::now() + Duration::from_secs(20);
    let mut started = false;
    while Instant::now() < deadline && !started {
        for event in handle.collect_pending_events() {
            match event {
                ClientEvent::SessionStarted { session_id } => {
                    assert_eq!(session_id, "thr_bridge");
                    started = true;
                }
                ClientEvent::Interrupted { reason } => panic!("startup interrupted: {reason}"),
                _ => {}
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(started, "timed out waiting for SessionStarted");

    let events = handle.send_prompt("Say hello").unwrap();
    let assistant = events
        .iter()
        .filter_map(|event| match event {
            ClientEvent::MessageChunk { content, .. } => Some(content.as_str()),
            _ => None,
        })
        .collect::<String>();
    assert_eq!(assistant, "Hello, world.");
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, ClientEvent::TurnFinished { .. }))
            .count(),
        1
    );
    assert!(events.iter().any(
        |event| matches!(event, ClientEvent::TurnFinished { stop_reason, .. } if stop_reason == "end_turn")
    ));
    assert!(events.iter().any(|event| matches!(
        event,
        ClientEvent::UsageUpdated { usage }
            if usage.scope == workspace_model::UsageEventScope::TurnDelta
                && usage.tokens.latency_ms.is_some()
    )));
    handle.shutdown();
}
