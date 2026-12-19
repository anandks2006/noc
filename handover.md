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
│   ├── interactive.rs        # Live page session: DOM/events/timers/commands for the TUI
│   ├── main.rs               # Thin `noc-spike` CLI wrapper (one-shot text output)
│   └── bin/noc.rs            # Interactive ratatui/crossterm terminal browser
├── examples/
│   ├── probe_sites.rs        # Real-site probe → missing_apis.md
│   └── qjs_parse.rs          # Minimal QuickJS parse-check repro harness
├── tests/
│   ├── integration_test.rs   # 105 cargo-test integration tests (bare TcpListener mock servers)
│   └── worker_test.rs        # 2 real child-process IPC tests for `noc --page-worker`
├── docs/adr/
│   └── 0001-page-isolation.md # Security architecture ADR (process-per-page, accepted + implemented)
├── missing_apis.md           # Latest 8-site probe output
├── known_limitations.md      # Tracked skipped/incomplete behaviour (MO-1..MO-7, etc.)
├── PERFORMANCE_BACKLOG.md    # Unimplemented performance work + tradeoffs/decisions
├── quickjs_bug_report*.md    # Prepared upstream repros (not filed)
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

/// Run and return the crude rendered visible text.
pub fn run_pipeline_render(html: &str) -> anyhow::Result<String>

/// Run from URL with simplified navigation and return rendered text.
pub fn run_pipeline_render_from_url(url: &str) -> anyhow::Result<String>

/// Walk the parsed tree and collect every element/text/comment node with parent/child links.
pub fn collect_node_records(handle: &Handle, out: &mut Vec<NodeRecord>)

/// Serialize node records as a JS array literal.
pub fn node_records_to_js(records: &[NodeRecord]) -> String

/// Shared DOM/document mock JS used by both the pipeline and the probe.
pub fn dom_mock_js(node_records_js: &str, initial_text: &str) -> String

/// Parse a URL (optionally relative to a base) with the `url` crate → JSON.
pub fn url_parse_json(input: &str, base: Option<&str>) -> String

/// Resolve a callee from a QuickJS stack frame; rejects keywords.
pub fn extract_callee_from_source(code: &str, stack: &str) -> Option<String>

/// Install a recursive HTTP ES module loader (resolver + loader + budget) on a runtime.
pub fn install_module_loader(
    rt: &Runtime,
    page_url: &str,
    client: reqwest::blocking::Client,
    budget: ModuleBudget,
) -> Rc<RefCell<ModuleLoaderState>>
```

---

## TUI (`noc`)

```bash
cargo run --offline --bin noc -- <url>
cargo run --offline --bin noc -- --demo <url>     # TodoMVC add/complete/delete (Clear completed)
cargo run --offline --bin noc -- --smoke <url>    # load, print elements, type once, quit
```

- Loads one URL into the **shared pipeline engine** on a background thread:
  real fetch/streaming, real timers, external scripts, and `install_module_loader`.
- Numbered controls: `[n]` for links/buttons/inputs, `[ ]`/`[x]` for
  checkboxes/radios, `[value]` for text inputs/selects/textarea.
- Navigation: `Tab`/`Shift+Tab`, `n`/`p`, or digits + `Enter` jump focus;
  focused line is highlighted.
- `Enter`/`Space` activates link/button, toggles checkbox/radio, cycles select,
  or enters text input mode. In input mode: type to update `.value` + `input`,
  `Backspace`, `Enter` submits, `Esc` returns to nav.
- `s` submits the focused element's form.
- `j`/`k` or arrows scroll, PageUp/PageDown page, Home/End jump. `q`/`Ctrl+C`
  quit; `Esc` cancels a pending jump/search or exits input mode.
- Status line: loading/done/error, URL, line count, focus element, NAV/INPUT,
  jump buffer, and last command summary.
- Persistent bottom legend:
  `Tab/Shift+Tab/n/p focus   0-9 jump (Enter)   Enter/Space activate   s submit   / find   y yank`
  and `j/k/Up/Down scroll   PgUp/PgDn page   Home/End   b back   Esc cancel   q quit`.
- Input loop: **16 ms** poll, drains all pending key events; `Press` and
  `Repeat` both work. Focus commands skip the full snapshot round-trip so
  Tab/Shift+Tab stays responsive; other commands use a 30 ms pump.
- Interactive settling ignores timers more than 100 ms away on load / 30 ms
  after commands; far-future timers stay pending.
- TUI redraws only when dirty (plus the loading animation); loading status
  includes elapsed seconds. The draw path materialises only the visible line
  window, so redraw cost is O(viewport) rather than O(document).
- Background DOM mutations redraw automatically: the DOM mock bumps
  `__dom_version__` on tree/style changes, the session checks it on its idle
  tick, and pushes an `Updated` snapshot at most once per **80 ms**. No
  keypress is needed.
- Rendered output is semantic: headings get `#`…`######`, `<ul>` items `- `,
  `<ol>` items `1. ` with two-space nesting, and `<tr>` rows stay on one line
  with cells separated by ` | `.
- External `<link rel="stylesheet">` sheets are fetched (screen/all only) and
  merged with inline `<style>` rules before CSS parsing.
- Mouse: left-click hit-tests the visible line/marker span and dispatches the
  same focus+activate path as the keyboard; wheel scrolls. Capture uses
  crossterm (WinAPI on Windows, ANSI elsewhere).
- `/` find highlights literal matches, `Enter` jumps, `Esc` clears. `y` yanks
  the visible viewport with OSC 52 (no clipboard crate). Marker hit-testing
  uses `unicode-width`.
- Long lines wrap to the terminal width. Scroll, PageUp/PageDown, mouse rows,
  and focus visibility all use **visual rows**; each row stores element owner
  ranges so a click on a wrapped continuation row activates the right element.
  Resize rebuilds the wrapping layout.
