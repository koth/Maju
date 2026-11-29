mod common;

use common::MockProcess;
use serde_json::{json, Value};

fn initialize(mock: &mut MockProcess, id: Value) {
    mock.send(json!({
        "method": "initialize",
        "id": id,
        "params": {
            "clientInfo": {"name": "kodex", "title": "Kodex", "version": "0.1.0"},
            "capabilities": {"experimentalApi": true}
        }
    }));
    let response = mock.recv();
    assert_eq!(response["id"], id);
    assert!(response["result"]["userAgent"].is_string());
    mock.send(json!({"method": "initialized"}));
}

#[test]
fn stdio_agent_turn_additive_and_unknown_messages() {
    let mut mock = MockProcess::spawn("initialize-and-agent-turn.json");
    initialize(&mut mock, json!(0));

    mock.send(json!({
        "method": "thread/start",
        "id": 1,
        "params": {"model": "gpt-5.1-codex", "cwd": "/workspace"}
    }));
    let started = mock.recv();
    assert_eq!(started["id"], json!(1));
    assert_eq!(started["result"]["thread"]["id"], json!("thr_basic"));
    let notification = mock.recv_method("thread/started");
    assert_eq!(
        notification["params"]["thread"]["futureThreadField"],
        json!("additive")
    );
    assert_eq!(
        notification["trace"]["spanId"],
        json!("optional-envelope-metadata")
    );

    mock.send(json!({
        "method": "turn/start",
        "id": "turn-start-1",
        "params": {
            "threadId": "thr_basic",
            "input": [{"type": "text", "text": "Say hello"}]
        }
    }));
    let turn_response = mock.recv();
    assert_eq!(turn_response["id"], json!("turn-start-1"));
    assert_eq!(turn_response["result"]["turn"]["id"], json!("turn_basic_1"));
    mock.recv_method("turn/started");
    mock.recv_method("item/started");
    assert_eq!(
        mock.recv_method("item/agentMessage/delta")["params"]["delta"],
        json!("Hello, ")
    );
    assert_eq!(
        mock.recv_method("item/agentMessage/delta")["params"]["delta"],
        json!("world.")
    );
    let completed = mock.recv_method("item/completed");
    assert_eq!(completed["params"]["item"]["text"], json!("Hello, world."));
    assert_eq!(completed["params"]["item"]["futureItemField"][1], json!(2));
    mock.recv_method("future/codex/notification");
    let unknown = mock.recv_method("future/codex/request");
    assert_eq!(unknown["id"], json!(99));

    mock.send(json!({
        "id": 99,
        "error": {"code": -32601, "message": "Method not found"}
    }));
    let completed = mock.recv_method("turn/completed");
    assert_eq!(completed["params"]["turn"]["status"], json!("completed"));

    let stderr = mock.finish();
    assert!(stderr.contains("scenario \"initialize-and-agent-turn\" completed"));
    assert!(stderr.contains("-> {"));
    assert!(stderr.contains("<- {"));
}

#[test]
fn stdio_command_approval_and_out_of_order_server_request_answers() {
    let mut mock = MockProcess::spawn("command-approval.json");
    initialize(&mut mock, json!("init-string"));

    mock.send(json!({"method": "thread/start", "id": 10, "params": {}}));
    assert_eq!(mock.recv()["id"], json!(10));
    mock.recv_method("thread/started");

    mock.send(json!({
        "method": "turn/start",
        "id": 11,
        "params": {
            "threadId": "thr_approval",
            "input": [{"type": "text", "text": "Run the approved command"}]
        }
    }));
    assert_eq!(mock.recv()["id"], json!(11));
    mock.recv_method("turn/started");
    let started = mock.recv_method("item/started");
    assert_eq!(started["params"]["item"]["type"], json!("commandExecution"));
    assert_eq!(started["params"]["item"]["status"], json!("inProgress"));

    let approval = mock.recv_method("item/commandExecution/requestApproval");
    assert_eq!(approval["id"], json!("approval-command-1"));
    assert_eq!(approval["params"]["itemId"], json!("item_command_1"));
    assert_eq!(approval["params"]["approvalId"], json!("subcommand-0"));
    let unknown = mock.recv_method("future/codex/request");
    assert_eq!(unknown["id"], json!(500));

    // Answer the unknown request first. The approval must remain correlated by
    // its own string id rather than being mistaken for a client RPC response.
    mock.send(json!({
        "id": 500,
        "error": {"code": -32601, "message": "Method not found"}
    }));
    mock.send(json!({
        "id": "approval-command-1",
        "result": {"decision": "accept"}
    }));

    assert_eq!(
        mock.recv_method("serverRequest/resolved")["params"]["requestId"],
        json!("approval-command-1")
    );
    assert_eq!(
        mock.recv_method("item/commandExecution/outputDelta")["params"]["delta"],
        json!("approved output\n")
    );
    let item = mock.recv_method("item/completed");
    assert_eq!(item["params"]["item"]["status"], json!("completed"));
    assert_eq!(item["params"]["item"]["exitCode"], json!(0));
    assert_eq!(
        mock.recv_method("turn/completed")["params"]["turn"]["status"],
        json!("completed")
    );
    mock.finish();
}

