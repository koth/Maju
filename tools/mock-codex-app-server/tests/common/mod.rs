#![allow(dead_code)]

use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const IO_TIMEOUT: Duration = Duration::from_secs(10);

pub fn scenario_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join("scenarios")
        .join(name)
}

pub struct MockProcess {
    child: Child,
    stdin: Option<ChildStdin>,
    stderr: Option<ChildStderr>,
    lines: Receiver<std::io::Result<String>>,
    reader: Option<JoinHandle<()>>,
    finished: bool,
}

impl MockProcess {
    pub fn spawn(scenario_file: &str) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_mock-codex-app-server"))
            .arg("--scenario")
            .arg(scenario_path(scenario_file))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn mock-codex-app-server");
        let stdin = child.stdin.take().expect("mock stdin");
        let stderr = child.stderr.take().expect("mock stderr");
        let stdout = child.stdout.take().expect("mock stdout");
        let (sender, receiver) = std::sync::mpsc::channel();
        let reader = std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        Self {
            child,
            stdin: Some(stdin),
            stderr: Some(stderr),
            lines: receiver,
            reader: Some(reader),
            finished: false,
        }
    }

    pub fn send(&mut self, value: Value) {
        assert!(value.get("jsonrpc").is_none(), "test input used jsonrpc");
        let stdin = self.stdin.as_mut().expect("mock stdin is open");
        serde_json::to_writer(&mut *stdin, &value).expect("encode test input");
        stdin.write_all(b"\n").expect("write test input newline");
        stdin.flush().expect("flush test input");
    }

    pub fn recv(&mut self) -> Value {
        let line = match self.lines.recv_timeout(IO_TIMEOUT) {
            Ok(Ok(line)) => line,
            Ok(Err(error)) => panic!("failed reading mock stdout: {error}"),
            Err(RecvTimeoutError::Timeout) => panic!("timed out waiting for mock stdout"),
            Err(RecvTimeoutError::Disconnected) => panic!("mock stdout closed unexpectedly"),
        };
        let value: Value = serde_json::from_str(&line)
            .unwrap_or_else(|error| panic!("stdout was not JSONL ({error}): {line:?}"));
        assert!(
            value.get("jsonrpc").is_none(),
            "wire output included jsonrpc: {value}"
        );
        value
    }

    pub fn recv_method(&mut self, method: &str) -> Value {
        let value = self.recv();
        assert_eq!(value["method"], Value::String(method.into()), "{value}");
        value
    }

    pub fn finish(mut self) -> String {
        self.stdin.take();
        let deadline = Instant::now() + IO_TIMEOUT;
        let status = loop {
            if let Some(status) = self.child.try_wait().expect("poll mock process") {
                break status;
            }
            if Instant::now() >= deadline {
                let _ = self.child.kill();
                let _ = self.child.wait();
                self.finished = true;
                panic!("mock process did not exit after scenario completion");
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        self.finished = true;
        if let Some(reader) = self.reader.take() {
            reader.join().expect("join mock stdout reader");
        }
        let remaining = self.lines.try_iter().collect::<Vec<_>>();
        assert!(
            remaining.is_empty(),
            "unconsumed stdout lines: {remaining:?}"
        );

        let mut stderr = String::new();
        self.stderr
            .take()
            .expect("mock stderr")
            .read_to_string(&mut stderr)
            .expect("read mock stderr");
        assert!(status.success(), "mock exited with {status}: {stderr}");
        stderr
    }
}

impl Drop for MockProcess {
    fn drop(&mut self) {
        if !self.finished {
            self.stdin.take();
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}
