//! End-to-end tests for the `noc --page-worker` process boundary.
//!
//! These exercise the real child executable, the length-prefixed JSON protocol,
//! handshake, and the orphan guard that makes a worker exit when its parent
//! closes stdin.

use std::io::{BufReader, Read, Write};
use std::net::TcpListener;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use noc_spike::interactive::{
    read_frame, write_frame, Command as PageCommand, UiEvent, IPC_PROTOCOL_VERSION,
};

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
            let mut reader = BufReader::new(stdout);
            let mut handshaken = false;
            loop {
                let payload = match read_frame(&mut reader) {
                    Ok(Some(payload)) => payload,
                    Ok(None) => break,
                    Err(e) => panic!("worker IPC framing error: {e}"),
                };
                let event: UiEvent =
                    serde_json::from_slice(&payload).expect("worker emitted invalid JSON");
                if let UiEvent::Ready { protocol } = event {
                    assert_eq!(protocol, IPC_PROTOCOL_VERSION, "protocol mismatch");
                    handshaken = true;
                    continue;
                }
                assert!(handshaken, "worker event before handshake");
                if tx.send(event).is_err() {
                    break;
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
        let json = serde_json::to_vec(command).expect("encode command");
        let stdin = self.stdin.as_mut().expect("worker stdin still open");
        write_frame(stdin, &json).expect("write command");
    }

    fn send_raw_frame(&mut self, payload: &[u8]) {
        let stdin = self.stdin.as_mut().expect("worker stdin still open");
        write_frame(stdin, payload).expect("write raw frame");
    }

    fn wait_for_loaded(&self) -> String {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            match self.events.recv_timeout(remaining.min(Duration::from_millis(500))) {
                Ok(UiEvent::Loaded { snapshot, .. }) => return snapshot.text,
                Ok(UiEvent::Error(message)) => panic!("worker reported error: {message}"),
                Ok(UiEvent::Ready { .. }) => {}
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

#[test]
fn page_worker_rejects_oversized_frame_lengths() {
    let url = serve_html("<!DOCTYPE html><html><body>frame-limit</body></html>");
    let mut worker = Worker::spawn(&url);
    // 0xFFFFFFFF length: the worker must refuse to allocate it and stop.
    let stdin = worker.stdin.as_mut().expect("worker stdin");
    stdin.write_all(&[0xFF, 0xFF, 0xFF, 0xFF]).expect("raw length");
    stdin.flush().expect("flush");
    assert!(
        worker.wait_exit(Duration::from_secs(10)),
        "worker did not stop after an oversized frame header"
    );
}

#[test]
fn page_worker_rejects_malformed_json_but_stays_alive() {
    let url = serve_html("<!DOCTYPE html><html><body>survives-bad-frame</body></html>");
    let mut worker = Worker::spawn(&url);
    assert!(worker.wait_for_loaded().contains("survives-bad-frame"));
    worker.send_raw_frame(b"{not a command");
    thread::sleep(Duration::from_millis(100));
    assert!(
        worker.stdin.is_some(),
        "worker stdin should remain open after a malformed command"
    );
    worker.send(&PageCommand::Quit);
    assert!(worker.wait_exit(Duration::from_secs(10)));
}