- `<img>` renders `[image: alt]` (or `[image]` when alt is empty), including
  inside image-only links.
- **Page isolation:** `noc` spawns `noc --page-worker <url>`; the TUI parent
  exchanges line-delimited JSON `Command`/`UiEvent` values with the child over
  stdin/stdout. Worker stderr is diagnostics only. A worker crash is a
  recoverable error; `r` reloads. Windows uses a Job Object with
  `NOC_WORKER_MEMORY_MB` (default 3072, `0` disables) and kill-on-close; Unix
  uses `RLIMIT_AS` plus opt-in `NOC_WORKER_CPU_SECONDS`. The engine runs on a
  large-stack worker thread.
- Script budgets: `NOC_SCRIPT_BUDGET_MS` (default 3000, `0` disables) covers
  commands/timers; `NOC_LOAD_SCRIPT_BUDGET_MS` (default 15000) covers initial
  page scripts; `NOC_SNAPSHOT_BUDGET_MS` (default 15000) covers rendering
  snapshots. Blocking module downloads are added back to the budget.
- Ctrl+C is handled through the TUI teardown path (Windows console handler /
  Unix SIGINT), restoring the terminal and exiting cleanly instead of
  terminating mid-frame.
- CSS matching is indexed by the rightmost id/class/tag, which keeps large
  sites (e.g. google.com) from spending seconds per getComputedStyle call.
- **Build profiles:** dev/test use `opt-level = 2` with debug info. The engine
  is interpreter-bound; `-O0` QuickJS made real pages many times slower and was
  the main reason budgets had to be raised. Release remains the distribution
  build.
- Measured after optimization (dev opt-level 2): Google ~0.86–0.94 s
  synchronous scripts / ~1.1–1.2 s to load; ChatGPT ~10.6–11.1 s synchronous
  scripts / ~12.7 s to load, then fails on `appInfo.getLocaleInfo` rather than
  timing out. Parallel prefetch downloads ChatGPT's 31-module graph in ~6 s.
- **Module prefetch and source cache.** Static module graphs are fetched
  concurrently before evaluation (`NOC_MODULE_PREFETCH=0` disables,
  `NOC_MODULE_PREFETCH_THREADS` default 8). External script/module sources are
  kept in a bounded process-wide cache (`NOC_MODULE_CACHE_MB` default 64,
  `NOC_MODULE_CACHE=0` disables). This is a source cache, not an HTTP cache; it
  ignores `Cache-Control`/`ETag` and does not persist across restarts.
- **Bytecode cache is blocked, not implemented.** rquickjs 0.15 exposes
  `Module::write` only after evaluation and QuickJS rejects writing evaluated
  modules; the declared-module pointer is `pub(crate)`. No bytecode cache code
  ships.
- **DOM nodes are data-only.** A one-time template installs accessors/methods on
  Node/Element/HTMLElement/Text/Comment prototypes; `__make_element__`
  allocates only fields. This is required for Svelte 5's prototype enumeration.
- **Incremental snapshots.** After `Loaded`, updates are `UiEvent::Patched`
  line diffs plus element lists only when they change. The TUI ignores
  out-of-order revisions.
- **Reflected HTML attributes and base URLs.** `document.baseURI` is real and
  `script.src`, `a.href`, `img.src`, `link.href`, `iframe.src`, `form.action`,
  media `src/poster`, and common string/boolean attributes reflect their
  attributes. These fixed gtm.js's `new URL(document.currentScript.src)` and
  webpack's publicPath detection on about.google.
- **Runtime script execution.** Appending a `<script>` after parse now runs it:
  inline scripts synchronously, classic external scripts through
  `__native_load_script__` (a no-CORS blocking fetch followed by deferred eval
  and a `load`/`error` event), and module scripts through dynamic `import()`.
  Parsed scripts are pre-marked so they never run twice. This is what
  rspack/webpack chunk loading and third-party tags need.
- **Timers.** `setTimeout(fn)`/`setInterval(fn)` default to 0 ms; clearing an
  undefined timer is a no-op; timers/microtasks before `load` use the load
  budget. The native timer bridge is `__native_set_timeout__`/
  `__native_set_interval__`; JS wrappers provide browser arity semantics.
- **New DOM surfaces.** `DOMParser`, `IntersectionObserver`,
  `ResizeObserver`, indexable/iterable `classList`/`relList`/`attributes`,
  `navigator.userAgentData`/`connection`, and `window.self/top/parent/frames`.
- **ChatGPT host shim.** A non-enumerable `Object.prototype.getLocaleInfo`
  fallback supplies `{locale, language}` for the Codex-shaped bundle's missing
  browser-host method. It removes the rejection, but ChatGPT still renders no
  visible text and is not functional.
- **Event phases.** `addEventListener(..., {capture:true})` is stored and
  dispatched in capture → target → bubble order with `eventPhase` 1/2/3 and
  stop flags. Shadow-boundary retargeting is still absent.
- **Persistent profile and HTTP cache.** Blocking text GETs use an on-disk
  cache under `NOC_PROFILE_DIR/http-cache` (or `NOC_HTTP_CACHE_DIR`) with
  `ETag`/`Last-Modified` revalidation and `Cache-Control`/`Vary`/`Set-Cookie`
  gates. Persistent cookies and `localStorage` round-trip through the profile.
  The TUI creates a default profile unless `NOC_NO_PROFILE=1`; library users
  stay in-memory unless `NOC_PROFILE_DIR` is set. The JS `fetch()` path does
  not use the disk cache.
- **Dedicated Workers.** `new Worker(url)` starts a classic QuickJS runtime on
  its own thread; `postMessage`/`onmessage`/`addEventListener` use JSON,
  `terminate`/`close`/`importScripts`/timers/`fetch` are available, and page
  teardown stops only that page's workers. Module/SharedWorker/service workers
  and transferables are absent.
