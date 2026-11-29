use acp_core::{ClientEvent, CodexAppServerSessionConfig, SessionConfig, SessionHandle};
use codex_app_server_bridge::CodexAppServerBridge;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[test]
fn normal_resume_keeps_thread_id_without_replaying_history() {
    let fixture = fixture("bridge-resume.json");
    let (mut handle, _root) = start("thr_existing", &fixture);
    let events = wait_for_start(&mut handle);
    assert!(events.iter().any(
        |event| matches!(event, ClientEvent::SessionStarted { session_id } if session_id == "thr_existing")
    ));
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, ClientEvent::MessageChunk { .. }))
    );
    handle.shutdown();
}

#[test]
fn missing_rollout_is_the_only_new_thread_fallback() {
    let fixture = fixture("bridge-resume-missing-fallback.json");
    let (mut handle, _root) = start("thr_missing", &fixture);
    let events = wait_for_start(&mut handle);
    assert!(events.iter().any(
        |event| matches!(event, ClientEvent::SessionStarted { session_id } if session_id == "thr_replacement")
    ));
    handle.shutdown();
}

#[test]
fn auth_error_never_starts_a_replacement_thread() {
    let fixture = fixture("bridge-resume-auth-error.json");
    let (mut handle, _root) = start("thr_auth", &fixture);
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut events = Vec::new();
    while Instant::now() < deadline && handle.is_alive() {
        events.extend(handle.collect_pending_events());
        std::thread::sleep(Duration::from_millis(20));
    }
    events.extend(handle.collect_pending_events());
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, ClientEvent::SessionStarted { .. }))
    );
    assert!(
        handle
            .last_error()
            .as_deref()
            .is_some_and(|error| error.contains("authentication required")),
        "unexpected last_error: {:?}",
        handle.last_error()
    );
}

fn fixture(name: &str) -> String {
    format!(
        "{}/../../tools/mock-codex-app-server/fixtures/scenarios/{name}",
        env!("CARGO_MANIFEST_DIR")
    )
}

fn start(resume_id: &str, scenario: &str) -> (SessionHandle, tempfile::TempDir) {
    let binary = std::env::var_os("KODEX_MOCK_CODEX_BINARY")
        .expect("KODEX_MOCK_CODEX_BINARY is required for resume tests");
    let root = tempfile::tempdir().unwrap();
    let workspace = root.path().join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    acp_core::set_codex_session_backend(Arc::new(CodexAppServerBridge::new()));
    let handle = SessionHandle::start(SessionConfig {
        workspace_root: workspace.display().to_string(),
        app_data_root: root.path().display().to_string(),
        model: "gpt-5.1-codex".into(),
        agent_command: "codex".into(),
        agent_env: Vec::new(),
        resume_session_id: Some(resume_id.into()),
        log_id: "bridge-resume".into(),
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
    (handle, root)
}

fn wait_for_start(handle: &mut SessionHandle) -> Vec<ClientEvent> {
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut events = Vec::new();
    while Instant::now() < deadline {
        events.extend(handle.collect_pending_events());
        if events
            .iter()
            .any(|event| matches!(event, ClientEvent::SessionStarted { .. }))
        {
            return events;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!(
        "timed out waiting for SessionStarted; last_error={:?}",
        handle.last_error()
    );
}
