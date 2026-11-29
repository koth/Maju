use acp_core::{ClientEvent, CodexAppServerSessionConfig, SessionConfig, SessionHandle};
use codex_app_server_bridge::CodexAppServerBridge;
use std::sync::Arc;
use std::time::{Duration, Instant};
use workspace_model::MessageRole;

#[test]
fn ephemeral_title_helper_updates_title_without_visible_transcript() {
    let Some(binary) = std::env::var_os("KODEX_MOCK_CODEX_BINARY") else {
        eprintln!("skipping title test: KODEX_MOCK_CODEX_BINARY is not set");
        return;
    };
    let scenario = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tools/mock-codex-app-server/fixtures/scenarios/bridge-title.json"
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
        log_id: "bridge-title".into(),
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
    wait_started(&mut handle);

    let mut events = handle.send_prompt("Fix auth").unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline
        && !events
            .iter()
            .any(|event| matches!(event, ClientEvent::SessionTitleUpdated { .. }))
    {
        events.extend(handle.collect_pending_events());
        std::thread::sleep(Duration::from_millis(20));
    }

    assert!(events.iter().any(
        |event| matches!(event, ClientEvent::SessionTitleUpdated { title } if title == "重构认证流程")
    ));
    let assistant = events
        .iter()
        .filter_map(|event| match event {
            ClientEvent::MessageChunk { role, content } if *role == MessageRole::Assistant => {
                Some(content.as_str())
            }
            _ => None,
        })
        .collect::<String>();
    assert_eq!(
        assistant, "hi",
        "title helper transcript leaked into the main conversation"
    );
    assert!(!events.iter().any(|event| matches!(
        event,
        ClientEvent::MessageChunk { content, .. } if content.contains("重构认证流程")
    )));
    handle.shutdown();
}

fn wait_started(handle: &mut SessionHandle) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        if handle
            .collect_pending_events()
            .iter()
            .any(|event| matches!(event, ClientEvent::SessionStarted { .. }))
        {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("timed out waiting for scripted app-server startup");
}
