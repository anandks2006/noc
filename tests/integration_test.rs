/// Integration tests for the noc-spike pipeline.
///
/// Each test loads a local HTML file via the `run_pipeline` function (not the binary),
/// runs the full parse → JS-execute → event-loop pipeline, and asserts
/// the exact expected stdout string.
///
/// Test pages live in `test_pages/` relative to the workspace root (Cargo sets the
/// working directory to the workspace root when running `cargo test`).
use noc_spike::run_pipeline;
use rquickjs::{CatchResultExt, Context, Module, Runtime};
use std::collections::HashMap;
use std::fs;
use std::sync::OnceLock;
use std::time::Instant;

fn t0() -> Instant {
    static T0: OnceLock<Instant> = OnceLock::new();
    *T0.get_or_init(Instant::now)
}

/// Read one HTTP request head. A single `read` can return a partial request,
/// so header-based assertions must wait for the blank line.
fn read_http_headers(stream: &mut std::net::TcpStream) -> String {
    use std::io::Read;
    let mut data = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        let n = stream.read(&mut buf).unwrap_or(0);
        if n == 0 {
            break;
        }
        data.extend_from_slice(&buf[..n]);
        if data.windows(4).any(|w| w == b"\r\n\r\n") {
            break;
        }
    }
    String::from_utf8_lossy(&data).to_string()
}

fn timed<F: FnOnce()>(name: &str, f: F) {
    let start = Instant::now();
    println!(
        "[{:6.1}ms] {:?} START {} on {:?}",
        (start - t0()).as_secs_f64() * 1000.0,
        start,
        name,
        std::thread::current().id()
    );
    f();
    let end = Instant::now();
    println!(
        "[{:6.1}ms] {:?} END   {} (took {:.1}ms) on {:?}",
        (end - t0()).as_secs_f64() * 1000.0,
        end,
        name,
        (end - start).as_secs_f64() * 1000.0,
        std::thread::current().id()
    );
}

// ── Helper ────────────────────────────────────────────────────────────────────

fn load_and_run(rel_path: &str) -> String {
    let html = fs::read_to_string(rel_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {}", rel_path, e));
    run_pipeline(&html).unwrap_or_else(|e| panic!("pipeline failed for {}: {}", rel_path, e))
}

// ── Task 1: original spike tests ──────────────────────────────────────────────

#[test]
fn test_static_html() {
    timed("test_static_html", || {
        let output = load_and_run("test_pages/static.html");
        assert_eq!(
            output,
            "Static Test Hello from static HTML This is a paragraph with bold text . No JavaScript required.",
            "static.html: unexpected output"
        );
    });
}

#[test]
fn test_dynamic_js_sets_innertext() {
    timed("test_dynamic_js_sets_innertext", || {
        let output = load_and_run("test_pages/dynamic.html");
        assert_eq!(
            output, "hello from javascript",
            "dynamic.html: expected JS to overwrite innerText"
        );
    });
}

// ── Task 2a: setTimeout ───────────────────────────────────────────────────────

#[test]
fn test_settimeout_callback_runs() {
    timed("test_settimeout_callback_runs", || {
        let output = load_and_run("test_pages/timers.html");
        assert_eq!(
            output, "after timer",
            "timers.html: setTimeout callback did not run or did not set innerText"
        );
    });
}

// ── Task 2b: createElement / appendChild / querySelector ─────────────────────

#[test]
fn test_dom_mutation_appends_text() {
    timed("test_dom_mutation_appends_text", || {
        let output = load_and_run("test_pages/dom_mutate.html");
        assert!(
            output.contains("injected paragraph"),
            "dom_mutate.html: expected 'injected paragraph' in output, got: {:?}",
            output
        );
    });
}

// ── Task 3: real wall-clock timer ordering & cancellation ─────────────────────

#[test]
fn test_timer_order_respects_wall_clock_delay() {
    timed("test_timer_order_respects_wall_clock_delay", || {
        let output = load_and_run("test_pages/timer_order.html");
        assert_eq!(
            output, "start,10ms,200ms",
            "timer_order.html: expected 10ms timer to fire before 200ms timer"
        );
    });
}

#[test]
fn test_clear_timeout_cancels_timer() {
    timed("test_clear_timeout_cancels_timer", || {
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
    });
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
    std_listener.set_nonblocking(true).expect("set_nonblocking");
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
    timed("test_fetch_and_timer_concurrency", || {
        let url = spawn_delayed_mock_server(150, "from-fetch");
        let template = fs::read_to_string("test_pages/fetch_and_timer.html")
            .expect("read fetch_and_timer.html");
        let html = template.replace("__MOCK_URL__", &url);

        let output = run_pipeline(&html).expect("pipeline failed");
        assert_eq!(
            output, "timer,fetch",
            "expected 10ms timer to complete before 150ms fetch"
        );
    });
}

// ── Task 1 (Session 5): concurrent fetches ────────────────────────────────────

#[test]
fn test_concurrent_fetches() {
    timed("test_concurrent_fetches", || {
        let url_a = spawn_delayed_mock_server(200, "A");
        let url_b = spawn_delayed_mock_server(50, "B");

        let template = fs::read_to_string("test_pages/fetch_concurrent.html")
            .expect("read fetch_concurrent.html");
        let html = template
            .replace("__URL_A__", &url_a)
            .replace("__URL_B__", &url_b);

        let output = run_pipeline(&html).expect("pipeline failed");
        assert_eq!(
            output,
            "order:B,A|A=A|B=B",
            "expected faster fetch B (50ms) to resolve before slower fetch A (200ms), with unswapped bodies"
        );
    });
}

// ── Task 2 (Session 5): 404 resolves with ok=false vs network error rejects ───

#[test]
fn test_fetch_404_resolves_with_ok_false() {
    timed("test_fetch_404_resolves_with_ok_false", || {
        let url = spawn_delayed_mock_server_with_status("404 Not Found", 0, "not found");
        let template =
            fs::read_to_string("test_pages/fetch_404.html").expect("read fetch_404.html");
        let html = template.replace("__MOCK_URL__", &url);

        let output = run_pipeline(&html).expect("pipeline failed");
        assert_eq!(
            output, "resolved:ok=false,status=404,body=not found",
            "404 must resolve with ok=false and status=404, not reject"
        );
    });
}

#[test]
fn test_fetch_network_error_rejects() {
    timed("test_fetch_network_error_rejects", || {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind ephemeral");
        let unused_port = listener.local_addr().expect("local_addr").port();
        drop(listener);

        let url = format!("http://127.0.0.1:{}/unreachable", unused_port);
        let template = fs::read_to_string("test_pages/fetch_network_error.html")
            .expect("read fetch_network_error.html");
        let html = template.replace("__MOCK_URL__", &url);

        let output = run_pipeline(&html).expect("pipeline failed");
        assert_eq!(
            output, "rejected:true",
            "connection refused must reject the fetch Promise and trigger .catch()"
        );
    });
}

// ── Task 3 (Session 5): streaming response.body.getReader() ───────────────────

/// Spawn a bare-TCP HTTP/1.1 mock server using `Transfer-Encoding: chunked` that
/// writes each chunk separately with `flush()` and a ~50ms delay between chunks.
fn spawn_chunked_streaming_server(chunks: &'static [&'static str], delay_ms: u64) -> String {
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let std_listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind streaming server");
    std_listener.set_nonblocking(true).expect("set_nonblocking");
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

                let headers =
                    "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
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
    timed("test_fetch_streaming_chunks", || {
        let url = spawn_chunked_streaming_server(&["alpha-", "beta-", "gamma"], 50);
        let template = fs::read_to_string("test_pages/fetch_streaming.html")
            .expect("read fetch_streaming.html");
        let html = template.replace("__MOCK_URL__", &url);

        let output = run_pipeline(&html).expect("pipeline failed");
        assert_eq!(
            output, "count=3|body=alpha-beta-gamma",
            "expected 3 separate streamed chunks concatenating to 'alpha-beta-gamma'"
        );
    });
}