#[test]
fn stdio_resume_steer_and_interrupt() {
    let mut mock = MockProcess::spawn("resume-steer-interrupt.json");
    initialize(&mut mock, json!(0));

    mock.send(json!({
        "method": "thread/resume",
        "id": "resume-1",
        "params": {"threadId": "thr_existing", "excludeTurns": true}
    }));
    let resumed = mock.recv();
    assert_eq!(resumed["id"], json!("resume-1"));
    assert_eq!(resumed["result"]["thread"]["id"], json!("thr_existing"));
    assert_eq!(resumed["result"]["thread"]["turns"], json!([]));
    mock.recv_method("thread/started");

    mock.send(json!({
        "method": "turn/start",
        "id": 20,
        "params": {
            "threadId": "thr_existing",
            "input": [{"type": "text", "text": "Start a resumable turn"}]
        }
    }));
    assert_eq!(mock.recv()["result"]["turn"]["id"], json!("turn_resume_1"));
    mock.recv_method("turn/started");
    mock.recv_method("item/started");

    mock.send(json!({
        "method": "turn/steer",
        "id": "steer-1",
        "params": {
            "threadId": "thr_existing",
            "expectedTurnId": "turn_resume_1",
            "input": [{"type": "text", "text": "Focus on cancellation next"}]
        }
    }));
    let steered = mock.recv();
    assert_eq!(steered["id"], json!("steer-1"));
    assert_eq!(steered["result"]["turnId"], json!("turn_resume_1"));
    mock.recv_method("item/agentMessage/delta");

    mock.send(json!({
        "method": "turn/interrupt",
        "id": 21,
        "params": {"threadId": "thr_existing", "turnId": "turn_resume_1"}
    }));
    assert_eq!(mock.recv(), json!({"id": 21, "result": {}}));
    mock.recv_method("item/completed");
    let interrupted = mock.recv_method("turn/completed");
    assert_eq!(
        interrupted["params"]["turn"]["status"],
        json!("interrupted")
    );
    assert_eq!(interrupted["params"]["turn"]["id"], json!("turn_resume_1"));
    mock.finish();
}

#[test]
fn stdio_reverse_order_ids_and_retryable_overload() {
    let mut mock = MockProcess::spawn("out-of-order-overload.json");
    initialize(&mut mock, json!(0));

    mock.send(json!({"method": "thread/start", "id": 1, "params": {}}));
    mock.recv_method("thread/started");
    mock.send(json!({
        "method": "thread/resume",
        "id": "1",
        "params": {"threadId": "thr_existing_out_of_order", "excludeTurns": true}
    }));

    let first = mock.recv();
    assert_eq!(first["id"], json!("1"));
    assert_eq!(
        first["result"]["responseMarker"],
        json!("resume-response-arrives-first")
    );
    let second = mock.recv();
    assert_eq!(second["id"], json!(1));
    assert_eq!(
        second["result"]["responseMarker"],
        json!("start-response-arrives-second")
    );
    assert_ne!(first["id"], second["id"]);

    mock.send(json!({
        "method": "turn/start",
        "id": 2,
        "params": {"threadId": "thr_new_out_of_order", "input": []}
    }));
    let overloaded = mock.recv();
    assert_eq!(overloaded["id"], json!(2));
    assert_eq!(overloaded["error"]["code"], json!(-32001));
    assert_eq!(
        overloaded["error"]["message"],
        json!("Server overloaded; retry later.")
    );
    assert_eq!(overloaded["error"]["data"]["retryable"], json!(true));
    mock.recv_method("future/codex/notification");

    mock.send(json!({
        "method": "turn/start",
        "id": "retry-turn",
        "params": {"threadId": "thr_new_out_of_order", "input": []}
    }));
    let retry = mock.recv();
    assert_eq!(retry["id"], json!("retry-turn"));
    assert_eq!(retry["result"]["turn"]["id"], json!("turn_after_retry"));
    mock.recv_method("turn/started");
    mock.recv_method("item/started");
    assert_eq!(
        mock.recv_method("item/reasoning/textDelta")["params"]["delta"],
        json!("Retry safely.")
    );
    mock.recv_method("item/completed");
    assert_eq!(
        mock.recv_method("turn/completed")["params"]["turn"]["status"],
        json!("completed")
    );
    mock.finish();
}
