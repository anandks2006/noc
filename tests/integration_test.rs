/// Integration tests for the noc-spike pipeline.
///
/// Each test loads a local HTML file via the `run_pipeline` function (not the binary),
/// runs the full parse → JS-execute → event-loop pipeline, and asserts
/// the exact expected stdout string.
///
/// Test pages live in `test_pages/` relative to the workspace root (Cargo sets the
/// working directory to the workspace root when running `cargo test`).
use noc_spike::run_pipeline;
use std::fs;

// ── Helper ────────────────────────────────────────────────────────────────────

fn load_and_run(rel_path: &str) -> String {
    let html = fs::read_to_string(rel_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {}", rel_path, e));
    run_pipeline(&html).unwrap_or_else(|e| panic!("pipeline failed for {}: {}", rel_path, e))
}

// ── Task 1: original spike tests ──────────────────────────────────────────────

#[test]
fn test_static_html() {
    let output = load_and_run("test_pages/static.html");
    assert_eq!(
        output,
        "Static Test Hello from static HTML This is a paragraph with bold text . No JavaScript required.",
        "static.html: unexpected output"
    );
}

#[test]
fn test_dynamic_js_sets_innertext() {
    let output = load_and_run("test_pages/dynamic.html");
    assert_eq!(
        output,
        "hello from javascript",
        "dynamic.html: expected JS to overwrite innerText"
    );
}

// ── Task 2a: setTimeout ───────────────────────────────────────────────────────

#[test]
fn test_settimeout_callback_runs() {
    let output = load_and_run("test_pages/timers.html");
    assert_eq!(
        output,
        "after timer",
        "timers.html: setTimeout callback did not run or did not set innerText"
    );
}

// ── Task 2b: createElement / appendChild / querySelector ─────────────────────

#[test]
fn test_dom_mutation_appends_text() {
    let output = load_and_run("test_pages/dom_mutate.html");
    assert!(
        output.contains("injected paragraph"),
        "dom_mutate.html: expected 'injected paragraph' in output, got: {:?}",
        output
    );
}

// ── Task 3: real wall-clock timer ordering & cancellation ─────────────────────

#[test]
fn test_timer_order_respects_wall_clock_delay() {
    // timer_order.html registers 200ms FIRST, then 10ms SECOND.
    // Real wall-clock ordering must fire 10ms before 200ms.
    let output = load_and_run("test_pages/timer_order.html");
    assert_eq!(
        output,
        "start,10ms,200ms",
        "timer_order.html: expected 10ms timer to fire before 200ms timer"
    );
}

#[test]
fn test_clear_timeout_cancels_timer() {
    let html = r#"
        <html><body><script>
            document.body.innerText = "init";
            var id1 = setTimeout(function() { document.body.innerText += ",cancelled"; }, 50);
            setTimeout(function() { document.body.innerText += ",kept"; }, 10);
            clearTimeout(id1);
        </script></body></html>
    "#;
    let output = run_pipeline(html).expect("pipeline failed");
    assert_eq!(output, "init,kept");
}

// ── Task 2: async fetch() + non-blocking event loop concurrency ──────────────

fn spawn_delayed_mock_server_with_status(
    status_line: &'static str,
    delay_ms: u64,
    body: &'static str,
) -> String {
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let std_listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind mock server");
    std_listener
        .set_nonblocking(true)
        .expect("set_nonblocking");
    let addr = std_listener.local_addr().expect("local_addr");
    let url = format!("http://127.0.0.1:{}/delayed", addr.port());

    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("mock server tokio rt");
        rt.block_on(async move {
            let listener =
                tokio::net::TcpListener::from_std(std_listener).expect("from_std listener");
            if let Ok((mut socket, _)) = listener.accept().await {
                // Read HTTP request headers until \r\n\r\n
                let mut buf = [0u8; 1024];
                let mut req = Vec::new();
                loop {
                    match socket.read(&mut buf).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            req.extend_from_slice(&buf[..n]);
                            if req.windows(4).any(|w| w == b"\r\n\r\n") {
                                break;
                            }
                        }
                    }
                }

                if delay_ms > 0 {
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                }

                let response = format!(
                    "HTTP/1.1 {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    status_line,
                    body.len(),
                    body
                );
                let _ = socket.write_all(response.as_bytes()).await;
                let _ = socket.shutdown().await;
            }
        });
    });

    url
}

/// Spawn a minimal bare-TCP HTTP/1.1 mock server on 127.0.0.1:0 that delays
/// its response by `delay_ms` before replying `200 OK` with `body`.
fn spawn_delayed_mock_server(delay_ms: u64, body: &'static str) -> String {
    spawn_delayed_mock_server_with_status("200 OK", delay_ms, body)
}