/// Spawn a chunked HTTP/1.1 mock server that emits raw byte chunks with an
/// optional `Content-Encoding` header (used for streaming decompression tests).
fn spawn_chunked_encoded_server(
    content_encoding: &'static str,
    chunks: Vec<Vec<u8>>,
    delay_ms: u64,
) -> String {
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let std_listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind encoded server");
    std_listener.set_nonblocking(true).expect("set_nonblocking");
    let addr = std_listener.local_addr().expect("local_addr");
    let url = format!("http://127.0.0.1:{}/encoded-stream", addr.port());

    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("encoded server tokio rt");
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
                let headers = format!(
                    "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Encoding: {content_encoding}\r\nConnection: close\r\n\r\n"
                );
                let _ = socket.write_all(headers.as_bytes()).await;
                let _ = socket.flush().await;
                for chunk in chunks {
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                    let _ = socket
                        .write_all(format!("{:x}\r\n", chunk.len()).as_bytes())
                        .await;
                    let _ = socket.write_all(&chunk).await;
                    let _ = socket.write_all(b"\r\n").await;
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

fn split_chunks(bytes: &[u8], parts: usize) -> Vec<Vec<u8>> {
    let chunk_len = (bytes.len() / parts.max(1)).max(1);
    bytes
        .chunks(chunk_len)
        .map(|chunk| chunk.to_vec())
        .collect()
}

fn run_streaming_fetch(url: &str) -> String {
    let template =
        fs::read_to_string("test_pages/fetch_streaming.html").expect("read fetch_streaming.html");
    let html = template.replace("__MOCK_URL__", url);
    run_pipeline(&html).expect("pipeline failed")
}

fn gzip_bytes(data: &[u8]) -> Vec<u8> {
    use std::io::Write as _;
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(data).expect("gzip write");
    encoder.finish().expect("gzip finish")
}

fn deflate_bytes(data: &[u8]) -> Vec<u8> {
    use std::io::Write as _;
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(data).expect("deflate write");
    encoder.finish().expect("deflate finish")
}

fn raw_deflate_bytes(data: &[u8]) -> Vec<u8> {
    use std::io::Write as _;
    let mut encoder =
        flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(data).expect("raw deflate write");
    encoder.finish().expect("raw deflate finish")
}

fn brotli_bytes(data: &[u8]) -> Vec<u8> {
    use std::io::Write as _;
    let mut output = Vec::new();
    {
        let mut encoder = brotli::CompressorWriter::new(&mut output, 4096, 5, 22);
        encoder.write_all(data).expect("brotli write");
        encoder.flush().expect("brotli flush");
    }
    output
}

#[test]
fn test_fetch_streaming_decompresses_gzip_deflate_and_brotli() {
    timed(
        "test_fetch_streaming_decompresses_gzip_deflate_and_brotli",
        || {
            let body = b"compressed-stream-alpha-beta-gamma-0123456789";
            let cases: [(&'static str, Vec<u8>); 4] = [
                ("gzip", gzip_bytes(body)),
                ("deflate", deflate_bytes(body)),
                ("deflate", raw_deflate_bytes(body)),
                ("br", brotli_bytes(body)),
            ];
            for (encoding, compressed) in cases {
                let url = spawn_chunked_encoded_server(encoding, split_chunks(&compressed, 3), 25);
                let output = run_streaming_fetch(&url);
                assert!(
                    output.ends_with(&format!("|body={}", String::from_utf8_lossy(body))),
                    "content-encoding {encoding} failed: {output}"
                );
            }
        },
    );
}

#[test]
fn test_fetch_streaming_utf8_split_across_chunks() {
    timed("test_fetch_streaming_utf8_split_across_chunks", || {
        let body = "alpha-é-🙂-omega";
        let chunks: Vec<Vec<u8>> = body
            .as_bytes()
            .chunks(1)
            .map(|chunk| chunk.to_vec())
            .collect();
        let url = spawn_chunked_encoded_server("identity", chunks, 2);
        let output = run_streaming_fetch(&url);
        assert!(
            output.ends_with(&format!("|body={body}")),
            "split multibyte UTF-8 must survive streaming: {output}"
        );
        assert!(!output.contains('\u{FFFD}'), "{output}");
    });
}

// ── Session 7: parsed DOM registry + attributes/dataset ──────────────────────

#[test]
fn test_parsed_dom_registry_attributes_and_dataset() {
    timed("test_parsed_dom_registry_attributes_and_dataset", || {
        let html = r#"<!DOCTYPE html>
<html data-app="x"><head><title>T</title></head><body>
<div id="root" class="app shell" data-theme="dark" data-user-id="42"></div>
<script>
  var root = document.getElementById('root');
  var viaSelector = document.querySelector('#root');
  var parts = [];
  parts.push('same=' + (root === viaSelector));
  parts.push('tag=' + root.tagName);
  parts.push('id=' + root.getAttribute('id'));
  parts.push('cls=' + root.className);
  parts.push('theme=' + root.dataset.theme);
  parts.push('userId=' + root.dataset.userId);
  root.dataset.theme = 'light';
  parts.push('theme2=' + root.getAttribute('data-theme'));
  root.setAttribute('data-extra', 'yes');
  parts.push('extra=' + root.dataset.extra);
  root.removeAttribute('data-extra');
  parts.push('removed=' + root.hasAttribute('data-extra'));
  parts.push('html=' + document.documentElement.tagName);
  document.body.innerText = parts.join('|');
</script>
</body></html>"#;
        let output = run_pipeline(html).expect("pipeline failed");
        assert_eq!(
            output,
            "same=true|tag=DIV|id=root|cls=app shell|theme=dark|userId=42|theme2=light|extra=yes|removed=false|html=HTML"
        );
    });
}

#[test]
fn test_created_element_attributes_and_dataset() {
    timed("test_created_element_attributes_and_dataset", || {
        let html = r#"<html><body><script>
  var el = document.createElement('div');
  el.setAttribute('data-count', '7');
  el.dataset.name = 'widget';
  var parts = [
    el.getAttribute('data-count'),
    el.dataset.count,
    el.getAttribute('data-name'),
    el.dataset.name
  ];
  el.removeAttribute('data-count');
  parts.push(String(el.hasAttribute('data-count')));
  parts.push(String(el.dataset.count === undefined));
  document.body.innerText = parts.join('|');
</script></body></html>"#;
        let output = run_pipeline(html).expect("pipeline failed");
        assert_eq!(output, "7|7|widget|widget|false|true");
    });
}

// ── Session 7: URL constructor + performance stub ────────────────────────────

#[test]
fn test_url_constructor_and_performance_stub() {
    timed("test_url_constructor_and_performance_stub", || {
        let html = r#"<html><body><script>
  var u = new URL('/a/b?x=1&y=2', 'https://example.com/base/');
  var parts = [u.href, u.pathname, u.search, u.hostname, u.origin, u.protocol];
  u.href = 'http://other.test:8080/z?q=9#frag';
  parts.push(u.href, u.pathname, u.search, u.hostname, u.host, u.port, u.hash);
  var t1 = performance.now();
  performance.mark('start');
  var t2 = performance.now();
  parts.push(typeof t1, t2 >= t1, performance.getEntriesByName('start').length);
  document.body.innerText = parts.join('|');
</script></body></html>"#;
        let output = run_pipeline(html).expect("pipeline failed");
        assert_eq!(
            output,
            "https://example.com/a/b?x=1&y=2|/a/b|?x=1&y=2|example.com|https://example.com|https:|http://other.test:8080/z?q=9#frag|/z|?q=9|other.test|other.test:8080|8080|#frag|number|true|1"
        );
    });
}

// ── Session 15: URLSearchParams leaf stub ─────────────────────────────────────

#[test]
fn test_url_search_params() {
    timed("test_url_search_params", || {
        let html = r#"<html><body><script>
  var p = new URLSearchParams('a=1&b=hello+world&a=3&flag&enc=%7E');
  var parts = [p.get('a'), p.get('b'), p.has('flag'), p.get('flag'), p.has('missing'), p.toString()];
  p.set('a', '9');
  parts.push(p.get('a'), p.toString());
  var q = new URLSearchParams('?x=1');
  parts.push(q.get('x'), q.toString());
  document.body.innerText = parts.join('|');
</script></body></html>"#;
        let output = run_pipeline(html).expect("pipeline failed");
        assert_eq!(
            output,
            "1|hello world|true||false|a=1&b=hello+world&a=3&flag=&enc=%7E|9|a=9&b=hello+world&flag=&enc=%7E|1|x=1"
        );
    });
}

#[test]
fn test_url_search_params_accessor() {
    timed("test_url_search_params_accessor", || {
        let html = r#"<html><body><script>
  var u = new URL('https://example.com/p?a=1&b=two');
  var p = u.searchParams;
  document.body.innerText = [p.get('a'), p.get('b'), p.toString(), p instanceof URLSearchParams].join('|');
</script></body></html>"#;
        let output = run_pipeline(html).expect("pipeline failed");
        assert_eq!(output, "1|two|a=1&b=two|true");
    });
}

#[test]
fn test_blob_basic() {
    timed("test_blob_basic", || {
        let html = r#"<html><body><script>
  var b = new Blob(['hi', ' ', 'there'], {type: 'Text/Plain'});
  var parts = [String(b.size), b.type, String(b instanceof Blob)];
  b.text().then(function (text) {
    parts.push(text);
    return b.arrayBuffer();
  }).then(function (ab) {
    parts.push(String(ab.byteLength), String(new Uint8Array(ab)[0]));
    document.body.innerText = parts.join('|');
  });
</script></body></html>"#;
        let output = run_pipeline(html).expect("pipeline failed");
        assert_eq!(output, "8|text/plain|true|hi there|8|104");
    });
}

#[test]
fn test_node_filter_tree_walker_and_iterator() {
    timed("test_node_filter_tree_walker_and_iterator", || {
        let html = r#"<html><body><div id="root"><span id="a">A</span><!--c--><span id="b">B</span></div><script>
  var root = document.getElementById('root');
  var walker = document.createTreeWalker(root, NodeFilter.SHOW_ELEMENT);
  var ids = [];
  var n;
  while ((n = walker.nextNode())) ids.push(n.id);

  var iter = document.createNodeIterator(root, NodeFilter.SHOW_ELEMENT);
  var ids2 = [];
  var x;
  while ((x = iter.nextNode())) ids2.push(x.id);

  document.body.innerText = [
    ids.join(','),
    ids2.join(','),
    String(NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT),
    String(NodeFilter.SHOW_ALL),
    String(NodeFilter.FILTER_SKIP),
    typeof document.createTreeWalker,
    typeof document.createNodeIterator
  ].join('|');
</script></body></html>"#;
        let output = run_pipeline(html).expect("pipeline failed");
        assert_eq!(output, "a,b|root,a,b|5|4294967295|3|function|function");
    });
}

#[test]
fn test_file_extends_blob() {
    timed("test_file_extends_blob", || {
        let html = r#"<html><body><script>
  var f = new File(['abc'], 'x.txt', {type: 'Text/Plain', lastModified: 123});
  var parts = [f.name, String(f.lastModified), f.type, String(f.size),
    String(f instanceof Blob), String(f instanceof File)];
  f.text().then(function (text) {
    parts.push(text);
    document.body.innerText = parts.join('|');
  });
</script></body></html>"#;
        let output = run_pipeline(html).expect("pipeline failed");
        assert_eq!(output, "x.txt|123|text/plain|3|true|true|abc");
    });
}

#[test]
fn test_classlist_replace() {
    timed("test_classlist_replace", || {
        let html = r#"<html><body><script>
  var el = document.createElement('div');
  el.className = 'a b c';
  var parts = [];
  parts.push(el.classList.replace('b', 'd'), el.className);
  parts.push(el.classList.replace('a', 'c'), el.className);
  parts.push(el.classList.replace('x', 'y'), el.className);
  document.body.innerText = parts.join('|');
</script></body></html>"#;
        let output = run_pipeline(html).expect("pipeline failed");
        assert_eq!(output, "true|a d c|true|d c|false|d c");
    });
}

#[test]
fn test_document_current_script() {
    timed("test_document_current_script", || {
        let html = r#"<html><body><script id="first">
  var first = document.currentScript && document.currentScript.id;
  setTimeout(function () {
    document.body.innerText = 'sync=' + first + '|async=' + String(document.currentScript);
  }, 0);
</script></body></html>"#;
        let output = run_pipeline(html).expect("pipeline failed");
        assert_eq!(output, "sync=first|async=null");
    });
}

#[test]
fn test_performance_mark_and_timing() {
    timed("test_performance_mark_and_timing", || {
        let html = r#"<html><body><script>
  var m = performance.mark('m1');
  var parts = [
    m.name,
    m.entryType,
    typeof m.startTime,
    String(m.duration),
    String(performance.getEntriesByName('m1')[0] === m),
    String(performance.timeOrigin > 0),
    String(performance.timing.responseStart)
  ];
  document.body.innerText = parts.join('|');
</script></body></html>"#;
        let output = run_pipeline(html).expect("pipeline failed");
        assert_eq!(output, "m1|mark|number|0|true|true|0");
    });
}

#[test]
fn test_query_selector_is_scoped_to_element_root() {
    timed("test_query_selector_is_scoped_to_element_root", || {
        let html = r#"<html><body>
<div id="inner"><span class="x">inner</span></div>
<span class="x">outer</span>
<script>
  var inner = document.getElementById('inner');
  var scoped = inner.querySelectorAll('.x');
  var first = inner.querySelector('.x');
  document.body.innerText = [String(scoped.length), first.textContent, String(document.querySelectorAll('.x').length)].join('|');
</script></body></html>"#;
        let output = run_pipeline(html).expect("pipeline failed");
        assert_eq!(output, "1|inner|2");
    });
}

#[test]
fn test_form_control_properties() {
    timed("test_form_control_properties", || {
        let html = r#"<html><body>
<form id="f" action="/go" method="get">
  <input id="t" name="q" value="hello">
  <input id="c" type="checkbox" name="done" checked>
  <select id="s" name="choice"><option value="a">A</option><option value="b" selected>B</option></select>
  <textarea id="ta" name="notes">hi</textarea>
</form>
<script>
  var t = document.getElementById('t');
  var c = document.getElementById('c');
  var s = document.getElementById('s');
  var ta = document.getElementById('ta');
  var parts = [t.value, String(c.checked), s.value, String(s.selectedIndex), ta.value,
    String(t.form === document.getElementById('f'))];
  t.value = 'bye';
  c.checked = false;
  s.value = 'a';
  ta.value = 'yo';
  parts.push(t.value, String(c.checked), s.value, ta.value);
  document.body.innerText = parts.join('|');
</script></body></html>"#;
        let output = run_pipeline(html).expect("pipeline failed");
        assert_eq!(output, "hello|true|b|1|hi|true|bye|false|a|yo");
    });
}

// ── Session 7: shared context + sloppy classic scripts ───────────────────────

#[test]
fn test_inline_scripts_share_sloppy_global_context() {
    timed("test_inline_scripts_share_sloppy_global_context", || {
        let html = r#"<html><body>
<script>
  var firstVar = 'one';
  implicitGlobal = 'two';
</script>
<script>
  document.body.innerText = firstVar + '|' + implicitGlobal + '|' + (typeof implicitGlobal);
</script>
</body></html>"#;
        let output = run_pipeline(html).expect("pipeline failed");
        assert_eq!(output, "one|two|string");
    });
}

// ── Session 8: parsed text/comment tree, streams, recursive modules ─────────

#[test]
fn test_parsed_comment_previous_sibling_data() {
    timed("test_parsed_comment_previous_sibling_data", || {
        // Mirrors React streaming SSR markers: <template id="B:0"> is preceded
        // by the comment <!--$?-->, and $RC writes previousSibling.data = "$~".
        let html = r#"<!DOCTYPE html><html><body><!--$?--><template id="B:0"></template>
<script>
  var t = document.getElementById('B:0');
  var prev = t.previousSibling;
  var parts = [String(prev && prev.nodeType), prev && prev.data];
  prev.data = '$~';
  parts.push(prev.data);
  parts.push(document.getElementById('B:0').previousSibling.data);
  parts.push(String(prev.parentNode === document.body));
  document.body.innerText = parts.join('|');
</script>
</body></html>"#;
        let output = run_pipeline(html).expect("pipeline failed");
        assert_eq!(output, "8|$?|$~|$~|true");
    });
}

#[test]
fn test_parsed_text_node_data_and_create_text_node() {
    timed("test_parsed_text_node_data_and_create_text_node", || {
        let html = r#"<!DOCTYPE html><html><body>
<div id="x">hello</div>
<script>
  var first = document.getElementById('x').firstChild;
  var parts = [String(first.nodeType), first.data];
  first.data = 'bye';
  parts.push(document.getElementById('x').textContent);
  var created = document.createTextNode('a');
  var div = document.createElement('div');
  div.appendChild(created);
  created.data = 'b';
  parts.push(String(created.nodeType), created.data, div.textContent, String(div.firstChild === created));
  document.body.innerText = parts.join('|');
</script>
</body></html>"#;
        let output = run_pipeline(html).expect("pipeline failed");
        assert_eq!(output, "3|hello|bye|3|b|b|true");
    });
}

#[test]
fn test_deep_native_call_recursion_is_catchable() {
    timed("test_deep_native_call_recursion_is_catchable", || {
        // Function.prototype.call adds native frames, similar to the rspack
        // module-require chain that previously overflowed the process stack.
        let html = r#"<html><body><script>
  function descend(n) { return descend.call(null, n + 1); }
  var result = 'none';
  try { descend(0); } catch (e) { result = e.name + ':' + String(e.message || ''); }
  document.body.innerText = result;
</script></body></html>"#;
        let output = run_pipeline(html).expect("pipeline failed");
        assert!(
            output.starts_with("RangeError") || output.starts_with("InternalError"),
            "expected a catchable stack error, got: {:?}",
            output
        );
    });
}

#[test]
fn test_deep_module_native_recursion_is_catchable() {
    // A module top-level uses the same production runtime helper and stack
    // limits as run_pipeline. Native `call` frames mimic a deep rspack module
    // factory chain.
    let handle = std::thread::Builder::new()
        .name("deep-module-test".to_string())
        .stack_size(noc_spike::PIPELINE_THREAD_STACK_SIZE)
        .spawn(|| {
            let rt = noc_spike::new_js_runtime().expect("runtime");
            let ctx = Context::full(&rt).expect("ctx");
            ctx.with(|ctx| {
                let source = r#"
                    globalThis.__deep_result__ = 'none';
                    function descend(n) { return descend.call(null, n + 1); }
                    try { descend(0); } catch (e) { globalThis.__deep_result__ = e.name; }
                "#;
                let module = Module::declare(ctx.clone(), "deep-module", source).expect("declare");
                let (_module, promise) = module.eval().expect("module eval");
                ctx.drain_jobs().expect("drain jobs");
                let _ = promise.finish::<rquickjs::Value>();
                ctx.eval::<String, _>("globalThis.__deep_result__")
                    .expect("read result")
            })
        })
        .expect("spawn deep-module thread");
    let result = handle.join().expect("join deep-module thread");
    assert!(
        result == "RangeError" || result == "InternalError",
        "expected a catchable stack error, got: {result:?}"
    );
}

#[test]
fn test_mutation_observer_child_attributes_character_data() {
    timed(
        "test_mutation_observer_child_attributes_character_data",
        || {
            let html = r#"<html><body><div id="box">hello</div><script>
  var box = document.getElementById('box');
  var text = box.firstChild;
  var log = [];
  var mo = new MutationObserver(function (records) {
    for (var i = 0; i < records.length; i++) {
      var r = records[i];
      var entry = r.type + ':' + (r.target === box ? 'box' : r.target === text ? 'text' : 'other');
      if (r.type === 'childList') entry += ':+' + r.addedNodes.length + ':-' + r.removedNodes.length;
      if (r.type === 'attributes') entry += ':' + r.attributeName + ':' + String(r.oldValue);
      if (r.type === 'characterData') entry += ':' + String(r.oldValue);
      log.push(entry);
    }
    document.body.innerText = 'async=' + window.__phase__ + '|' + log.join('|') +
      '|mo=' + (mo instanceof MutationObserver) + '|rec=' + (records[0] instanceof MutationRecord);
  });
  mo.observe(box, {childList: true, attributes: true, characterData: true,
    subtree: true, attributeOldValue: true, characterDataOldValue: true});
  window.__phase__ = 'script';
  var span = document.createElement('span');
  box.appendChild(span);
  span.setAttribute('data-x', '1');
  span.setAttribute('data-x', '2');
  text.data = 'bye';
  box.removeChild(span);
  document.body.innerText = 'after-script';
</script></body></html>"#;
            let output = run_pipeline(html).expect("pipeline failed");
            assert_eq!(
            output,
            "async=script|childList:box:+1:-0|attributes:other:data-x:null|attributes:other:data-x:1|characterData:text:hello|childList:box:+0:-1|mo=true|rec=true"
        );
        },
    );
}

#[test]
fn test_mutation_observer_take_records_and_disconnect() {
    timed("test_mutation_observer_take_records_and_disconnect", || {
        let html = r#"<html><body><div id="box"></div><script>
  var box = document.getElementById('box');
  var calls = 0;
  var mo = new MutationObserver(function () { calls++; });
  mo.observe(box, {attributes: true, attributeOldValue: true});
  box.setAttribute('a', '1');
  var taken = mo.takeRecords();
  var first = taken.length ? taken[0].type + ':' + taken[0].attributeName + ':' + String(taken[0].oldValue) : 'none';
  mo.disconnect();
  box.setAttribute('a', '2');
  Promise.resolve().then(function () {
    document.body.innerText = first + '|calls=' + calls;
  });
</script></body></html>"#;
        let output = run_pipeline(html).expect("pipeline failed");
        assert_eq!(output, "attributes:a:null|calls=0");
    });
}

#[test]
fn test_mutation_observer_document_subtree() {
    timed("test_mutation_observer_document_subtree", || {
        let html = r#"<html><body><div id="box"></div><script>
  var box = document.getElementById('box');
  var count = 0;
  var mo = new MutationObserver(function (records) { count += records.length; });
  mo.observe(document, {childList: true, subtree: true});
  var span = document.createElement('span');
  box.appendChild(span);
  box.removeChild(span);
  Promise.resolve().then(function () { document.body.innerText = 'doc=' + count; });
</script></body></html>"#;
        let output = run_pipeline(html).expect("pipeline failed");
        assert_eq!(output, "doc=2");
    });
}

#[test]
fn test_readable_stream_start_enqueue_close() {
    timed("test_readable_stream_start_enqueue_close", || {
        let html = r#"<html><body><script>
  var out = [];
  var stream = new ReadableStream({
    start: function (controller) {
      controller.enqueue('a');
      controller.enqueue('b');
      controller.close();
    }
  });
  var reader = stream.getReader();
  reader.read().then(function (r) {
    out.push(r.value);
    return reader.read();
  }).then(function (r) {
    out.push(r.value);
    return reader.read();
  }).then(function (r) {
    out.push(String(r.done));
    document.body.innerText = out.join('|');
  });
</script></body></html>"#;
        let output = run_pipeline(html).expect("pipeline failed");
        assert_eq!(output, "a|b|true");
    });
}

#[test]
fn test_readable_stream_pull_controller() {
    timed("test_readable_stream_pull_controller", || {
        let html = r#"<html><body><script>
  var out = [];
  var n = 0;
  var stream = new ReadableStream({
    pull: function (controller) {
      if (n < 2) controller.enqueue('p' + (n++));
      else controller.close();
    }
  });
  var reader = stream.getReader();
  function next() {
    return reader.read().then(function (r) {
      out.push(r.done ? 'done' : r.value);
      if (!r.done) return next();
    });
  }
  next().then(function () { document.body.innerText = out.join('|'); });
</script></body></html>"#;
        let output = run_pipeline(html).expect("pipeline failed");
        assert_eq!(output, "p0|p1|done");
    });
}

#[test]
fn test_text_encoder_stream_pipe_through() {
    timed("test_text_encoder_stream_pipe_through", || {
        let html = r#"<html><body><script>
  var source = new ReadableStream({
    start: function (controller) {
      controller.enqueue('hé');
      controller.close();
    }
  });
  var encoded = source.pipeThrough(new TextEncoderStream());
  encoded.getReader().read().then(function (r) {
    document.body.innerText = r.value.length + ':' + Array.prototype.join.call(r.value, ',');
  });
</script></body></html>"#;
        let output = run_pipeline(html).expect("pipeline failed");
        assert_eq!(output, "3:104,195,169");
    });
}

#[test]
fn test_text_decoder_utf8() {
    timed("test_text_decoder_utf8", || {
        let html = r#"<html><body><script>
  var parts = [];
  parts.push(new TextDecoder().decode(new Uint8Array([0x68, 0xC3, 0xA9])));
  parts.push(new TextDecoder('utf8').decode(new Uint8Array([0xF0, 0x9F, 0x98, 0x80])));
  parts.push(new TextDecoder().decode(new Uint8Array([0xEF, 0xBB, 0xBF, 0x61])));
  parts.push(new TextDecoder().decode({0: 0x68, 1: 0x69, length: 2}));
  var u8 = new Uint8Array([0x68, 0xC3, 0xA9]);
  parts.push(new TextDecoder().decode(u8.buffer));
  parts.push(new TextDecoder().decode(u8.subarray(1)));
  parts.push(new TextDecoder().decode(new Uint8Array([0xFF])));
  var unsupported = '';
  try { new TextDecoder('utf-16le'); } catch (e) { unsupported = e.name + ':' + e.message; }
  parts.push(unsupported);
  document.body.innerText = parts.join('|');
</script></body></html>"#;
        let output = run_pipeline(html).expect("pipeline failed");
        assert_eq!(
            output,
            "hé|😀|a|hi|hé|é|�|RangeError:unsupported encoding: utf-16le"
        );
    });
}

#[test]
fn test_storage_methods_and_length() {
    timed("test_storage_methods_and_length", || {
        let html = r#"<html><body><script>
  localStorage.setItem('a', 1);
  localStorage.setItem('b', 'two');
  var parts = [localStorage.length, localStorage.key(0), localStorage.key(1), localStorage.getItem('a'), localStorage.getItem('b')];
  localStorage.removeItem('a');
  parts.push(localStorage.length, localStorage.key(0), String(localStorage.getItem('a')));
  localStorage.clear();
  parts.push(localStorage.length, String(localStorage.key(0)));
  sessionStorage.setItem('x', 'y');
  parts.push(sessionStorage.length, sessionStorage.getItem('x'), String(localStorage.getItem('x')));
  document.body.innerText = parts.join('|');
</script></body></html>"#;
        let output = run_pipeline(html).expect("pipeline failed");
        assert_eq!(output, "2|a|b|1|two|1|b|null|0|null|1|y|null");
    });
}

#[test]
fn test_document_cookie_expiry_and_parsing() {
    timed("test_document_cookie_expiry_and_parsing", || {
        let html = r#"<html><body><script>
  var parts = [];
  document.cookie = 'a=1';
  document.cookie = 'b=2; max-age=3600';
  parts.push(document.cookie);
  document.cookie = 'a=3';
  parts.push(document.cookie);
  document.cookie = 'b=; max-age=0';
  parts.push(document.cookie);
  document.cookie = 'c=old; expires=Thu, 01 Jan 1970 00:00:00 GMT';
  parts.push(document.cookie);
  document.cookie = 'd=future; expires=Wed, 31 Dec 2099 23:59:59 GMT';
  parts.push(document.cookie);
  document.cookie = 'e=x=y';
  parts.push(document.cookie);
  document.cookie = 'f=1; max-age=3600; expires=Thu, 01 Jan 1970 00:00:00 GMT';
  parts.push(document.cookie);
  document.cookie = 'g=1; max-age=0; expires=Wed, 31 Dec 2099 23:59:59 GMT';
  parts.push(document.cookie);
  document.body.innerText = parts.join('|');
</script></body></html>"#;
        let output = run_pipeline(html).expect("pipeline failed");
        assert_eq!(
            output,
            "a=1; b=2|a=3; b=2|a=3|a=3|a=3; d=future|a=3; d=future; e=x=y|a=3; d=future; e=x=y; f=1|a=3; d=future; e=x=y; f=1"
        );
    });
}

#[test]
fn test_minimal_intl_stubs() {
    timed("test_minimal_intl_stubs", || {
        let html = r#"<html><body><script>
  var parts = [];
  var c = new Intl.Collator('en', {sensitivity: 'base'});
  parts.push(String(c.compare('a', 'A')), String(c.compare('a', 'b')), c.resolvedOptions().sensitivity);
  var nf = new Intl.NumberFormat('en-US');
  parts.push(nf.format(1234.5), nf.format(0.12345), nf.format(NaN), nf.format(-1234.567));
  parts.push(new Intl.NumberFormat('en-US', {style: 'currency', currency: 'USD'}).format(1234.5));
  parts.push(new Intl.NumberFormat('en-US', {style: 'percent'}).format(0.25));
  parts.push(new Intl.NumberFormat('en-US', {minimumFractionDigits: 2, maximumFractionDigits: 2}).format(1));
  var dt = new Intl.DateTimeFormat('en-US');
  parts.push(dt.format(new Date(2020, 0, 2)));
  var dt2 = new Intl.DateTimeFormat('en-US', {year: 'numeric', month: 'short', day: '2-digit'});
  parts.push(dt2.format(new Date(2020, 0, 2)));
  var pr = new Intl.PluralRules('en');
  parts.push(pr.select(1), pr.select(2), pr.select(0));
  var pro = new Intl.PluralRules('en', {type: 'ordinal'});
  parts.push(pro.select(1), pro.select(2), pro.select(3), pro.select(4), pro.select(11));
  document.body.innerText = parts.join('|');
</script></body></html>"#;
        let output = run_pipeline(html).expect("pipeline failed");
        assert_eq!(
            output,
            "0|-1|base|1,234.5|0.123|NaN|-1,234.567|$1,234.50|25%|1.00|1/2/2020|Jan 02 2020|one|other|other|one|two|few|other|other"
        );
    });
}

#[test]
fn test_intl_supported_locales_of_guard() {
    timed("test_intl_supported_locales_of_guard", || {
        let html = r#"<html><body><script>
  var parts = [];
  parts.push(Intl.NumberFormat.supportedLocalesOf(['en-US', 'fr-FR']).join(','));
  parts.push(Intl.Collator.supportedLocalesOf('de-DE').join(','));
  parts.push(String(Intl.DateTimeFormat.supportedLocalesOf([]).length));
  var looping = {
    toString: function () {
      return Intl.NumberFormat.supportedLocalesOf([looping]);
    }
  };
  try {
    Intl.NumberFormat.supportedLocalesOf([looping]);
    parts.push('no-throw');
  } catch (e) {
    parts.push(String(e.message || e));
  }
  parts.push(Intl.NumberFormat.supportedLocalesOf(['en-US']).join(','));
  document.body.innerText = parts.join('|');
</script></body></html>"#;
        let output = run_pipeline(html).expect("pipeline failed");
        assert_eq!(
            output,
            "en-US,fr-FR|de-DE|0|Intl.*.supportedLocalesOf recursion depth exceeded|en-US"
        );
    });
}

#[test]
fn test_text_encoder_utf8() {
    timed("test_text_encoder_utf8", || {
        let html = r#"<html><body><script>
  var e = new TextEncoder();
  var bytes = e.encode('hé');
  var dest = new Uint8Array(8);
  var into = e.encodeInto('hi', dest);
  document.body.innerText = bytes.length + ':' + Array.prototype.join.call(bytes, ',') + ':' + e.encoding + ':' + into.written + ':' + dest[0] + ',' + dest[1];
</script></body></html>"#;
        let output = run_pipeline(html).expect("pipeline failed");
        assert_eq!(output, "3:104,195,169:utf-8:2:104,105");
    });
}

#[test]
fn test_abort_controller_signal() {
    timed("test_abort_controller_signal", || {
        let html = r#"<html><body><script>
  var parts = [];
  var c = new AbortController();
  var seen = [];
  c.signal.addEventListener('abort', function () { seen.push(c.signal.reason.name); });
  parts.push(String(c.signal.aborted));
  c.abort();
  parts.push(String(c.signal.aborted), String(seen.length), seen[0]);
  var s = AbortSignal.abort('x');
  parts.push(String(s.aborted), String(s.reason));
  try { s.throwIfAborted(); } catch (e) { parts.push(String(e)); }
  var any = AbortSignal.any([c.signal, s]);
  parts.push(String(any.aborted));
  document.body.innerText = parts.join('|');
</script></body></html>"#;
        let output = run_pipeline(html).expect("pipeline failed");
        assert_eq!(output, "false|true|1|AbortError|true|x|x|true");
    });
}

#[test]
fn test_structured_clone_basics() {
    timed("test_structured_clone_basics", || {
        let html = r#"<html><body><script>
  var a = {x: 1, arr: [1, {y: 2}], d: new Date(0), m: new Map([['k', {z: 3}]]), s: new Set([1, 2]), u: new Uint8Array([1, 2])};
  a.self = a;
  var b = structuredClone(a);
  b.arr[1].y = 99;
  b.m.get('k').z = 42;
  document.body.innerText = [b.x, b.arr[1].y, a.arr[1].y, b.d.getTime(), b.m.get('k').z, a.m.get('k').z, b.s.size, b.u[1], String(b.self === b), String(a.self === a)].join('|');
</script></body></html>"#;
        let output = run_pipeline(html).expect("pipeline failed");
        assert_eq!(output, "1|99|2|0|42|3|2|2|true|true");
    });
}

#[test]
fn test_webcrypto_ecdsa_sign_verify_digest() {
    timed("test_webcrypto_ecdsa_sign_verify_digest", || {
        let html = r#"<html><body><script>
  var parts = [];
  crypto.subtle.generateKey({name: 'ECDSA', namedCurve: 'P-256'}, false, ['sign', 'verify'])
    .then(function (pair) {
      parts.push('keys=' + pair.privateKey.type + ',' + pair.publicKey.type + ',' + String(pair.privateKey.extractable));
      var data = new TextEncoder().encode('hello');
      return crypto.subtle.sign({name: 'ECDSA', hash: {name: 'SHA-256'}}, pair.privateKey, data)
        .then(function (sig) {
          return crypto.subtle.verify({name: 'ECDSA', hash: {name: 'SHA-256'}}, pair.publicKey, sig, data)
            .then(function (ok) {
              parts.push('verify=' + ok);
              var altered = new TextEncoder().encode('hellp');
              return crypto.subtle.verify({name: 'ECDSA', hash: {name: 'SHA-256'}}, pair.publicKey, sig, altered)
                .then(function (bad) {
                  parts.push('altered=' + bad);
                  return crypto.subtle.exportKey('raw', pair.privateKey).then(function () {
                    parts.push('export=unexpected');
                  }, function (e) {
                    parts.push('export=' + e.name);
                  });
                });
            });
        });
    })
    .then(function () {
      return crypto.subtle.digest('SHA-256', new TextEncoder().encode('hello'));
    })
    .then(function (digest) {
      var bytes = new Uint8Array(digest);
      parts.push('digest=' + bytes.length + ':' + bytes[0] + ',' + bytes[1]);
      document.body.innerText = parts.join('|');
    })
    .catch(function (e) {
      document.body.innerText = 'ERR:' + e.name + ':' + e.message;
    });
</script></body></html>"#;
        let output = run_pipeline(html).expect("pipeline failed");
        assert_eq!(
            output,
            "keys=private,public,false|verify=true|altered=false|export=InvalidAccessError|digest=32:44,242"
        );
    });
}

#[test]
fn test_event_bubbling_click() {
    timed("test_event_bubbling_click", || {
        let html = r#"<!DOCTYPE html><html><body>
<div id="outer"><div id="inner">x</div></div>
<script>
  var order = [];
  var outer = document.getElementById('outer');
  var inner = document.getElementById('inner');
  document.body.addEventListener('click', function (e) { order.push('body'); });
  outer.addEventListener('click', function (e) { order.push('outer:' + e.currentTarget.id); });
  inner.addEventListener('click', function (e) { order.push('inner:' + e.target.id); });
  var ev = new Event('click', {bubbles: true});
  var result = inner.dispatchEvent(ev);
  document.body.innerText = order.join('|') + '|' + String(ev.target === inner) + '|' + String(result);
</script>
</body></html>"#;
        let output = run_pipeline(html).expect("pipeline failed");
        assert_eq!(output, "inner:inner|outer:outer|body|true|true");
    });
}

#[test]
fn test_dom_content_loaded_once_after_parsing() {
    timed("test_dom_content_loaded_once_after_parsing", || {
        let html = r#"<!DOCTYPE html><html><body>
<script>
  window.__events__ = [];
  document.addEventListener('DOMContentLoaded', function () { window.__events__.push('dcl:' + document.readyState); });
  window.__events__.push('script1:' + document.readyState);
</script>
<div id="late">content</div>
<script>
  window.__events__.push('script2:' + document.readyState);
  document.addEventListener('DOMContentLoaded', function () { window.__events__.push('dcl2'); });
  window.addEventListener('load', function () {
    window.__events__.push('load:' + document.readyState);
    document.body.innerText = window.__events__.join('|');
  });
</script>
</body></html>"#;
        let output = run_pipeline(html).expect("pipeline failed");
        assert_eq!(
            output,
            "script1:loading|script2:loading|dcl:interactive|dcl2|load:complete"
        );
    });
}

#[test]
fn test_history_push_replace_updates_location_without_navigation() {
    timed(
        "test_history_push_replace_updates_location_without_navigation",
        || {
            let html = r#"<html><body><script>
  var parts = [];
  parts.push(String(history.length), location.pathname);
  history.pushState({a: 1}, '', '/page2?x=1');
  parts.push(location.pathname, location.search, String(history.state.a), String(history.length));
  history.replaceState({b: 2}, '', '/page3');
  parts.push(location.pathname, String(history.state.b), String(history.length));
  document.body.innerText = parts.join('|');
</script></body></html>"#;
            let output = run_pipeline(html).expect("pipeline failed");
            assert_eq!(output, "1|/|/page2|?x=1|1|2|/page3|2|2");
        },
    );
}

#[test]
fn test_custom_event_target_subclass() {
    timed("test_custom_event_target_subclass", || {
        let html = r#"<html><body><script>
  class Emitter extends EventTarget {}
  var e = new Emitter();
  var seen = [];
  e.addEventListener('ping', function (ev) { seen.push(ev.type + ':' + String(ev.target === e)); });
  var result = e.dispatchEvent(new Event('ping'));
  document.body.innerText = String(e instanceof EventTarget) + '|' + seen.join(',') + '|' + String(result);
</script></body></html>"#;
        let output = run_pipeline(html).expect("pipeline failed");
        assert_eq!(output, "true|ping:true|true");
    });
}

fn spawn_navigation_server() -> String {
    use std::io::{Read, Write};

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind navigation server");
    let addr = listener.local_addr().expect("local_addr");
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut buf = [0u8; 8192];
            let n = stream.read(&mut buf).unwrap_or(0);
            let request = String::from_utf8_lossy(&buf[..n]);
            let path = request
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("/");
            let body = match path {
                "/start" => "<html><body><script>location.href = '/next';</script>start</body></html>",
                "/next" => "<html><body><script>document.body.innerText = 'next-page';</script></body></html>",
                _ => "<html><body>missing</body></html>",
            };
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    format!("http://127.0.0.1:{}/start", addr.port())
}

#[test]
fn test_location_assignment_refetches_next_page() {
    timed("test_location_assignment_refetches_next_page", || {
        let url = spawn_navigation_server();
        let output = noc_spike::run_pipeline_from_url(&url).expect("pipeline failed");
        assert_eq!(output, "next-page");
    });
}

#[test]
fn test_intl_supported_locales_of_direct() {
    timed("test_intl_supported_locales_of_direct", || {
        let html = r#"<html><body><script>
  Intl.Collator.supportedLocalesOf = __supported_locales_of__;
  Intl.NumberFormat.supportedLocalesOf = __supported_locales_of__;
  Intl.DateTimeFormat.supportedLocalesOf = __supported_locales_of__;
  Intl.PluralRules.supportedLocalesOf = __supported_locales_of__;
  var parts = [];
  parts.push(Intl.NumberFormat.supportedLocalesOf('en-US').join(','));
  parts.push(Intl.DateTimeFormat.supportedLocalesOf(['en-US', 'fr']).join(','));
  parts.push(String(Intl.Collator.supportedLocalesOf(undefined).length));
  parts.push(Intl.PluralRules.supportedLocalesOf({length: 1, 0: 'de'}).join(','));
  var n = 'en-US';
  parts.push(String(Intl.NumberFormat.supportedLocalesOf(n).length));
  parts.push(String(Intl.DateTimeFormat.supportedLocalesOf(n).length));
  var nf = new Intl.NumberFormat(n);
  var df = new Intl.DateTimeFormat(n, {year: 'numeric', month: 'numeric', day: 'numeric'});
  parts.push(nf.format(1234.5));
  parts.push(df.format(new Date(2020, 0, 2)));
  document.body.innerText = parts.join('|');
</script></body></html>"#;
        let output = run_pipeline(html).expect("pipeline failed");
        assert_eq!(output, "en-US|en-US,fr|0|de|1|1|1,234.5|1 2 2020");
    });
}

#[test]
fn test_intl_supported_locales_of_recursion_guard() {
    timed("test_intl_supported_locales_of_recursion_guard", || {
        // A locale whose toString re-enters supportedLocalesOf is the only
        // self-referential shape in the mock. The depth guard must turn the
        // would-be stack overflow into a catchable JS error.
        let html = r#"<html><body><script>
  Intl.NumberFormat.supportedLocalesOf = __supported_locales_of__;
  var evil = {length: 1};
  evil[0] = { toString: function () { return Intl.NumberFormat.supportedLocalesOf(evil).join(','); } };
  var out = '';
  try {
    Intl.NumberFormat.supportedLocalesOf(evil);
    out = 'no error';
  } catch (e) {
    out = e.message;
  }
  document.body.innerText = out;
</script></body></html>"#;
        let output = run_pipeline(html).expect("pipeline failed");
        assert_eq!(output, "Intl.*.supportedLocalesOf recursion depth exceeded");
    });
}

#[test]
fn test_render_visible_text_skips_hidden_and_scripts() {
    timed("test_render_visible_text_skips_hidden_and_scripts", || {
        let html = r#"<!DOCTYPE html><html><head><style>.x{color:red}</style><title>T</title></head><body>
<div id="root">
  <h1>Title</h1>
  <p>Hello <span>world</span></p>
  <script>var ignored = 'script text';</script>
  <div style="display:none">hidden inline</div>
  <div hidden>hidden attr</div>
  <ul><li>one</li><li>two</li></ul>
</div>
<script>
  var p = document.createElement('p');
  p.textContent = 'dynamic';
  document.getElementById('root').appendChild(p);
</script>
</body></html>"#;
        let output = noc_spike::run_pipeline_render(html).expect("pipeline failed");
        assert_eq!(
            output,
            "# Title\n\nHello world\n\n- one\n\n- two\n\ndynamic"
        );
    });
}

#[test]
fn test_html_element_interface_identity() {
    timed("test_html_element_interface_identity", || {
        let html = r#"<!DOCTYPE html><html><body>
<div id="d"><span id="s">x</span><input id="i"><iframe id="f"></iframe></div>
<script>
  var d = document.getElementById('d');
  var parts = [
    String(d instanceof HTMLDivElement),
    String(d instanceof HTMLElement),
    String(d instanceof Element),
    String(d instanceof Node),
    String(d instanceof EventTarget),
    String(document.getElementById('s') instanceof HTMLSpanElement),
    String(document.getElementById('i') instanceof HTMLInputElement),
    String(document.getElementById('f') instanceof HTMLIFrameElement),
    String(document.body instanceof HTMLBodyElement),
    String(document instanceof Document),
    String(document instanceof HTMLDocument),
    String(window instanceof Window),
    String(window instanceof EventTarget),
    String(document.getElementById('i') instanceof HTMLDivElement),
    String(document.createElement('iframe') instanceof HTMLIFrameElement),
    String(document.createElement('span') instanceof HTMLSpanElement)
  ];
  document.body.innerText = parts.join('|');
</script>
</body></html>"#;
        let output = run_pipeline(html).expect("pipeline failed");
        assert_eq!(
            output,
            "true|true|true|true|true|true|true|true|true|true|true|true|true|false|true|true"
        );
    });
}

#[test]
fn test_render_respects_stylesheet_display_and_visibility() {
    timed(
        "test_render_respects_stylesheet_display_and_visibility",
        || {
            let html = r#"<!DOCTYPE html><html><head><style>
  .hidden-class { display: none; }
  #hidden-id { display: none; }
  div.hidden-combo { display: none; }
  p { visibility: hidden; }
  .shown { visibility: visible; }
</style></head><body>
  <div class="hidden-class">class hidden</div>
  <div id="hidden-id">id hidden</div>
  <div class="hidden-combo">combo hidden</div>
  <p>paragraph hidden<span class="shown">child shown</span></p>
  <div id="visible" style="display: block">visible inline</div>
  <div class="shown">shown class</div>
</body></html>"#;
            let output = noc_spike::run_pipeline_render(html).expect("pipeline failed");
            assert_eq!(output, "child shown\n\nvisible inline\n\nshown class");
        },
    );
}

fn spawn_module_server() -> (
    String,
    std::sync::Arc<std::sync::Mutex<HashMap<String, usize>>>,
) {
    use std::io::{Read, Write};

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind module server");
    let addr = listener.local_addr().expect("local_addr");
    let counts = std::sync::Arc::new(std::sync::Mutex::new(HashMap::new()));
    let counts_for_thread = std::sync::Arc::clone(&counts);

    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut buf = [0u8; 8192];
            let n = stream.read(&mut buf).unwrap_or(0);
            let request = String::from_utf8_lossy(&buf[..n]);
            let path = request
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("/")
                .to_string();
            *counts_for_thread
                .lock()
                .unwrap()
                .entry(path.clone())
                .or_insert(0) += 1;

            let (status, content_type, body) = match path.as_str() {
                "/b.js" => ("200 OK", "text/javascript; charset=utf-8", "import { d } from './d.js'; export const b = 'b' + d;"),
                "/c.js" => ("200 OK", "text/javascript; charset=utf-8", "import { d } from './d.js'; export const c = 'c' + d;"),
                "/d.js" => ("200 OK", "text/javascript; charset=utf-8", "export const d = 'd';"),
                "/meta.js" => ("200 OK", "text/javascript; charset=utf-8", "export const url = import.meta.url;"),
                "/cycle-a.js" => ("200 OK", "text/javascript; charset=utf-8", "import { b } from './cycle-b.js'; export const a = 'a'; export const both = a + b;"),
                "/cycle-b.js" => ("200 OK", "text/javascript; charset=utf-8", "import { a } from './cycle-a.js'; export const b = 'b';"),
                "/dyn.js" => ("200 OK", "text/javascript; charset=utf-8", "export default 'ok';"),
                "/bad.js" => ("200 OK", "text/javascript; charset=utf-8", "throw new Error('boom');"),
                "/missing.js" => ("404 Not Found", "text/plain", "not found"),
                "/page.html" => (
                    "200 OK",
                    "text/html; charset=utf-8",
                    "<!DOCTYPE html><html><body><script type=\"module\">import './bad.js';</script><script>window.addEventListener('load', function () { document.body.innerText = 'errors:' + __noc_errors__.length + ':' + (__noc_errors__[0] ? __noc_errors__[0].message : ''); });</script></body></html>",
                ),
                _ => ("200 OK", "text/javascript; charset=utf-8", "export const unknown = true;"),
            };
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len(),
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });

    (format!("http://127.0.0.1:{}/", addr.port()), counts)
}

fn run_root_module_with_source(
    base: &str,
    source: &'static str,
    budget: noc_spike::ModuleBudget,
) -> (
    Result<String, String>,
    std::rc::Rc<std::cell::RefCell<noc_spike::ModuleLoaderState>>,
) {
    let rt = Runtime::new().expect("qjs rt");
    let state = noc_spike::install_module_loader(
        &rt,
        base,
        reqwest::blocking::Client::builder()
            .no_proxy()
            .build()
            .expect("client"),
        budget,
    );
    let ctx = Context::full(&rt).expect("qjs ctx");
    let mut result = Ok(String::new());
    ctx.with(|ctx| {
        let name = format!("{}root.js", base);
        match Module::declare(ctx.clone(), name, source).catch(&ctx) {
            Ok(module) => match module.eval().catch(&ctx) {
                Ok((module, promise)) => {
                    // Dynamic imports resolve through the job queue; drain a few
                    // times so their loader fetch and `.then` continuations run.
                    for _ in 0..32 {
                        let _ = ctx.drain_jobs();
                    }
                    match promise.finish::<rquickjs::Value>().catch(&ctx) {
                        Ok(_) => match module.get::<_, String>("out") {
                            Ok(value) => result = Ok(value),
                            Err(e) => result = Err(format!("out export: {e}")),
                        },
                        Err(e) => result = Err(format!("module evaluate: {e}")),
                    }
                }
                Err(e) => result = Err(format!("module eval: {e}")),
            },
            Err(e) => result = Err(format!("module compile: {e}")),
        }
    });
    (result, state)
}

fn run_root_module(
    base: &str,
    budget: noc_spike::ModuleBudget,
) -> (
    Result<String, String>,
    std::rc::Rc<std::cell::RefCell<noc_spike::ModuleLoaderState>>,
) {
    run_root_module_with_source(
        base,
        "import { b } from './b.js'; import { c } from './c.js'; export const out = b + c;",
        budget,
    )
}

#[test]
fn test_recursive_module_loader_cache_and_depth() {
    timed("test_recursive_module_loader_cache_and_depth", || {
        let (base, counts) = spawn_module_server();
        let (result, state) = run_root_module(&base, noc_spike::ModuleBudget::default());
        assert_eq!(result, Ok("bdcd".to_string()));

        {
            let state = state.borrow();
            assert_eq!(state.loaded.len(), 3, "expected b, c, d fetched once each");
            assert_eq!(state.max_depth, 2, "expected d at import depth 2");
            assert!(state.stopped_reason.is_none());
        }

        let counts = counts.lock().unwrap();
        assert_eq!(counts.get("/b.js").copied().unwrap_or(0), 1);
        assert_eq!(counts.get("/c.js").copied().unwrap_or(0), 1);
        assert_eq!(
            counts.get("/d.js").copied().unwrap_or(0),
            1,
            "d.js is imported by both b.js and c.js and must be fetched once"
        );
    });
}

#[test]
fn test_module_loader_budget_stops_recursion() {
    timed("test_module_loader_budget_stops_recursion", || {
        let (base, _counts) = spawn_module_server();
        let budget = noc_spike::ModuleBudget {
            max_modules: 1,
            max_total_bytes: 20 * 1024 * 1024,
            max_depth: 32,
        };
        let (result, state) = run_root_module(&base, budget);
        assert!(
            result.is_err(),
            "expected module evaluation to stop at the budget"
        );

        let state = state.borrow();
        let reason = state.stopped_reason.as_deref().unwrap_or("");
        assert!(
            reason.contains("module budget exceeded"),
            "expected an explicit module budget stop, got: {:?}",
            reason
        );
        assert_eq!(state.loaded.len(), 1, "only b.js should be fetched");
    });
}

#[test]
fn test_set_module_meta_url_for_declared_module() {
    timed("test_set_module_meta_url_for_declared_module", || {
        let rt = Runtime::new().expect("qjs rt");
        let ctx = Context::full(&rt).expect("qjs ctx");
        ctx.with(|ctx| {
            let name = "https://example.com/a.js";
            let module = Module::declare(
                ctx.clone(),
                name,
                "globalThis.__meta_url__ = import.meta.url;",
            )
            .catch(&ctx)
            .expect("declare");
            noc_spike::set_module_meta_url(&module, name).expect("set meta");
            let (_module, promise) = module.eval().catch(&ctx).expect("eval");
            let _ = ctx.drain_jobs();
            promise
                .finish::<rquickjs::Value>()
                .catch(&ctx)
                .expect("finish");
            let url: String = ctx.globals().get("__meta_url__").expect("meta url global");
            assert_eq!(url, name);
        });
    });
}

#[test]
fn test_module_loader_sets_import_meta_url() {
    timed("test_module_loader_sets_import_meta_url", || {
        let (base, _counts) = spawn_module_server();
        let rt = Runtime::new().expect("qjs rt");
        let _state = noc_spike::install_module_loader(
            &rt,
            &base,
            reqwest::blocking::Client::builder()
                .no_proxy()
                .build()
                .expect("client"),
            noc_spike::ModuleBudget::default(),
        );
        let ctx = Context::full(&rt).expect("qjs ctx");
        ctx.with(|ctx| {
            let name = format!("{}root.js", base);
            let source = "import { url } from './meta.js'; export const out = url;";
            let module = Module::declare(ctx.clone(), name.clone(), source)
                .catch(&ctx)
                .expect("declare");
            noc_spike::set_module_meta_url(&module, &name).expect("set root meta");
            let (module, promise) = module.eval().catch(&ctx).expect("eval");
            let _ = ctx.drain_jobs();
            promise
                .finish::<rquickjs::Value>()
                .catch(&ctx)
                .expect("finish");
            let out: String = module.get("out").expect("out export");
            assert_eq!(out, format!("{}meta.js", base));
        });
    });
}

#[test]
fn test_interactive_preview_fires_before_settle() {
    use noc_spike::{run_interactive_page, InteractiveDriver};
    use rquickjs::Ctx;

    struct PreviewDriver {
        previewed: bool,
        ready_after_preview: bool,
        preview_text: String,
    }

    impl InteractiveDriver for PreviewDriver {
        fn on_preview(&mut self, ctx: &Ctx<'_>) -> anyhow::Result<()> {
            self.previewed = true;
            self.preview_text = ctx.eval("__read_inner_text__()").unwrap_or_default();
            Ok(())
        }

        fn on_ready(
            &mut self,
            _ctx: &Ctx<'_>,
            _navigation: &std::rc::Rc<std::cell::RefCell<Option<String>>>,
            _pump: &mut dyn FnMut() -> anyhow::Result<()>,
        ) -> anyhow::Result<()> {
            self.ready_after_preview = self.previewed;
            Ok(())
        }
    }

    let html = r#"<!DOCTYPE html><html><body>
<p>static shell text</p>
<script>setTimeout(function(){ document.body.innerText = 'late'; }, 250);</script>
</body></html>"#;
    // QuickJS needs the large pipeline stack; run on the same kind of thread the
    // TUI uses instead of the test harness's default stack.
    let (previewed, ready_after_preview, preview_text) = std::thread::Builder::new()
        .stack_size(noc_spike::PIPELINE_THREAD_STACK_SIZE)
        .spawn(move || {
            let mut driver = PreviewDriver {
                previewed: false,
                ready_after_preview: false,
                preview_text: String::new(),
            };
            let nav = run_interactive_page(html, "https://example.test/", &mut driver, "")
                .expect("interactive page");
            assert!(nav.is_none());
            (
                driver.previewed,
                driver.ready_after_preview,
                driver.preview_text,
            )
        })
        .expect("spawn pipeline thread")
        .join()
        .expect("pipeline thread");
    assert!(previewed, "on_preview must fire");
    assert!(
        preview_text.contains("static shell text"),
        "preview should contain static content, got {preview_text:?}"
    );
    assert!(
        ready_after_preview,
        "on_ready must only run after the preview"
    );
}

fn spawn_static_html_server(html: &'static str, css: Option<&'static str>) -> String {
    use std::io::{Read, Write};

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind html server");
    let addr = listener.local_addr().expect("local_addr");
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let req = String::from_utf8_lossy(&buf);
            let wants_css = req.starts_with("GET /style.css");
            let (content_type, body) = if wants_css {
                ("text/css; charset=utf-8", css.unwrap_or(""))
            } else {
                ("text/html; charset=utf-8", html)
            };
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.flush();
        }
    });
    format!("http://127.0.0.1:{}/", addr.port())
}