- **Cache API and IndexedDB basics.** `caches.*` and a `Cache` with
  `put/add/match/delete/keys` are backed by `localStorage`; `indexedDB.open`,
  `onupgradeneeded`, object stores, transactions, and
  `put/add/get/getAll/delete/clear/count` support `keyPath`/numeric
  `autoIncrement`. No indexes, cursors, key ranges, binary values, service
  workers, or full IDB transaction semantics.
- **Rust CSS style engine (Phase 5).** `src/dom/css.rs` parses stylesheets,
  applies cascade/specificity, inheritance, initial values, inline styles, and
  media queries over the Rust DOM. `compute_style`/`compute_styles` are
  mode-independent. Full property set, pseudo-elements, and layout consumption
  are not implemented.
- **Rust shared layout engine (Phase 6).** `src/dom/layout.rs` builds a
  mode-independent layout tree with block/inline text wrapping, basic box
  model, geometry, display:none, and revision invalidation.
  `LayoutTree::to_text_lines()` is a first Text Mode consumer. Flexbox/grid,
  advanced positioning, fragmentation, real text measurement, and renderer
  integration are not implemented.
- **Rust DOM QuickJS bindings (Phase 3 spike).** `src/dom/js_bindings.rs`
  exposes the Rust DOM to QuickJS through handle-based native functions and
  JavaScript-installed prototypes/accessors. Wrapper identity is cached per
  handle; mutations go straight into the Rust document. Not yet wired into the
  live page pipeline.
- **Rust-DOM pipeline (opt-in).** `NOC_RUST_DOM=1` bootstraps the Rust DOM for
  both one-shot and interactive runs. All local suites pass under the flag:
  71 lib, 24 bin, 122 integration, 4 worker. Browser runtime compat (crypto,
  Intl, streams, encoders, Blob/File, fetch/WebSocket/Cache/IDB) is included
  from `src/dom/rust_runtime_compat.js` + the shared fetch shim; shim covers
  location/history, timers, storage, cookies, Workers, events and Rust-computed
  style. CSS has a real selector engine + custom-property/var resolution; layout
  emits semantic text lines. The ignored React TodoMVC real-site test still
  fails under Rust DOM (React event bundle exception), so the default remains
  the JS mock until that gap is fixed.
- Module readiness: `load` waits for async module evaluation promises, bounded
  by `NOC_MODULE_SETTLE_MS` (default 1000, `0` skips). Rejections and a
  deadline expiry are recorded in `__noc_errors__`; neither hangs the page.
- Unhandled promise rejections are logged: `[js unhandled rejection] ...`.
  Navigation drops the old page's timers/promises/fetches with its context;
  a test verifies an old-page timer cannot fire after navigation.
- The TUI binary uses **mimalloc** as its global allocator.
- QuickJS has a **512 MiB default heap cap** (`NOC_JS_HEAP_MB` override, `0`
  disables). Heap exhaustion becomes a recoverable `page too heavy: ...`
  error in the TUI instead of an OOM. An explicit session error is no longer
  overwritten by the generic disconnect message.
- `PERFORMANCE_BACKLOG.md` tracks landed and remaining performance work;
  prefetch/source cache/delta snapshots are marked implemented, bytecode
  caching is marked blocked by the upstream API.
- `b` goes back through an in-memory stack that caches the rendered page
  (lines, elements, focus, scroll; max 6 entries / 4 MiB each / 12 MiB total).
  Line buffers are `Arc<[String]>`, so caching a page is an O(1) clone.
  The cached page paints immediately, then refreshes in the background; focus
  is restored when the fresh snapshot arrives. No forward history yet.
- The static shell is painted from `UiEvent::Preview` before slow modules
  settle. Previews are text-only; activation/focus keys are ignored while
  `Loading`.
- `noc <url>` is the real interactive entry point; `--demo`/`--smoke` are
  optional automation modes.
- `TerminalGuard` + panic hook restore raw mode/alternate screen/cursor on
  normal exit, error, and panic. `--panic-test` verifies the panic path.
- Interactive settling is bounded (2 s initial, 30 ms per command) so
  far-future timers do not freeze the TUI. Pending timers/fetches are cleared
  at page teardown so old sessions do not leak JS callbacks across navigation.
- Page/script/module fetches share one process-wide blocking HTTP client, so
  TLS sessions and connections are reused across navigations and Back. The
  async `fetch()` client remains per-pipeline for runtime isolation.
- **Cookies:** a custom RFC 6265 store (`cookie_store` crate) backs all
  requests and `document.cookie`. `document.cookie` shows eligible server
  cookies and hides `HttpOnly`; Path/Domain/Secure/SameSite/expiry/deletion and
  redirect `Set-Cookie` are covered by tests. `NOC_TRACE_COOKIES=1` logs
  store/read decisions.
- **Storage:** `localStorage` is origin-scoped, process-wide, and bounded by
  `NOC_STORAGE_ITEM_QUOTA_KB` (1024), `NOC_STORAGE_ORIGIN_QUOTA_MB` (5), and
  `NOC_STORAGE_TOTAL_QUOTA_MB` (50). Over-quota writes throw
  `QuotaExceededError`. No disk persistence yet.
- **POST forms:** native submission with urlencoded, multipart, and text/plain
  encodings; redirects are followed and 4xx/5xx bodies are rendered.
- **Hash/history + contenteditable:** same-document `#` navigation updates the
  URL and fires `hashchange`/`popstate` without reloading; `history.go/back/
  forward` work. The TUI maps `[`/`]` (and Alt+Left/Right) to in-page history.
  Contenteditable text and label double-click editing are supported.
