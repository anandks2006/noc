# NOC Spike — Handover

## What this spike is

A minimal Rust library + binary (`noc-spike`) that proves the full pipeline:
**fetch → HTML parse → inline-JS execution → single-threaded Tokio event loop (timers + concurrent & streaming `fetch()`) → DOM text readback → stdout**

It is **not** a browser. It is a falsifiable proof-of-concept with automated tests.

---

## Repository layout

```
noc/
├── Cargo.toml
├── src/
│   ├── lib.rs                # Pipeline library — run_pipeline(html) + run_pipeline_from_url(url)
│   └── main.rs               # Thin binary wrapper (CLI entrypoint)
├── tests/
│   └── integration_test.rs   # 11 cargo-test integration tests (bare TcpListener mock servers)
├── test_pages/
│   ├── static.html           # No JS; asserts static text extraction
│   ├── dynamic.html          # JS sets document.body.innerText = "hello from javascript"
│   ├── timers.html           # setTimeout callback sets innerText = "after timer"
│   ├── timer_order.html      # Registers 200ms first, 10ms second; asserts "start,10ms,200ms"
│   ├── fetch_and_timer.html  # Slow 150ms fetch() + 10ms setTimeout; asserts "timer,fetch"
│   ├── fetch_concurrent.html # Two concurrent fetches (200ms "A", 50ms "B"); asserts "order:B,A|A=A|B=B"
│   ├── fetch_404.html        # HTTP 404 resolves with ok=false, status=404
│   ├── fetch_network_error.html # Connection refused rejects Promise -> .catch()
│   ├── fetch_streaming.html  # response.body.getReader() loop over 3 chunked-encoding chunks
│   └── dom_mutate.html       # createElement + textContent + querySelector + appendChild
├── handover.md               # This file
└── progress.md               # Session log with real terminal output
```

---

## Public API (src/lib.rs)

```rust
/// Parse HTML string, run inline scripts, drain microtasks, timers, fetches & streams → return final innerText.
pub fn run_pipeline(html: &str) -> anyhow::Result<String>

/// Load HTML from file:// or HTTP(S) URL, then run run_pipeline.
pub fn run_pipeline_from_url(url: &str) -> anyhow::Result<String>
```

---

## Event loop & streaming `fetch()` architecture (as of session 5)

Single-threaded, non-blocking Tokio `current_thread` event loop in Rust (`src/lib.rs`):

- **Runtime**: `tokio::runtime::Builder::new_current_thread().enable_all().build()?` (stays on the QuickJS thread; `rquickjs` context never moves across threads).
- **Timers**:
  - `PendingTimer { id, due: Instant, callback: Persistent<Function<'static>> }`.
  - `setTimeout(fn, ms)` records `(callback, Instant::now() + Duration::from_millis(ms))`.
  - `clearTimeout(id)` removes the matching timer before it fires.
- **Async `fetch(url)` & streaming `response.body.getReader()`**:
  - JS `fetch(url)` returns a real `Promise` wrapping `__native_fetch__(url, onResolve, onReject)`.
  - `__native_fetch__` spawns `client.get(&url).send().await` on `tokio_rt.handle()`.
  - **Network failure** (`Err(e)` from `send()`) sends `LoopMsg::FetchHeaders { result: Err(...) }` → calls `onReject` → rejects the JS Promise.
  - **Any HTTP response** (`Ok(resp)`, including 404/500) resolves immediately once headers arrive: spawns a stream task over `resp.bytes_stream()` (via `futures_util::StreamExt`) and resolves the JS `Response` with `ok: status >= 200 && status < 300`, `status`, `body: { getReader() }`, and `text()` (implemented in JS by pumping `body.getReader()`).
  - **Streaming reads**: `reader.read()` calls `__native_stream_read__(streamId, onResolve, onReject)`, which sends `read_id` to the stream task; the task awaits `stream.next().await` on the live TCP connection and sends `LoopMsg::StreamChunk` back to the `tokio::select!` loop, resolving `{ done: false, value: chunkString }` (or `{ done: true, value: undefined }` at EOF).
- **Loop (`tokio::select!`)**:
  - Runs while `!timers.is_empty() || !fetches.is_empty() || !reads.is_empty()`.
  - Races `loop_rx.recv()` against `tokio::time::sleep_until(earliest_due)` and drains `ctx.drain_jobs()` after every event.

---

## DOM & Web API mock surface

| API | Status | Notes |
|---|---|---|
| `document.body.innerText` / `textContent` / `innerHTML` | ✅ read/write | Backed by `__inner_text__` Rust-readable global |
| `document.body.appendChild(el)` | ✅ | Appends `el._text` to body text |
| `document.createElement(tag)` / `createTextNode(text)` | ✅ | Mock elements registered in `__created_elements__` |
| `document.querySelector(sel)` / `querySelectorAll(sel)` | ✅ partial | `#id` → body; tag name → first matching created element, else body |
| `document.getElementById(id)` | ✅ stub | Always returns body |
| `setTimeout(fn, ms)` / `clearTimeout(id)` | ✅ real wall-clock | Tokio `sleep_until` on `current_thread` runtime |
| `requestAnimationFrame(cb)` / `cancelAnimationFrame(id)` | ✅ timer-backed stub | Delegates to `setTimeout(cb, 16)` / `clearTimeout(id)` |
| `addEventListener(type, fn)` / `removeEventListener(type, fn)` | ✅ no-op stub | Stores/removes listeners in `__event_listeners__`; does not dispatch events yet |
| `self` | ✅ | Alias for `globalThis` |
| `fetch(url)` | ✅ concurrent + streaming | Real `Promise`; resolves on headers; `ok` / `status` / `body.getReader()` / `text()`; rejects on network error |
| `response.body.getReader().read()` | ✅ real streaming | Pulls chunks incrementally from `reqwest::Response::bytes_stream()` |
| `window`, `console`, `location`, `navigator` | ✅ stub | Minimal surface |

---

## Still simplified / NOT implemented

- `reader.read().value` is delivered as a UTF-8 `String` (`String::from_utf8_lossy`) rather than a `Uint8Array` (so binary/split multi-byte UTF-8 across chunk boundaries is simplified).
- `fetch()` request options (POST/headers/body), `response.headers`, `response.json()`, `reader.cancel()`.
- `XMLHttpRequest`, `setInterval` / `clearInterval` / `requestAnimationFrame`.
- Real mutable DOM tree, complex CSS selectors, ES modules, storage, `addEventListener`.

---

## Crate versions

| Crate | Version | Notes |
|---|---|---|
| rquickjs | 0.15 | QuickJS-NG bindings; feature `full` |
| reqwest | 0.12 | async + blocking; `rustls-tls`, `stream`; no OpenSSL |
| futures-util | 0.3 | `StreamExt` for `bytes_stream()` |
| html5ever | 0.40 | HTML5 parser |
| markup5ever_rcdom | 0.40 | DOM tree; `Handle = Rc<Node>` |
| anyhow | 1 | Error propagation |
| tokio | 1 | `rt`, `rt-multi-thread`, `macros`, `time`, `net`, `io-util`, `sync` |

---

## Running tests

```powershell
cd c:\Users\Anand\Desktop\noc
cargo test                              # all 11 integration tests
```
