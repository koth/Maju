use acp_core::{ClientEvent, CodexAppServerSessionConfig, SessionConfig, SessionHandle};
use codex_app_server_bridge::CodexAppServerBridge;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[test]
fn two_codex_handles_own_independent_processes() {
    let Some(binary) = std::env::var_os("KODEX_MOCK_CODEX_BINARY") else {
        eprintln!("skipping two-handle test: KODEX_MOCK_CODEX_BINARY is not set");
        return;
    };
    let scenario = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tools/mock-codex-app-server/fixtures/scenarios/bridge-basic-turn.json"
    );
    acp_core::set_codex_session_backend(Arc::new(CodexAppServerBridge::new()));
    let root_a = tempfile::tempdir().unwrap();
    let root_b = tempfile::tempdir().unwrap();
    let mut first = start(
        binary.to_string_lossy().into_owned(),
        scenario,
        root_a.path(),
    );
    let mut second = start(
        binary.to_string_lossy().into_owned(),
        scenario,
        root_b.path(),
    );
    wait_started(&mut first);
    wait_started(&mut second);

    first.shutdown();
    assert!(second.is_alive());
    let events = second.send_prompt("Say hello").unwrap();
    assert!(events.iter().any(
        |event| matches!(event, ClientEvent::TurnFinished { stop_reason, .. } if stop_reason == "end_turn")
    ));
    second.shutdown();
}

#[test]
fn crash_in_one_handle_does_not_affect_the_other() {
    let Some(binary) = std::env::var_os("KODEX_MOCK_CODEX_BINARY") else {
        eprintln!("skipping crash-isolation test: fake server not set");
        return;
    };
    let crash = fixture("bridge-crash.json");
    let healthy = fixture("bridge-basic-turn.json");
    acp_core::set_codex_session_backend(Arc::new(CodexAppServerBridge::new()));
    let root_a = tempfile::tempdir().unwrap();
    let root_b = tempfile::tempdir().unwrap();
    let binary = binary.to_string_lossy().into_owned();
    let mut crashing = start(binary.clone(), &crash, root_a.path());
    let mut healthy_handle = start(binary, &healthy, root_b.path());
    wait_started(&mut crashing);
    wait_started(&mut healthy_handle);

    let mut task = crashing.send_prompt_async("crash").unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut events = Vec::new();
    while !task.is_finished() && Instant::now() < deadline {
        events.extend(task.wait_for_events(&mut crashing).unwrap());
    }
    events.extend(task.into_events());
    assert!(
        events
            .iter()
            .any(|event| matches!(event, ClientEvent::Interrupted { .. }))
    );
    assert!(healthy_handle.is_alive());
    let reply = healthy_handle.send_prompt("Say hello").unwrap();
    assert!(reply.iter().any(|event| matches!(
        event,
        ClientEvent::TurnFinished { stop_reason, .. } if stop_reason == "end_turn"
    )));
    healthy_handle.shutdown();
}

fn fixture(name: &str) -> String {
    format!(
        "{}/../../tools/mock-codex-app-server/fixtures/scenarios/{name}",
        env!("CARGO_MANIFEST_DIR")
    )
}

fn start(binary: String, scenario: &str, root: &std::path::Path) -> SessionHandle {
    let workspace = root.join("workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    SessionHandle::start(SessionConfig {
        workspace_root: workspace.display().to_string(),
        app_data_root: root.display().to_string(),
        model: "gpt-5.1-codex".into(),
        agent_command: "codex".into(),
        agent_env: Vec::new(),
        resume_session_id: None,
        log_id: "two-handles".into(),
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
    .unwrap()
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
    panic!("timed out waiting for SessionStarted");
}