#[test]
fn test_interactive_background_mutation_pushes_update_without_input() {
    let html = r#"<!DOCTYPE html><html><body>
<div id="out">before</div>
<script>
  setTimeout(function () {
    document.getElementById('out').textContent = 'after';
  }, 400);
</script>
</body></html>"#;
    let url = spawn_static_html_server(html, None);

    let (cmd_tx, cmd_rx) = std::sync::mpsc::channel();
    let (evt_tx, evt_rx) = std::sync::mpsc::channel();
    let handle = std::thread::Builder::new()
        .stack_size(noc_spike::PIPELINE_THREAD_STACK_SIZE)
        .spawn(move || noc_spike::interactive::run_session(url, cmd_rx, evt_tx))
        .expect("spawn session thread");

    use noc_spike::interactive::{Command, UiEvent};
    let deadline = Instant::now() + std::time::Duration::from_secs(5);
    let mut saw_before = false;
    let mut saw_after = false;
    let mut text = String::new();
    while Instant::now() < deadline && !(saw_before && saw_after) {
        match evt_rx.recv_timeout(std::time::Duration::from_millis(500)) {
            Ok(UiEvent::Loaded { snapshot, .. }) if snapshot.text.contains("before") => {
                text = snapshot.text;
                saw_before = true;
            }
            Ok(UiEvent::Updated { snapshot, .. }) if snapshot.text.contains("after") => {
                text = snapshot.text;
                saw_after = true;
            }
            Ok(UiEvent::Patched { text: patch, .. }) => {
                text = patch.apply(&text);
                if text.contains("after") {
                    saw_after = true;
                }
            }
            Ok(_) => {}
            Err(_) => {}
        }
    }
    let _ = cmd_tx.send(Command::Quit);
    let _ = handle.join();

    assert!(saw_before, "initial Loaded must show the pre-timer text");
    assert!(
        saw_after,
        "a timer mutation must push an Updated snapshot without any keypress"
    );
}

