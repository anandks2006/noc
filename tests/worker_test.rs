//! End-to-end tests for the `noc --page-worker` process boundary.
//!
//! These exercise the real child executable, the length-prefixed JSON protocol,
//! handshake, and the orphan guard that makes a worker exit when its parent
//! closes stdin.

use std::io::{BufReader, Read, Write};
use std::net::TcpListener;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use noc_spike::interactive::{
    read_frame, write_frame, Command as PageCommand, Snapshot, UiEvent, ViewMode,
    IPC_PROTOCOL_VERSION,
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

    fn wait_for_loaded_snapshot(&self) -> Snapshot {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            match self
                .events
                .recv_timeout(remaining.min(Duration::from_millis(500)))
            {
                Ok(UiEvent::Loaded { snapshot, .. }) => return snapshot,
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

    fn wait_for_loaded(&self) -> String {
        self.wait_for_loaded_snapshot().text
    }

    fn wait_for_event<T>(&self, mut pick: impl FnMut(UiEvent) -> Option<T>) -> T {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            match self
                .events
                .recv_timeout(remaining.min(Duration::from_millis(500)))
            {
                Ok(UiEvent::Error(message)) => panic!("worker reported error: {message}"),
                Ok(event) => {
                    if let Some(value) = pick(event) {
                        return value;
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() >= deadline => {
                    panic!("timed out waiting for worker event")
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    panic!("worker exited while waiting for event")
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

/// Serve `html` and count HTTP requests so tests can assert that a projection
/// switch did not reload the page.
fn serve_html_counted(html: &'static str) -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind counted test server");
    let addr = listener.local_addr().expect("local_addr");
    let hits = Arc::new(AtomicUsize::new(0));
    let counter = hits.clone();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            counter.fetch_add(1, Ordering::SeqCst);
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
    (format!("http://127.0.0.1:{}/", addr.port()), hits)
}

#[test]
fn page_worker_switches_projections_on_one_live_session() {
    let url = serve_html_counted(
        r#"<!DOCTYPE html><html><head><style>main { color: #123456; }</style></head><body>
        <nav>menu-only</nav>
        <main><article>
          <h1>Projection Article</h1>
          <p>First paragraph with enough words, commas, and detail so the reader selects this article container.</p>
          <p>Second paragraph shares the same DOM across modes.</p>
        </article></main>
        <form><input name="q" value="initial"></form>
        </body></html>"#,
    );
    let (url, hits) = url;
    let mut worker = Worker::spawn(&url);
    let loaded = worker.wait_for_loaded_snapshot();
    let input_index = loaded
        .elements
        .iter()
        .find(|element| element.tag == "input")
        .expect("input control")
        .index;
    assert_eq!(hits.load(Ordering::SeqCst), 1);

    worker.send(&PageCommand::SetView {
        mode: ViewMode::Reader,
        width: 80,
        height: 20,
    });
    let article = worker.wait_for_event(|event| match event {
        UiEvent::Reader { article } => Some(article),
        _ => None,
    });
    assert_eq!(article.title, "Projection Article");
    assert!(article.text.contains("First paragraph"), "{}", article.text);
    assert!(!article.text.contains("menu-only"), "{}", article.text);
    assert_eq!(
        hits.load(Ordering::SeqCst),
        1,
        "Reader switch must not reload the page"
    );

    // Edit a form control while the reader projection is active; the same
    // live session must carry the value into the visual projection.
    worker.send(&PageCommand::SetValue(
        input_index,
        "edited-value".to_string(),
        false,
    ));
    let edited_patch = worker.wait_for_event(|event| match event {
        UiEvent::Patched { text, .. } => Some(text),
        _ => None,
    });
    let edited_text = edited_patch.apply(&loaded.text);
    assert!(edited_text.contains("edited-value"), "{edited_text}");

    worker.send(&PageCommand::SetView {
        mode: ViewMode::Visual,
        width: 48,
        height: 16,
    });
    let projection = worker.wait_for_event(|event| match event {
        UiEvent::Visual { projection } => Some(projection),
        _ => None,
    });
    let visual = projection.text();
    assert!(visual.contains("Projection Article"), "{visual}");
    assert!(visual.contains("edited-value"), "{visual}");
    assert!(
        projection.fg_palette.iter().any(|color| color == "#123456"),
        "expected computed color in palette: {:?}",
        projection.fg_palette
    );
    assert_eq!(
        hits.load(Ordering::SeqCst),
        1,
        "Visual switch must not reload the page"
    );

    worker.send(&PageCommand::SetView {
        mode: ViewMode::Text,
        width: 80,
        height: 20,
    });
    worker.send(&PageCommand::SetValue(
        input_index,
        "text-again".to_string(),
        false,
    ));
    let patched = worker.wait_for_event(|event| match event {
        UiEvent::Patched { text, .. } => Some(text),
        _ => None,
    });
    assert!(
        patched.apply(&edited_text).contains("text-again"),
        "{}",
        patched.apply(&edited_text)
    );
    assert_eq!(
        hits.load(Ordering::SeqCst),
        1,
        "Text switch must not reload the page"
    );
    worker.send(&PageCommand::Quit);
    assert!(worker.wait_exit(Duration::from_secs(10)));
}

#[cfg(windows)]
#[test]
fn page_worker_appcontainer_helper_handshakes_and_exits() {
    use std::process::Stdio;

    let mut child = Command::new(env!("CARGO_BIN_EXE_noc"))
        .args([
            "--appcontainer-launch",
            "--page-worker",
            "file:///noc-appcontainer-missing.html",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn appcontainer helper");
    let mut stdout = BufReader::new(child.stdout.take().expect("helper stdout"));
    let payload = read_frame(&mut stdout)
        .expect("read helper frame")
        .expect("helper handshake frame");
    let event: UiEvent = serde_json::from_slice(&payload).expect("decode helper handshake");
    match event {
        UiEvent::Ready { protocol } => assert_eq!(protocol, IPC_PROTOCOL_VERSION),
        other => panic!("expected Ready, got {other:?}"),
    }
    drop(child.stdin.take());
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut exited = false;
    while Instant::now() < deadline {
        if let Ok(Some(_)) = child.try_wait() {
            exited = true;
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    if !exited {
        let _ = child.kill();
    }
    let _ = child.wait();
    assert!(
        exited,
        "AppContainer worker helper did not exit after stdin EOF"
    );
}

#[test]
fn page_worker_bfcache_preserves_live_js_state_on_back_navigation() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind bfcache server");
    let addr = listener.local_addr().expect("addr");
    let base = format!("http://127.0.0.1:{}/", addr.port());
    let hits = Arc::new(std::sync::Mutex::new(std::collections::HashMap::<
        String,
        usize,
    >::new()));
    let counter = hits.clone();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let path = req
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("/")
                .to_string();
            *counter.lock().unwrap().entry(path.clone()).or_insert(0) += 1;
            let html = if path.starts_with("/a") {
                "<!DOCTYPE html><html><body><button id=\"b\">Keep</button><div id=\"out\">fresh</div><script>window.n=0; document.getElementById('b').addEventListener('click', function(){ document.getElementById('out').innerText='clicked:'+(++window.n); });</script></body></html>"
            } else {
                "<!DOCTYPE html><html><body><div id=\"out\">page-b</div></body></html>"
            };
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                html.len(),
                html
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    let url_a = format!("{base}a");
    let url_b = format!("{base}b");
    let mut worker = Worker::spawn(&url_a);
    let first = worker.wait_for_loaded_snapshot();
    assert!(first.text.contains("fresh"), "{}", first.text);
    let button = first
        .elements
        .iter()
        .find(|element| element.tag == "button")
        .expect("button");
    let button_index = button.index;
    worker.send(&PageCommand::Click(button_index));
    let patch = worker.wait_for_event(|event| match event {
        UiEvent::Patched { text, .. } => Some(text),
        _ => None,
    });
    let after_click = patch.apply(&first.text);
    assert!(after_click.contains("clicked:1"), "{after_click}");

    worker.send(&PageCommand::Navigate(url_b));
    let b = worker.wait_for_event(|event| match event {
        UiEvent::Loaded { snapshot, .. } => Some(snapshot),
        _ => None,
    });
    assert!(b.text.contains("page-b"), "{}", b.text);

    worker.send(&PageCommand::Navigate(url_a));
    let resumed = worker.wait_for_event(|event| match event {
        UiEvent::Loaded { snapshot, .. } => Some(snapshot),
        _ => None,
    });
    assert!(
        resumed.text.contains("clicked:1"),
        "bfcache should preserve live DOM/JS state: {}",
        resumed.text
    );
    worker.send(&PageCommand::Click(button_index));
    let patch2 = worker.wait_for_event(|event| match event {
        UiEvent::Patched { text, .. } => Some(text),
        _ => None,
    });
    let after_second_click = patch2.apply(&resumed.text);
    assert!(
        after_second_click.contains("clicked:2"),
        "resumed JS context should keep window.n: {after_second_click}"
    );
    let hits = hits.lock().unwrap();
    assert_eq!(
        hits.get("/a").copied().unwrap_or(0),
        1,
        "bfcache back navigation must not refetch /a: {hits:?}"
    );
    worker.send(&PageCommand::Quit);
    assert!(worker.wait_exit(Duration::from_secs(10)));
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
    stdin
        .write_all(&[0xFF, 0xFF, 0xFF, 0xFF])
        .expect("raw length");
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
