use acp_core::{ClientEvent, CodexAppServerSessionConfig, SessionConfig, SessionHandle};
use codex_app_server_bridge::CodexAppServerBridge;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[test]
fn provider_reconnect_resumes_same_thread_and_keeps_new_provider() {
    let Some(binary) = std::env::var_os("KODEX_MOCK_CODEX_BINARY") else {
        eprintln!("skipping reconnect test: KODEX_MOCK_CODEX_BINARY is not set");
        return;
    };
    let scenario_dir = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tools/mock-codex-app-server/fixtures/scenarios"
    );
    let root = tempfile::tempdir().unwrap();
    let state = root.path().join("state");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::copy(
        format!("{scenario_dir}/bridge-reconnect-1.json"),
        state.join("1.json"),
    )
    .unwrap();
    std::fs::copy(
        format!("{scenario_dir}/bridge-reconnect-2.json"),
        state.join("2.json"),
    )
    .unwrap();
    std::fs::write(state.join("next"), "1").unwrap();
    let workspace = root.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();

    acp_core::set_codex_session_backend(Arc::new(CodexAppServerBridge::new()));
    let mut handle = SessionHandle::start(SessionConfig {
        workspace_root: workspace.display().to_string(),
        app_data_root: root.path().display().to_string(),
        model: "gpt-5.1-codex".into(),
        agent_command: "codex".into(),
        agent_env: vec![("KODEX_TEST_PROXY".into(), "http://127.0.0.1:17851".into())],
        resume_session_id: None,
        log_id: "bridge-reconnect".into(),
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
            extra_args: vec![
                "--scenario-state".into(),
                state.display().to_string(),
                "--require-env".into(),
                "KODEX_TEST_PROXY".into(),
            ],
        }),
    })
    .unwrap();
    wait_started(&mut handle);

    let switched = handle.set_model("gpt-5.1", Some("venus".into())).unwrap();
    assert!(switched.iter().any(|event| matches!(
        event,
        ClientEvent::SessionConfigUpdated { state }
            if state.controls.iter().any(|control| control.id == "model"
                && control.current_value_id == "gpt-5.1")
    )));

    // The second switch must use thread/settings/update on the same reconnected
    // process (scenario 2 asserts it), not start a third process.
    let same_provider = handle.set_model("gpt-5.1", Some("venus".into())).unwrap();
    assert!(
        same_provider
            .iter()
            .any(|event| matches!(event, ClientEvent::SessionConfigUpdated { .. }))
    );
    handle.shutdown();
}

#[test]
fn provider_reconnect_without_rollout_starts_a_new_thread() {
    let Some(binary) = std::env::var_os("KODEX_MOCK_CODEX_BINARY") else {
        return;
    };
    let scenario_dir = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tools/mock-codex-app-server/fixtures/scenarios"
    );
    let root = tempfile::tempdir().unwrap();
    let state = root.path().join("state");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::copy(
        format!("{scenario_dir}/bridge-reconnect-1.json"),
        state.join("1.json"),
    )
    .unwrap();
    std::fs::copy(
        format!("{scenario_dir}/bridge-reconnect-missing-2.json"),
        state.join("2.json"),
    )
    .unwrap();
    std::fs::write(state.join("next"), "1").unwrap();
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
        log_id: "bridge-reconnect-missing".into(),
        acp_port: 0,
        remote_ssh: None,
        mcp_servers: Vec::new(),
        harness_endpoint: None,
        agent_preset: None,
        codex_app_server: Some(CodexAppServerSessionConfig {
            binary_path: binary.to_string_lossy().into_owned(),
            expected_version: "latest".into(),
            expected_revision: codex_app_server_bridge::CODEX_APP_SERVER_REVISION.into(),
            replay_history: false,
            extra_args: vec!["--scenario-state".into(), state.display().to_string()],
        }),
    })
    .unwrap();
    wait_started(&mut handle);

    handle.set_model("gpt-5.1", Some("venus".into())).unwrap();
    let events = handle.set_model("gpt-5.1", Some("venus".into())).unwrap();
    assert!(
        events
            .iter()
            .any(|event| matches!(event, ClientEvent::SessionConfigUpdated { .. }))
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
    panic!(
        "timed out waiting for scripted app-server startup; last_error={:?}",
        handle.last_error()
    );
}