#[test]
fn test_render_semantic_structure() {
    let html = r#"<!DOCTYPE html><html><body>
<h1>Top</h1><h2>Sub</h2>
<ul><li>alpha</li><li>beta<ul><li>nested</li></ul></li></ul>
<ol><li>first</li><li>second</li></ol>
<table><tr><th>Name</th><th>Age</th></tr><tr><td>Alice</td><td>42</td></tr></table>
</body></html>"#;
    let output = noc_spike::run_pipeline_render(html).expect("pipeline failed");
    assert_eq!(
        output,
        "# Top\n\n## Sub\n\n- alpha\n\n- beta\n\n  - nested\n\n1. first\n\n2. second\n\nName | Age\n\nAlice | 42"
    );
}

#[test]
fn test_external_stylesheet_display_rules_apply() {
    let html = r#"<!DOCTYPE html><html><head>
<link rel="stylesheet" href="/style.css">
</head><body>
<div class="secret">secret</div>
<div class="shown">visible</div>
</body></html>"#;
    let css = ".secret { display: none; }\n.shown { display: block; }\n";
    let url = spawn_static_html_server(html, Some(css));
    let output = noc_spike::run_pipeline_render_from_url(&url).expect("pipeline failed");
    assert_eq!(output, "visible");
}

#[test]
fn test_interactive_render_semantic_structure() {
    let html = r#"<!DOCTYPE html><html><body>
<h1>Top</h1>
<ul><li>alpha</li></ul>
<ol><li>first</li></ol>
<table><tr><th>Name</th><th>Age</th></tr><tr><td>Alice</td><td>42</td></tr></table>
</body></html>"#;
    let url = spawn_static_html_server(html, None);

    let (cmd_tx, cmd_rx) = std::sync::mpsc::channel();
    let (evt_tx, evt_rx) = std::sync::mpsc::channel();
    let handle = std::thread::Builder::new()
        .stack_size(noc_spike::PIPELINE_THREAD_STACK_SIZE)
        .spawn(move || noc_spike::interactive::run_session(url, cmd_rx, evt_tx))
        .expect("spawn session thread");

    use noc_spike::interactive::{Command, UiEvent};
    let snapshot = match evt_rx.recv_timeout(std::time::Duration::from_secs(5)) {
        Ok(UiEvent::Loaded { snapshot, .. }) => Some(snapshot.text),
        Ok(UiEvent::Preview { snapshot, .. }) => Some(snapshot.text),
        _ => None,
    };
    let _ = cmd_tx.send(Command::Quit);
    let _ = handle.join();

    let snapshot = snapshot.expect("session must deliver a snapshot");
    assert!(snapshot.contains("# Top"), "heading marker: {snapshot}");
    assert!(snapshot.contains("- alpha"), "list marker: {snapshot}");
    assert!(snapshot.contains("1. first"), "numbered list: {snapshot}");
    assert!(
        snapshot.contains("Name | Age"),
        "table header row: {snapshot}"
    );
    assert!(
        snapshot.contains("Alice | 42"),
        "table body row: {snapshot}"
    );
}

#[test]
fn test_css_combinators_pseudos_and_query_selector() {
    let html = r#"<!DOCTYPE html><html><body>
<div id="root">
  <div class="parent"><span class="child">c</span><div><span class="child">nested</span></div></div>
  <span class="first">a</span><span class="second">b</span>
  <ul><li>1</li><li>2</li><li>3</li></ul>
</div>
<script>
  var out = [
    document.querySelectorAll('.parent > .child').length,
    document.querySelectorAll('.parent .child').length,
    document.querySelectorAll('.first + .second').length,
    document.querySelectorAll('li:nth-child(2)').length,
    document.querySelectorAll('li:first-child').length,
    document.querySelectorAll('li:last-child').length
  ].join(',');
  document.body.innerText = out;
</script>
</body></html>"#;
    let output = noc_spike::run_pipeline(html).expect("pipeline failed");
    assert_eq!(output, "1,2,1,1,1,1");
}

#[test]
fn test_css_specificity_combinators_nth_and_custom_properties() {
    let html = r#"<!DOCTYPE html><html><head><style>
:root { --gone: none; --shown: block; }
.outer .inner { display: none; }
.parent > .child { display: none; }
.first + .second { display: none; }
.specific { display: block; }
div.specific { display: none; }
#byid { display: block; }
.wouldhide { display: none; }
.hide-var { display: var(--gone); }
.show-var { display: var(--shown, none); }
.tail:last-child { display: none; }
.nth:first-child { display: none; }
ul li:nth-child(2) { display: none; }
</style></head><body>
<div class="outer"><span class="inner">DESC</span></div>
<div class="parent"><span class="child">CHILD</span><div><span class="child">NESTEDVISIBLE</span></div></div>
<span class="first">A1</span><span class="second">ADJ</span>
<div class="specific">SPECIFIC</div>
<div id="byid" class="wouldhide">IDWINS</div>
<div class="hide-var">VARHIDDEN</div>
<div class="show-var">VARSHOWN</div>
<div><span class="nth">FIRST</span><span>SECOND</span></div>
<div><span>KEEP</span><span class="tail">LAST</span></div>
<ul><li>ONE</li><li>NTH</li><li>THREE</li></ul>
</body></html>"#;
    let output = noc_spike::run_pipeline_render(html).expect("pipeline failed");
    for hidden in [
        "DESC",
        "CHILD",
        "ADJ",
        "SPECIFIC",
        "VARHIDDEN",
        "FIRST",
        "NTH",
        "LAST",
    ] {
        assert!(
            !output.contains(hidden),
            "expected {hidden} hidden, got:\n{output}"
        );
    }
    for visible in [
        "NESTEDVISIBLE",
        "A1",
        "IDWINS",
        "VARSHOWN",
        "SECOND",
        "ONE",
        "THREE",
        "KEEP",
    ] {
        assert!(
            output.contains(visible),
            "expected {visible} visible, got:\n{output}"
        );
    }
}

#[test]
fn test_mutation_records_convenience_methods_siblings_style_and_text() {
    let html = r#"<!DOCTYPE html><html><body>
<div id="box"><span id="x">x</span></div>
<script>
  var box = document.getElementById('box');
  var records = [];
  var obs = new MutationObserver(function (rs) { records = records.concat(rs); });
  obs.observe(box, {
    childList: true, attributes: true, characterData: true, subtree: true,
    attributeOldValue: true, characterDataOldValue: true
  });

  var b = document.createElement('b');
  b.textContent = 'new';
  box.replaceChild(b, document.getElementById('x'));
  box.append('a', 'p');
  box.prepend('z');
  b.before('before');
  b.after('after');
  var order = box.textContent;

  box.style.display = 'none';
  var styleValue = box.getAttribute('style');
  box.textContent = 'T';

  var rs = obs.takeRecords();
  function has(pred) {
    for (var i = 0; i < rs.length; i++) if (pred(rs[i])) return true;
    return false;
  }
  var out = [
    has(function (r) { return r.type === 'attributes' && r.attributeName === 'style'; }),
    has(function (r) { return r.type === 'childList' && r.addedNodes.length > 0 && r.removedNodes.length > 0; }),
    has(function (r) { return r.type === 'childList' && (r.previousSibling || r.nextSibling); }),
    order.indexOf('before') !== -1 && order.indexOf('after') !== -1 && order.charAt(0) === 'z',
    styleValue.indexOf('display') !== -1,
    box.textContent === 'T',
    has(function (r) {
      return r.type === 'childList' && r.addedNodes.length === 1
        && r.addedNodes[0].nodeType === 3 && r.removedNodes.length > 0;
    })
  ].join(',');
  document.body.innerText = out;
</script>
</body></html>"#;
    let output = noc_spike::run_pipeline(html).expect("pipeline failed");
    assert_eq!(output, "true,true,true,true,true,true,true");
}

#[test]
fn test_treewalker_reject_and_indirect_siblings() {
    let html = r#"<!DOCTYPE html><html><body>
<div id="root">
  <div id="skip"><span id="a">A</span></div>
  <div id="reject"><span id="b">B</span></div>
  <span id="c">C</span>
</div>
<script>
  var root = document.getElementById('root');
  var filter = { acceptNode: function (n) {
    if (n.id === 'skip') return NodeFilter.FILTER_SKIP;
    if (n.id === 'reject') return NodeFilter.FILTER_REJECT;
    return NodeFilter.FILTER_ACCEPT;
  } };
  var w = document.createTreeWalker(root, NodeFilter.SHOW_ELEMENT, filter);
  var seq = [];
  var n;
  while ((n = w.nextNode())) seq.push(n.id || n.tagName);

  var w2 = document.createTreeWalker(root, NodeFilter.SHOW_ELEMENT, filter);
  var fc = w2.firstChild();
  var ns = w2.nextSibling();
  var ps = w2.previousSibling();
  var lc = document.createTreeWalker(root, NodeFilter.SHOW_ELEMENT, filter).lastChild();
  document.body.innerText = [seq.join('>'), fc.id, ns.id, ps.id, lc.id].join('|');
</script>
</body></html>"#;
    let output = noc_spike::run_pipeline(html).expect("pipeline failed");
    assert_eq!(output, "a>c|a|c|a|c");
}

#[test]
fn test_document_fragment_and_template_content() {
    let html = r#"<!DOCTYPE html><html><body>
<template id="tpl"><b>inside</b><span>two</span></template>
<div id="host"></div>
<script>
  var tpl = document.getElementById('tpl');
  var frag = document.createDocumentFragment();
  var a = document.createElement('i');
  a.textContent = 'A';
  frag.appendChild(a);
  document.getElementById('host').appendChild(frag);
  var out = [
    tpl.content.childNodes.length,
    tpl.content.querySelector('b').textContent,
    frag.childNodes.length,
    document.getElementById('host').textContent,
    document.getElementById('host').children.length,
    tpl.textContent
  ].join('|');
  document.body.innerText = out;
</script>
</body></html>"#;
    let output = noc_spike::run_pipeline(html).expect("pipeline failed");
    assert_eq!(output, "2|inside|0|A|1|");
}

#[test]
fn test_range_and_selection_programmatic() {
    let html = r#"<!DOCTYPE html><html><body>
<p id="p">Hello <b>world</b>!</p>
<script>
  var p = document.getElementById('p');
  var sel = document.getSelection();
  sel.removeAllRanges();
  var r = document.createRange();
  r.selectNodeContents(p);
  sel.addRange(r);
  var selected = sel.toString();
  var r2 = document.createRange();
  r2.setStart(p.firstChild, 0);
  r2.setEnd(p.firstChild, 5);
  var part = r2.toString();
  var out = [
    selected,
    part,
    sel.rangeCount,
    sel.isCollapsed,
    sel.anchorNode === p,
    sel.focusNode === p
  ].join('|');
  document.body.innerText = out;
</script>
</body></html>"#;
    let output = noc_spike::run_pipeline(html).expect("pipeline failed");
    assert_eq!(output, "Hello world!|Hello|1|false|true|true");
}

#[test]
fn test_render_image_alt_text_and_placeholder() {
    let html = r#"<!DOCTYPE html><html><body>
<p>Before <img alt="a red fox"> after</p>
<p><img></p>
<p><img alt=""></p>
</body></html>"#;
    let output = noc_spike::run_pipeline_render(html).expect("pipeline failed");
    assert!(
        output.contains("[image: a red fox]"),
        "alt text missing:\n{output}"
    );
    assert_eq!(
        output.matches("[image]").count(),
        2,
        "placeholders missing:\n{output}"
    );
}

#[test]
fn test_interactive_render_image_alt_text() {
    let html = r#"<!DOCTYPE html><html><body><p>Before <img alt="diagram"> after</p><a href="/x"><img alt="linked"></a></body></html>"#;
    let url = spawn_static_html_server(html, None);
    let (cmd_tx, cmd_rx) = std::sync::mpsc::channel();
    let (evt_tx, evt_rx) = std::sync::mpsc::channel();
    let handle = std::thread::Builder::new()
        .stack_size(noc_spike::PIPELINE_THREAD_STACK_SIZE)
        .spawn(move || noc_spike::interactive::run_session(url, cmd_rx, evt_tx))
        .expect("spawn session thread");
    use noc_spike::interactive::{Command, UiEvent};
    let text = match evt_rx.recv_timeout(std::time::Duration::from_secs(5)) {
        Ok(UiEvent::Loaded { snapshot, .. }) | Ok(UiEvent::Preview { snapshot, .. }) => {
            snapshot.text
        }
        other => panic!("expected a snapshot, got {other:?}"),
    };
    let _ = cmd_tx.send(Command::Quit);
    let _ = handle.join();
    assert!(text.contains("[image: diagram]"), "got:\n{text}");
    assert!(
        text.contains("[image: linked]"),
        "link-only image lost its alt:\n{text}"
    );
}

#[test]
fn test_live_class_and_style_changes_rerender() {
    let html = r#"<!DOCTYPE html><html><head><style>
.hidden { display: none; }
</style></head><body>
<div id="classy">CLASSY_TEXT</div>
<div id="styled">STYLED_TEXT</div>
<div id="keep">KEEP_TEXT</div>
<script>
setTimeout(function () {
  document.getElementById('classy').className = 'hidden';
  document.getElementById('styled').style.display = 'none';
}, 300);
</script>
</body></html>"#;
    let url = spawn_static_html_server(html, None);
    let (cmd_tx, cmd_rx) = std::sync::mpsc::channel();
    let (evt_tx, evt_rx) = std::sync::mpsc::channel();
    let handle = std::thread::Builder::new()
        .stack_size(noc_spike::PIPELINE_THREAD_STACK_SIZE)
        .spawn(move || noc_spike::interactive::run_session(url, cmd_rx, evt_tx))
        .expect("spawn session thread");

    use noc_spike::interactive::{Command, UiEvent};
    let mut before = String::new();
    let mut after: Option<String> = None;
    let mut text = String::new();
    let deadline = Instant::now() + std::time::Duration::from_secs(5);
    while Instant::now() < deadline && after.is_none() {
        match evt_rx.recv_timeout(std::time::Duration::from_millis(500)) {
            Ok(UiEvent::Loaded { snapshot, .. }) => {
                text = snapshot.text.clone();
                before = snapshot.text;
            }
            Ok(UiEvent::Preview { snapshot, .. }) if before.is_empty() => {
                text = snapshot.text.clone();
                before = snapshot.text;
            }
            Ok(UiEvent::Updated { snapshot, .. }) => {
                text = snapshot.text;
                if !text.contains("CLASSY_TEXT") && !text.contains("STYLED_TEXT") {
                    after = Some(text.clone());
                }
            }
            Ok(UiEvent::Patched { text: patch, .. }) => {
                text = patch.apply(&text);
                if !text.contains("CLASSY_TEXT") && !text.contains("STYLED_TEXT") {
                    after = Some(text.clone());
                }
            }
            Ok(_) => {}
            Err(_) => {}
        }
    }
    let _ = cmd_tx.send(Command::Quit);
    let _ = handle.join();

    assert!(before.contains("CLASSY_TEXT"), "initial snapshot: {before}");
    assert!(before.contains("STYLED_TEXT"), "initial snapshot: {before}");
    let after = after.expect("class/style change must trigger a re-render");
    assert!(
        !after.contains("CLASSY_TEXT"),
        "class change not re-evaluated: {after}"
    );
    assert!(
        !after.contains("STYLED_TEXT"),
        "style change not re-evaluated: {after}"
    );
    assert!(
        after.contains("KEEP_TEXT"),
        "unrelated text disappeared: {after}"
    );
}

#[test]
fn test_module_circular_imports_do_not_deadlock() {
    let (base, counts) = spawn_module_server();
    let (result, state) = run_root_module_with_source(
        &base,
        "import { both } from './cycle-a.js'; export const out = both;",
        noc_spike::ModuleBudget::default(),
    );
    assert_eq!(result, Ok("ab".to_string()));
    assert!(state.borrow().stopped_reason.is_none());
    let counts = counts.lock().unwrap();
    assert_eq!(counts.get("/cycle-a.js").copied().unwrap_or(0), 1);
    assert_eq!(counts.get("/cycle-b.js").copied().unwrap_or(0), 1);
}

#[test]
fn test_dynamic_import_resolves() {
    let (base, _counts) = spawn_module_server();
    let (result, _state) = run_root_module_with_source(
        &base,
        "export let out = 'pending'; import('./dyn.js').then(function (m) { out = 'dynamic:' + m.default; }, function (e) { out = 'dynamic-error:' + e.message; });",
        noc_spike::ModuleBudget::default(),
    );
    assert_eq!(result, Ok("dynamic:ok".to_string()));
}

#[test]
fn test_dynamic_import_failure_is_catchable() {
    let (base, _counts) = spawn_module_server();
    let (result, _state) = run_root_module_with_source(
        &base,
        "export let out = 'pending'; import('./missing.js').then(function () { out = 'unexpected'; }, function (e) { out = 'caught:' + e.message; });",
        noc_spike::ModuleBudget::default(),
    );
    let out = result.expect("dynamic import failure must be catchable");
    assert!(
        out.starts_with("caught:"),
        "expected catchable error, got {out}"
    );
}

