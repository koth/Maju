//! Blocking-thread line I/O for child-process standard streams.
//!
//! The public types in this module use only standard IO/channel and `futures`
//! traits. Protocol adapters decide how to interpret the lines.

use futures::channel::mpsc as futures_mpsc;
use std::io::{BufRead, BufReader, Write};
use std::process::{ChildStderr, ChildStdin, ChildStdout};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;

/// Newline-delimited stdout values produced by [`StdioLineIo`].
pub type StdoutLineStream = futures_mpsc::UnboundedReceiver<std::io::Result<String>>;

/// Serialized sender for newline-delimited child stdin writes.
#[derive(Clone)]
pub struct StdinLineWriter {
    tx: mpsc::Sender<String>,
}

impl StdinLineWriter {
    /// Queue one line. The writer thread appends `\n` and flushes the pipe.
    pub fn send_line(&self, line: impl Into<String>) -> std::io::Result<()> {
        self.tx
            .send(line.into())
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::BrokenPipe, "child stdin closed"))
    }

    /// Adapt this sender to a protocol-independent `futures::Sink<String>`.
    pub fn into_sink(self) -> impl futures::Sink<String, Error = std::io::Error> {
        futures::sink::unfold(self, |writer, line: String| async move {
            writer.send_line(line)?;
            Ok::<_, std::io::Error>(writer)
        })
    }
}

/// Keeps child stdin open while a protocol connection is still alive.
///
/// Hold this guard for the full process/protocol lifetime. Dropping every
/// guard lets the keepalive thread close stdin after queued writes finish.
#[must_use = "stdin closes when the keepalive guard is dropped"]
pub struct StdinKeepalive {
    _tx: mpsc::Sender<()>,
}

/// Owned stdio line channels for one child process.
pub struct StdioLineIo {
    stdin_writer: StdinLineWriter,
    stdout_lines: StdoutLineStream,
    stdin_keepalive: StdinKeepalive,
}

impl StdioLineIo {
    /// Start stdout reading and serialized stdin writing on dedicated threads.
    pub fn new(stdin: ChildStdin, stdout: ChildStdout) -> Self {
        let (stdout_tx, stdout_lines) = futures_mpsc::unbounded::<std::io::Result<String>>();
        thread::spawn(move || read_stdout_lines(stdout, stdout_tx));

        let (stdin_tx, stdin_rx) = mpsc::channel::<String>();
        let shared_stdin = Arc::new(Mutex::new(Some(stdin)));
        let keepalive_stdin = shared_stdin.clone();
        let (stdin_keepalive_tx, stdin_keepalive_rx) = mpsc::channel::<()>();
        thread::spawn(move || {
            let _ = stdin_keepalive_rx.recv();
            if let Ok(mut guard) = keepalive_stdin.lock() {
                guard.take();
            }
        });
        thread::spawn(move || write_stdin_lines(shared_stdin, stdin_rx));

        Self {
            stdin_writer: StdinLineWriter { tx: stdin_tx },
            stdout_lines,
            stdin_keepalive: StdinKeepalive {
                _tx: stdin_keepalive_tx,
            },
        }
    }

    /// Split into writer, stdout stream, and the stdin lifetime guard.
    pub fn split(self) -> (StdinLineWriter, StdoutLineStream, StdinKeepalive) {
        (self.stdin_writer, self.stdout_lines, self.stdin_keepalive)
    }
}

/// Collect all child stderr on a dedicated thread.
///
/// The returned channel receives one string after EOF, with lines joined by
/// `\n`; this preserves the diagnostics behavior of the existing transports.
pub fn spawn_stderr_collector(stderr: ChildStderr) -> mpsc::Receiver<String> {
    let (tx, rx) = mpsc::channel::<String>();
    thread::spawn(move || collect_stderr(stderr, tx));
    rx
}

fn read_stdout_lines(
    stdout: ChildStdout,
    tx: futures_mpsc::UnboundedSender<std::io::Result<String>>,
) {
    let mut reader = BufReader::new(stdout);
    loop {
        let mut line = String::new();
        match reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {
                trim_line_ending(&mut line);
                if tx.unbounded_send(Ok(line)).is_err() {
                    break;
                }
            }
            Err(err) => {
                let _ = tx.unbounded_send(Err(err));
                break;
            }
        }
    }
}

/// Keep diagnostic stderr bounded even if a child process misbehaves and
/// writes indefinitely. The stream is still drained so the child cannot block.
const MAX_STDERR_BYTES: usize = 64 * 1024;

fn collect_stderr(stderr: ChildStderr, tx: mpsc::Sender<String>) {
    let mut reader = BufReader::new(stderr);
    let mut collected = String::new();
    let mut truncated = false;
    loop {
        let mut line = String::new();
        match reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {
                trim_line_ending(&mut line);
                if collected.len() >= MAX_STDERR_BYTES {
                    truncated = true;
                    continue;
                }
                let remaining = MAX_STDERR_BYTES - collected.len();
                let mut append = line.as_str();
                if append.len() > remaining {
                    let mut end = remaining;
                    while end > 0 && !append.is_char_boundary(end) {
                        end -= 1;
                    }
                    append = &append[..end];
                    truncated = true;
                }
                if !collected.is_empty() {
                    collected.push('\n');
                }
                collected.push_str(append);
            }
            Err(_) => break,
        }
    }
    if truncated {
        collected.push_str("\n[stderr truncated]");
    }
    let _ = tx.send(collected);
}

fn write_stdin_lines(shared_stdin: Arc<Mutex<Option<ChildStdin>>>, rx: mpsc::Receiver<String>) {
    for line in rx {
        let Ok(mut guard) = shared_stdin.lock() else {
            break;
        };
        let Some(ref mut stdin) = *guard else {
            break;
        };
        if stdin.write_all(line.as_bytes()).is_err() {
            break;
        }
        if stdin.write_all(b"\n").is_err() {
            break;
        }
        if stdin.flush().is_err() {
            break;
        }
    }
}

/// Remove one LF and its optional preceding CR from a line.
pub fn trim_line_ending(line: &mut String) {
    if line.ends_with('\n') {
        line.pop();
        if line.ends_with('\r') {
            line.pop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::trim_line_ending;

    #[test]
    fn trims_lf_and_crlf_without_removing_other_content() {
        let mut lf = "line\n".to_string();
        trim_line_ending(&mut lf);
        assert_eq!(lf, "line");

        let mut crlf = "line\r\n".to_string();
        trim_line_ending(&mut crlf);
        assert_eq!(crlf, "line");

        let mut bare_cr = "line\r".to_string();
        trim_line_ending(&mut bare_cr);
        assert_eq!(bare_cr, "line\r");
    }
}
