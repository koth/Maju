use crate::envelope::{Envelope, RequestId};
use crate::scenario::{expand_templates, Scenario};
use crate::{MockError, Result};
use serde_json::Value;
use std::collections::HashMap;
use std::io::{BufRead, Write};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunReport {
    pub scenario_name: String,
    pub consumed: usize,
    pub emitted: usize,
}

/// Execute a scenario without any process or stdio assumptions.
pub fn run<R, W>(reader: R, writer: W, scenario: &Scenario) -> Result<RunReport>
where
    R: BufRead,
    W: Write,
{
    run_with_logger(reader, writer, scenario, |_| {})
}

/// Execute a scenario and send human-readable wire diagnostics to `logger`.
/// The binary passes `eprintln!`, keeping stdout exclusively JSONL.
pub fn run_with_logger<R, W, F>(
    mut reader: R,
    mut writer: W,
    scenario: &Scenario,
    mut logger: F,
) -> Result<RunReport>
where
    R: BufRead,
    W: Write,
    F: FnMut(&str),
{
    scenario.validate()?;
    logger(&format!("scenario {:?} started", scenario.name));

    let mut step_ids = HashMap::<String, RequestId>::new();
    let mut consumed = 0;
    let mut emitted = 0;

    for step in &scenario.steps {
        let (value, envelope) = loop {
            let mut line = String::new();
            let bytes = reader.read_line(&mut line).map_err(|error| {
                MockError::new(format!("failed reading step {:?}: {error}", step.name))
            })?;
            if bytes == 0 {
                return Err(MockError::new(format!(
                    "unexpected EOF while waiting for step {:?} ({:?})",
                    step.name, step.expect.kind
                )));
            }
            if line.trim().is_empty() {
                logger("ignored blank input line");
                continue;
            }
            logger(&format!("<- {}", line.trim_end()));
            let value: Value = serde_json::from_str(&line).map_err(|error| {
                MockError::new(format!(
                    "step {:?} received invalid JSON: {error}",
                    step.name
                ))
            })?;
            let envelope = Envelope::from_value(value.clone()).map_err(|error| {
                MockError::new(format!(
                    "step {:?} received invalid envelope: {error}",
                    step.name
                ))
            })?;
            break (value, envelope);
        };

        step.expect.assert_matches(&envelope).map_err(|error| {
            MockError::new(format!(
                "step {:?} did not match input {value}: {error}",
                step.name
            ))
        })?;
        consumed += 1;

        let current_id = envelope.id().cloned();
        if let Some(id) = &current_id {
            step_ids.insert(step.name.clone(), id.clone());
        }

        for message in &step.send {
            let message = expand_templates(message, current_id.as_ref(), &step_ids)
                .map_err(|error| MockError::new(format!("step {:?}: {error}", step.name)))?;
            Envelope::from_value(message.clone()).map_err(|error| {
                MockError::new(format!(
                    "step {:?} generated an invalid envelope: {error}",
                    step.name
                ))
            })?;
            let encoded = serde_json::to_string(&message)?;
            logger(&format!("-> {encoded}"));
            writer.write_all(encoded.as_bytes())?;
            writer.write_all(b"\n")?;
            writer.flush()?;
            emitted += 1;
        }
    }

    logger(&format!(
        "scenario {:?} completed: {consumed} consumed, {emitted} emitted",
        scenario.name
    ));
    Ok(RunReport {
        scenario_name: scenario.name.clone(),
        consumed,
        emitted,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Cursor;

    #[test]
    fn executes_out_of_order_and_bidirectional_scenario() {
        let scenario = Scenario::from_json_str(
            r#"{
                "name": "out-of-order-unit",
                "steps": [
                    {
                        "name": "numeric-request",
                        "expect": {"kind": "request", "method": "thread/start", "id": 1},
                        "send": []
                    },
                    {
                        "name": "string-request",
                        "expect": {"kind": "request", "method": "thread/resume", "id": "1"},
                        "send": [
                            {"id": "${request.id}", "result": {"order": 1}},
                            {"id": "${steps.numeric-request.id}", "result": {"order": 2}},
                            {"method": "future/notification", "params": {"additive": true}},
                            {"method": "item/commandExecution/requestApproval", "id": "approval-1", "params": {}}
                        ]
                    },
                    {
                        "name": "approval-response",
                        "expect": {
                            "kind": "response",
                            "id": "approval-1",
                            "result": {"decision": "accept"}
                        },
                        "send": [{"method": "turn/completed", "params": {"status": "completed"}}]
                    }
                ]
            }"#,
        )
        .unwrap();
        let input = concat!(
            "{\"method\":\"thread/start\",\"id\":1,\"params\":{}}\n",
            "{\"method\":\"thread/resume\",\"id\":\"1\",\"params\":{\"threadId\":\"thr_1\"}}\n",
            "{\"id\":\"approval-1\",\"result\":{\"decision\":\"accept\"}}\n"
        );
        let mut output = Vec::new();
        let report = run(Cursor::new(input), &mut output, &scenario).unwrap();
        assert_eq!(report.consumed, 3);
        assert_eq!(report.emitted, 5);

        let lines = String::from_utf8(output).unwrap();
        assert!(!lines.contains("jsonrpc"));
        let messages = lines
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(messages[0]["id"], json!("1"));
        assert_eq!(messages[0]["result"]["order"], json!(1));
        assert_eq!(messages[1]["id"], json!(1));
        assert_eq!(messages[1]["result"]["order"], json!(2));
        assert_eq!(messages[2]["method"], json!("future/notification"));
        assert_eq!(
            messages[3]["method"],
            json!("item/commandExecution/requestApproval")
        );
        assert_eq!(messages[4]["method"], json!("turn/completed"));
    }

    #[test]
    fn mismatch_is_an_error_and_does_not_write_stdout() {
        let scenario = Scenario::from_json_str(
            r#"{
                "name": "strict",
                "steps": [{
                    "name": "initialize",
                    "expect": {"kind": "request", "method": "initialize", "id": 0},
                    "send": [{"id": "${request.id}", "result": {}}]
                }]
            }"#,
        )
        .unwrap();
        let mut output = Vec::new();
        let error = run(
            Cursor::new("{\"method\":\"initialized\"}\n"),
            &mut output,
            &scenario,
        )
        .unwrap_err();
        assert!(error.to_string().contains("expected Request"));
        assert!(output.is_empty());
    }

    #[test]
    fn eof_identifies_the_unfinished_step() {
        let scenario = Scenario::from_json_str(
            r#"{
                "name": "eof",
                "steps": [{
                    "name": "initialize",
                    "expect": {"kind": "request", "method": "initialize"}
                }]
            }"#,
        )
        .unwrap();
        let error = run(Cursor::new(""), Vec::new(), &scenario).unwrap_err();
        assert!(error.to_string().contains("unexpected EOF"));
        assert!(error.to_string().contains("initialize"));
    }
}
