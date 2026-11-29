use acp_core::{ClientEvent, CodexAppServerSessionConfig, SessionConfig, SessionHandle};
use codex_app_server_bridge::CodexAppServerBridge;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[test]
fn build_mode_scripted_source_write_declines_and_steers_apply_patch() {
    let Some(binary) = std::env::var_os("KODEX_MOCK_CODEX_BINARY") else {
        eprintln!("skipping guidance test: KODEX_MOCK_CODEX_BINARY is not set");
        return;
    };
    let scenario = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tools/mock-codex-app-server/fixtures/scenarios/bridge-apply-patch-guidance.json"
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
        log_id: "bridge-guidance".into(),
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

    let events = handle.send_prompt("Write source").unwrap();
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, ClientEvent::ToolPermissionRequest { .. })),
        "safe host policy must not ask the user for a scripted source write"
    );
    assert!(events.iter().any(|event| matches!(
        event,
        ClientEvent::MessageChunk { role, content }
            if *role == workspace_model::MessageRole::System && content.contains("apply_patch")
    )));
    assert!(
        events
            .iter()
            .any(|event| matches!(event, ClientEvent::TurnFinished { .. }))
    );
    handle.shutdown();
}

#[test]
fn guidance_steer_after_turn_completion_is_ignored_without_hanging() {
    let Some(binary) = std::env::var_os("KODEX_MOCK_CODEX_BINARY") else {
        return;
    };
    let scenario = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tools/mock-codex-app-server/fixtures/scenarios/bridge-guidance-race.json"
    );
    let root = tempfile::tempdir().unwrap();
    let workspace = root.path().join("workspace");
    std::fs::create_dir_all(workspace.join("src")).unwrap();
    std::fs::write(workspace.join("src/main.rs"), "fn main() {}\n").unwrap();
    acp_core::set_codex_session_backend(Arc::new(CodexAppServerBridge::new()));
    let mut handle = SessionHandle::start(SessionConfig {
        workspace_root: workspace.display().to_string(),
        app_data_root: root.path().display().to_string(),
        model: "gpt-5.1-codex".into(),
        agent_command: "codex".into(),
        agent_env: Vec::new(),
        resume_session_id: None,
        log_id: "bridge-guidance-race".into(),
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
    let mut task = handle
        .send_prompt_content_async(vec![workspace_model::UserPromptContent::WorkspaceFile {
            path: "src/main.rs".into(),
            start_line: None,
            end_line: None,
        }])
        .unwrap();
    let mut events = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !task.is_finished() && Instant::now() < deadline {
        events.extend(task.wait_for_events(&mut handle).unwrap());
    }
    events.extend(task.into_events());
    assert!(events.iter().any(|event| matches!(
        event,
        ClientEvent::MessageChunk { role, content }
            if *role == workspace_model::MessageRole::System && content.contains("apply_patch")
    )));
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, ClientEvent::TurnFinished { .. }))
            .count(),
        1
    );
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, ClientEvent::ToolPermissionRequest { .. })),
        "guidance must not surface a permission prompt"
    );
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
