# NOC Spike — Progress Log

## Status: ✅ Session 6 — Task 1 complete (2026-11-28)

---

## Session 6 — 2026-11-28

### Task 2: Real-site JS probe, ES module evaluation & cheap global stubs

- **Module-mode evaluation (`examples/probe_sites.rs`)**: detects `<script type="module">` or top-level `import`/`export` statements and evaluates them with `rquickjs::Module::evaluate` (draining jobs + awaiting the module Promise) instead of `ctx.eval`, while skipping non-JS `<script type="application/json">` / `application/ld+json` tags. This eliminated all 4 `SyntaxError`s from the initial probe and exposed real `import` resolution gaps (`could not load module '...'`).
- **Stubs added (`src/lib.rs` & `examples/probe_sites.rs`)**: `self = globalThis`, `requestAnimationFrame`/`cancelAnimationFrame` (timer-backed `setTimeout(cb, 16)`/`clearTimeout`), and `addEventListener`/`removeEventListener` on `globalThis` + `document` (no-op listener-storing stub; does not fire events yet).
- **Improved error capture**: `extract_callee_from_source` parses `(line:col)` from QuickJS stack traces to record the actual callee on `TypeError: not a function` (e.g., `performance.mark`, `.test`).
- **Tests**: `cargo test --offline` remains **11 passed, 0 failed**. Full probe results are in `missing_apis.md`.

### Task 1: Why the test suite went from 0.21s to 2.04s

Investigated — here's the specific cause and why it's fine for now: temporary wall-clock and thread-ID instrumentation across all 11 tests under `cargo test -- --test-threads=4` proved that tests are **not** serialized; they overlap normally across distinct worker threads (`ThreadId(2)`–`ThreadId(17)`), and 10 of the 11 tests finish within 426.1ms total. The entire 2.04s runtime comes from a single test, `test_fetch_network_error_rejects`, which took 2037.9ms (from 11.9ms to 2049.8ms on `ThreadId(12)`) because Windows's TCP stack takes ~2 seconds to fail a connection attempt to an unbound `127.0.0.1` port (`WSAECONNREFUSED` SYN retry backoff) inside `reqwest`/`hyper`. This is an OS-level loopback refusal delay specific to that negative test, not contention or serialization in our Tokio/QuickJS architecture, so it's fine for now.

---

## Session 5 — 2026-11-28

### Task 1: Concurrent fetches
- Added `test_pages/fetch_concurrent.html` and `test_concurrent_fetches` in `tests/integration_test.rs`.
- Fires two concurrent `fetch()` calls (200ms returning `"A"`, 50ms returning `"B"`), asserting `"order:B,A|A=A|B=B"`.

### Task 2: HTTP non-200 vs network error paths
- Updated `fetch()` in `src/lib.rs` so HTTP responses resolve `Promise` once headers arrive with `ok: status >= 200 && status < 300` and `status`, while network-level errors from `reqwest` reject the `Promise`.
- Added `test_pages/fetch_404.html` (`test_fetch_404_resolves_with_ok_false` → `"resolved:ok=false,status=404,body=not found"`) and `test_pages/fetch_network_error.html` (`test_fetch_network_error_rejects` → `"rejected:true"`).

### Task 3: Streaming response bodies (`response.body.getReader()`)
- Enabled `reqwest` `"stream"` feature and added `futures-util = "0.3"` in `Cargo.toml`.
- Wired `resp.bytes_stream()` to a per-stream Tokio task pulled on demand by `__native_stream_read__` when JS calls `reader.read()`.
- Each chunk resolves `{ done: false, value: chunkString }` incrementally as bytes arrive over TCP; EOF resolves `{ done: true, value: undefined }`.
- `response.text()` is now implemented in JS by pumping `this.body.getReader()`.
- Mock server in `tests/integration_test.rs` (`spawn_chunked_streaming_server`) uses `Transfer-Encoding: chunked` with 3 separate writes + `flush()` + 50ms delays.
- Added `test_pages/fetch_streaming.html` and `test_fetch_streaming_chunks`, asserting `"count=3|body=alpha-beta-gamma"`.
- **What is still simplified**: `value` is a UTF-8 lossy `String` rather than `Uint8Array`; `response.headers`, `reader.cancel()`, and non-GET methods are not implemented.

### Actual `cargo test --offline` output (Session 5)

```
    Finished `test` profile [unoptimized + debuginfo] target(s) in 7.41s
     Running unittests src\lib.rs (target\debug\deps\noc_spike-1fc0a89ae51e5635.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\main.rs (target\debug\deps\noc_spike-98ba6a0892bc1873.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\integration_test.rs (target\debug\deps\integration_test-cbb5cdde5737ff3d.exe)

running 11 tests
test test_static_html ... ok
test test_dynamic_js_sets_innertext ... ok
test test_dom_mutation_appends_text ... ok
test test_fetch_404_resolves_with_ok_false ... ok
test test_clear_timeout_cancels_timer ... ok
test test_settimeout_callback_runs ... ok
test test_fetch_and_timer_concurrency ... ok
test test_fetch_streaming_chunks ... ok
test test_timer_order_respects_wall_clock_delay ... ok
test test_concurrent_fetches ... ok
test test_fetch_network_error_rejects ... ok

test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.04s

   Doc-tests noc_spike

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
```

---

## Previous sessions

- **Session 4**: Non-blocking `tokio::runtime::Builder::new_current_thread()` + `tokio::select!` event loop; async `fetch()` + `test_fetch_and_timer_concurrency` (`7 passed, 0 failed`).
- **Session 3**: Real wall-clock `setTimeout`/`clearTimeout` with `Instant` (`6 passed, 0 failed`).
- **Session 2**: Refactored to `src/lib.rs` + `src/main.rs`; `createElement`/`appendChild`/`querySelector` (`4 passed, 0 failed`).
- **Session 1**: Initial `noc-spike` proof of concept (`static.html` and `dynamic.html`).