#[test]
fn test_fetch_and_timer_concurrency() {
    let url = spawn_delayed_mock_server(150, "from-fetch");
    let template =
        fs::read_to_string("test_pages/fetch_and_timer.html").expect("read fetch_and_timer.html");
    let html = template.replace("__MOCK_URL__", &url);

    let output = run_pipeline(&html).expect("pipeline failed");
    assert_eq!(
        output,
        "timer,fetch",
        "expected 10ms timer to complete before 150ms fetch"
    );
}

// ── Task 1 (Session 5): concurrent fetches ────────────────────────────────────

#[test]
fn test_concurrent_fetches() {
    let url_a = spawn_delayed_mock_server(200, "A");
    let url_b = spawn_delayed_mock_server(50, "B");

    let template =
        fs::read_to_string("test_pages/fetch_concurrent.html").expect("read fetch_concurrent.html");
    let html = template
        .replace("__URL_A__", &url_a)
        .replace("__URL_B__", &url_b);

    let output = run_pipeline(&html).expect("pipeline failed");
    assert_eq!(
        output,
        "order:B,A|A=A|B=B",
        "expected faster fetch B (50ms) to resolve before slower fetch A (200ms), with unswapped bodies"
    );
}

// ── Task 2 (Session 5): 404 resolves with ok=false vs network error rejects ───

#[test]
fn test_fetch_404_resolves_with_ok_false() {
    let url = spawn_delayed_mock_server_with_status("404 Not Found", 0, "not found");
    let template = fs::read_to_string("test_pages/fetch_404.html").expect("read fetch_404.html");
    let html = template.replace("__MOCK_URL__", &url);

    let output = run_pipeline(&html).expect("pipeline failed");
    assert_eq!(
        output,
        "resolved:ok=false,status=404,body=not found",
        "404 must resolve with ok=false and status=404, not reject"
    );
}

#[test]
fn test_fetch_network_error_rejects() {
    // Bind a port and immediately drop the listener so connection is guaranteed refused.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind ephemeral");
    let unused_port = listener.local_addr().expect("local_addr").port();
    drop(listener);

    let url = format!("http://127.0.0.1:{}/unreachable", unused_port);
    let template = fs::read_to_string("test_pages/fetch_network_error.html")
        .expect("read fetch_network_error.html");
    let html = template.replace("__MOCK_URL__", &url);

    let output = run_pipeline(&html).expect("pipeline failed");
    assert_eq!(
        output,
        "rejected:true",
        "connection refused must reject the fetch Promise and trigger .catch()"
    );
}

// ── Task 3 (Session 5): streaming response.body.getReader() ───────────────────

/// Spawn a bare-TCP HTTP/1.1 mock server using `Transfer-Encoding: chunked` that
/// writes each chunk separately with `flush()` and a ~50ms delay between chunks.
fn spawn_chunked_streaming_server(chunks: &'static [&'static str], delay_ms: u64) -> String {
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let std_listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind streaming server");
    std_listener
        .set_nonblocking(true)
        .expect("set_nonblocking");
    let addr = std_listener.local_addr().expect("local_addr");
    let url = format!("http://127.0.0.1:{}/stream", addr.port());

    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("streaming server tokio rt");
        rt.block_on(async move {
            let listener =
                tokio::net::TcpListener::from_std(std_listener).expect("from_std listener");
            if let Ok((mut socket, _)) = listener.accept().await {
                let mut buf = [0u8; 1024];
                let mut req = Vec::new();
                loop {
                    match socket.read(&mut buf).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            req.extend_from_slice(&buf[..n]);
                            if req.windows(4).any(|w| w == b"\r\n\r\n") {
                                break;
                            }
                        }
                    }
                }

                let headers = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
                let _ = socket.write_all(headers.as_bytes()).await;
                let _ = socket.flush().await;

                for chunk in chunks {
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                    let frame = format!("{:x}\r\n{}\r\n", chunk.len(), chunk);
                    let _ = socket.write_all(frame.as_bytes()).await;
                    let _ = socket.flush().await;
                }

                let _ = socket.write_all(b"0\r\n\r\n").await;
                let _ = socket.flush().await;
                let _ = socket.shutdown().await;
            }
        });
    });

    url
}

#[test]
fn test_fetch_streaming_chunks() {
    let url = spawn_chunked_streaming_server(&["alpha-", "beta-", "gamma"], 50);
    let template =
        fs::read_to_string("test_pages/fetch_streaming.html").expect("read fetch_streaming.html");
    let html = template.replace("__MOCK_URL__", &url);

    let output = run_pipeline(&html).expect("pipeline failed");
    assert_eq!(
        output,
        "count=3|body=alpha-beta-gamma",
        "expected 3 separate streamed chunks concatenating to 'alpha-beta-gamma'"
    );
}
