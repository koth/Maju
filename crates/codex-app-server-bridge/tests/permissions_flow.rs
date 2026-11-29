use acp_core::{ClientEvent, CodexAppServerSessionConfig, SessionConfig, SessionHandle};
use codex_app_server_bridge::CodexAppServerBridge;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[test]
fn additional_permissions_grant_only_the_requested_profile() {
    let Some(binary) = std::env::var_os("KODEX_MOCK_CODEX_BINARY") else {
        eprintln!("skipping permissions test: KODEX_MOCK_CODEX_BINARY is not set");
        return;
    };
    let scenario = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tools/mock-codex-app-server/fixtures/scenarios/bridge-permissions.json"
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
        log_id: "bridge-permissions".into(),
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

    let mut task = handle.send_prompt_async("Need network").unwrap();
    let mut saw_request = false;
    let mut events = Vec::new();
    while !task.is_finished() {
        for event in task.wait_for_events(&mut handle).unwrap() {
            if let ClientEvent::ToolPermissionRequest {
                id, name, details, ..
            } = &event
            {
                assert_eq!(id, "network-permission");
                assert_eq!(name, "additional permissions");
                assert!(
                    details
                        .as_deref()
                        .is_some_and(|details| details.contains("network"))
                );
                saw_request = true;
                assert!(
                    handle
                        .resolve_permission(id, Some("accept".into()), None, None)
                        .unwrap()
                );
            }
            events.push(event);
        }
    }
    events.extend(task.into_events());
    assert!(saw_request);
    assert!(events.iter().any(|event| matches!(
        event,
        ClientEvent::ToolPermissionResolved { id, outcome }
            if id == "network-permission" && outcome == "accept"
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