- **Networking rules:** cross-origin `fetch` sends `Origin`, performs
  preflights for non-simple requests, validates CORS on every redirect hop,
  suppresses cookies unless `credentials: include` is explicitly allowed, and
  omits SameSite Strict/Lax cookies for cross-site subresources. `AbortSignal`
  cancels in-flight native requests. Fetch is capped at
  `NOC_FETCH_MAX_CONCURRENT` (64) and redirects at `NOC_MAX_REDIRECTS` (10).
  Only HTTP(S) is fetchable; `file:` navigation is allowed only from file
  documents. `NOC_ALLOWED_ORIGINS` and `NOC_BLOCK_PRIVATE_NETWORK=1` add
  allowlist/private-network policy.
- **Worker containment:** length-prefixed IPC + handshake + frame caps; scrubbed
  worker environment; Windows Job Object memory/job/process/UI limits; Linux
  rlimits + non-dumpable + `no_new_privs` + seccomp denylist.
- **WebSocket / custom elements / CSS:** real ws/wss WebSocket with text,
  binary, ping/pong, close/error; `customElements` constructor/connected/
  attributeChanged lifecycle; `:not`/`:is`/`:where`, `~`, attribute operators,
  `:empty`, and of-type/nth-last selectors.
- Still scoped: `Worker`, AppContainer/restricted token, Linux namespaces/
  Landlock, native select dropdowns, file-input POST, asset caching, visual
  mode. See `known_limitations.md`.
- Tests: 24 TUI tests (`TestBackend`), 21 lib tests (including cookie/storage,
  hash history, contenteditable, and double-click), 109 integration tests,
  4 worker-process tests, and 2 ignored real-site acceptance tests
  (`tests/real_site_test.rs`).
- `NOC_TRACE_TIMING=1` logs parse/script/settle/module/load/render phases plus
  per-module fetch and per-script eval times.

### Security architecture

`docs/adr/0001-page-isolation.md` compares page-level budgets, process-per-page
isolation, and WASM-sandboxed JS. The decision is **process-per-page** workers,
now implemented: the TUI is a supervisor and pages run in
`noc --page-worker`. Page budgets remain defense-in-depth. OS sandboxing
(AppContainer/seccomp/namespaces), binary IPC framing, and multi-page/tab
workers are still future work.

---

## Interactive session API (`src/interactive.rs`)

```rust
pub enum Command { Focus(usize), Click(usize), Toggle(usize),
                   Select(usize, i32), SetValue(usize, String, bool),
                   Submit(usize), Quit }
pub enum UiEvent { Preview{..}, Loaded{..}, Updated{..}, Navigating(String), Error(String) }
pub fn run_session(start_url: String, rx: Receiver<Command>, tx: Sender<UiEvent>);

// Shared engine entry point in src/lib.rs:
pub trait InteractiveDriver {
    fn on_preview(&mut self, ctx: &Ctx<'_>) -> Result<()> { Ok(()) }
    fn on_ready(&mut self, ctx: &Ctx<'_>,
                navigation: &Rc<RefCell<Option<String>>>,
                pump: &mut dyn FnMut() -> Result<()>) -> Result<()>;
}
pub fn run_interactive_page(html: &str, base_url: &str,
                            driver: &mut dyn InteractiveDriver,
                            extra_js: &str) -> Result<Option<String>>;
```

`run_interactive_page` runs the same `run_pipeline_inner_ext` engine as the
one-shot pipeline: real fetch/streaming, timers, external scripts, and module
loader. The `InteractiveDriver` keeps the context alive and pumps events
between commands. `run_session` fetches HTML and drives the driver; it does not
own a separate runtime. Snapshots contain rendered text with `[n]` markers plus
`ElementInfo` descriptors. Initial settle is bounded at 2 s; per-command pumps
at 500 ms.

---

## Event loop & streaming `fetch()` architecture (as of session 5)

Single-threaded, non-blocking Tokio `current_thread` event loop in Rust (`src/lib.rs`):

- **Runtime**: `tokio::runtime::Builder::new_current_thread().enable_all().build()?` (stays on the QuickJS thread; `rquickjs` context never moves across threads).
- **Timers**:
  - `PendingTimer { id, due: Instant, callback: Persistent<Function<'static>> }`.
  - `setTimeout(fn, ms)` records a one-shot timer.
  - `setInterval(fn, ms)` records a repeating timer re-armed after each callback.
  - `clearTimeout(id)` / `clearInterval(id)` remove the matching timer before it fires; clearing an interval from inside its callback prevents re-arming.
- **Async `fetch(input, init)` & streaming `response.body.getReader()`**:
  - JS `fetch(input, init)` builds a `Request`, returns a real `Promise` wrapping `__native_fetch__(url, method, headers, body, onResolve, onReject)`.
  - `__native_fetch__` spawns a reqwest request with the method, headers, and body on `tokio_rt.handle()`; response headers are returned to JS as a `Headers` object.
  - **Network failure** (`Err(e)` from `send()`) sends `LoopMsg::FetchHeaders { result: Err(...) }` → calls `onReject` → rejects the JS Promise.
  - **Any HTTP response** (`Ok(resp)`, including 404/500) resolves immediately once headers arrive: spawns a stream task over `resp.bytes_stream()` (via `futures_util::StreamExt`) and resolves the JS `Response` with `ok: status >= 200 && status < 300`, `status`, `body: ReadableStream`, and `text()` (implemented in JS by pumping `body.getReader()`).
  - **Streaming reads**: `reader.read()` calls `__native_stream_read__(streamId, onResolve, onReject)`, which sends `read_id` to the stream task; the task awaits `stream.next().await` on the live TCP connection and sends `LoopMsg::StreamChunk` back to the `tokio::select!` loop, resolving `{ done: false, value: chunkString }` (or `{ done: true, value: undefined }` at EOF).
- **Loop (`tokio::select!`)**:
  - Runs while `!timers.is_empty() || !fetches.is_empty() || !reads.is_empty()`.
  - Races `loop_rx.recv()` against `tokio::time::sleep_until(earliest_due)` and drains `ctx.drain_jobs()` after every event.