#[test]
fn test_static_module_evaluation_error_is_reported() {
    let (base, _counts) = spawn_module_server();
    let (result, _state) = run_root_module_with_source(
        &base,
        "import './bad.js'; export const out = 'unreached';",
        noc_spike::ModuleBudget::default(),
    );
    let err = result.expect_err("static module failure must surface");
    assert!(err.contains("boom"), "expected the module error, got {err}");
}

#[test]
fn test_page_module_failure_is_observable_in_page_code() {
    let (base, _counts) = spawn_module_server();
    let url = format!("{base}page.html");
    let output = noc_spike::run_pipeline_from_url(&url).expect("pipeline failed");
    assert!(
        output.contains("errors:1:"),
        "expected the module error to be recorded, got: {output}"
    );
    assert!(
        output.contains("boom"),
        "expected the module error message, got: {output}"
    );
}

#[test]
fn test_unhandled_rejection_dispatches_window_event_to_page() {
    let html = r#"<html><body><div id="out">pending</div><script>
      window.addEventListener('unhandledrejection', function (e) {
        document.getElementById('out').textContent =
          'caught:' + (e.reason && e.reason.message ? e.reason.message : String(e.reason));
        e.preventDefault();
      });
      setTimeout(function () { Promise.reject(new Error('late-boom')); }, 0);
    </script></body></html>"#;
    let output = noc_spike::run_pipeline_render(html).expect("pipeline failed");
    assert!(
        output.contains("caught:late-boom"),
        "expected unhandledrejection listener to run, got: {output}"
    );
}

#[test]
fn test_unhandled_rejection_is_counted_and_logged() {
    let rt = Runtime::new().expect("runtime");
    let count = noc_spike::install_rejection_tracker(&rt);
    let ctx = Context::full(&rt).expect("context");
    ctx.with(|ctx| {
        ctx.eval::<(), _>("Promise.reject(new Error('unhandled-boom'));")
            .expect("eval");
        for _ in 0..8 {
            let _ = ctx.drain_jobs();
        }
    });
    assert!(
        count.load(std::sync::atomic::Ordering::SeqCst) >= 1,
        "unhandled rejection must be observed"
    );
}

fn spawn_teardown_server() -> (
    String,
    std::sync::Arc<std::sync::Mutex<HashMap<String, usize>>>,
) {
    use std::io::{Read, Write};

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind teardown server");
    let addr = listener.local_addr().expect("local_addr");
    let base = format!("http://127.0.0.1:{}", addr.port());
    let leak_url = format!("{base}/leak");
    let counts = std::sync::Arc::new(std::sync::Mutex::new(HashMap::new()));
    let counts_for_thread = std::sync::Arc::clone(&counts);
    let a_html = format!(
        "<!DOCTYPE html><html><body><a href=\"/b.html\">Go</a><div>A_PAGE</div><script>setTimeout(function () {{ fetch('{leak_url}').catch(function () {{}}); }}, 500);</script></body></html>"
    );
    let b_html = "<!DOCTYPE html><html><body><div>B_PAGE</div></body></html>".to_string();

    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut buf = [0u8; 8192];
            let n = stream.read(&mut buf).unwrap_or(0);
            let request = String::from_utf8_lossy(&buf[..n]);
            let path = request
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("/")
                .to_string();
            *counts_for_thread
                .lock()
                .unwrap()
                .entry(path.clone())
                .or_insert(0) += 1;
            let body = match path.as_str() {
                "/a.html" => a_html.as_str(),
                "/b.html" => b_html.as_str(),
                "/leak" => "leak",
                _ => "unknown",
            };
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    (base, counts)
}

#[test]
fn test_navigation_tears_down_old_page_timer() {
    let (base, counts) = spawn_teardown_server();
    let start = format!("{base}/a.html");
    let (cmd_tx, cmd_rx) = std::sync::mpsc::channel();
    let (evt_tx, evt_rx) = std::sync::mpsc::channel();
    let handle = std::thread::Builder::new()
        .stack_size(noc_spike::PIPELINE_THREAD_STACK_SIZE)
        .spawn(move || noc_spike::interactive::run_session(start, cmd_rx, evt_tx))
        .expect("spawn session thread");

    use noc_spike::interactive::{Command, UiEvent};
    let mut saw_a = false;
    let mut saw_b = false;
    let deadline = Instant::now() + std::time::Duration::from_secs(5);
    while Instant::now() < deadline && !saw_b {
        match evt_rx.recv_timeout(std::time::Duration::from_millis(500)) {
            Ok(UiEvent::Loaded { snapshot, .. }) if snapshot.text.contains("A_PAGE") => {
                if !saw_a {
                    saw_a = true;
                    let _ = cmd_tx.send(Command::Click(1));
                }
            }
            Ok(UiEvent::Loaded { snapshot, .. }) if snapshot.text.contains("B_PAGE") => {
                saw_b = true;
            }
            Ok(_) => {}
            Err(_) => {}
        }
    }
    std::thread::sleep(std::time::Duration::from_millis(800));
    let _ = cmd_tx.send(Command::Quit);
    let _ = handle.join();

    assert!(saw_a, "page A must load");
    assert!(saw_b, "clicking the link must navigate to page B");
    let counts = counts.lock().unwrap();
    assert_eq!(
        counts.get("/leak").copied().unwrap_or(0),
        0,
        "old page timer fired after navigation: {counts:?}"
    );
}

#[test]
fn test_url_search_params_full_surface() {
    let html = r#"<!DOCTYPE html><html><body><script>
  var p = new URLSearchParams('a=1&b=2&a=3');
  p.delete('a', '1');
  p.append('c', '4');
  p.set('b', '9');
  var entries = [];
  var it = p.entries();
  var step;
  while (!(step = it.next()).done) entries.push(step.value[0] + '=' + step.value[1]);
  var out = [
    p.get('a'),
    p.getAll('a').join(','),
    p.get('b'),
    p.has('c'),
    p.size,
    p.toString(),
    entries.join(';')
  ].join('|');
  document.body.innerText = out;
</script></body></html>"#;
    let output = noc_spike::run_pipeline(html).expect("pipeline failed");
    assert_eq!(output, "3|3|9|true|3|b=9&a=3&c=4|b=9;a=3;c=4");
}

#[test]
fn test_shadow_dom_basics() {
    let html = r#"<!DOCTYPE html><html><body><div id="host"></div><script>
  var host = document.getElementById('host');
  var root = host.attachShadow({ mode: 'open' });
  var span = document.createElement('span');
  span.textContent = 'shadow';
  root.appendChild(span);
  var out = [
    host.shadowRoot === root,
    root.host === host,
    root.nodeType,
    span.getRootNode() === root,
    root.querySelector('span').textContent,
    root instanceof ShadowRoot,
    root instanceof DocumentFragment
  ].join('|');
  document.body.innerText = out;
</script></body></html>"#;
    let output = noc_spike::run_pipeline(html).expect("pipeline failed");
    assert_eq!(output, "true|true|11|true|shadow|true|true");
}

#[test]
fn test_service_worker_registration_and_fetch_intercept() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind sw server");
    let addr = listener.local_addr().expect("addr");
    let url = format!("http://127.0.0.1:{}/", addr.port());
    let html = r#"<!DOCTYPE html><html><body><script>
        navigator.serviceWorker.register('/sw.js', { scope: '/' }).then(function (reg) {
            return navigator.serviceWorker.ready.then(function (ready) {
                return ready.navigationPreload.enable().then(function () {
                    return ready.navigationPreload.getState();
                }).then(function (preload) {
                    return ready.sync.register('refresh').then(function () {
                        return fetch('/offline');
                    }).then(function (offRes) {
                        return offRes.text().then(function (offline) {
                            return fetch('/intercepted').then(function (res) {
                                return res.text().then(function (body) {
                                    return fetch('/native').then(function (r2) {
                                        return r2.text().then(function (native) {
                                            return navigator.serviceWorker.getRegistration().then(function (reg) {
                                                var controlled = navigator.serviceWorker.controller === ready.active;
                                                return reg.unregister().then(function () {
                                                    document.body.innerText =
                                                        'sw=' + body + '|status=' + res.status +
                                                        '|native=' + native + '|offline=' + offline +
                                                        '|preload=' + preload.enabled + '|sync=true' +
                                                        '|controlled=' + controlled + '|active=' +
                                                        (ready.active && ready.active.state === 'activated');
                                                });
                                            });
                                        });
                                    });
                                });
                            });
                        });
                    });
                });
            });
        }).catch(function (e) {
            document.body.innerText = 'sw-error:' + e;
        });
    </script></body></html>"#;
    let sw = r#"
        self.addEventListener('install', function (e) {
            e.waitUntil(caches.open('v1').then(function (cache) { return cache.add('/offline'); }));
        });
        self.addEventListener('activate', function (e) { e.waitUntil(clients.claim()); });
        self.addEventListener('sync', function (e) { e.waitUntil(Promise.resolve()); });
        self.addEventListener('fetch', function (e) {
            if (e.request.url.indexOf('/offline') !== -1) {
                e.respondWith(caches.match('/offline').then(function (hit) {
                    return hit || fetch(e.request);
                }));
                return;
            }
            if (e.request.url.indexOf('/intercepted') !== -1) {
                e.respondWith(new Response('from-sw', { status: 201 }));
            }
        });
    "#;
    std::thread::spawn(move || {
        for _ in 0..12 {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let path = req
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("/");
            let (content_type, body) = match path {
                "/sw.js" => ("application/javascript", sw),
                "/native" => ("text/plain", "native-ok"),
                "/intercepted" => ("text/plain", "native-intercepted"),
                "/offline" => ("text/plain", "offline-ok"),
                _ => ("text/html", html),
            };
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.flush();
        }
    });
    let text = noc_spike::run_pipeline_from_url(&url).expect("pipeline failed");
    assert!(
        text.contains(
            "sw=from-sw|status=201|native=native-ok|offline=offline-ok|preload=true|sync=true|controlled=true|active=true"
        ),
        "{text}"
    );
}

#[test]
fn test_shadow_slotchange_fires_on_assignment_change() {
    let html = r#"<!DOCTYPE html><html><body><script>
    var host = document.createElement('div');
    document.body.appendChild(host);
    var root = host.attachShadow({ mode: 'open' });
    var slot = document.createElement('slot');
    slot.name = 'a';
    root.appendChild(slot);
    var count = 0;
    slot.addEventListener('slotchange', function () { count++; });
    var child = document.createElement('span');
    child.slot = 'a';
    host.appendChild(child);
    setTimeout(function () {
        child.slot = 'b';
        setTimeout(function () {
            document.body.innerText = 'slotchanges:' + count;
        }, 20);
    }, 20);
    </script></body></html>"#;
    let output = noc_spike::run_pipeline(html).expect("pipeline failed");
    assert!(output.contains("slotchanges:1"), "{output}");
}

#[test]
fn test_message_error_and_rejection_events() {
    let html = r#"<!DOCTYPE html><html><body><script>
  var m = new MessageEvent('message', { data: { x: 1 }, origin: 'https://example.test' });
  var e = new ErrorEvent('error', { message: 'bad', filename: 'a.js', lineno: 3, colno: 4 });
  var p = new PromiseRejectionEvent('unhandledrejection', { reason: 'why' });
  document.body.innerText = [
    m instanceof Event, m.type, m.data.x, m.origin,
    e.message, e.filename, e.lineno, e.colno,
    p.reason, p instanceof Event
  ].join('|');
</script></body></html>"#;
    let output = noc_spike::run_pipeline(html).expect("pipeline failed");
    assert_eq!(
        output,
        "true|message|1|https://example.test|bad|a.js|3|4|why|true"
    );
}

#[test]
fn test_writable_and_transform_streams() {
    let html = r#"<!DOCTYPE html><html><body><script>
  var out = '';
  var ts = new TransformStream({
    start: function (controller) { controller.enqueue('start-'); },
    transform: function (chunk, controller) { controller.enqueue(String(chunk).toUpperCase()); },
    flush: function (controller) { controller.enqueue('-end'); }
  });
  var reader = ts.readable.getReader();
  function pump() {
    return reader.read().then(function (res) {
      if (res.done) { document.body.innerText = out; return; }
      out += res.value;
      return pump();
    });
  }
  var writer = ts.writable.getWriter();
  writer.write('a');
  writer.write('b');
  writer.close();
  pump();
</script></body></html>"#;
    let output = noc_spike::run_pipeline(html).expect("pipeline failed");
    assert_eq!(output, "start-AB-end");
}

#[test]
fn test_headers_request_response_fetch_surface() {
    let html = r#"<!DOCTYPE html><html><body><script>
  var h = new Headers({ A: '1' });
  h.append('a', '2');
  h.set('b', '3');
  var req = new Request('/p', { method: 'post', headers: { X: '1' } });
  var res = new Response('{"x":1}', { status: 201, headers: { 'Content-Type': 'application/json' } });
  var copy = res.clone();
  Promise.all([res.json(), copy.text()]).then(function (values) {
    document.body.innerText = [
      h.get('a'), h.get('b'), h.has('a'), h.delete('a'), h.has('a'),
      req.method, req.url.indexOf('/p') >= 0,
      res.status, res.ok, values[0].x, values[1]
    ].join('|');
  });
</script></body></html>"#;
    let output = noc_spike::run_pipeline(html).expect("pipeline failed");
    assert_eq!(output, "1, 2|3|true||false|POST|true|201|true|1|{\"x\":1}");
}

#[test]
fn test_attributes_named_node_map_and_rel_list() {
    let html = r#"<!DOCTYPE html><html><body><script>
  var d = document.createElement('div');
  d.setAttribute('a', '1');
  d.setAttribute('b', '2');
  var attrs = d.attributes;
  var names = [];
  for (var i = 0; i < attrs.length; i++) names.push(attrs[i].name + '=' + attrs[i].value);
  d.removeAttributeNode(attrs[0]);
  var link = document.createElement('link');
  link.setAttribute('rel', 'stylesheet preload');
  document.body.innerText = [
    names.join(','), d.attributes.length,
    link.relList.supports('preload'), link.relList.supports('madeup'),
    link.relList.contains('stylesheet'), link.relList.length
  ].join('|');
</script></body></html>"#;
    let output = noc_spike::run_pipeline(html).expect("pipeline failed");
    assert_eq!(output, "a=1,b=2|1|true|false|true|2");
}

#[test]
fn test_attributes_collection_is_live() {
    let html = r#"<!DOCTYPE html><html><body><script>
  var d = document.createElement('div');
  d.setAttribute('a', '1');
  d.setAttribute('b', '2');
  var live = d.attributes;
  var removed = [];
  while (live.length) {
    removed.push(live[0].name);
    d.removeAttributeNode(live[0]);
  }
  document.body.innerText = [removed.join(','), live.length, d.attributes.length].join('|');
</script></body></html>"#;
    let output = noc_spike::run_pipeline(html).expect("pipeline failed");
    assert_eq!(output, "a,b|0|0");
}

#[test]
fn test_intl_locale_direction() {
    let html = r#"<!DOCTYPE html><html><body><script>
  var en = new Intl.Locale('en-US');
  var ar = new Intl.Locale('ar-EG');
  document.body.innerText = [
    en.language, en.region, en.toString(), en.getTextInfo().direction,
    ar.getTextInfo?.().direction, ar.textInfo?.direction,
    Intl.Locale.prototype.getWeekInfo.call(en).firstDay
  ].join('|');
</script></body></html>"#;
    let output = noc_spike::run_pipeline(html).expect("pipeline failed");
    assert_eq!(output, "en|US|en-US|ltr|rtl|rtl|7");
}

#[test]
fn test_common_element_methods() {
    let html = r#"<!DOCTYPE html><html><body><div id="outer" class="x"><span id="inner">i</span></div><script>
  var inner = document.getElementById('inner');
  var outer = document.getElementById('outer');
  inner.toggleAttribute('data-flag');
  var first = inner.toggleAttribute('data-flag');
  var second = inner.toggleAttribute('data-flag');
  var rect = inner.getBoundingClientRect();
  document.body.innerText = [
    first, second, inner.hasAttribute('data-flag'),
    inner.matches('.x span'), inner.closest('.x') === outer,
    inner.localName, inner.isConnected, inner.offsetWidth,
    rect.width, inner.checkVisibility(), typeof inner.animate().finished.then
  ].join('|');
</script></body></html>"#;
    let output = noc_spike::run_pipeline(html).expect("pipeline failed");
    assert_eq!(
        output,
        "false|true|true|true|true|span|true|0|0|true|function"
    );
}

#[test]
fn test_set_interval_repeats_and_clears() {
    let html = r#"<!DOCTYPE html><html><body><script>
  var count = 0;
  var id = setInterval(function () {
    count++;
    if (count >= 3) {
      clearInterval(id);
      document.body.innerText = 'n=' + count;
    }
  }, 5);
</script></body></html>"#;
    let output = noc_spike::run_pipeline(html).expect("pipeline failed");
    assert_eq!(output, "n=3");
}

#[test]
fn test_style_set_property_and_remove_property() {
    let html = r#"<!DOCTYPE html><html><body><div id="d">text</div><script>
  var d = document.getElementById('d');
  d.style.setProperty('--decorative-animation-play-state', 'paused');
  d.style.setProperty('display', 'none');
  var paused = d.style.getPropertyValue('--decorative-animation-play-state');
  var count = d.style.length;
  var removed = d.style.removeProperty('display');
  document.body.innerText = [
    paused, count, removed, d.style.getPropertyValue('display'),
    d.getAttribute('style').indexOf('paused') >= 0
  ].join('|');
</script></body></html>"#;
    let output = noc_spike::run_pipeline(html).expect("pipeline failed");
    assert_eq!(output, "paused|2|none||true");
}

#[test]
fn test_fetch_post_headers_body_and_response_headers() {
    use std::io::{Read, Write};

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind echo server");
    let addr = listener.local_addr().expect("local_addr");
    let base = format!("http://127.0.0.1:{}", addr.port());
    let html = r#"<!DOCTYPE html><html><body><script>
  fetch('/api', { method: 'POST', headers: { 'X-Client': 'noc' }, body: 'hello' })
    .then(function (r) {
      return Promise.all([r.text(), r.status, r.headers.get('x-test')]);
    })
    .then(function (values) { document.body.innerText = values.join('|'); });
</script></body></html>"#
        .to_string();
    let html_for_thread = html.clone();

    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut buf = Vec::new();
            let mut tmp = [0u8; 4096];
            loop {
                let n = stream.read(&mut tmp).unwrap_or(0);
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&tmp[..n]);
                if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            let headers = String::from_utf8_lossy(&buf).to_string();
            let path = headers
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("/")
                .to_string();
            if path == "/page.html" {
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    html_for_thread.len(),
                    html_for_thread
                );
                let _ = stream.write_all(response.as_bytes());
                continue;
            }
            let lower = headers.to_lowercase();
            let length = lower
                .lines()
                .find_map(|line| line.strip_prefix("content-length:"))
                .and_then(|value| value.trim().parse::<usize>().ok())
                .unwrap_or(0);
            let header_end = headers
                .find("\r\n\r\n")
                .map(|i| i + 4)
                .unwrap_or(headers.len());
            let mut have = headers.len().saturating_sub(header_end);
            while have < length {
                let n = stream.read(&mut tmp).unwrap_or(0);
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&tmp[..n]);
                have += n;
            }
            let full = String::from_utf8_lossy(&buf);
            let method_ok = full.starts_with("POST /api");
            let header_ok = full.to_lowercase().contains("x-client: noc");
            let body_ok = full.ends_with("hello");
            let body = format!("{method_ok}|{header_ok}|{body_ok}");
            let response = format!(
                "HTTP/1.1 201 Created\r\nContent-Type: text/plain\r\nX-Test: yes\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });

    let output =
        noc_spike::run_pipeline_from_url(&format!("{base}/page.html")).expect("pipeline failed");
    assert_eq!(output, "true|true|true|201|yes");
}

#[test]
fn test_same_origin_iframe_src_is_inlined_without_scripts() {
    use std::io::{Read, Write};

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind iframe server");
    let addr = listener.local_addr().expect("addr");
    let base = format!("http://127.0.0.1:{}", addr.port());
    let page = r#"<!DOCTYPE html><html><body><p>Host page</p><iframe src="/frame.html"></iframe></body></html>"#;
    let frame = r#"<!DOCTYPE html><html><body><p>Frame from src</p><script>document.body.textContent='FRAME_LEAK'</script></body></html>"#;
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut buf = Vec::new();
            let mut tmp = [0u8; 1024];
            loop {
                let n = stream.read(&mut tmp).unwrap_or(0);
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&tmp[..n]);
                if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            let request = String::from_utf8_lossy(&buf);
            let body = if request.starts_with("GET /frame.html") {
                frame
            } else if request.starts_with("GET /page.html") {
                page
            } else {
                ""
            };
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    let output =
        noc_spike::run_pipeline_from_url(&format!("{base}/page.html")).expect("pipeline failed");
    assert!(output.contains("Host page"), "{output}");
    assert!(
        output.contains("FRAME_LEAK"),
        "frame script should mutate its own realm: {output}"
    );
}

