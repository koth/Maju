use acp_core::{ClientEvent, CodexAppServerSessionConfig, SessionConfig, SessionHandle};
use codex_app_server_bridge::CodexAppServerBridge;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[test]
fn command_approval_round_trip_unblocks_the_turn() {
    let Some(binary) = std::env::var_os("KODEX_MOCK_CODEX_BINARY") else {
        eprintln!("skipping approval bridge test: KODEX_MOCK_CODEX_BINARY is not set");
        return;
    };
    let scenario = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tools/mock-codex-app-server/fixtures/scenarios/bridge-command-approval.json"
    );
    let root = tempfile::tempdir().unwrap();
    let workspace = root.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();

    acp_core::set_codex_session_backend(Arc::new(CodexAppServerBridge::new()));
    let mut handle = start_handle(
        binary.to_string_lossy().into_owned(),
        scenario,
        &workspace,
        root.path(),
    );

    let mut task = handle.send_prompt_async("Run a command").unwrap();
    let mut saw_permission = false;
    let mut events = Vec::new();
    while !task.is_finished() {
        let ready = task.wait_for_events(&mut handle).unwrap();
        for event in ready {
            if let ClientEvent::ToolPermissionRequest { id, .. } = &event {
                assert_eq!(id, "cmd-1");
                saw_permission = true;
                let delivered = handle
                    .resolve_permission(id, Some("accept".into()), None, None)
                    .unwrap();
                assert!(delivered);
            }
            events.push(event);
        }
    }
    events.extend(task.into_events());

    assert!(saw_permission, "bridge never surfaced the command approval");
    assert!(events.iter().any(|event| matches!(
        event,
        ClientEvent::ToolStarted { id, .. } if id == "cmd-1"
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        ClientEvent::ToolProgress { id, content } if id == "cmd-1" && content.contains("ok")
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        ClientEvent::ToolCompleted { id, terminal_output: Some(output), .. }
            if id == "cmd-1" && output.exit_code == Some(0)
    )));
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, ClientEvent::TurnFinished { .. }))
            .count(),
        1
    );
    handle.shutdown();
}

#[test]
fn shutdown_during_pending_approval_does_not_hang_or_leave_a_process() {
    let Some(binary) = std::env::var_os("KODEX_MOCK_CODEX_BINARY") else {
        eprintln!("skipping pending-approval shutdown test: fake server not set");
        return;
    };
    let scenario = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tools/mock-codex-app-server/fixtures/scenarios/bridge-command-approval.json"
    );
    let root = tempfile::tempdir().unwrap();
    let workspace = root.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    acp_core::set_codex_session_backend(Arc::new(CodexAppServerBridge::new()));
    let mut handle = start_handle(
        binary.to_string_lossy().into_owned(),
        scenario,
        &workspace,
        root.path(),
    );
    let mut task = handle.send_prompt_async("Run a command").unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut pending = false;
    while Instant::now() < deadline && !pending {
        pending = task
            .wait_for_events(&mut handle)
            .unwrap()
            .iter()
            .any(|event| matches!(event, ClientEvent::ToolPermissionRequest { .. }));
    }
    assert!(pending, "approval was never surfaced");
    handle.shutdown();
    assert!(!handle.is_alive());
}

#[test]
fn externally_resolved_approval_cancels_the_pending_card() {
    let Some(binary) = std::env::var_os("KODEX_MOCK_CODEX_BINARY") else {
        eprintln!("skipping external-resolution test: fake server not set");
        return;
    };
    let scenario = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tools/mock-codex-app-server/fixtures/scenarios/bridge-external-resolved.json"
    );
    let root = tempfile::tempdir().unwrap();
    let workspace = root.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    acp_core::set_codex_session_backend(Arc::new(CodexAppServerBridge::new()));
    let mut handle = start_handle(
        binary.to_string_lossy().into_owned(),
        scenario,
        &workspace,
        root.path(),
    );
    let events = handle.send_prompt("Run externally resolved").unwrap();
    assert!(events.iter().any(|event| matches!(
        event,
        ClientEvent::ToolPermissionResolved { id, outcome }
            if id == "cmd-resolved" && outcome == "resolved"
    )));
    assert!(
        events
            .iter()
            .any(|event| matches!(event, ClientEvent::TurnFinished { .. }))
    );
    handle.shutdown();
}

fn start_handle(
    binary: String,
    scenario: &str,
    workspace: &std::path::Path,
    app_data: &std::path::Path,
) -> SessionHandle {
    let mut handle = SessionHandle::start(SessionConfig {
        workspace_root: workspace.display().to_string(),
        app_data_root: app_data.display().to_string(),
        model: "gpt-5.1-codex".into(),
        agent_command: "codex".into(),
        agent_env: Vec::new(),
        resume_session_id: None,
        log_id: "bridge-approval".into(),
        acp_port: 0,
        remote_ssh: None,
        mcp_servers: Vec::new(),
        harness_endpoint: None,
        agent_preset: None,
        codex_app_server: Some(CodexAppServerSessionConfig {
            binary_path: binary,
            expected_version: "0.146.0".into(),
            expected_revision: codex_app_server_bridge::CODEX_APP_SERVER_REVISION.into(),
            replay_history: false,
            extra_args: vec!["--scenario".into(), scenario.into()],
        }),
    })
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        if handle
            .collect_pending_events()
            .iter()
            .any(|event| matches!(event, ClientEvent::SessionStarted { .. }))
        {
            return handle;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("timed out waiting for scripted app-server startup");
}