---

## DOM & Web API mock surface

| API | Status | Notes |
|---|---|---|
| Parsed DOM registry | ✅ | Every html5ever element, text, and comment node is registered with tag/id/attributes/data and real parent/child links |
| `document.getElementById(id)` | ✅ | Returns the real parsed element (or script-created match), not body |
| `document.querySelector(sel)` / `querySelectorAll(sel)` | ✅ partial | `#id`, `.class`, `tag`, `tag#id.class`, simple `[attr]` / `[attr=value]`; element nodes only |
| `document.body` / `head` / `documentElement` | ✅ | Resolve to parsed elements; fallback body if absent |
| Element `getAttribute` / `setAttribute` / `removeAttribute` / `hasAttribute` | ✅ | Real attribute map on parsed and created elements |
| Element `dataset` | ✅ Proxy | camelCase ⇄ `data-*`; supports get/set/has/delete/ownKeys |
| Element `classList` / `style` / `nodeType` / siblings | ✅ basic | Real parsed tree; `classList.add/remove/toggle/replace`; `style` is still a plain object |
| Element `appendChild` / `insertBefore` | ✅ real move semantics | A node is detached from its old parent first (`child === ref` is a no-op); required by React 19's streaming SSR reveal loop |
| `document.currentScript` | ✅ | The currently-executing `<script>` during synchronous execution (matched by src/body); `null` after execution and in timers |
| Text/comment `.data` / `.nodeValue` | ✅ read/write | Needed by React streaming SSR markers (`<!--$?-->`) |
| `document.createElement(tag)` / `createTextNode(text)` / `createComment(text)` | ✅ | Same element factory + registry as parsed nodes |
| `document.body.innerText` / `textContent` / `innerHTML` | ✅ read/write | Backed by `__inner_text__` Rust-readable global |
| `setTimeout(fn, ms)` / `clearTimeout(id)` | ✅ real wall-clock | Tokio `sleep_until` on `current_thread` runtime |
| `requestAnimationFrame(cb)` / `cancelAnimationFrame(id)` | ✅ timer-backed stub | Delegates to `setTimeout(cb, 16)` / `clearTimeout(id)` |
| `addEventListener` / `removeEventListener` / `dispatchEvent` | ✅ bubble phase | Listener registry with `once`, stop/prevent, target/currentTarget; bubbles up the parsed tree to document/window (capture ignored) |
| `URL` | ✅ Rust-backed | `url` crate; `.href`, `.pathname`, `.search`, `.searchParams`, `.hostname`, plus origin/protocol/host/port/hash |
| `URLSearchParams` | ? full collection | String/record/iterable constructors, `append`/`delete`/`get`/`getAll`/`has`/`set`/`sort`/`size`/`forEach`/`entries`/`keys`/`values`/iterator, encoding |
| `Blob` | ✅ leaf stub | `new Blob(parts, {type})`, `.size`, `.type`, `.text()`, `.arrayBuffer()`; no `slice` or streams |
| `File` | ✅ leaf stub | `new File(parts, name, {type, lastModified})` reuses `Blob`; adds `.name` / `.lastModified` |
| `NodeFilter` / `TreeWalker` / `NodeIterator` | ✅ first version | `NodeFilter` constants; `document.createTreeWalker` and `document.createNodeIterator` with `whatToShow`, filter functions/`acceptNode`, pre-order `nextNode`/`previousNode`; see `known_limitations.md` for filtered traversal gaps |
| `performance.now()` | ✅ monotonic | Rust `Instant` elapsed milliseconds |
| `performance.mark(name)` | ✅ entry-shaped | Returns `{name, entryType:'mark', startTime, duration:0}` and stores the same object; no measures |
| `performance.timing` | ✅ static zero | Navigation Timing object is all zeros; enough for telemetry-only `responseStart`; real navigation entries are not implemented (PERF-3) |
| `ReadableStream` / `WritableStream` / `TransformStream` | ? | Controllers, readers/writers, `pipeTo`/`pipeThrough`, ordered writer queues, transform/flush |
| `TextEncoderStream` | ✅ minimal | `readable` + `writable`, UTF-8 encodes each write |
| `TextDecoder` | ✅ UTF-8 | `new TextDecoder(encoding).decode(buffer)`; accepts ArrayBuffer/typed arrays/DataView/array-likes/strings; other encodings throw `RangeError` |
| `TextEncoder` | ✅ UTF-8 | `.encode(str)` → `Uint8Array`; `.encodeInto(str, dest)` |
| `Intl` | ✅ minimal | `Collator`, `NumberFormat`, `DateTimeFormat`, `PluralRules`; English-centric, **not ICU-correct** |
| `localStorage` / `sessionStorage` | ? origin-scoped / per page | `localStorage` persists across page loads in one worker process (origin-scoped, quota-bounded native store); `sessionStorage` remains per page |
| `document.cookie` | ? shared RFC 6265 store | Eligible server cookies are visible; `HttpOnly` ones are hidden from script but still sent. Path/Domain/Secure/SameSite/expiry honored |
| `AbortController` / `AbortSignal` | ✅ minimal | abort/reason/listeners/`throwIfAborted`/`timeout`/`any` |
| `structuredClone` | ✅ basic | objects/arrays/Date/RegExp/Map/Set/typed arrays/cycles |
| `crypto.subtle` | ✅ ECDSA P-256 + SHA-256 | `generateKey`/`sign`/`verify`/`digest` backed by Rust `p256`/`sha2`; `CryptoKey` is an opaque Rust-registry handle; `exportKey` refuses non-extractable keys |
| Events | ✅ bubble phase | `Event`/`CustomEvent`/`MouseEvent`/`EventTarget`, listeners, `once`, stop/prevent, target/currentTarget; capture ignored |
| `MutationObserver` | ✅ first version | `childList`/`attributes`/`characterData`, `subtree` ancestor walk, `attributeFilter`, old-value options, `takeRecords`/`disconnect`; Promise-microtask delivery; style-property and convenience-method mutations are not observed |
| Page lifecycle | ✅ | `DOMContentLoaded` once after scripts, `load` once after initial async pass; `readyState` loading→interactive→complete |
| `history` / `location` | ✅ simplified | push/replace update URL/state; `location.href` navigation re-fetched by `run_pipeline_from_url` (5-hop cap); no back/forward/popstate/bfcache |
| DOM-to-text renderer | ? crude, stylesheet-aware, semantic markers | Walks the live DOM in order; skips script/style/hidden/`display:none`; honors inline and external `<style>`/`<link rel=stylesheet>` rules with descendant/`>`/`+` combinators, specificity, `:first-child`/`:last-child`/`:nth-child`, and `var()` custom properties; headings `#`, lists `- `/`1. `, table rows `cell | cell`, images `[image: alt]`/`[image]`; blank lines between block tags; no layout or input placeholders |
| HTML element constructors | ✅ prototype identity | Real `EventTarget→Node→Element→HTMLElement→HTMLDivElement/…` chain; parsed and created elements are `instanceof` their matching interfaces; document/window are `HTMLDocument`/`Window` |
| `fetch(input, init)` | ? concurrent + streaming | `Request`/`Headers`/method/body; returns a `Response` with status, headers, streaming body; rejects on network error |
| `response.body.getReader().read()` | ✅ real streaming | Same reader as constructed streams; native fetch source pulls `reqwest::Response::bytes_stream()` |
| `window` / `self` | ? environment | Viewport dimensions, `devicePixelRatio`, `screen`, `visualViewport`, `matchMedia`, `getComputedStyle`, `queueMicrotask`, idle callbacks, richer `navigator`, document visibility/focus/fonts |
| `console`, `location`, `navigator`, `history`, storage | ✅ stub | Minimal surface; `console.info/debug` added |