#[test]
fn test_cache_api_method_vary_and_options() {
    let html = r#"<!DOCTYPE html><html><body><script>
      caches.open('vary-test').then(function (cache) {
        var request = new Request('/data.json', { headers: { 'X-Version': 'one' } });
        return cache.put(request, new Response('first', {
          headers: { 'Vary': 'X-Version' }
        })).then(function () {
          return Promise.all([
            cache.match(new Request('/data.json', { headers: { 'X-Version': 'one' } }))
              .then(function (r) { return r ? r.text() : 'miss'; }),
            cache.match(new Request('/data.json', { headers: { 'X-Version': 'two' } }))
              .then(function (r) { return r ? r.text() : 'miss'; }),
            cache.match(new Request('/data.json', { method: 'POST' }))
              .then(function (r) { return r ? 'wrong' : 'miss-method'; }),
            cache.keys().then(function (keys) {
              return keys.length + ':' + keys[0].method + ':' + keys[0].url;
            })
          ]);
        });
      }).then(function (values) {
        document.body.innerText = values.join('|');
      });
    </script></body></html>"#;
    let output = noc_spike::run_pipeline(html).expect("pipeline failed");
    assert!(
        output.starts_with("first|miss|miss-method|1:GET:"),
        "Cache semantics failed: {output}"
    );
}

#[test]
fn test_iframe_realm_isolation_and_postmessage() {
    let html = r#"<!DOCTYPE html><html><body>
<div id="out">pending</div>
<iframe srcdoc="<p id='x'>before</p><script>
  document.getElementById('x').textContent = 'frame script ran';
  try { parent.document.body.textContent = 'ESCAPE'; } catch (e) {}
  parent.postMessage('hello from frame', '*');
</script>"></iframe>
<script>
  document.querySelector('iframe').addEventListener('message', function (event) {
    var out = document.getElementById('out');
    if (out) out.textContent = event.data + '|alive';
  });
</script>
</body></html>"#;
    let output = noc_spike::run_pipeline_render(html).expect("pipeline failed");
    assert!(
        output.contains("hello from frame|alive"),
        "postMessage/realm isolation failed: {output}"
    );
    assert!(
        output.contains("frame script ran"),
        "frame DOM snapshot missing: {output}"
    );
    assert!(
        !output.contains("ESCAPE"),
        "frame escaped its realm: {output}"
    );
}

#[test]
fn test_cross_origin_iframe_content_document_is_blocked() {
    use std::io::{Read, Write};

    fn serve_once(body: &'static str) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind origin server");
        let addr = listener.local_addr().expect("addr");
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut buf = Vec::new();
                let mut tmp = [0u8; 1024];
                loop {
                    let n = stream.read(&mut tmp).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                        break;
                    }
                }
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });
        format!("http://127.0.0.1:{}", addr.port())
    }

    let frame_base = serve_once(
        "<!doctype html><html><body><p>third party frame</p>\
         <script>var p = document.createElement('p'); \
         p.textContent = 'frame realm'; document.body.appendChild(p);</script></body></html>",
    );
    let page = format!(
        "<!doctype html><html><body><div id='out'>pending</div>\
         <iframe id='f' src='{frame_base}/frame.html'></iframe>\
         <script>var f = document.getElementById('f'); \
         try {{ f.contentDocument; document.getElementById('out').textContent = 'LEAK'; }} \
         catch (e) {{ document.getElementById('out').textContent = 'blocked'; }}</script>\
         </body></html>"
    );
    let page_base = serve_once(Box::leak(page.into_boxed_str()));
    let output = noc_spike::run_pipeline_from_url(&format!("{page_base}/page.html"))
        .expect("pipeline failed");
    assert!(output.contains("blocked"), "{output}");
    assert!(!output.contains("LEAK"), "{output}");
    assert!(output.contains("third party frame"), "{output}");
    assert!(output.contains("frame realm"), "{output}");
}

#[test]
fn test_cross_origin_and_dynamic_iframe_src() {
    use std::io::{Read, Write};

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind frame server");
    let addr = listener.local_addr().expect("addr");
    let base = format!("http://127.0.0.1:{}", addr.port());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut buf = Vec::new();
            let mut tmp = [0u8; 1024];
            loop {
                let n = stream.read(&mut tmp).unwrap_or(0);
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&tmp[..n]);
                if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            let request = String::from_utf8_lossy(&buf);
            let body = if request.starts_with("GET /frame.html") {
                "<!doctype html><html><body><p>Frame text</p></body></html>"
            } else {
                "<!doctype html><html><body>\
                 <iframe id=\"static\" src=\"/frame.html\"></iframe>\
                 <iframe id=\"dynamic\"></iframe>\
                 <script>document.getElementById('dynamic').src = '/frame.html';</script>\
                 </body></html>"
            };
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    let output =
        noc_spike::run_pipeline_from_url(&format!("{base}/page.html")).expect("pipeline failed");
    assert_eq!(
        output.matches("Frame text").count(),
        2,
        "both static and dynamic iframes should render: {output}"
    );
}

#[test]
fn test_file_reader_blob_slice_base64_and_dom_exception() {
    let html = r#"<!DOCTYPE html><html><body><script>
      var blob = new Blob(['hello '], { type: 'text/plain' });
      var extra = new Blob(['world']);
      var joined = new Blob([blob, extra], { type: 'text/plain' });
      var slice = joined.slice(0, 5);
      var reader = new FileReader();
      reader.onload = function () {
        var err = new DOMException('oops', 'AbortError');
        var errOk = err instanceof DOMException && err.name === 'AbortError'
          && err.code === 20 && err.message === 'oops';
        document.body.innerText = [
          reader.result, reader.readyState, slice.size, btoa('hi'), atob('aGk='),
          errOk, typeof FileReader.prototype.readAsDataURL
        ].join('|');
      };
      reader.readAsText(slice);
    </script></body></html>"#;
    let output = noc_spike::run_pipeline(html).expect("pipeline failed");
    assert_eq!(output, "hello|2|5|aGk=|hi|true|function");
}

#[test]
fn test_audio_context_and_periodic_wave_compat() {
    let html = r#"<!DOCTYPE html><html><body><script>
      const ctx = new AudioContext({ sampleRate: 48000 });
      const osc = ctx.createOscillator();
      osc.frequency.setValueAtTime(220, 0);
      const gain = ctx.createGain();
      gain.gain.value = 0.5;
      const analyser = ctx.createAnalyser();
      const data = new Uint8Array(32);
      analyser.getByteFrequencyData(data);
      const buffer = ctx.createBuffer(2, 128, 48000);
      const result = [
        ctx.state, ctx.sampleRate, osc.frequency.value, gain.gain.value,
        data[0], buffer.numberOfChannels, buffer.length,
        typeof ctx.resume, typeof ctx.decodeAudioData, typeof PeriodicWave
      ].join('|');
      ctx.close().then(function () {
        document.body.innerText = result + '|' + ctx.state;
      });
    </script></body></html>"#;
    let output = noc_spike::run_pipeline(html).expect("pipeline failed");
    assert_eq!(
        output,
        "running|48000|220|0.5|0|2|128|function|function|function|closed"
    );
}

#[test]
fn test_formdata_population_and_fetch_multipart_encoding() {
    use std::io::{Read, Write};

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind formdata server");
    let addr = listener.local_addr().expect("addr");
    let base = format!("http://127.0.0.1:{}", addr.port());
    let html = r#"<!DOCTYPE html><html><body><script>
      var form = document.createElement('form');
      form.innerHTML = '<input name="title" value="Hello">'
        + '<select name="s"><option value="a">A</option>'
        + '<option value="b" selected>B</option></select>';
      var fd = new FormData(form);
      fd.set('title', 'Changed');
      var api = [fd.get('title'), fd.get('s'), fd.has('title'), fd.getAll('title').length].join(',');
      fetch('/api', { method: 'POST', body: fd }).then(function (r) {
        return r.text();
      }).then(function (text) {
        document.body.innerText = api + '|' + text;
      });
    </script></body></html>"#;
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut buf = Vec::new();
            let mut tmp = [0u8; 4096];
            let header_end = loop {
                let n = stream.read(&mut tmp).unwrap_or(0);
                if n == 0 {
                    break 0;
                }
                buf.extend_from_slice(&tmp[..n]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos + 4;
                }
            };
            let headers = String::from_utf8_lossy(&buf[..header_end]).to_string();
            if headers.starts_with("GET /page.html") {
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    html.len(),
                    html
                );
                let _ = stream.write_all(response.as_bytes());
                continue;
            }
            let lower = headers.to_lowercase();
            let length = lower
                .lines()
                .find_map(|line| line.strip_prefix("content-length:"))
                .and_then(|value| value.trim().parse::<usize>().ok())
                .unwrap_or(0);
            while buf.len().saturating_sub(header_end) < length {
                let n = stream.read(&mut tmp).unwrap_or(0);
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&tmp[..n]);
            }
            let body = String::from_utf8_lossy(&buf[header_end..]);
            let ok = lower.contains("content-type: multipart/form-data; boundary=")
                && body.contains("name=\"title\"\r\n\r\nChanged")
                && body.contains("name=\"s\"\r\n\r\nb");
            let reply = if ok { "ok" } else { "bad" };
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                reply.len(),
                reply
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    let output =
        noc_spike::run_pipeline_from_url(&format!("{base}/page.html")).expect("pipeline failed");
    assert_eq!(output, "Changed,b,true,1|ok");
}

#[test]
fn test_fetch_cookie_jar_persists_set_cookie() {
    use std::io::Write;

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind cookie server");
    let addr = listener.local_addr().expect("local_addr");
    let base = format!("http://127.0.0.1:{}", addr.port());
    let html = r#"<!DOCTYPE html><html><body><script>
  fetch('/set')
    .then(function () { return fetch('/check'); })
    .then(function (r) { return r.text(); })
    .then(function (text) { document.body.innerText = text; });
</script></body></html>"#
        .to_string();
    let html_for_thread = html.clone();

    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let request = read_http_headers(&mut stream);
            let path = request
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("/")
                .to_string();
            if path == "/page.html" {
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    html_for_thread.len(),
                    html_for_thread
                );
                let _ = stream.write_all(response.as_bytes());
            } else if path == "/set" {
                let response = "HTTP/1.1 200 OK\r\nSet-Cookie: noc_test_cookie=abc123; Path=/\r\nContent-Length: 3\r\nConnection: close\r\n\r\nset";
                let _ = stream.write_all(response.as_bytes());
            } else {
                let has_cookie = request.to_lowercase().contains("noc_test_cookie=abc123");
                let body = if has_cookie {
                    "cookie=yes"
                } else {
                    "cookie=no"
                };
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(response.as_bytes());
            }
        }
    });

    let output =
        noc_spike::run_pipeline_from_url(&format!("{base}/page.html")).expect("pipeline failed");
    assert_eq!(output, "cookie=yes");
}

#[test]
fn test_window_environment_compatibility_surface() {
    let html = r#"<!DOCTYPE html><html><body><script>
  document.body.innerText = [
    innerWidth, innerHeight, devicePixelRatio, screen.width,
    matchMedia('(min-width: 1000px)').matches,
    matchMedia('(min-width: 2000px)').matches,
    matchMedia('(prefers-color-scheme: dark)').matches,
    typeof queueMicrotask, typeof requestIdleCallback,
    getComputedStyle(document.body).display,
    getComputedStyle(document.body).getPropertyValue('display'),
    getComputedStyle(document.body).getPropertyValue('--nope'),
    navigator.languages.length, navigator.hardwareConcurrency,
    document.visibilityState, document.hidden, document.hasFocus(),
    document.fonts.status, typeof structuredClone
  ].join('|');
</script></body></html>"#;
    let output = noc_spike::run_pipeline(html).expect("pipeline failed");
    assert_eq!(
        output,
        "1200|800|1|1200|true|false|false|function|function|block|block||2|4|visible|false|true|loaded|function"
    );
}

#[test]
fn test_local_storage_persists_across_page_loads() {
    use std::io::{Read, Write};

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind storage server");
    let addr = listener.local_addr().expect("local_addr");
    let base = format!("http://127.0.0.1:{}", addr.port());
    let a_html = r#"<!DOCTYPE html><html><body><script>
  localStorage.setItem('noc_persist_key', 'value123');
  document.body.innerText = 'set';
</script></body></html>"#
        .to_string();
    let b_html = r#"<!DOCTYPE html><html><body><script>
  document.body.innerText = 'stored=' + localStorage.getItem('noc_persist_key');
</script></body></html>"#
        .to_string();

    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            let request = String::from_utf8_lossy(&buf[..n]);
            let path = request
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("/");
            let body = if path == "/a.html" {
                a_html.as_str()
            } else {
                b_html.as_str()
            };
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });

    let first = noc_spike::run_pipeline_from_url(&format!("{base}/a.html")).expect("page A");
    assert_eq!(first, "set");
    let second = noc_spike::run_pipeline_from_url(&format!("{base}/b.html")).expect("page B");
    assert_eq!(second, "stored=value123");
}

#[test]
fn test_document_cookie_write_reaches_fetch_cookie_jar() {
    use std::io::Write;

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind js cookie server");
    let addr = listener.local_addr().expect("local_addr");
    let base = format!("http://localhost:{}", addr.port());
    let html = r#"<!DOCTYPE html><html><body><script>
  document.cookie = 'js_cookie=yes; path=/';
  fetch('/check').then(function (r) { return r.text(); })
    .then(function (text) { document.body.innerText = text; });
</script></body></html>"#
        .to_string();
    let html_for_thread = html.clone();

    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let request = read_http_headers(&mut stream);
            let path = request
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("/");
            if path == "/page.html" {
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    html_for_thread.len(),
                    html_for_thread
                );
                let _ = stream.write_all(response.as_bytes());
            } else {
                let body = if request.to_lowercase().contains("cookie: js_cookie=yes") {
                    "js-cookie=yes"
                } else {
                    "js-cookie=no"
                };
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(response.as_bytes());
            }
        }
    });

    let output = noc_spike::run_pipeline_from_url(&format!("{base}/page.html")).expect("pipeline");
    assert_eq!(output, "js-cookie=yes");
}

#[test]
fn test_module_top_level_await_does_not_deadlock() {
    let html = r#"<!DOCTYPE html><html><body><script type="module">
  await new Promise(function (resolve) { setTimeout(resolve, 20); });
  document.body.innerText = 'tla-done';
</script></body></html>"#;
    let output = noc_spike::run_pipeline(html).expect("pipeline failed");
    assert_eq!(output, "tla-done");
}

#[test]
fn test_never_resolving_top_level_await_teardown() {
    let html = r#"<!DOCTYPE html><html><body><script type="module">
  await new Promise(function () {});
</script></body></html>"#;
    let output = noc_spike::run_pipeline(html).expect("pipeline failed");
    assert_eq!(output, "");
}

#[test]
fn test_page_load_waits_for_top_level_await_module() {
    let html = r#"<html><body><script>
  window.__order = [];
  window.addEventListener('load', function () {
    document.body.innerText = 'order:' + window.__order.join(',');
  });
</script><script type="module">
  window.__order.push('module-start');
  await new Promise(function (resolve) { setTimeout(resolve, 25); });
  window.__order.push('module-done');
</script></body></html>"#;
    let output = run_pipeline(html).expect("pipeline failed");
    // `load` must not fire until the async module settled.
    assert_eq!(output, "order:module-start,module-done");
}

#[test]
fn test_rejected_module_does_not_block_page_load() {
    let html = r#"<html><body><script>
  window.addEventListener('load', function () {
    document.body.innerText = 'loaded errors:' + __noc_errors__.length;
  });
</script><script type="module">
  await Promise.resolve();
  throw new Error('module-boom');
</script></body></html>"#;
    let output = run_pipeline(html).expect("pipeline failed");
    assert_eq!(output, "loaded errors:1");
}

#[test]
fn test_never_resolving_module_reaches_load_after_deadline() {
    let started = std::time::Instant::now();
    let html = r#"<html><body><script>
  window.addEventListener('load', function () {
    document.body.innerText = 'loaded after deadline';
  });
</script><script type="module">
  await new Promise(function () {});
</script></body></html>"#;
    let output = run_pipeline(html).expect("pipeline failed");
    assert_eq!(output, "loaded after deadline");
    assert!(
        started.elapsed() >= std::time::Duration::from_millis(900),
        "module deadline was not honored"
    );
    assert!(
        started.elapsed() < std::time::Duration::from_secs(5),
        "module deadline took too long"
    );
}

#[test]
fn test_interactive_ready_waits_for_async_module() {
    use noc_spike::{run_interactive_page, InteractiveDriver};
    use rquickjs::Ctx;

    struct ModuleDriver {
        pending_at_ready: i32,
        order: String,
        load_fired: bool,
    }

    impl InteractiveDriver for ModuleDriver {
        fn on_ready(
            &mut self,
            ctx: &Ctx<'_>,
            _navigation: &std::rc::Rc<std::cell::RefCell<Option<String>>>,
            _pump: &mut dyn FnMut() -> anyhow::Result<()>,
        ) -> anyhow::Result<()> {
            self.pending_at_ready = ctx.eval("__noc_pending_module_count__()")?;
            self.order = ctx.eval("window.__order.join(',')")?;
            self.load_fired = ctx.eval("!!window.__load_fired__")?;
            Ok(())
        }
    }

    let html = r#"<html><body><script>
  window.__order = [];
  window.addEventListener('load', function () {
    window.__load_fired__ = true;
    window.__order.push('load');
  });
</script><script type="module">
  window.__order.push('module-start');
  await new Promise(function (resolve) { setTimeout(resolve, 30); });
  window.__order.push('module-done');
</script></body></html>"#;
    let (pending, order, load_fired) = std::thread::Builder::new()
        .stack_size(noc_spike::PIPELINE_THREAD_STACK_SIZE)
        .spawn(move || {
            let mut driver = ModuleDriver {
                pending_at_ready: -1,
                order: String::new(),
                load_fired: false,
            };
            let nav = run_interactive_page(html, "https://example.test/", &mut driver, "")
                .expect("interactive page");
            assert!(nav.is_none());
            (driver.pending_at_ready, driver.order, driver.load_fired)
        })
        .expect("spawn pipeline thread")
        .join()
        .expect("pipeline thread");

    assert_eq!(pending, 0, "on_ready must see settled module promises");
    assert_eq!(order, "module-start,module-done,load");
    assert!(load_fired, "load must fire before interactive readiness");
}

