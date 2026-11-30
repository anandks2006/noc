//! End-to-end tests for the `noc --page-worker` process boundary.
//!
//! These exercise the real child executable, the line-delimited JSON protocol,
//! and the orphan guard that makes a worker exit when its parent closes stdin.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use noc_spike::interactive::{Command as PageCommand, UiEvent};

struct Worker {
    child: Child,
    stdin: Option<ChildStdin>,
    events: Receiver<UiEvent>,
}

impl Worker {
    fn spawn(url: &str) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_noc"))
            .arg("--page-worker")
            .arg(url)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("spawn page worker");

        let stdout = child.stdout.take().expect("worker stdout");
        let stdin = child.stdin.take().expect("worker stdin");
        let (tx, events) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if line.trim().is_empty() {
                    continue;
                }
                match serde_json::from_str::<UiEvent>(&line) {
                    Ok(event) => {
                        if tx.send(event).is_err() {
                            break;
                        }
                    }
                    Err(e) => panic!("worker emitted invalid JSON: {e}\n{line}"),
                }
            }
        });

        Self {
            child,
            stdin: Some(stdin),
            events,
        }
    }

    fn send(&mut self, command: &PageCommand) {
        let json = serde_json::to_string(command).expect("encode command");
        let stdin = self.stdin.as_mut().expect("worker stdin still open");
        writeln!(stdin, "{json}").expect("write command");
        stdin.flush().expect("flush command");
    }

    fn wait_for_loaded(&self) -> String {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            match self.events.recv_timeout(remaining.min(Duration::from_millis(500))) {
                Ok(UiEvent::Loaded { snapshot, .. }) => return snapshot.text,
                Ok(UiEvent::Error(message)) => panic!("worker reported error: {message}"),
                Ok(_) => {}
                Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() >= deadline => {
                    panic!("timed out waiting for Loaded event")
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    panic!("worker exited before Loaded")
                }
            }
        }
    }

    fn wait_exit(&mut self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            if let Ok(Some(_)) = self.child.try_wait() {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        if let Ok(Some(_)) = self.child.try_wait() {
            return;
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Serve `html` for every request in the background and return its base URL.
fn serve_html(html: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind worker test server");
    let addr = listener.local_addr().expect("local_addr");
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                html.len(),
                html
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    format!("http://127.0.0.1:{}/", addr.port())
}

#[test]
fn page_worker_loads_a_page_over_the_json_protocol() {
    let url = serve_html(
        "<!DOCTYPE html><html><body><h1>worker-ok</h1><script>document.body.innerText = 'worker-ok';</script></body></html>",
    );
    let mut worker = Worker::spawn(&url);
    assert_eq!(worker.wait_for_loaded().trim(), "worker-ok");
    worker.send(&PageCommand::Quit);
    assert!(
        worker.wait_exit(Duration::from_secs(10)),
        "worker ignored the Quit command"
    );
}

#[test]
fn page_worker_exits_when_parent_closes_stdin() {
    let url = serve_html("<!DOCTYPE html><html><body>orphan-guard</body></html>");
    let mut worker = Worker::spawn(&url);
    assert!(worker.wait_for_loaded().contains("orphan-guard"));
    // Simulate the TUI process dying: the worker must not linger.
    drop(worker.stdin.take());
    assert!(
        worker.wait_exit(Duration::from_secs(10)),
        "worker survived stdin EOF (orphan guard failed)"
    );
}