### Script execution model

- One QuickJS context per page. All classic inline scripts run in document order in that shared global context, like a real page load.
- Classic scripts are evaluated with `EvalOptions.strict = false`; rquickjs defaults to strict, which previously made browser-style implicit globals (`$RB = []`) throw.
- ES modules are evaluated with `Module::declare` + `Module::eval` and remain strict. `install_module_loader` resolves each specifier against the importing module's URL (or the page URL for inline modules), fetches it synchronously, recursively declares its imports, and caches by resolved URL.
- `ModuleBudget` (default 100 modules / 20 MiB / depth 32) stops pathological dependency graphs and records `ModuleLoaderState.stopped_reason`. The probe accepts `NOC_MODULE_BUDGET_MODULES`, `NOC_MODULE_BUDGET_BYTES`, and `NOC_MODULE_BUDGET_DEPTH` overrides; `NOC_PROBE_FULL_STACK=1` prints complete stack traces.
- `set_module_meta_url()` uses rquickjs `Module::meta()` (which wraps QuickJS `JS_GetImportMeta`) to set `import.meta.url` per module. The loader sets it for every fetched module and the probe sets it for top-level modules before `eval`. Without this, rquickjs leaves `import.meta.url` undefined, unlike standalone `qjs`.
- After the meta fix, chatgpt.com's `633146.*.js` resolves `new URL("../", import.meta.url)` correctly. `TextDecoder`, `Intl`, `TextEncoder`, `AbortController`, `structuredClone`, `EventTarget`, and WebCrypto are now implemented; with `supportedLocalesOf` enabled, inline #5 now advances past react-intl and stops at a TypeError in `956483.*.js`.

### Runtime stack sizing (session 19)

- The public pipeline entry points run on a **64 MiB OS thread**
  (`PIPELINE_THREAD_STACK_SIZE`).
- QuickJS is created through `new_js_runtime()`, which applies
  **`DEFAULT_JS_STACK_SIZE` = 4 MiB**. No environment variable is required.
- This is the same sizing that fixed the probe's native stack overflow on
  chatgpt.com's deep rspack module graph.
- Tests `test_deep_native_call_recursion_is_catchable` and
  `test_deep_module_native_recursion_is_catchable` confirm deep native-call
  recursion becomes a catchable `RangeError`/`InternalError`, not a process
  abort.
- `URL.searchParams` is implemented. chatgpt.com advanced past the old `.get`
  and `.startTime` blockers; its current error is `not a function` at
  `617936.*.js:184:3925` (tracked as JS-1, not yet diagnosed).

---

## Cross-site probe findings (session 18)

Targets: TodoMVC (control), chatgpt.com, claude.ai, hoppscotch.io (Vue 3),
hn.svelte.dev (SvelteKit), vaadin.com (Web Components), tradingview.com
(WebSocket), youtube.com (large non-React SPA). Full run: 200 modules / 80 MiB
/ depth 32.

- **No conventional Web API appears on 3+ independent sites.** The only Web API
  seen twice is `MutationObserver` (hoppscotch.io, youtube.com).
- The strongest cross-site signal is the **QuickJS regex/parser limitation**
  (claude.ai `invalid number literal`, vaadin.com `invalid character in class`,
  tradingview.com `too many captures`), but that is an engine limitation, not a
  missing mock.
- Single-site Web API gaps: `document.currentScript` (SvelteKit hydration),
  `document.createTreeWalker`, `classList.replace`, constructable stylesheets
  (`styles`/`adoptedStyleSheets`/`CSSStyleSheet`), `WebSocket`,
  `HTMLCanvasElement.getContext`, and Navigation Timing `responseStart`.
- **Structural gaps still deliberately not built:** custom elements + Shadow DOM
  (Vaadin, YouTube), WebSocket (TradingView), and real canvas rendering. Each is
  a subsystem, not a leaf stub. `MutationObserver` is now implemented (first
  version) after being validated on two sites.