#[test]
fn test_cookie_model_matches_browser_visibility_rules() {
    use std::io::Write;

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind cookie model server");
    let addr = listener.local_addr().expect("local_addr");
    let base = format!("http://127.0.0.1:{}", addr.port());
    let page_html = r#"<!DOCTYPE html><html><body><script>
  document.cookie = 'noc_test_del=1; path=/';
  var hadDelete = document.cookie.indexOf('noc_test_del=1') >= 0;
  document.cookie = 'noc_test_del=; path=/; max-age=0';
  var deleted = document.cookie.indexOf('noc_test_del=') < 0;
  var js = document.cookie;
  fetch('/echo').then(function (r) { return r.text(); }).then(function (http) {
    document.body.innerText = 'js=' + js + '\nhttp=' + http
      + '\nhadDelete=' + hadDelete + ' deleted=' + deleted;
  });
</script></body></html>"#;

    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let request = read_http_headers(&mut stream);
            let path = request
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("/")
                .to_string();

            if path == "/echo" {
                let sent = request
                    .lines()
                    .find_map(|line| {
                        line.strip_prefix("cookie: ")
                            .or_else(|| line.strip_prefix("Cookie: "))
                    })
                    .unwrap_or("");
                let body = sent.to_string();
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(response.as_bytes());
                continue;
            }

            if path == "/redirect" {
                let response = "HTTP/1.1 302 Found\r\nSet-Cookie: noc_test_redirect=1; Path=/\r\nLocation: /page.html\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                let _ = stream.write_all(response.as_bytes());
                continue;
            }

            let response = format!(
                "HTTP/1.1 200 OK\r\n\
                 Content-Type: text/html\r\n\
                 Set-Cookie: noc_test_plain=server; Path=/\r\n\
                 Set-Cookie: noc_test_secret=hidden; Path=/; HttpOnly\r\n\
                 Set-Cookie: noc_test_scoped=sub; Path=/sub\r\n\
                 Set-Cookie: noc_test_secure=yes; Path=/; Secure\r\n\
                 Set-Cookie: noc_test_samesite=strict; Path=/; SameSite=Strict\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{}",
                page_html.len(),
                page_html
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });

    let output =
        noc_spike::run_pipeline_from_url(&format!("{base}/page.html")).expect("root page pipeline");
    let js_line = output
        .lines()
        .find(|line| line.starts_with("js="))
        .unwrap_or("");
    // Non-HttpOnly server cookies are visible to scripts.
    assert!(js_line.contains("noc_test_plain=server"), "{output}");
    assert!(js_line.contains("noc_test_samesite=strict"), "{output}");
    // HttpOnly cookies remain hidden from document.cookie.
    assert!(!js_line.contains("noc_test_secret=hidden"), "{output}");
    // Path scoping is enforced.
    assert!(!js_line.contains("noc_test_scoped=sub"), "{output}");
    // Loopback is a secure context (like localhost in browsers), so Secure
    // cookies are visible and sent here. Public-host Secure behavior is covered
    // by the `cookie_tests` unit test in src/lib.rs.
    assert!(js_line.contains("noc_test_secure=yes"), "{output}");
    // HTTP still sends HttpOnly cookies.
    let http_line = output
        .lines()
        .find(|line| line.starts_with("http="))
        .unwrap_or("");
    assert!(http_line.contains("noc_test_secret=hidden"), "{output}");
    assert!(http_line.contains("noc_test_secure=yes"), "{output}");
    // Deletion through max-age=0 is reflected in document.cookie.
    assert!(output.contains("hadDelete=true deleted=true"), "{output}");

    // Path=/sub cookies only appear at /sub URLs.
    let sub = noc_spike::run_pipeline_from_url(&format!("{base}/sub/page.html"))
        .expect("sub page pipeline");
    let sub_js = sub
        .lines()
        .find(|line| line.starts_with("js="))
        .unwrap_or("");
    assert!(sub_js.contains("noc_test_plain=server"), "{sub}");
    assert!(sub_js.contains("noc_test_scoped=sub"), "{sub}");
    assert!(!sub_js.contains("noc_test_secret=hidden"), "{sub}");
    assert!(sub_js.contains("noc_test_secure=yes"), "{sub}");

    // Cookies set on an intermediate redirect response are kept.
    let redirected = noc_spike::run_pipeline_from_url(&format!("{base}/redirect"))
        .expect("redirect page pipeline");
    assert!(redirected.contains("noc_test_redirect=1"), "{redirected}");
}

#[test]
fn test_native_post_form_submission_end_to_end() {
    use noc_spike::interactive::{Command, UiEvent};
    use std::io::{Read, Write};
    use std::sync::{Arc, Mutex};

    fn read_http_request(stream: &mut std::net::TcpStream) -> (String, Vec<u8>) {
        let mut data = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            let n = stream.read(&mut buf).unwrap_or(0);
            if n == 0 {
                break;
            }
            data.extend_from_slice(&buf[..n]);
            if data.windows(4).any(|w| w == b"\r\n\r\n") {
                break;
            }
        }
        let header_end = data
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .unwrap_or(data.len());
        let headers = String::from_utf8_lossy(&data[..header_end]).to_string();
        let content_length = headers
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().ok())
                    .flatten()
            })
            .unwrap_or(0);
        let mut body = data.get(header_end + 4..).unwrap_or(&[]).to_vec();
        while body.len() < content_length {
            let n = stream.read(&mut buf).unwrap_or(0);
            if n == 0 {
                break;
            }
            body.extend_from_slice(&buf[..n]);
        }
        (headers, body)
    }

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind form server");
    let addr = listener.local_addr().expect("local_addr");
    let base = format!("http://127.0.0.1:{}", addr.port());
    let log = Arc::new(Mutex::new(Vec::<String>::new()));
    let log_for_thread = Arc::clone(&log);

    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let (headers, body) = read_http_request(&mut stream);
            let path = headers
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("/")
                .to_string();
            let method = headers
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().next())
                .unwrap_or("GET")
                .to_string();
            let content_type = headers
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-type")
                        .then(|| value.trim().to_string())
                })
                .unwrap_or_default();
            log_for_thread.lock().unwrap().push(format!(
                "{}|{}|{}|{}",
                path,
                method,
                content_type,
                String::from_utf8_lossy(&body)
            ));

            let form_page = |action: &str, marker: &str| {
                format!(
                    "<!DOCTYPE html><html><body><p>{marker}</p>\
                     <form action=\"{action}\" method=\"post\">\
                     <input name=\"title\" value=\"Hello World\">\
                     <input type=\"checkbox\" name=\"done\" checked>\
                     <button type=\"submit\">Save</button>\
                     </form></body></html>"
                )
            };

            let (status, extra_headers, body) = match path.as_str() {
                "/form-post" => ("200 OK", String::new(), form_page("/submit", "FORM_POST")),
                "/form-redirect" => (
                    "200 OK",
                    String::new(),
                    form_page("/submit-redirect", "FORM_REDIRECT"),
                ),
                "/form-error" => (
                    "200 OK",
                    String::new(),
                    form_page("/submit-error", "FORM_ERROR"),
                ),
                "/submit" => (
                    "200 OK",
                    String::new(),
                    format!(
                        "<div>POST_OK ctype={} body={}</div>",
                        content_type,
                        String::from_utf8_lossy(&body)
                    ),
                ),
                "/submit-redirect" => (
                    "303 See Other",
                    "Location: /after-redirect\r\n".to_string(),
                    String::new(),
                ),
                "/after-redirect" => (
                    "200 OK",
                    String::new(),
                    "<div>AFTER_REDIRECT</div>".to_string(),
                ),
                "/submit-error" => (
                    "500 Internal Server Error",
                    String::new(),
                    "<div>SERVER_ERROR_BODY</div>".to_string(),
                ),
                _ => ("404 Not Found", String::new(), "missing".to_string()),
            };
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\n{extra_headers}Content-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });

    fn run_form_session(base: &str, path: &str, marker: &str, expected: &str) -> String {
        let (cmd_tx, cmd_rx) = std::sync::mpsc::channel();
        let (evt_tx, evt_rx) = std::sync::mpsc::channel();
        let url = format!("{base}{path}");
        let handle = std::thread::Builder::new()
            .name("post-form-session".to_string())
            .stack_size(noc_spike::PIPELINE_THREAD_STACK_SIZE)
            .spawn(move || noc_spike::interactive::run_session(url, cmd_rx, evt_tx))
            .expect("spawn session thread");

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut submitted = false;
        let text = loop {
            match evt_rx.recv_timeout(std::time::Duration::from_millis(250)) {
                Ok(UiEvent::Loaded { snapshot, .. }) | Ok(UiEvent::Updated { snapshot, .. }) => {
                    if !submitted && snapshot.text.contains(marker) {
                        let button = snapshot
                            .elements
                            .iter()
                            .find(|element| element.tag == "button")
                            .expect("submit button");
                        cmd_tx.send(Command::Click(button.index)).expect("click");
                        submitted = true;
                    } else if submitted && snapshot.text.contains(expected) {
                        break snapshot.text;
                    }
                }
                Ok(UiEvent::Error(message)) => panic!("session error: {message}"),
                Ok(_) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                    if std::time::Instant::now() >= deadline =>
                {
                    panic!("timed out waiting for {expected}")
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    panic!("session ended before {expected}")
                }
            }
        };
        let _ = cmd_tx.send(Command::Quit);
        let _ = handle.join();
        text
    }

    let success = run_form_session(&base, "/form-post", "FORM_POST", "POST_OK");
    assert!(success.contains("POST_OK"), "{success}");
    assert!(
        success.contains("ctype=application/x-www-form-urlencoded"),
        "{success}"
    );
    assert!(success.contains("title=Hello+World"), "{success}");
    assert!(success.contains("done=on"), "{success}");

    let redirected = run_form_session(&base, "/form-redirect", "FORM_REDIRECT", "AFTER_REDIRECT");
    assert!(redirected.contains("AFTER_REDIRECT"), "{redirected}");

    let errored = run_form_session(&base, "/form-error", "FORM_ERROR", "SERVER_ERROR_BODY");
    assert!(errored.contains("SERVER_ERROR_BODY"), "{errored}");

    let log = log.lock().unwrap();
    assert!(
        log.iter()
            .any(|entry| entry.starts_with("/submit|POST|application/x-www-form-urlencoded|")),
        "no urlencoded POST observed: {log:?}"
    );
    assert!(
        log.iter()
            .any(|entry| entry.starts_with("/submit-redirect|POST|")),
        "no redirect POST observed: {log:?}"
    );
    assert!(
        log.iter()
            .any(|entry| entry.starts_with("/submit-error|POST|")),
        "no error POST observed: {log:?}"
    );
    assert!(
        log.iter()
            .any(|entry| entry.starts_with("/after-redirect|GET|")),
        "redirect target was not fetched with GET: {log:?}"
    );
}

#[test]
fn test_local_storage_quota_throws_quota_exceeded() {
    use std::io::{Read, Write};

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind quota server");
    let addr = listener.local_addr().expect("local_addr");
    let base = format!("http://127.0.0.1:{}", addr.port());
    let html = r#"<!DOCTYPE html><html><body><script>
  var name = 'none';
  try {
    localStorage.setItem('noc_quota_big', 'x'.repeat(2 * 1024 * 1024));
  } catch (e) {
    name = e.name;
  }
  document.body.innerText = 'threw=' + name
    + ' stored=' + String(localStorage.getItem('noc_quota_big'));
</script></body></html>"#;
    let html_for_thread = html.to_string();

    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                html_for_thread.len(),
                html_for_thread
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });

    let output = noc_spike::run_pipeline_from_url(&format!("{base}/page.html"))
        .expect("quota page pipeline");
    assert_eq!(output, "threw=QuotaExceededError stored=null");
}

#[test]
fn test_local_storage_is_scoped_by_origin() {
    use std::io::{Read, Write};

    fn serve(html: &'static str) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind origin server");
        let addr = listener.local_addr().expect("local_addr");
        std::thread::spawn(move || {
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
        format!("http://127.0.0.1:{}/page.html", addr.port())
    }

    let first = serve(
        "<!DOCTYPE html><html><body><script>localStorage.setItem('noc_origin_key', 'from-a'); document.body.innerText = 'set-a';</script></body></html>",
    );
    let second = serve(
        "<!DOCTYPE html><html><body><script>document.body.innerText = 'b=' + String(localStorage.getItem('noc_origin_key'));</script></body></html>",
    );

    assert_eq!(
        noc_spike::run_pipeline_from_url(&first).expect("first origin"),
        "set-a"
    );
    assert_eq!(
        noc_spike::run_pipeline_from_url(&second).expect("second origin"),
        "b=null"
    );
}

#[test]
fn test_fetch_cors_abort_scheme_and_redirects() {
    use std::io::{Read, Write};
    use std::sync::{Arc, Mutex};

    fn read_request(stream: &mut std::net::TcpStream) -> (String, Vec<u8>) {
        let mut data = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            let n = stream.read(&mut buf).unwrap_or(0);
            if n == 0 {
                break;
            }
            data.extend_from_slice(&buf[..n]);
            if data.windows(4).any(|w| w == b"\r\n\r\n") {
                break;
            }
        }
        let header_end = data
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .unwrap_or(data.len());
        let headers = String::from_utf8_lossy(&data[..header_end]).to_string();
        let length = headers
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().ok())
                    .flatten()
            })
            .unwrap_or(0);
        let mut body = data.get(header_end + 4..).unwrap_or(&[]).to_vec();
        while body.len() < length {
            let n = stream.read(&mut buf).unwrap_or(0);
            if n == 0 {
                break;
            }
            body.extend_from_slice(&buf[..n]);
        }
        (headers, body)
    }

    let api = std::net::TcpListener::bind("127.0.0.1:0").expect("bind cors api");
    let api_addr = api.local_addr().expect("api addr");
    let api_base = format!("http://127.0.0.1:{}", api_addr.port());
    let api_base_for_thread = api_base.clone();
    let seen_preflight = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen_for_thread = Arc::clone(&seen_preflight);

    std::thread::spawn(move || {
        for stream in api.incoming() {
            let Ok(mut stream) = stream else { continue };
            let (headers, body) = read_request(&mut stream);
            let first = headers.lines().next().unwrap_or("");
            let method = first.split_whitespace().next().unwrap_or("GET").to_string();
            let path = first.split_whitespace().nth(1).unwrap_or("/").to_string();
            let origin = headers
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("origin")
                        .then(|| value.trim().to_string())
                })
                .unwrap_or_default();
            let cookie = headers
                .lines()
                .any(|line| line.to_ascii_lowercase().contains("noc_cors_cookie=1"));
            let acao = format!("Access-Control-Allow-Origin: {origin}\r\n");
            let (status, extra, body) = match (method.as_str(), path.as_str()) {
                ("OPTIONS", "/preflight") => {
                    seen_for_thread
                        .lock()
                        .unwrap()
                        .push("preflight".to_string());
                    ("204 No Content", format!("{acao}Access-Control-Allow-Methods: POST\r\nAccess-Control-Allow-Headers: content-type\r\n"), String::new())
                }
                ("POST", "/preflight") => ("200 OK", acao.clone(), "pre-ok".to_string()),
                ("OPTIONS", "/preflight-bad") => {
                    seen_for_thread
                        .lock()
                        .unwrap()
                        .push("preflight-bad".to_string());
                    ("204 No Content", format!("{acao}Access-Control-Allow-Methods: GET\r\nAccess-Control-Allow-Headers: content-type\r\n"), String::new())
                }
                ("GET", "/cors-ok") => ("200 OK", acao.clone(), "ok".to_string()),
                ("GET", "/cors-bad") => ("200 OK", String::new(), "bad".to_string()),
                ("GET", "/echo-cookie") => (
                    "200 OK",
                    format!("{acao}Access-Control-Allow-Credentials: true\r\n"),
                    format!("cookie={}", if cookie { "yes" } else { "no" }),
                ),
                ("GET", "/echo-cookie-nocred") => (
                    "200 OK",
                    acao.clone(),
                    format!("cookie={}", if cookie { "yes" } else { "no" }),
                ),
                ("GET", "/echo-cookie-raw") => {
                    let raw = headers
                        .lines()
                        .find_map(|line| {
                            let (name, value) = line.split_once(':')?;
                            name.eq_ignore_ascii_case("cookie")
                                .then(|| value.trim().to_string())
                        })
                        .unwrap_or_default();
                    (
                        "200 OK",
                        format!("{acao}Access-Control-Allow-Credentials: true\r\n"),
                        format!("cookies={raw}"),
                    )
                }
                ("GET", "/slow") => {
                    std::thread::sleep(std::time::Duration::from_millis(400));
                    ("200 OK", acao.clone(), "slow".to_string())
                }
                ("GET", "/loop") => (
                    "302 Found",
                    format!("{acao}Location: /loop\r\n"),
                    String::new(),
                ),
                ("POST", "/redirect307") => (
                    "307 Temporary Redirect",
                    format!("{acao}Location: {api_base_for_thread}/method\r\n"),
                    String::new(),
                ),
                ("POST", "/redirect-303") => (
                    "303 See Other",
                    format!("{acao}Location: {api_base_for_thread}/method\r\n"),
                    String::new(),
                ),
                ("GET", "/redirect-bad") => (
                    "302 Found",
                    "Location: /cors-bad\r\n".to_string(),
                    String::new(),
                ),
                ("GET", "/redirect-good") => (
                    "302 Found",
                    format!("{acao}Location: /cors-ok\r\n"),
                    String::new(),
                ),
                ("POST", "/method") | ("GET", "/method") => {
                    let ctype = headers
                        .lines()
                        .find_map(|line| {
                            let (name, value) = line.split_once(':')?;
                            name.eq_ignore_ascii_case("content-type")
                                .then(|| value.trim().to_string())
                        })
                        .unwrap_or_default();
                    (
                        "200 OK",
                        acao.clone(),
                        format!(
                            "method={} body={} ct={}",
                            method,
                            String::from_utf8_lossy(&body),
                            ctype
                        ),
                    )
                }
                _ => ("404 Not Found", String::new(), "missing".to_string()),
            };
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: text/plain\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(), body
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });

    let web = std::net::TcpListener::bind("127.0.0.1:0").expect("bind cors web");
    let web_addr = web.local_addr().expect("web addr");
    let web_base = format!("http://127.0.0.1:{}", web_addr.port());
    let html = format!(
        r#"<!DOCTYPE html><html><body><script>
async function run() {{
  var out = [];
  document.cookie = 'noc_cors_cookie=1; path=/';
  document.cookie = 'noc_ss_strict=1; path=/; SameSite=Strict';
  document.cookie = 'noc_ss_lax=1; path=/; SameSite=Lax';
  document.cookie = 'noc_ss_none=1; path=/; SameSite=None; Secure';
  try {{ out.push('ok:' + await (await fetch('{api_base}/cors-ok')).text()); }}
  catch (e) {{ out.push('ok-err:' + e.name); }}
  try {{ await fetch('{api_base}/cors-bad'); out.push('bad:resolved'); }}
  catch (e) {{ out.push('bad:' + e.name); }}
  try {{
    var r = await fetch('{api_base}/preflight', {{ method: 'POST', headers: {{ 'content-type': 'application/json' }}, body: '{{"a":1}}' }});
    out.push('pre:' + await r.text());
  }} catch (e) {{ out.push('pre-err:' + e.name + ':' + e.message); }}
  try {{ await fetch('{api_base}/preflight-bad', {{ method: 'POST', headers: {{ 'content-type': 'application/json' }}, body: '{{}}' }}); out.push('prebad:resolved'); }}
  catch (e) {{ out.push('prebad:' + e.name + ':' + e.message); }}
  try {{ out.push('cookiedefault:' + await (await fetch('{api_base}/echo-cookie')).text()); }}
  catch (e) {{ out.push('cookiedefault-err:' + e.name); }}
  try {{ out.push('cookieinclude:' + await (await fetch('{api_base}/echo-cookie', {{ credentials: 'include' }})).text()); }}
  catch (e) {{ out.push('cookieinclude-err:' + e.name); }}
  try {{ out.push('samesite:' + await (await fetch('{api_base}/echo-cookie-raw', {{ credentials: 'include' }})).text()); }}
  catch (e) {{ out.push('samesite-err:' + e.name); }}
  try {{ await fetch('{api_base}/echo-cookie-nocred', {{ credentials: 'include' }}); out.push('nocred:resolved'); }}
  catch (e) {{ out.push('nocred:' + e.name); }}
  var controller = new AbortController();
  setTimeout(function () {{ controller.abort(); }}, 30);
  try {{ await fetch('{api_base}/slow', {{ signal: controller.signal }}); out.push('abort:resolved'); }}
  catch (e) {{ out.push('abort:' + e.name); }}
  try {{ await fetch('{api_base}/loop'); out.push('loop:resolved'); }}
  catch (e) {{ out.push('loop:error'); }}
  try {{
    var r307 = await fetch('{api_base}/redirect307', {{ method: 'POST', headers: {{ 'content-type': 'text/plain' }}, body: 'payload' }});
    out.push('r307:' + await r307.text() + ' redir=' + r307.redirected);
  }} catch (e) {{ out.push('r307-err:' + e.name + ':' + e.message); }}
  try {{
    var r303 = await fetch('{api_base}/redirect-303', {{ method: 'POST', headers: {{ 'content-type': 'text/plain' }}, body: 'payload' }});
    out.push('r303:' + await r303.text() + ' redir=' + r303.redirected);
  }} catch (e) {{ out.push('r303-err:' + e.name + ':' + e.message); }}
  try {{ await fetch('{api_base}/redirect-bad'); out.push('redirbad:resolved'); }}
  catch (e) {{ out.push('redirbad:' + e.name); }}
  try {{
    var good = await fetch('{api_base}/redirect-good');
    out.push('redirgood:' + await good.text() + ' redir=' + good.redirected);
  }} catch (e) {{ out.push('redirgood-err:' + e.name); }}
  try {{ await fetch('file:///C:/Windows/win.ini'); out.push('file:resolved'); }}
  catch (e) {{ out.push('file:' + e.name); }}
  document.body.innerText = out.join('|');
}}
run();
</script></body></html>"#
    );
    let html_for_thread = html.clone();
    std::thread::spawn(move || {
        for stream in web.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                html_for_thread.len(), html_for_thread
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });

    let output = noc_spike::run_pipeline_from_url(&format!("{web_base}/page.html"))
        .expect("cors page pipeline");
    assert!(output.contains("ok:ok"), "{output}");
    assert!(output.contains("bad:TypeError"), "{output}");
    assert!(output.contains("pre:pre-ok"), "{output}");
    assert!(output.contains("prebad:TypeError"), "{output}");
    assert!(output.contains("cookiedefault:cookie=no"), "{output}");
    assert!(output.contains("cookieinclude:cookie=yes"), "{output}");
    assert!(output.contains("samesite:cookies="), "{output}");
    assert!(output.contains("noc_ss_none=1"), "{output}");
    assert!(!output.contains("noc_ss_strict=1"), "{output}");
    assert!(!output.contains("noc_ss_lax=1"), "{output}");
    assert!(output.contains("nocred:TypeError"), "{output}");
    assert!(output.contains("abort:AbortError"), "{output}");
    assert!(output.contains("loop:error"), "{output}");
    assert!(
        output.contains("r307:method=POST body=payload ct=text/plain redir=true"),
        "{output}"
    );
    assert!(
        output.contains("r303:method=GET body= ct= redir=true"),
        "{output}"
    );
    assert!(output.contains("redirbad:TypeError"), "{output}");
    assert!(output.contains("redirgood:ok redir=true"), "{output}");
    assert!(output.contains("file:TypeError"), "{output}");
    let preflight = seen_preflight.lock().unwrap();
    assert!(preflight.iter().any(|item| item == "preflight"));
    assert!(preflight.iter().any(|item| item == "preflight-bad"));
}

