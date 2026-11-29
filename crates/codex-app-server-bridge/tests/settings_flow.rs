use acp_core::{ClientEvent, CodexAppServerSessionConfig, SessionConfig, SessionHandle};
use codex_app_server_bridge::CodexAppServerBridge;
use std::sync::Arc;
use std::time::{Duration, Instant};
use workspace_model::{SessionConfigCategory, SessionConfigState};

#[test]
fn model_pagination_and_reasoning_controls_emit_config_state() {
    let Some(binary) = std::env::var_os("KODEX_MOCK_CODEX_BINARY") else {
        eprintln!("skipping settings test: KODEX_MOCK_CODEX_BINARY is not set");
        return;
    };
    let scenario = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tools/mock-codex-app-server/fixtures/scenarios/bridge-settings.json"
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
        log_id: "bridge-settings".into(),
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
    let startup = wait_started(&mut handle);
    let state = startup
        .iter()
        .find_map(|event| match event {
            ClientEvent::SessionConfigUpdated { state } => Some(state.clone()),
            _ => None,
        })
        .expect("startup config state");
    let model = control(&state, SessionConfigCategory::Model);
    assert_eq!(model.choices.len(), 3, "second model page was not merged");
    assert!(model.choices.iter().any(|choice| choice.id == "o3"));
    let effort = control(&state, SessionConfigCategory::ThoughtLevel);
    assert_eq!(effort.current_value_id, "medium");

    let changed = handle.set_model("gpt-5.1", None).unwrap();
    let state = state_from(&changed);
    assert_eq!(
        control(&state, SessionConfigCategory::Model).current_value_id,
        "gpt-5.1"
    );

    let changed = handle
        .set_config_option("reasoning_effort", "high", None)
        .unwrap();
    let state = state_from(&changed);
    assert_eq!(
        control(&state, SessionConfigCategory::ThoughtLevel).current_value_id,
        "high"
    );
    handle.shutdown();
}

fn state_from(events: &[ClientEvent]) -> SessionConfigState {
    events
        .iter()
        .find_map(|event| match event {
            ClientEvent::SessionConfigUpdated { state } => Some(state.clone()),
            _ => None,
        })
        .expect("config state event")
}

fn control(
    state: &SessionConfigState,
    category: SessionConfigCategory,
) -> &workspace_model::SessionConfigControl {
    state
        .controls
        .iter()
        .find(|control| control.category == category)
        .expect("config control")
}

fn wait_started(handle: &mut SessionHandle) -> Vec<ClientEvent> {
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut events = Vec::new();
    while Instant::now() < deadline {
        events.extend(handle.collect_pending_events());
        if events
            .iter()
            .any(|event| matches!(event, ClientEvent::SessionConfigUpdated { .. }))
        {
            return events;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("timed out waiting for startup config state");
}