- The probe accepts `NOC_PROBE_URL` for one-off targets; the default target list
  now contains the 8 sites above.
- **Update (session 19):** `MutationObserver` is now implemented. The same
  recheck advances hoppscotch.io to `Blob` and youtube.com to `NodeFilter`
  (then still `customElements`/`polyfillWrapFlushCallback`). The table above is
  the pre-implementation measurement.
- **Update (session 21):** `File`, `classList.replace`, `document.currentScript`,
  and `performance.mark`/`timing.responseStart` are now implemented. SvelteKit
  (hn.svelte.dev) has **no missing APIs**. Current blockers: chatgpt
  `not a function` (JS-1), hoppscotch `r.append` (API-1), vaadin `CSS`,
  youtube `createHTMLDocument` + `getContext` + `customElements`. See
  `known_limitations.md` for tracked debt.

---

## Still simplified / NOT implemented

- `reader.read().value` for fetch streams is delivered as a UTF-8 `String` (`String::from_utf8_lossy`) rather than a `Uint8Array` (binary and split multi-byte UTF-8 across chunk boundaries are simplified). Constructed `ReadableStream`/`TextEncoderStream` values are real `Uint8Array`s.
- `Worker`, AppContainer/restricted-token confinement, Linux namespaces/
  Landlock, and canvas 2D/WebGL.
- `Worker`, AppContainer/restricted-token confinement, Linux namespaces/
  Landlock, canvas 2D/WebGL.
