use acp_core::{ClientEvent, CodexAppServerSessionConfig, SessionConfig, SessionHandle};
use codex_app_server_bridge::CodexAppServerBridge;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[test]
fn consecutive_turns_keep_text_and_terminal_events_separate() {
    let scenario = fixture("bridge-two-turns.json");
    let Some((mut handle, _root)) = start(scenario, "continues") else {
        return;
    };
    wait_started(&mut handle);
    let first = handle.send_prompt("one").unwrap();
    assert_eq!(assistant_text(&first), "A");
    assert_eq!(terminal_count(&first), 1);
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut title_seen = false;
    while Instant::now() < deadline && !title_seen {
        title_seen = handle
            .collect_pending_events()
            .iter()
            .any(|event| matches!(event, ClientEvent::SessionTitleUpdated { .. }));
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        title_seen,
        "title helper did not settle before the second turn"
    );
    let mut second = handle.send_prompt("two").unwrap();
    assert_eq!(assistant_text(&second), "B", "second events: {second:?}");
    assert_eq!(terminal_count(&second), 1, "second events: {second:?}");
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline
        && !second.iter().any(
            |event| matches!(event, ClientEvent::SessionTitleUpdated { title } if title == "Second"),
        )
    {
        second.extend(handle.collect_pending_events());
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        second.iter().any(
            |event| matches!(event, ClientEvent::SessionTitleUpdated { title } if title == "Second")
        ),
        "latest title did not win: {second:?}"
    );
    handle.shutdown();
}

#[test]
fn mixed_workspace_reference_and_image_prompt_streams_without_title_helper() {
    let scenario = fixture("bridge-mixed.json");
    let Some((mut handle, root)) = start_with_workspace(scenario, "mixed") else {
        return;
    };
    std::fs::write(root.path().join("workspace/src.rs"), "fn main() {}\n").unwrap();
    let mut task = handle
        .send_prompt_content_async(vec![
            workspace_model::UserPromptContent::workspace_file("src.rs", None, None),
            workspace_model::UserPromptContent::Image {
                data: "aW1hZ2U=".into(),
                mime_type: "image/png".into(),
                name: Some("screen.png".into()),
                display_url: None,
                thumbnail_data: None,
                thumbnail_mime_type: None,
            },
        ])
        .unwrap();
    let mut events = Vec::new();
    while !task.is_finished() {
        events.extend(task.wait_for_events(&mut handle).unwrap());
    }
    events.extend(task.into_events());
    assert!(events.iter().any(
        |event| matches!(event, ClientEvent::MessageChunk { content, .. } if content == "mixed-ok")
    ));
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, ClientEvent::SessionTitleUpdated { .. }))
    );
    handle.shutdown();
}

fn start_with_workspace(
    scenario: String,
    log_id: &str,
) -> Option<(SessionHandle, tempfile::TempDir)> {
    let Some(binary) = std::env::var_os("KODEX_MOCK_CODEX_BINARY") else {
        return None;
    };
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
        log_id: log_id.into(),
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
            extra_args: vec!["--scenario".into(), scenario],
        }),
    })
    .unwrap();
    wait_started(&mut handle);
    Some((handle, root))
}

#[test]
fn process_crash_mid_turn_ends_prompt_with_interrupted() {
    let scenario = fixture("bridge-crash.json");
    let Some((mut handle, _root)) = start(scenario, "crash") else {
        return;
    };
    wait_started(&mut handle);
    let mut task = handle.send_prompt_async("crash").unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut events = Vec::new();
    while !task.is_finished() && Instant::now() < deadline {
        events.extend(task.wait_for_events(&mut handle).unwrap());
    }
    events.extend(task.into_events());
    assert!(
        events
            .iter()
            .any(|event| matches!(event, ClientEvent::Interrupted { .. })),
        "crash did not settle the prompt: {events:?}"
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && handle.is_alive() {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!handle.is_alive());
}

fn fixture(name: &str) -> String {
    format!(
        "{}/../../tools/mock-codex-app-server/fixtures/scenarios/{name}",
        env!("CARGO_MANIFEST_DIR")
    )
}

fn start(scenario: String, log_id: &str) -> Option<(SessionHandle, tempfile::TempDir)> {
    let Some(binary) = std::env::var_os("KODEX_MOCK_CODEX_BINARY") else {
        eprintln!("skipping continuity tests: KODEX_MOCK_CODEX_BINARY is not set");
        return None;
    };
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
        resume_session_id: None,
        log_id: log_id.into(),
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
            extra_args: vec!["--scenario".into(), scenario],
        }),
    })
    .unwrap();
    Some((handle, root))
}

fn assistant_text(events: &[ClientEvent]) -> String {
    events
        .iter()
        .filter_map(|event| match event {
            ClientEvent::MessageChunk { role, content }
                if *role == workspace_model::MessageRole::Assistant =>
            {
                Some(content.as_str())
            }
            _ => None,
        })
        .collect()
}

fn terminal_count(events: &[ClientEvent]) -> usize {
    events
        .iter()
        .filter(|event| matches!(event, ClientEvent::TurnFinished { .. }))
        .count()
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