#[test]
fn test_websocket_connect_message_and_close() {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind ws server");
    let addr = listener.local_addr().expect("ws addr");

    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("ws runtime");
        rt.block_on(async move {
            let (stream, _) = tokio::net::TcpListener::from_std(listener)
                .expect("tokio listener")
                .accept()
                .await
                .expect("ws accept");
            let mut ws = tokio_tungstenite::accept_async(stream)
                .await
                .expect("ws handshake");
            if let Some(Ok(Message::Text(text))) = ws.next().await {
                assert_eq!(text.as_str(), "ping");
                ws.send(Message::Text("pong".into()))
                    .await
                    .expect("ws reply");
            }
            let _ = ws.next().await; // close
        });
    });

    let html = format!(
        r#"<html><body><div id="out"></div><script>
  var out = document.getElementById('out');
  var ws = new WebSocket('ws://127.0.0.1:{}');
  ws.onopen = function () {{ out.innerText = 'open'; ws.send('ping'); }};
  ws.onmessage = function (event) {{ out.innerText = 'ws:' + event.data; ws.close(); }};
  ws.onerror = function () {{ out.innerText = 'ws-error'; }};
  setTimeout(function () {{ if (out.innerText === '') out.innerText = 'ws-timeout'; }}, 3000);
</script></body></html>"#,
        addr.port()
    );
    let output = noc_spike::run_pipeline(&html).expect("websocket pipeline");
    assert_eq!(output, "ws:pong");
}

#[test]
fn test_custom_elements_constructor_lifecycle_and_attributes() {
    let html = r#"<html><body><div id="out"></div><script>
  customElements.define('x-counter', class extends HTMLElement {
    static get observedAttributes() { return ['label']; }
    constructor() {
      super();
      this._count = 0;
      this.setAttribute('data-ready', 'yes');
    }
    connectedCallback() { this.render(); }
    disconnectedCallback() { this.setAttribute('data-gone', 'yes'); }
    attributeChangedCallback(name, oldValue, newValue) {
      this.setAttribute('data-seen', name + ':' + newValue);
    }
    render() {
      document.getElementById('out').innerText =
        'count=' + this._count + ' label=' + this.getAttribute('label')
        + ' ready=' + this.getAttribute('data-ready');
    }
  });
  var el = document.createElement('x-counter');
  el.setAttribute('label', 'alpha');
  document.body.appendChild(el);
</script></body></html>"#;
    let output = run_pipeline(html).expect("custom elements pipeline");
    assert!(
        output.contains("count=0 label=alpha ready=yes"),
        "got: {output}"
    );

    let late = r#"<html><body><x-late></x-late><div id="out"></div><script>
  customElements.define('x-late', class extends HTMLElement {
    connectedCallback() { document.getElementById('out').innerText = 'late-connected'; }
  });
</script></body></html>"#;
    let output = run_pipeline(late).expect("late custom elements pipeline");
    assert!(output.contains("late-connected"), "got: {output}");
}

#[test]
fn test_css_selector_depth_is_and_not_and_siblings() {
    let html = r#"<html><head><style>
      .done { display: none; }
      p:is(.a, .b) { display: none; }
      p ~ span { display: none; }
      [data-k^="x"] { display: none; }
      li:nth-last-child(1) { display: none; }
    </style></head><body>
      <ul>
        <li class="done">hidden-done</li>
        <li>visible-one</li>
        <li>hidden-last</li>
      </ul>
      <p class="a">hidden-is</p>
      <span>hidden-sibling</span>
      <div data-k="xyz">hidden-attr</div>
    </body></html>"#;
    let output = noc_spike::run_pipeline_render(html).expect("css selector pipeline");
    let visible = output.trim();
    assert!(visible.contains("visible-one"), "{output}");
    assert!(!visible.contains("hidden-done"), "{output}");
    assert!(!visible.contains("hidden-last"), "{output}");
    assert!(!visible.contains("hidden-is"), "{output}");
    assert!(!visible.contains("hidden-sibling"), "{output}");
    assert!(!visible.contains("hidden-attr"), "{output}");
}

#[test]
fn test_module_prefetch_fetches_static_imports_in_parallel() {
    use std::io::{Read, Write};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind prefetch server");
    let addr = listener.local_addr().expect("prefetch addr");
    let base = format!("http://127.0.0.1:{}", addr.port());
    let counts = Arc::new(Mutex::new(HashMap::<String, usize>::new()));
    let active = Arc::new(AtomicUsize::new(0));
    let max_active = Arc::new(AtomicUsize::new(0));
    let counts_for_thread = Arc::clone(&counts);
    let active_for_thread = Arc::clone(&active);
    let max_for_thread = Arc::clone(&max_active);

    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let counts = Arc::clone(&counts_for_thread);
            let active = Arc::clone(&active_for_thread);
            let max_active = Arc::clone(&max_for_thread);
            std::thread::spawn(move || {
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = request
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("/")
                    .to_string();
                *counts.lock().unwrap().entry(path.clone()).or_insert(0) += 1;
                let current = active.fetch_add(1, Ordering::SeqCst) + 1;
                max_active.fetch_max(current, Ordering::SeqCst);
                let (content_type, body) = if path == "/page.html" {
                    (
                        "text/html",
                        "<!DOCTYPE html><html><body><script type=\"module\" src=\"/entry.js\"></script></body></html>".to_string(),
                    )
                } else if path == "/entry.js" {
                    (
                        "text/javascript",
                        "import './m0.js'; import './m1.js'; import './m2.js'; import './m3.js'; import './m4.js'; import './m5.js'; document.body.innerText = 'modules-ok';".to_string(),
                    )
                } else {
                    std::thread::sleep(std::time::Duration::from_millis(200));
                    (
                        "text/javascript",
                        format!("export const value = '{}';", path),
                    )
                };
                active.fetch_sub(1, Ordering::SeqCst);
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
            });
        }
    });

    let started = Instant::now();
    let output =
        noc_spike::run_pipeline_from_url(&format!("{base}/page.html")).expect("prefetch pipeline");
    let elapsed = started.elapsed();
    assert_eq!(output, "modules-ok");
    assert!(
        elapsed < std::time::Duration::from_millis(900),
        "static imports look serial: {elapsed:?}"
    );
    assert!(
        max_active.load(Ordering::SeqCst) >= 2,
        "expected concurrent module fetches"
    );
    let counts = counts.lock().unwrap();
    for index in 0..6 {
        let path = format!("/m{index}.js");
        assert_eq!(counts.get(&path).copied().unwrap_or(0), 1, "{path} count");
    }
}

#[test]
fn test_module_source_cache_survives_navigation() {
    use std::io::{Read, Write};
    use std::sync::{Arc, Mutex};

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind module cache server");
    let addr = listener.local_addr().expect("module cache addr");
    let base = format!("http://127.0.0.1:{}", addr.port());
    let counts = Arc::new(Mutex::new(HashMap::<String, usize>::new()));
    let counts_for_thread = Arc::clone(&counts);

    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            let request = String::from_utf8_lossy(&buf[..n]).to_string();
            let path = request
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("/")
                .to_string();
            *counts_for_thread
                .lock()
                .unwrap()
                .entry(path.clone())
                .or_insert(0) += 1;
            let (content_type, body) = if path == "/mod.js" {
                (
                    "text/javascript",
                    "document.body.innerText = 'cached-module';".to_string(),
                )
            } else {
                (
                    "text/html",
                    "<!DOCTYPE html><html><body><script type=\"module\" src=\"/mod.js\"></script></body></html>".to_string(),
                )
            };
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });

    for page in ["/a.html", "/b.html"] {
        let output =
            noc_spike::run_pipeline_from_url(&format!("{base}{page}")).expect("module cache page");
        assert_eq!(output, "cached-module");
    }
    let counts = counts.lock().unwrap();
    assert_eq!(
        counts.get("/mod.js").copied().unwrap_or(0),
        1,
        "module should be fetched once across navigation: {counts:?}"
    );
}

// Appended after the existing suite: reflected URL attributes, runtime script
// execution, DOMParser, and viewport observers. These cover the browser APIs
// that real marketing/app bundles (about.google, ChatGPT) depend on.
#[test]
fn test_reflected_url_properties_and_base_uri() {
    let html = r#"<html><head><base href="https://example.com/dir/"></head><body>
        <a id="a" href="page?q=1">A</a>
        <form id="f"></form>
        <img id="i" src="pixel.png">
        <div id="out">pending</div>
        <script>
            var out = [];
            out.push(document.baseURI);
            out.push(document.getElementById('a').href);
            out.push(document.getElementById('a').pathname);
            out.push(document.getElementById('f').action);
            out.push(document.getElementById('i').src);
            document.getElementById('out').textContent = out.join('|');
        </script>
    </body></html>"#;
    let output = run_pipeline(html).expect("pipeline failed");
    assert!(
        output.contains("https://example.com/dir/|https://example.com/dir/page?q=1|/dir/page|https://example.com/dir/|https://example.com/dir/pixel.png"),
        "reflected URL properties were wrong: {output}"
    );
}

#[test]
fn test_runtime_inline_script_executes() {
    let html = r#"<html><body><div id="out">pending</div>
        <script>
            var script = document.createElement('script');
            script.textContent = "document.getElementById('out').textContent = 'inline-ran'";
            document.head.appendChild(script);
        </script>
    </body></html>"#;
    let output = run_pipeline(html).expect("pipeline failed");
    assert!(
        output.contains("inline-ran"),
        "runtime inline script did not execute: {output}"
    );
}

#[test]
fn test_set_timeout_without_delay_and_clear_undefined() {
    let html = r#"<html><body><div id="out">pending</div>
        <script>
            clearTimeout(undefined);
            clearInterval(undefined);
            setTimeout(function () {
                document.getElementById('out').textContent = 'zero-delay';
            });
        </script>
    </body></html>"#;
    let output = run_pipeline(html).expect("pipeline failed");
    assert!(
        output.contains("zero-delay"),
        "setTimeout without a delay should behave as 0 ms: {output}"
    );
}

#[test]
fn test_dom_parser_and_viewport_observers() {
    let html = r#"<html><body><div id="out">pending</div>
        <script>
            var doc = new DOMParser().parseFromString(
                '<html><body><div id="x">parsed-text</div></body></html>',
                'text/html'
            );
            var parsed = doc.getElementById('x').textContent;
            var seen = [parsed];
            var io = new IntersectionObserver(function (entries) {
                seen.push('io:' + entries.length + ':' + entries[0].isIntersecting);
                document.getElementById('out').textContent = seen.join('|');
            });
            io.observe(document.body);
            var ro = new ResizeObserver(function (entries) {
                seen.push('ro:' + entries.length);
                document.getElementById('out').textContent = seen.join('|');
            });
            ro.observe(document.body);
        </script>
    </body></html>"#;
    let output = run_pipeline(html).expect("pipeline failed");
    assert!(
        output.contains("parsed-text") && output.contains("io:1:true") && output.contains("ro:1"),
        "DOMParser/observers were incomplete: {output}"
    );
}

#[test]
fn test_class_list_is_indexable_and_iterable() {
    let html = r#"<html><body>
        <div id="el" class="alpha beta"></div>
        <div id="out">pending</div>
        <script>
            var el = document.getElementById('el');
            var spread = [...el.classList];
            document.getElementById('out').textContent =
                el.classList[0] + '|' + el.classList.length + '|' + spread.join(',');
        </script>
    </body></html>"#;
    let output = run_pipeline(html).expect("pipeline failed");
    assert!(
        output.contains("alpha|2|alpha,beta"),
        "classList is not array-like/iterable: {output}"
    );
}

#[test]
fn test_runtime_external_script_executes_without_cors() {
    let url = spawn_delayed_mock_server(
        0,
        "document.getElementById('out').textContent = 'external-ran';",
    );
    let html = format!(
        "<html><body><div id=\"out\">pending</div><script>
            var s = document.createElement('script');
            s.src = '{}';
            document.head.appendChild(s);
        </script></body></html>",
        url
    );
    let output = run_pipeline(&html).expect("pipeline failed");
    assert!(
        output.contains("external-ran"),
        "runtime external script did not execute: {output}"
    );
}

#[test]
fn test_event_capture_target_and_bubble_order() {
    let html = r#"<html><body>
        <div id="outer"><button id="inner">x</button></div>
        <div id="out">pending</div>
        <script>
            var outer = document.getElementById('outer');
            var inner = document.getElementById('inner');
            var out = document.getElementById('out');
            var order = [];
            outer.addEventListener('click', function (e) {
                order.push('outer-capture:' + e.eventPhase);
            }, true);
            inner.addEventListener('click', function (e) {
                order.push('target:' + e.eventPhase);
            });
            outer.addEventListener('click', function (e) {
                order.push('outer-bubble:' + e.eventPhase);
            });
            document.body.addEventListener('click', function (e) {
                order.push('body-bubble:' + e.eventPhase);
            });
            inner.dispatchEvent(new Event('click', { bubbles: true }));
            out.textContent = order.join('|');
        </script>
    </body></html>"#;
    let output = run_pipeline(html).expect("pipeline failed");
    assert!(
        output.contains("outer-capture:1|target:2|outer-bubble:3|body-bubble:3"),
        "event phase order was wrong: {output}"
    );
}

#[test]
fn test_worker_roundtrip_and_terminate() {
    let worker_js =
        "self.onmessage = function (event) { postMessage({ echo: event.data.value + 1 }); };";
    let url = spawn_delayed_mock_server(0, worker_js);
    let html = r#"<html><body><div id="out">pending</div>
        <script>
            var worker = new Worker('__URL__');
            worker.onmessage = function (event) {
                document.getElementById('out').textContent = 'got:' + event.data.echo;
                worker.terminate();
            };
            worker.postMessage({ value: 41 });
        </script>
        </body></html>"#
        .replace("__URL__", &url);
    let output = run_pipeline(&html).expect("pipeline failed");
    assert!(
        output.contains("got:42"),
        "worker message round-trip failed: {output}"
    );
}

#[test]
fn test_worker_timer_posts_message() {
    let worker_js = "setTimeout(function () { postMessage('timer-fired'); }, 10);";
    let url = spawn_delayed_mock_server(0, worker_js);
    let html = r#"<html><body><div id="out">pending</div>
        <script>
            var worker = new Worker('__URL__');
            worker.onmessage = function (event) {
                document.getElementById('out').textContent = event.data;
                worker.terminate();
            };
        </script>
        </body></html>"#
        .replace("__URL__", &url);
    let output = run_pipeline(&html).expect("pipeline failed");
    assert!(
        output.contains("timer-fired"),
        "worker timer message failed: {output}"
    );
}

#[test]
fn test_cache_api_put_match_and_delete() {
    let html = r#"<html><body><div id="out">pending</div>
        <script>
            var name = 'test-cache-' + (new Date().getTime());
            caches.open(name).then(function (cache) {
                return cache.put('/asset.txt', new Response('cached-body', { status: 200 }))
                    .then(function () { return cache.match('/asset.txt'); })
                    .then(function (response) { return response.text(); })
                    .then(function (text) {
                        return cache.delete('/asset.txt').then(function () {
                            return cache.match('/asset.txt');
                        }).then(function (missing) {
                            document.getElementById('out').textContent =
                                'cache:' + text + '|missing:' + (missing === undefined);
                        });
                    });
            });
        </script>
    </body></html>"#;
    let output = run_pipeline(html).expect("pipeline failed");
    assert!(
        output.contains("cache:cached-body|missing:true"),
        "Cache API behavior was wrong: {output}"
    );
}

#[test]
fn test_indexed_db_indexes_and_cursor_query() {
    let html = r#"<html><body><div id="out">pending</div>
        <script>
            var name = 'idb-index-test-' + (new Date().getTime());
            var request = indexedDB.open(name, 1);
            request.onupgradeneeded = function () {
                var store = request.result.createObjectStore('items', { keyPath: 'id' });
                store.createIndex('by_group', 'group', { unique: false });
                store.createIndex('by_unique', 'code', { unique: true });
            };
            request.onsuccess = function () {
                var db = request.result;
                var tx = db.transaction('items', 'readwrite');
                var store = tx.objectStore('items');
                store.put({ id: 1, group: 'b', code: 'x', name: 'one' });
                store.put({ id: 2, group: 'a', code: 'y', name: 'two' });
                store.put({ id: 3, group: 'b', code: 'z', name: 'three' });
                var idx = store.index('by_group');
                var names = [];
                idx.openCursor(IDBKeyRange.only('b')).onsuccess = function (event) {
                    var cursor = event.target.result;
                    if (!cursor) {
                        idx.getAll('b').onsuccess = function (e2) {
                            var all = e2.target.result.map(function (v) { return v.name; }).join(',');
                            store.getAll(IDBKeyRange.lowerBound(2)).onsuccess = function (e3) {
                                document.getElementById('out').textContent =
                                    'idx:' + names.join(',') + '|all:' + all +
                                    '|range:' + e3.target.result.length +
                                    '|names:' + store.indexNames.join(',') +
                                    '|unique:' + idx.unique;
                            };
                        };
                        return;
                    }
                    names.push(cursor.primaryKey + ':' + cursor.key);
                    cursor.continue();
                };
            };
        </script>
    </body></html>"#;
    let output = run_pipeline(html).expect("pipeline failed");
    assert_eq!(
        output.trim(),
        "idx:1:b,3:b|all:one,three|range:2|names:by_group,by_unique|unique:false"
    );
}

#[test]
fn test_indexed_db_transaction_abort_rolls_back() {
    let html = r#"<html><body><div id="out">pending</div>
        <script>
            var name = 'idb-abort-test-' + (new Date().getTime());
            var open = indexedDB.open(name, 1);
            open.onupgradeneeded = function () {
                open.result.createObjectStore('items', { keyPath: 'id' });
            };
            open.onsuccess = function () {
                var db = open.result;
                var seed = db.transaction('items', 'readwrite');
                seed.objectStore('items').put({ id: 1, value: 'old' }).onsuccess = function () {
                    var tx = db.transaction('items', 'readwrite');
                    var store = tx.objectStore('items');
                    store.put({ id: 1, value: 'new' }).onsuccess = function () {
                        tx.abort();
                    };
                    tx.onabort = function () {
                        setTimeout(function () {
                            db.transaction('items', 'readonly').objectStore('items').get(1).onsuccess = function (event) {
                                document.getElementById('out').textContent = 'after-abort:' + event.target.result.value;
                            };
                        }, 5);
                    };
                };
            };
        </script>
    </body></html>"#;
    let output = run_pipeline(html).expect("pipeline failed");
    assert!(output.contains("after-abort:old"), "{output}");
}

#[test]
fn test_indexed_db_object_store_roundtrip() {
    let html = r#"<html><body><div id="out">pending</div>
        <script>
            var name = 'idb-test-' + (new Date().getTime());
            var request = indexedDB.open(name, 1);
            request.onupgradeneeded = function () {
                request.result.createObjectStore('items', { keyPath: 'id' });
            };
            request.onsuccess = function () {
                var db = request.result;
                var tx = db.transaction('items', 'readwrite');
                var store = tx.objectStore('items');
                store.put({ id: 1, value: 'hello' }).onsuccess = function () {
                    store.get(1).onsuccess = function (event) {
                        document.getElementById('out').textContent =
                            'idb:' + event.target.result.value;
                    };
                };
            };
        </script>
    </body></html>"#;
    let output = run_pipeline(html).expect("pipeline failed");
    assert!(
        output.contains("idb:hello"),
        "IndexedDB round-trip failed: {output}"
    );
}