- Full CSS selector engine, `innerHTML` parsing, real event bubbling/dispatch, layout/style computation.
- ES module resolution is implemented in the probe via `install_module_loader`, not inside `run_pipeline`. QuickJS may still reject valid modern syntax: `quickjs_bug_report.md` documents a regex-literal-vs-division lookahead bug (`({m(){if(1)/[0-9a]/}})`); `quickjs_bug_report_v_mode_hyphen.md` documents `/-/v`; `quickjs_bug_report_capture_limit.md` documents 255+ capture groups. Node accepts all three.
- Upstream status (2026-11-30): no matching quickjs-ng issue or `test262_errors.txt` entry for the three bugs. `test262.fyi` qjs_ng overall is 44,924/53,822 = 83.47% (language 98.16%, built-ins 79.32%, dominated by Intl402), with `language/literals/regexp` 240/240, `built-ins/RegExp` 1,879/1,879, and `built-ins/RegExp/unicodeSets` 114/114. #1886/#1887 are the closest for the first bug but cover a template-literal token, not `)`.
- The library pipeline runs on a 64 MiB OS thread and creates QuickJS through `new_js_runtime()` with a 4 MiB stack; no env var is required. The probe has the same sizing and additionally accepts `NOC_PROBE_QJS_STACK_BYTES`.
- Circular imports (A↔B) and dynamic `import()` are supported; dynamic failures reject catchably. Static module failures are logged and recorded in `__noc_errors__` for page code. A module promise still pending after `drain_jobs` (top-level await / async module) is watched asynchronously instead of being finished synchronously, avoiding the rquickjs deadlock. Module loading remains synchronous and bounded by `ModuleBudget`. At the default 100 modules / 20 MiB / depth 32, chatgpt.com stops at 23 modules / 20,156,521 bytes / depth 2. With 200 modules / 80 MiB / depth 32 it completes at 33 modules / 21,882,697 bytes / depth 3 and inline #5 reaches a TypeError. claude.ai reaches 23 modules / 5,977,628 bytes / depth 5 before the QuickJS parser bug.
- `import.meta.url` is set explicitly by `set_module_meta_url()`; rquickjs's `Module::declare` does not populate it by itself. With `supportedLocalesOf` enabled, chatgpt.com advances past `URL.searchParams`/`performance.mark` and stops at a `not a function` (`617936.*.js:184:3925`, JS-1).
- The probe runs its body on a 64 MiB OS thread stack and defaults to a 4 MiB QuickJS stack (`NOC_PROBE_QJS_STACK_BYTES` overrides it). This lets chatgpt's deep rspack module-initialization chain complete; the QuickJS default of 256 KiB overflowed the process stack on Windows before QuickJS could throw.
- `URL.searchParams` is implemented as `new URLSearchParams(this._search)` (not a live object).
- `MutationObserver` is implemented for `childList`, `attributes`, and `characterData`, with basic `subtree`, `attributeFilter`, old-value options, `takeRecords`, and `disconnect`. The skipped mutation-record cases are tracked as MO-1..MO-7 in `known_limitations.md`.
- All deliberately skipped behaviour is tracked in `known_limitations.md` (MutationObserver gaps, current Web API blockers, and structural gaps). Update it when a gap is fixed or a new one is knowingly deferred.
- `Blob` and `File` are implemented as leaf stubs (`Blob`: `size`/`type`/`text()`/`arrayBuffer()`; `File`: `name`/`lastModified` on top of Blob). `NodeFilter`, `createTreeWalker`, and `createNodeIterator` are implemented; filtered traversal caveats are tracked in `known_limitations.md`.
- `document.currentScript` returns the executing `<script>` during synchronous execution and `null` afterward. `classList.replace` and `performance.mark` returning an entry with `startTime` are implemented; `performance.timing` is a static zero object (PERF-3).
- `TextDecoderStream` / BYOB readers and binary-fidelity fetch bodies are not implemented. `TextDecoder` is UTF-8 only and non-streaming; other encodings throw.
- `Intl` is intentionally minimal and English-centric, not full ICU. `sessionStorage` is per page; `localStorage` persists by origin within a worker process and is quota-bounded. The JS `document.cookie` getter exposes eligible non-HttpOnly server cookies and hides HttpOnly ones.
- WebCrypto scope is ECDSA P-256 + SHA-256 only; `exportKey` is a non-extractable refusal + `NotSupportedError` stub. `crypto.subtle` does not implement RSA/AES/ECDH/HMAC, key import, or raw/JWK export.
- Event dispatch is bubble-phase only (no capture). Navigation re-fetch is same-process and capped at 5 hops; there is no back/forward history, popstate, or bfcache.
- `Intl.*.supportedLocalesOf` is installed globally and backed by a depth-8 guarded helper; a self-referential input throws a catchable `Intl.*.supportedLocalesOf recursion depth exceeded` Error. The original real-bundle recursion was not reproduced in isolation, but the guard is permanent and the react-intl blocker is cleared.
- The renderer supports `#id` / `.class` / `tag` / attribute selectors, descendant/`>`/`+` combinators, specificity, `:first-child`/`:last-child`/`:nth-child`, and `var()` custom properties for `display`/`visibility`. Deferred: full cascade/`!important`, media queries, pseudo-elements, general sibling `~`, `:not`/`:is`, and real layout. Inline styles override.
- TodoMVC's empty state renders `todos` plus the static footer; the SPA renderer outputs are still empty for chatgpt.com and claude.ai in their current partial-execution state. chatgpt.com's `#root` has React boundary comments and hidden/empty divs but no visible text; claude.ai's `#root` has no children at all.
- The probe has an unconditional JS timer-drain safety bound of **5000 callbacks / 2000 ms real time per drain**, plus a **60 s virtual-time horizon**, enforced with a QuickJS interrupt handler for a single runaway callback. It reports `settled (...)`, `drain reached the virtual-time horizon (...)`, or `drain did not settle, hit the safety bound (...)`. The bound applies only to the probe's local JS queue.
- The probe drain uses a **virtual clock**: timers carry `due = virtual now + declared delay`, the earliest due fires next, and virtual time jumps to that due with no real sleeping. `Date.now()` is not coupled to the virtual clock, so code that computes delays from `Date.now()` (claude.ai's ~6 s poll) sees its declared delay shrink slightly per virtual jump.
- claude.ai's initial drain fires 16 ms → 5000 ms → 6000 ms → 6000 ms → the ~6 s poll at ~12 s, 18 s, 24 s, … and stops at the 60 s horizon; its 30-minute heartbeat remains queued (`due = 1,805,000 ms`). This does not change claude's result because its entry module still fails to parse.
- chatgpt.com's `#root` dump: 18 React Suspense comment markers, an empty hidden `<span>`, an empty hidden `<div inert>`, and one empty visible overlay `<div>` — no text at all. The raw server HTML is the same, so it is a pre-hydration shell, not a legitimate minimal logged-out page.
- chatgpt.com's drain hang was fixed by making `appendChild`/`insertBefore` real DOM moves; React 19's SSR reveal loop depends on `insertBefore` detaching the node from its old parent.
- Probe-only flags: `NOC_PROBE_URL` (single ad-hoc target), `NOC_PROBE_RENDER`, `NOC_PROBE_TARGET`, `NOC_PROBE_CHATGPT_ONLY`, `NOC_PROBE_OUTPUT`, `NOC_PROBE_LABEL`, `NOC_PROBE_PHASE_LOG` (phase boundaries + per-step drain log), `NOC_PROBE_JS_LOG` (forward JS `console.*` to stderr), `NOC_PROBE_DUMP_INLINE` (writes `probe_script_N.js` + `probe_scripts.txt`), `NOC_PROBE_FULL_STACK`, `NOC_PROBE_QJS_STACK_BYTES`, and the `NOC_MODULE_BUDGET_*` overrides. The library event loop remains the real timer/fetch loop.

---

## Crate versions

| Crate | Version | Notes |
|---|---|---|
| rquickjs | 0.15 | QuickJS-NG bindings; feature `full`; bundles QuickJS-NG 0.18.0 |
| reqwest | 0.12 | async + blocking; `rustls-tls`, `stream`; no OpenSSL |
| futures-util | 0.3 | `StreamExt` for `bytes_stream()` |
| html5ever | 0.40 | HTML5 parser |
| markup5ever_rcdom | 0.40 | DOM tree; `Handle = Rc<Node>` |
| url | 2 | Rust URL parser backing the JS `URL` constructor |
| serde_json | 1 | JSON bridge for URL/crypto components and interactive snapshots |
| serde | 1 | `Deserialize`/`Serialize` for interactive element/snapshot data |
| p256 | 0.13 | ECDSA P-256 signing/verification for `crypto.subtle` |
| sha2 | 0.10 | SHA-256 for `crypto.subtle.digest` and ECDSA hashing |
| rand_core | 0.6 | `OsRng` for ECDSA key generation |
| anyhow | 1 | Error propagation |
| tokio | 1 | `rt`, `rt-multi-thread`, `macros`, `time`, `net`, `io-util`, `sync` |
| ratatui | 0.30 | TUI widgets/terminal backend; `crossterm` feature |
| crossterm | 0.29 | Raw mode, alternate screen, key events |

---

## Running tests

```powershell
cd c:\Users\Anand\Desktop\noc
cargo test                              # 21 lib + 24 noc bin + 109 integration + 4 worker tests
cargo test --test real_site_test -- --ignored   # network: React/Svelte TodoMVC end-to-end
cargo run --bin noc -- https://todomvc.com/examples/react/dist/   # interactive TUI
cargo run --bin noc -- --demo https://todomvc.com/examples/react/dist/  # scripted smoke test
cargo run --example probe_sites         # regenerate missing_apis.md (default budget)
cargo run --bin noc-spike -- --render https://todomvc.com/examples/react/dist/   # crude visible text
```

Bounded module-graph re-run:

```powershell
$env:NOC_MODULE_BUDGET_MODULES=200
$env:NOC_MODULE_BUDGET_BYTES=83886080   # 80 MiB
$env:NOC_MODULE_BUDGET_DEPTH=32
cargo run --example probe_sites
```
