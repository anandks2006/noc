/// NOC spike pipeline — reusable library entry point.
///
/// Pipeline:
///   1. Parse HTML (html5ever + markup5ever_rcdom)
///   2. Collect inline <script> bodies, visible text, and every element/text/comment node
///   3. Set up one QuickJS context with a DOM tree hydrated from the parsed source,
///      plus Rust-backed timers/fetch/URL/performance bridges
///   4. Run all synchronous inline scripts in document order in that shared
///      context; classic scripts use sloppy mode like a real page load
///   5. Run the single-threaded blocking event loop:
///      - Drain QuickJS microtasks (`ctx.drain_jobs()`)
///      - Find pending timer with earliest due time (`(Instant, id)`)
///      - Sleep until due, fire callback, drain new microtasks
///      - Repeat until no pending timers/fetches/stream reads remain
///   6. Return final `document.body.innerText`
///
/// DOM mock surface:
///   - Every element/text/comment node parsed from the source is registered with
///     tag/id/attributes/data and real parent/child/sibling links
///   - `document.{body,head,documentElement,getElementById,querySelector,querySelectorAll}`
///   - Element `{getAttribute,setAttribute,removeAttribute,hasAttribute,dataset,classList}`
///   - Text/comment `{data,nodeValue}` (React streaming SSR markers)
///   - `document.createElement(tag)` / `createTextNode(text)` / `createComment(text)`
///   - `document.querySelector(sel)` — `#id`, `.class`, `tag`, `tag#id.class`,
///     and simple `[attr]` / `[attr=value]` selectors
///   - `setTimeout(fn, ms)` / `clearTimeout(id)` — real wall-clock timers
///   - `requestAnimationFrame` / `cancelAnimationFrame` — timer-backed stubs
///   - `URL` — backed by Rust's `url` crate (`.href`, `.pathname`, `.search`,
///     `.hostname`, plus origin/protocol/host/port/hash)
///   - `performance.now()` — monotonic milliseconds; `performance.mark(name)`
///     records the call only (no real User Timing semantics)
///   - `ReadableStream` / `TextEncoderStream` / `TextDecoder`; `fetch()` bodies are the same
///     stream type, with a native Rust byte source behind `getReader()`
///   - `window` / `self` — alias for `globalThis`
///
/// [`install_module_loader`] provides recursive ES module fetching for the probe;
/// `run_pipeline` itself still only executes classic inline scripts.
///
/// NOT IMPLEMENTED (explicitly out of scope for this spike):
///   - `XMLHttpRequest`
///   - `setInterval` / `clearInterval`
///   - Full CSS selector engine (pseudo-classes, combinators, `:has`, etc.)
///   - Full DOM tree mutation/layout, `innerHTML` parsing, event bubbling
///   - ES modules in `run_pipeline` (the probe handles them separately)
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::default::Default;
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};

use html5ever::driver::parse_document;
use html5ever::tendril::TendrilSink;
// markup5ever_rcdom v0.40: Handle = Rc<Node>; fields accessed directly (no .borrow() on Handle)
use markup5ever_rcdom::{Handle, NodeData, RcDom};

use p256::ecdsa::signature::{Signer, Verifier};
use p256::ecdsa::{Signature, SigningKey, VerifyingKey};
use rand_core::OsRng;
use sha2::{Digest, Sha256};

use rquickjs::context::EvalOptions;
use rquickjs::loader::{ImportAttributes, Loader, Resolver};
use rquickjs::module::Declared;
use rquickjs::{
    Context, Ctx, Error as QjsError, Function, Module, Persistent, Result as QjsResult, Runtime,
};

pub mod adblock;
pub mod dom;
pub mod eink;
pub mod interactive;
pub mod pixel;
pub mod security;
mod worker;

/// OS thread stack used for the whole pipeline. QuickJS executes deep
/// synchronous module-initialisation chains (for example rspack's
/// `__webpack_require__` graph) that can exhaust a default Windows thread stack
/// before QuickJS's own stack check fires.
pub const PIPELINE_THREAD_STACK_SIZE: usize = 64 * 1024 * 1024;

/// QuickJS execution stack. This is large enough for legitimate deep module
/// graphs seen in real bundles, while still turning genuinely unbounded
/// recursion into a catchable `RangeError`.
pub const DEFAULT_JS_STACK_SIZE: usize = 4 * 1024 * 1024;

/// Default synchronous-script time budget. A tight loop is interrupted after
/// this and surfaces as a recoverable "page unresponsive" error.
pub const DEFAULT_SCRIPT_BUDGET_MS: u64 = 3000;
/// Initial page scripts (bundles/modules) are allowed a larger one-shot budget:
/// the TUI is now isolated in another process, so a slow page cannot freeze
/// the terminal and `q` can kill the worker.
pub const DEFAULT_LOAD_SCRIPT_BUDGET_MS: u64 = 15_000;
pub const DEFAULT_SNAPSHOT_BUDGET_MS: u64 = 15_000;

static SCRIPT_BUDGET_ORIGIN: OnceLock<Instant> = OnceLock::new();

thread_local! {
    static SCRIPT_DEADLINE_MS: Cell<u64> = const { Cell::new(0) };
    static SCRIPT_BUDGET_TRIPPED: Cell<bool> = const { Cell::new(false) };
    static SCRIPT_BUDGET_OVERRIDE_MS: Cell<Option<u64>> = const { Cell::new(None) };
    static SCRIPT_LAST_BUDGET_MS: Cell<u64> = const { Cell::new(DEFAULT_SCRIPT_BUDGET_MS) };
    /// True while the initial document is loading. Timers and microtasks that
    /// run before the `load` event get the larger load budget, matching the
    /// browser behavior where startup work is not treated as an interactive
    /// command.
    static INITIAL_LOAD_PHASE: Cell<bool> = const { Cell::new(false) };
}

pub(crate) fn set_initial_load_phase(active: bool) {
    INITIAL_LOAD_PHASE.with(|c| c.set(active));
}

pub(crate) fn in_initial_load_phase() -> bool {
    INITIAL_LOAD_PHASE.with(|c| c.get())
}

struct InitialLoadPhaseGuard;

impl InitialLoadPhaseGuard {
    fn enter() -> Self {
        set_initial_load_phase(true);
        Self
    }
}

impl Drop for InitialLoadPhaseGuard {
    fn drop(&mut self) {
        set_initial_load_phase(false);
    }
}

fn budget_now_ms() -> u64 {
    SCRIPT_BUDGET_ORIGIN
        .get_or_init(Instant::now)
        .elapsed()
        .as_millis() as u64
}

fn script_budget_ms() -> u64 {
    if let Some(ms) = SCRIPT_BUDGET_OVERRIDE_MS.with(|c| c.get()) {
        return ms;
    }
    std::env::var("NOC_SCRIPT_BUDGET_MS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_SCRIPT_BUDGET_MS)
}

fn load_script_budget_ms() -> u64 {
    if let Some(ms) = SCRIPT_BUDGET_OVERRIDE_MS.with(|c| c.get()) {
        return ms;
    }
    std::env::var("NOC_LOAD_SCRIPT_BUDGET_MS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_LOAD_SCRIPT_BUDGET_MS)
}

fn snapshot_budget_ms() -> u64 {
    if let Some(ms) = SCRIPT_BUDGET_OVERRIDE_MS.with(|c| c.get()) {
        return ms;
    }
    std::env::var("NOC_SNAPSHOT_BUDGET_MS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_SNAPSHOT_BUDGET_MS)
}

#[cfg(test)]
fn set_script_budget_override(ms: Option<u64>) {
    SCRIPT_BUDGET_OVERRIDE_MS.with(|c| c.set(ms));
}

/// Arms a wall-clock deadline for the current thread. `0` budget disables it.
pub(crate) struct ScriptBudgetGuard {
    previous: u64,
}

impl ScriptBudgetGuard {
    pub(crate) fn arm() -> Self {
        if in_initial_load_phase() {
            Self::arm_load()
        } else {
            Self::arm_ms(script_budget_ms())
        }
    }

    pub(crate) fn arm_load() -> Self {
        Self::arm_ms(load_script_budget_ms())
    }

    pub(crate) fn arm_snapshot() -> Self {
        Self::arm_ms(snapshot_budget_ms())
    }

    fn arm_ms(budget: u64) -> Self {
        let previous = SCRIPT_DEADLINE_MS.with(|c| c.replace(0));
        SCRIPT_BUDGET_TRIPPED.with(|c| c.set(false));
        SCRIPT_LAST_BUDGET_MS.with(|c| c.set(budget));
        if budget > 0 {
            SCRIPT_DEADLINE_MS.with(|c| c.set(budget_now_ms().saturating_add(budget)));
        }
        Self { previous }
    }
}

impl Drop for ScriptBudgetGuard {
    fn drop(&mut self) {
        SCRIPT_DEADLINE_MS.with(|c| c.set(self.previous));
    }
}

pub(crate) fn budget_tripped() -> bool {
    SCRIPT_BUDGET_TRIPPED.with(|c| c.get())
}

/// Blocking host work inside an armed eval (module downloads) must not count
/// against the JS time budget.
fn extend_script_budget(elapsed: Duration) {
    let deadline = SCRIPT_DEADLINE_MS.with(|c| c.get());
    if deadline > 0 {
        SCRIPT_DEADLINE_MS.with(|c| c.set(deadline.saturating_add(elapsed.as_millis() as u64)));
    }
}

pub fn page_unresponsive_error(reason: &str) -> anyhow::Error {
    let budget = SCRIPT_LAST_BUDGET_MS.with(|c| c.get());
    anyhow::anyhow!(
        "page unresponsive: synchronous JavaScript exceeded the time budget ({} ms). Set NOC_SCRIPT_BUDGET_MS=0 (or NOC_LOAD_SCRIPT_BUDGET_MS=0 for initial page scripts) to disable. [{}]",
        budget,
        reason
    )
}

pub fn is_page_unresponsive(err: &anyhow::Error) -> bool {
    format!("{err:#}").contains("page unresponsive")
}

fn eval_void_with_budget(ctx: &Ctx<'_>, code: &str) -> anyhow::Result<()> {
    let guard = ScriptBudgetGuard::arm();
    let result = ctx.eval::<(), _>(code);
    let tripped = budget_tripped();
    drop(guard);
    if tripped {
        return Err(page_unresponsive_error("lifecycle eval"));
    }
    result.map_err(|e| anyhow::anyhow!("{}", qjs_error_string(ctx, e)))
}

fn drain_jobs_with_budget(ctx: &Ctx<'_>) -> anyhow::Result<()> {
    let guard = ScriptBudgetGuard::arm();
    let result = ctx.drain_jobs();
    let tripped = budget_tripped();
    drop(guard);
    if tripped {
        return Err(page_unresponsive_error("microtask"));
    }
    result.map_err(|e| anyhow::anyhow!("{e}"))
}

fn log_unless_unresponsive(result: anyhow::Result<()>, label: &str) -> anyhow::Result<()> {
    match result {
        Ok(()) => Ok(()),
        Err(e) if is_page_unresponsive(&e) => Err(e),
        Err(e) => {
            eprintln!("[noc-spike] {label}: {e}");
            Ok(())
        }
    }
}

fn call_with_budget<'js, F>(f: F) -> (Result<rquickjs::Value<'js>, rquickjs::Error>, bool)
where
    F: FnOnce() -> Result<rquickjs::Value<'js>, rquickjs::Error>,
{
    let guard = ScriptBudgetGuard::arm();
    let result = f();
    let tripped = budget_tripped();
    drop(guard);
    (result, tripped)
}

fn install_script_budget(rt: &Runtime) {
    rt.set_interrupt_handler(Some(Box::new(|| {
        let deadline = SCRIPT_DEADLINE_MS.with(|c| c.get());
        if deadline == 0 {
            return false;
        }
        if budget_now_ms() >= deadline {
            SCRIPT_BUDGET_TRIPPED.with(|c| c.set(true));
            SCRIPT_DEADLINE_MS.with(|c| c.set(0));
            true
        } else {
            false
        }
    })));
}

/// Default QuickJS heap cap. A page that exceeds this fails with a recoverable
/// error instead of consuming all system memory.
pub const DEFAULT_JS_HEAP_MB: usize = 512;

fn js_heap_limit_bytes() -> usize {
    std::env::var("NOC_JS_HEAP_MB")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|mb| *mb > 0)
        .unwrap_or(DEFAULT_JS_HEAP_MB)
        .saturating_mul(1024 * 1024)
}

/// Install a promise-rejection tracker that logs unhandled rejections and
/// returns a counter tests can observe.
pub fn install_rejection_tracker(rt: &Runtime) -> std::sync::Arc<std::sync::atomic::AtomicUsize> {
    let count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = std::sync::Arc::clone(&count);
    rt.set_host_promise_rejection_tracker(Some(Box::new(move |ctx, promise, reason, handled| {
        if handled {
            return;
        }
        counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let text = if let Some(string) = reason.as_string() {
            string.to_string().unwrap_or_default()
        } else if let Some(exception) = reason.as_exception() {
            format!("{exception}")
        } else {
            format!("{reason:?}")
        };
        // Deliver the browser `unhandledrejection` event to page code
        // when the DOM shims are installed. The host log remains as the
        // fallback for pages/tests without listeners.
        let delivered = ctx
            .globals()
            .get::<_, rquickjs::Function>("__noc_dispatch_unhandled_rejection__")
            .and_then(|dispatch| dispatch.call::<_, bool>((promise, reason)))
            .unwrap_or(false);
        if !delivered {
            eprintln!("[js unhandled rejection] {text}");
        }
    })));
    count
}

/// Create a QuickJS runtime with NOC's production stack and heap limits applied.
pub fn new_js_runtime() -> QjsResult<Runtime> {
    let rt = new_js_runtime_with_heap(js_heap_limit_bytes())?;
    let _ = install_rejection_tracker(&rt);
    install_script_budget(&rt);
    Ok(rt)
}

fn new_js_runtime_with_heap(heap_bytes: usize) -> QjsResult<Runtime> {
    let rt = Runtime::new()?;
    rt.set_max_stack_size(DEFAULT_JS_STACK_SIZE);
    if heap_bytes > 0 {
        rt.set_memory_limit(heap_bytes);
    }
    Ok(rt)
}

fn heap_used(rt: &Runtime) -> usize {
    let usage = rt.memory_usage();
    (usage.memory_used_size.max(0) as usize).max(usage.malloc_size.max(0) as usize)
}

fn is_heap_oom(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("out of memory") || lower.contains("memory limit")
}

fn page_too_heavy_error(reason: &str) -> anyhow::Error {
    anyhow::anyhow!(
        "page too heavy: JavaScript heap limit reached ({} MiB). Raise NOC_JS_HEAP_MB or try a lighter page. [{reason}]",
        js_heap_limit_bytes() / (1024 * 1024)
    )
}

/// QuickJS reports allocation failure as an exception with an empty message, so
/// classify it by how close the heap is to the configured cap.
fn heap_error_if_exhausted(err: anyhow::Error, used: usize, limit: usize) -> anyhow::Error {
    if limit > 0 && used >= limit.saturating_mul(95) / 100 {
        anyhow::anyhow!(
            "page too heavy: JavaScript heap limit reached (~{} MiB used of {} MiB). Raise NOC_JS_HEAP_MB or try a lighter page. [{err:#}]",
            used / (1024 * 1024),
            limit / (1024 * 1024)
        )
    } else {
        err
    }
}

/// Format an engine error for the UI. The heap cap is expected in normal use
/// on very heavy pages, so it gets an actionable message.
pub fn describe_pipeline_error(err: &anyhow::Error) -> String {
    let text = format!("{err:#}");
    let lower = text.to_ascii_lowercase();
    if lower.contains("page too heavy") {
        return text;
    }
    if lower.contains("out of memory")
        || lower.contains("memory limit")
        || lower.contains("heap limit")
    {
        return page_too_heavy_error(&text).to_string();
    }
    text
}

const BROWSER_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/156.0.0.0 Safari/537.36";

// ─── Profile and HTTP cache ──────────────────────────────────────────────────
//
// Persistence is opt-in through `NOC_PROFILE_DIR` (the TUI sets a default
// profile path unless `NOC_NO_PROFILE` is set). Library users/tests keep the
// previous in-memory behavior unless they opt in.

fn profile_root() -> Option<std::path::PathBuf> {
    let value = std::env::var_os("NOC_PROFILE_DIR")?;
    if value.is_empty() {
        return None;
    }
    let path = std::path::PathBuf::from(value);
    std::fs::create_dir_all(&path).ok()?;
    Some(path)
}

fn http_cache_dir() -> Option<std::path::PathBuf> {
    if std::env::var("NOC_HTTP_CACHE").ok().as_deref() == Some("0") {
        return None;
    }
    if let Some(dir) = std::env::var_os("NOC_HTTP_CACHE_DIR") {
        let path = std::path::PathBuf::from(dir);
        std::fs::create_dir_all(&path).ok()?;
        return Some(path);
    }
    let path = profile_root()?.join("http-cache");
    std::fs::create_dir_all(&path).ok()?;
    Some(path)
}

fn http_cache_max_bytes() -> u64 {
    std::env::var("NOC_HTTP_CACHE_MB")
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .unwrap_or(128)
        .saturating_mul(1024 * 1024)
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn cache_key(url: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    url.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
struct HttpCacheMeta {
    etag: Option<String>,
    last_modified: Option<String>,
    max_age: u64,
    stored_unix: u64,
}

struct HttpCache {
    dir: Option<std::path::PathBuf>,
    max_bytes: u64,
}

impl HttpCache {
    fn new() -> Self {
        Self {
            dir: http_cache_dir(),
            max_bytes: http_cache_max_bytes(),
        }
    }

    fn read(&self, key: &str) -> Option<(HttpCacheMeta, String)> {
        let dir = self.dir.as_ref()?;
        let meta = std::fs::read_to_string(dir.join(format!("{key}.meta"))).ok()?;
        let meta: HttpCacheMeta = serde_json::from_str(&meta).ok()?;
        let body = std::fs::read_to_string(dir.join(format!("{key}.body"))).ok()?;
        Some((meta, body))
    }

    fn write(&self, key: &str, meta: &HttpCacheMeta, body: &str) {
        let Some(dir) = self.dir.as_ref() else {
            return;
        };
        if body.len() as u64 > self.max_bytes / 4 {
            return;
        }
        let _ = std::fs::write(dir.join(format!("{key}.body")), body.as_bytes());
        if let Ok(meta_json) = serde_json::to_string(meta) {
            let _ = std::fs::write(dir.join(format!("{key}.meta")), meta_json);
        }
        self.prune();
    }

    fn prune(&self) {
        let Some(dir) = self.dir.as_ref() else {
            return;
        };
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let mut files: Vec<(u64, u64, std::path::PathBuf)> = Vec::new();
        let mut total = 0u64;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("body") {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            let size = meta.len();
            let modified = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);
            total = total.saturating_add(size);
            files.push((modified, size, path));
        }
        if total <= self.max_bytes {
            return;
        }
        files.sort_by_key(|(modified, _, _)| *modified);
        for (_, size, path) in files {
            let meta_path = path.with_extension("meta");
            let _ = std::fs::remove_file(&path);
            let _ = std::fs::remove_file(meta_path);
            total = total.saturating_sub(size);
            if total <= self.max_bytes {
                break;
            }
        }
    }
}

fn http_cache() -> &'static std::sync::Mutex<HttpCache> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<HttpCache>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(HttpCache::new()))
}

fn cache_control_directives(headers: &reqwest::header::HeaderMap) -> Vec<String> {
    let mut out = Vec::new();
    for value in headers.get_all(reqwest::header::CACHE_CONTROL) {
        if let Ok(text) = value.to_str() {
            for part in text.split(',') {
                let part = part.trim().to_ascii_lowercase();
                if !part.is_empty() {
                    out.push(part);
                }
            }
        }
    }
    out
}

fn cache_control_max_age(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    for directive in cache_control_directives(headers) {
        if let Some(value) = directive.strip_prefix("max-age=") {
            if let Ok(seconds) = value.trim().parse::<u64>() {
                return Some(seconds);
            }
        }
    }
    None
}

fn response_is_cacheable(headers: &reqwest::header::HeaderMap) -> bool {
    let directives = cache_control_directives(headers);
    if directives.iter().any(|d| d == "no-store") {
        return false;
    }
    if headers.get(reqwest::header::SET_COOKIE).is_some() {
        return false;
    }
    if let Some(vary) = headers
        .get(reqwest::header::VARY)
        .and_then(|v| v.to_str().ok())
    {
        let vary = vary.to_ascii_lowercase();
        if vary.contains('*') || vary.contains("cookie") || vary.contains("authorization") {
            return false;
        }
    }
    let has_validator = headers.get(reqwest::header::ETAG).is_some()
        || headers.get(reqwest::header::LAST_MODIFIED).is_some();
    has_validator || cache_control_max_age(headers).unwrap_or(0) > 0
}

/// Fetch text over HTTP with a small on-disk cache.
///
/// The cache honours `Cache-Control: no-store`, `Vary` and `Set-Cookie`, and
/// revalidates with `ETag`/`Last-Modified` when a response is stale. It is
/// intentionally limited to cacheable GET text resources; the JS `fetch()`
/// path keeps its own streaming/CORS semantics.
fn http_get_text_cached(client: &reqwest::blocking::Client, url: &str) -> anyhow::Result<String> {
    http_get_text_cached_in(client, url, http_cache())
}

/// Decode a response body according to its `Content-Encoding`. Some CDNs serve
/// stored-gzip scripts even when the client did not advertise gzip, so relying
/// on the absence of an `Accept-Encoding` header is not sufficient.
fn decode_http_content_encoding(
    headers: &reqwest::header::HeaderMap,
    raw: Vec<u8>,
) -> anyhow::Result<Vec<u8>> {
    let encoding = headers
        .get(reqwest::header::CONTENT_ENCODING)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    decode_content_encoding(&encoding, raw)
}

fn decode_content_encoding(encoding: &str, raw: Vec<u8>) -> anyhow::Result<Vec<u8>> {
    use std::io::Read;
    if raw.is_empty() || encoding.is_empty() || encoding == "identity" {
        return Ok(raw);
    }
    // Content-Encoding can list multiple codings; decode from the last applied
    // backwards, as required by RFC 9110.
    let mut data = raw;
    for coding in encoding.split(',').map(str::trim).rev() {
        let mut decoded = Vec::new();
        match coding {
            "gzip" | "x-gzip" => {
                let mut decoder = flate2::read::MultiGzDecoder::new(data.as_slice());
                decoder
                    .read_to_end(&mut decoded)
                    .map_err(|e| anyhow::anyhow!("gzip decode failed: {e}"))?;
            }
            "deflate" => {
                let mut decoder = flate2::read::ZlibDecoder::new(data.as_slice());
                if decoder.read_to_end(&mut decoded).is_err() {
                    decoded.clear();
                    let mut fallback = flate2::read::DeflateDecoder::new(data.as_slice());
                    fallback
                        .read_to_end(&mut decoded)
                        .map_err(|e| anyhow::anyhow!("deflate decode failed: {e}"))?;
                }
            }
            "br" => {
                let mut decoder = brotli::Decompressor::new(data.as_slice(), 4096);
                decoder
                    .read_to_end(&mut decoded)
                    .map_err(|e| anyhow::anyhow!("brotli decode failed: {e}"))?;
            }
            other => {
                // Unknown coding: leave the payload untouched rather than
                // corrupting it; the caller will report parse errors if any.
                let _ = other;
                return Ok(data);
            }
        }
        data = decoded;
    }
    Ok(data)
}

/// Shared decoded-byte sink used by the incremental `fetch()` stream decoder.
/// Decoders write into this buffer; the stream task drains it after each input
/// chunk so `Response.body` yields decompressed text incrementally.
struct DecodedSink(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for DecodedSink {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if let Ok(mut output) = self.0.lock() {
            output.extend_from_slice(buf);
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn take_decoded(sink: &std::sync::Arc<std::sync::Mutex<Vec<u8>>>) -> Vec<u8> {
    sink.lock()
        .map(|mut output| std::mem::take(&mut *output))
        .unwrap_or_default()
}

/// Incremental HTTP stream decoder for async `fetch()` response bodies.
///
/// Gzip and brotli decode chunk by chunk; deflate and multi-coding headers are
/// buffered until EOF and decoded with the same routine as blocking loads. The
/// identity path returns each network chunk unchanged, preserving stream chunk
/// boundaries for uncompressed responses.
enum HttpStreamDecoder {
    Identity,
    Gzip {
        decoder: Box<flate2::write::GzDecoder<DecodedSink>>,
        sink: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
    },
    Brotli {
        decoder: Box<brotli::DecompressorWriter<DecodedSink>>,
        sink: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
    },
    DeflateProbe {
        raw: Vec<u8>,
    },
    DeflateZlib {
        decoder: Box<flate2::write::ZlibDecoder<DecodedSink>>,
        sink: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
    },
    DeflateRaw {
        decoder: Box<flate2::write::DeflateDecoder<DecodedSink>>,
        sink: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
    },
    Buffered {
        encoding: String,
        raw: Vec<u8>,
    },
}

/// Incremental UTF-8 decoder for streamed fetch chunks. Complete prefixes are
/// returned immediately; an incomplete trailing code point is buffered until
/// the next chunk so multi-byte characters split across chunks survive.
#[derive(Default)]
struct Utf8StreamDecoder {
    pending: Vec<u8>,
}

impl Utf8StreamDecoder {
    fn push(&mut self, bytes: &[u8]) -> String {
        self.pending.extend_from_slice(bytes);
        if self.pending.is_empty() {
            return String::new();
        }
        match std::str::from_utf8(&self.pending) {
            Ok(text) => {
                let out = text.to_string();
                self.pending.clear();
                out
            }
            Err(error) => {
                let valid = error.valid_up_to();
                let out = String::from_utf8_lossy(&self.pending[..valid]).into_owned();
                if error.error_len().is_none() {
                    self.pending.drain(..valid);
                    out
                } else {
                    let rest = String::from_utf8_lossy(&self.pending[valid..]).into_owned();
                    self.pending.clear();
                    format!("{out}{rest}")
                }
            }
        }
    }

    fn finish(&mut self) -> String {
        if self.pending.is_empty() {
            return String::new();
        }
        let rest = std::mem::take(&mut self.pending);
        String::from_utf8_lossy(&rest).into_owned()
    }
}

impl HttpStreamDecoder {
    fn from_headers(headers: &reqwest::header::HeaderMap) -> Self {
        let encoding = headers
            .get(reqwest::header::CONTENT_ENCODING)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        let codings: Vec<&str> = encoding
            .split(',')
            .map(str::trim)
            .filter(|coding| !coding.is_empty())
            .collect();
        if codings.is_empty() || (codings.len() == 1 && codings[0] == "identity") {
            return Self::Identity;
        }
        if codings.len() == 1 && matches!(codings[0], "gzip" | "x-gzip") {
            let sink = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            return Self::Gzip {
                decoder: Box::new(flate2::write::GzDecoder::new(DecodedSink(sink.clone()))),
                sink,
            };
        }
        if codings.len() == 1 && codings[0] == "br" {
            let sink = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            return Self::Brotli {
                decoder: Box::new(brotli::DecompressorWriter::new(
                    DecodedSink(sink.clone()),
                    4096,
                )),
                sink,
            };
        }
        if codings.len() == 1 && codings[0] == "deflate" {
            return Self::DeflateProbe { raw: Vec::new() };
        }
        Self::Buffered {
            encoding,
            raw: Vec::new(),
        }
    }

    fn push(&mut self, data: &[u8]) -> std::io::Result<Vec<u8>> {
        use std::io::Write;
        if let Self::DeflateProbe { raw } = self {
            raw.extend_from_slice(data);
            if raw.len() < 2 {
                return Ok(Vec::new());
            }
            let pending = std::mem::take(raw);
            let cmf = pending[0];
            let flg = pending[1];
            let zlib_header = (cmf & 0x0f) == 8
                && (cmf >> 4) <= 7
                && (((cmf as u16) << 8) | flg as u16).is_multiple_of(31);
            let sink = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            if zlib_header {
                let mut decoder =
                    Box::new(flate2::write::ZlibDecoder::new(DecodedSink(sink.clone())));
                decoder.write_all(&pending)?;
                decoder.flush()?;
                *self = Self::DeflateZlib {
                    decoder,
                    sink: sink.clone(),
                };
            } else {
                let mut decoder = Box::new(flate2::write::DeflateDecoder::new(DecodedSink(
                    sink.clone(),
                )));
                decoder.write_all(&pending)?;
                decoder.flush()?;
                *self = Self::DeflateRaw {
                    decoder,
                    sink: sink.clone(),
                };
            }
            return Ok(take_decoded(&sink));
        }
        match self {
            Self::Identity => Ok(data.to_vec()),
            Self::Gzip { decoder, sink } => {
                decoder.write_all(data)?;
                decoder.flush()?;
                Ok(take_decoded(sink))
            }
            Self::Brotli { decoder, sink } => {
                decoder.write_all(data)?;
                decoder.flush()?;
                Ok(take_decoded(sink))
            }
            Self::DeflateZlib { decoder, sink } => {
                decoder.write_all(data)?;
                decoder.flush()?;
                Ok(take_decoded(sink))
            }
            Self::DeflateRaw { decoder, sink } => {
                decoder.write_all(data)?;
                decoder.flush()?;
                Ok(take_decoded(sink))
            }
            Self::DeflateProbe { raw } => {
                raw.extend_from_slice(data);
                Ok(Vec::new())
            }
            Self::Buffered { raw, .. } => {
                raw.extend_from_slice(data);
                Ok(Vec::new())
            }
        }
    }

    fn finish(&mut self) -> std::io::Result<Vec<u8>> {
        match self {
            Self::Identity => Ok(Vec::new()),
            Self::Gzip { decoder, sink } => {
                decoder
                    .try_finish()
                    .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
                Ok(take_decoded(sink))
            }
            Self::Brotli { decoder, sink } => {
                decoder
                    .close()
                    .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
                Ok(take_decoded(sink))
            }
            Self::DeflateZlib { decoder, sink } => {
                decoder
                    .try_finish()
                    .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
                Ok(take_decoded(sink))
            }
            Self::DeflateRaw { decoder, sink } => {
                decoder
                    .try_finish()
                    .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
                Ok(take_decoded(sink))
            }
            Self::DeflateProbe { raw } => {
                let raw = std::mem::take(raw);
                decode_content_encoding("deflate", raw).map_err(|e| {
                    std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string())
                })
            }
            Self::Buffered { encoding, raw } => {
                let raw = std::mem::take(raw);
                decode_content_encoding(encoding, raw).map_err(|e| {
                    std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string())
                })
            }
        }
    }
}

fn http_get_text_cached_in(
    client: &reqwest::blocking::Client,
    url: &str,
    cache: &std::sync::Mutex<HttpCache>,
) -> anyhow::Result<String> {
    if let Some(reason) = crate::security::request_blocked_reason(url) {
        return Err(anyhow::anyhow!("{reason}: {url}"));
    }
    let key = cache_key(url);
    let cached = cache.lock().ok().and_then(|cache| cache.read(&key));
    if let Some((meta, body)) = &cached {
        if meta.max_age > 0 && unix_now() < meta.stored_unix.saturating_add(meta.max_age) {
            return Ok(body.clone());
        }
    }

    let mut request = client.get(url);
    if let Some((meta, _)) = &cached {
        if let Some(etag) = &meta.etag {
            request = request.header(reqwest::header::IF_NONE_MATCH, etag);
        }
        if let Some(last_modified) = &meta.last_modified {
            request = request.header(reqwest::header::IF_MODIFIED_SINCE, last_modified);
        }
    }
    let response = request.send()?;
    if response.status() == reqwest::StatusCode::NOT_MODIFIED {
        if let Some((mut meta, body)) = cached {
            meta.stored_unix = unix_now();
            if let Some(max_age) = cache_control_max_age(response.headers()) {
                meta.max_age = max_age;
            }
            if let Ok(cache) = cache.lock() {
                cache.write(&key, &meta, &body);
            }
            return Ok(body);
        }
        anyhow::bail!("304 without a cached body for {url}");
    }
    let status = response.status();
    if !status.is_success() {
        anyhow::bail!("HTTP {} for {}", status.as_u16(), url);
    }
    let headers = response.headers().clone();
    let raw = response.bytes()?.to_vec();
    let decoded = decode_http_content_encoding(&headers, raw)?;
    let body = String::from_utf8_lossy(&decoded).into_owned();
    if response_is_cacheable(&headers) {
        let meta = HttpCacheMeta {
            etag: headers
                .get(reqwest::header::ETAG)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string),
            last_modified: headers
                .get(reqwest::header::LAST_MODIFIED)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string),
            max_age: cache_control_max_age(&headers).unwrap_or(0),
            stored_unix: unix_now(),
        };
        if let Ok(cache) = cache.lock() {
            cache.write(&key, &meta, &body);
        }
    }
    Ok(body)
}

/// Fetch a stylesheet body (http/https, or a local `file://` path).
fn css_import_spans(css: &str) -> Vec<(usize, usize, String)> {
    let lower = css.to_ascii_lowercase();
    let mut spans = Vec::new();
    let mut search_from = 0usize;
    while let Some(found) = lower[search_from..].find("@import") {
        let start = search_from + found;
        let Some(end_offset) = lower[start..].find(';') else {
            break;
        };
        let end = start + end_offset + 1;
        let body = &css[start + "@import".len()..end - 1];
        let body = body.trim();
        let target = if let Some(rest) = body
            .strip_prefix("url(")
            .or_else(|| body.strip_prefix("URL("))
        {
            let close = rest.find(')').unwrap_or(rest.len());
            rest[..close]
                .trim()
                .trim_matches(|ch| ch == '"' || ch == '\'')
                .to_string()
        } else if (body.starts_with('"') && body.len() >= 2)
            || (body.starts_with('\'') && body.len() >= 2)
        {
            let quote = body.chars().next().unwrap_or('"');
            let inner = &body[1..];
            inner
                .find(quote)
                .map(|end| inner[..end].to_string())
                .unwrap_or_default()
        } else {
            body.split_whitespace().next().unwrap_or("").to_string()
        };
        if !target.is_empty() {
            spans.push((start, end, target));
        }
        search_from = end;
    }
    spans
}

fn expand_css_imports(css: &str, base: Option<&str>, depth: usize, budget: &mut usize) -> String {
    let imports = css_import_spans(css);
    if imports.is_empty() {
        return css.to_string();
    }
    let mut out = String::new();
    let mut cursor = 0usize;
    for (start, end, target) in imports {
        if start < cursor {
            continue;
        }
        out.push_str(&css[cursor..start]);
        cursor = end;
        if depth >= 6 {
            continue;
        }
        let resolved = if let Some(base) = base {
            if let Some(base_path) = base.strip_prefix("file://") {
                std::path::Path::new(base_path)
                    .parent()
                    .map(|dir| format!("file://{}", dir.join(&target).display()))
                    .unwrap_or_else(|| target.clone())
            } else {
                url::Url::parse(base)
                    .ok()
                    .and_then(|base| base.join(&target).ok())
                    .map(|url| url.to_string())
                    .unwrap_or_else(|| target.clone())
            }
        } else {
            target.clone()
        };
        if !(resolved.starts_with("http://")
            || resolved.starts_with("https://")
            || resolved.starts_with("file://"))
        {
            continue;
        }
        if let Ok(imported) = fetch_css_text(&resolved) {
            if imported.len() > 2 * 1024 * 1024 || *budget + imported.len() > 8 * 1024 * 1024 {
                continue;
            }
            *budget += imported.len();
            let expanded = expand_css_imports(&imported, Some(&resolved), depth + 1, budget);
            out.push_str(&expanded);
            out.push('\n');
        }
    }
    out.push_str(&css[cursor..]);
    out
}

fn fetch_css_text(url: &str) -> anyhow::Result<String> {
    if let Some(path) = url.strip_prefix("file://") {
        return Ok(std::fs::read_to_string(path)?);
    }
    http_get_text_cached(shared_blocking_client(), url)
}

/// Process-wide RFC 6265 cookie storage shared by document requests, external
/// scripts/modules, and `fetch()`.
///
/// Unlike `reqwest::cookie::Jar`, this keeps each cookie's attributes, so the
/// JavaScript `document.cookie` view can return server cookies that are visible
/// to scripts while hiding `HttpOnly` ones.
#[derive(Debug, Default)]
struct NocCookieStore {
    inner: std::sync::Mutex<cookie_store::CookieStore>,
}

impl NocCookieStore {
    fn profile_path() -> Option<std::path::PathBuf> {
        profile_root().map(|dir| dir.join("cookies.json"))
    }

    #[allow(deprecated)]
    fn load_from(&self, path: &std::path::Path) {
        let Ok(file) = std::fs::File::open(path) else {
            return;
        };
        if let Ok(loaded) = cookie_store::CookieStore::load_json(std::io::BufReader::new(file)) {
            if let Ok(mut store) = self.inner.lock() {
                *store = loaded;
            }
        }
    }

    #[allow(deprecated)]
    fn save_to(&self, path: &std::path::Path) {
        let Ok(store) = self.inner.lock() else {
            return;
        };
        if let Ok(file) = std::fs::File::create(path) {
            let mut writer = std::io::BufWriter::new(file);
            let _ = store.save_json(&mut writer);
        }
    }

    fn load_persisted(&self) {
        if let Some(path) = Self::profile_path() {
            self.load_from(&path);
        }
    }

    fn save_persisted(&self) {
        if let Some(path) = Self::profile_path() {
            self.save_to(&path);
        }
    }

    fn add_cookie_str(&self, value: &str, url: &url::Url) {
        let Ok(cookie) = cookie_store::RawCookie::parse(value.to_string()) else {
            eprintln!("[noc-spike] ignored unparsable cookie: {value}");
            return;
        };
        if let Ok(mut store) = self.inner.lock() {
            store.store_response_cookies(std::iter::once(cookie.into_owned()), url);
        }
        self.save_persisted();
    }

    /// The `document.cookie` value for `url`: matching, unexpired cookies minus
    /// `HttpOnly` ones. Path/Domain/Secure/expiry rules come from the store.
    fn document_cookie(&self, url: &url::Url) -> String {
        let Ok(store) = self.inner.lock() else {
            return String::new();
        };
        store
            .matches(url)
            .iter()
            .filter(|cookie| !cookie.http_only().unwrap_or(false))
            .map(|cookie| format!("{}={}", cookie.name(), cookie.value()))
            .collect::<Vec<_>>()
            .join("; ")
    }

    /// Test/diagnostics helper: the raw `Cookie` header a request would send.
    fn request_cookie_header(&self, url: &url::Url) -> Option<String> {
        self.request_cookie_header_for(url, false)
    }

    /// Request cookies, optionally applying SameSite request context. A
    /// cross-site subresource request must not send Strict/Lax cookies.
    fn request_cookie_header_for(&self, url: &url::Url, cross_site: bool) -> Option<String> {
        let store = self.inner.lock().ok()?;
        let value = store
            .matches(url)
            .iter()
            .filter(|cookie| {
                if !cross_site {
                    return true;
                }
                matches!(cookie.same_site(), None | Some(cookie::SameSite::None))
            })
            .map(|cookie| format!("{}={}", cookie.name(), cookie.value()))
            .collect::<Vec<_>>()
            .join("; ");
        (!value.is_empty()).then_some(value)
    }

    /// Store `Set-Cookie` response headers seen by an async fetch (which does
    /// not use a cookie-provider client).
    fn store_response_headers(&self, headers: &reqwest::header::HeaderMap, url: &url::Url) {
        for value in headers.get_all(reqwest::header::SET_COOKIE) {
            if let Ok(text) = value.to_str() {
                self.add_cookie_str(text, url);
            }
        }
    }
}

impl reqwest::cookie::CookieStore for NocCookieStore {
    fn set_cookies(
        &self,
        cookie_headers: &mut dyn Iterator<Item = &reqwest::header::HeaderValue>,
        url: &url::Url,
    ) {
        let parsed = cookie_headers
            .filter_map(|value| {
                std::str::from_utf8(value.as_bytes())
                    .ok()
                    .and_then(|text| cookie_store::RawCookie::parse(text.to_string()).ok())
                    .map(|cookie| cookie.into_owned())
            })
            .collect::<Vec<_>>();
        if std::env::var_os("NOC_TRACE_COOKIES").is_some() {
            eprintln!("[noc-cookie] set_cookies for {url}: {parsed:?}");
        }
        if let Ok(mut store) = self.inner.lock() {
            store.store_response_cookies(parsed.into_iter(), url);
        }
        self.save_persisted();
    }

    fn cookies(&self, url: &url::Url) -> Option<reqwest::header::HeaderValue> {
        let value = self.request_cookie_header(url)?;
        if std::env::var_os("NOC_TRACE_COOKIES").is_some() {
            eprintln!("[noc-cookie] sending for {url}: {value}");
        }
        reqwest::header::HeaderValue::from_str(&value).ok()
    }
}

fn cookie_jar() -> &'static std::sync::Arc<NocCookieStore> {
    static JAR: std::sync::OnceLock<std::sync::Arc<NocCookieStore>> = std::sync::OnceLock::new();
    JAR.get_or_init(|| {
        let store = NocCookieStore::default();
        store.load_persisted();
        std::sync::Arc::new(store)
    })
}

/// Bounded, origin-scoped `localStorage` backing store.
///
/// Entries live for the duration of the NOC process. Disk persistence is a
/// separate profile-lifecycle decision (see known_limitations.md); this type
/// only guarantees correct behavior and explicit quotas in memory.
#[derive(Default)]
struct StorageStore {
    entries: HashMap<(String, String), String>,
    origin_bytes: HashMap<String, usize>,
    total_bytes: usize,
}

impl StorageStore {
    fn get(&self, origin: &str, key: &str) -> Option<&String> {
        self.entries.get(&(origin.to_string(), key.to_string()))
    }

    /// Stores `key=value` if within per-item, per-origin, and total quotas.
    /// Returns `false` without changing the store when a quota is exceeded.
    fn set(&mut self, origin: &str, key: &str, value: String) -> bool {
        let (origin_quota, total_quota, item_quota) = storage_limits();
        let key_bytes = origin.len() + key.len();
        let new_bytes = key_bytes.saturating_add(value.len());
        if new_bytes > item_quota {
            return false;
        }
        let old_bytes = self
            .entries
            .get(&(origin.to_string(), key.to_string()))
            .map(|old| key_bytes + old.len())
            .unwrap_or(0);
        let origin_used = self.origin_bytes.get(origin).copied().unwrap_or(0);
        if origin_used - old_bytes + new_bytes > origin_quota {
            return false;
        }
        if self.total_bytes - old_bytes + new_bytes > total_quota {
            return false;
        }

        self.entries
            .insert((origin.to_string(), key.to_string()), value);
        let new_origin = origin_used - old_bytes + new_bytes;
        if new_origin == 0 {
            self.origin_bytes.remove(origin);
        } else {
            self.origin_bytes.insert(origin.to_string(), new_origin);
        }
        self.total_bytes = self.total_bytes - old_bytes + new_bytes;
        true
    }

    fn remove(&mut self, origin: &str, key: &str) {
        if let Some(value) = self.entries.remove(&(origin.to_string(), key.to_string())) {
            let bytes = origin.len() + key.len() + value.len();
            self.total_bytes = self.total_bytes.saturating_sub(bytes);
            let remaining = self
                .origin_bytes
                .get(origin)
                .copied()
                .unwrap_or(0)
                .saturating_sub(bytes);
            if remaining == 0 {
                self.origin_bytes.remove(origin);
            } else {
                self.origin_bytes.insert(origin.to_string(), remaining);
            }
        }
    }

    fn clear(&mut self, origin: &str) {
        self.entries
            .retain(|(entry_origin, _), _| entry_origin != origin);
        self.origin_bytes.remove(origin);
        self.total_bytes = self.origin_bytes.values().sum();
    }

    fn keys(&self, origin: &str) -> Vec<String> {
        self.entries
            .keys()
            .filter(|(entry_origin, _)| entry_origin == origin)
            .map(|(_, key)| key.clone())
            .collect()
    }

    fn storage_path() -> Option<std::path::PathBuf> {
        profile_root().map(|dir| dir.join("local-storage.json"))
    }

    fn load_from(&mut self, path: &std::path::Path) {
        let Ok(text) = std::fs::read_to_string(path) else {
            return;
        };
        let Ok(entries) = serde_json::from_str::<Vec<StoredEntry>>(&text) else {
            return;
        };
        for entry in entries {
            self.set(&entry.origin, &entry.key, entry.value);
        }
    }

    fn save_to(&self, path: &std::path::Path) {
        let entries: Vec<StoredEntry> = self
            .entries
            .iter()
            .map(|((origin, key), value)| StoredEntry {
                origin: origin.clone(),
                key: key.clone(),
                value: value.clone(),
            })
            .collect();
        if let Ok(json) = serde_json::to_string(&entries) {
            let _ = std::fs::write(path, json);
        }
    }

    fn load_persisted(&mut self) {
        if let Some(path) = Self::storage_path() {
            self.load_from(&path);
        }
    }

    fn save_persisted(&self) {
        if let Some(path) = Self::storage_path() {
            self.save_to(&path);
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct StoredEntry {
    origin: String,
    key: String,
    value: String,
}

fn persist_local_storage() {
    if let Ok(store) = local_storage().lock() {
        store.save_persisted();
    }
}

fn storage_limits() -> (usize, usize, usize) {
    fn env_mib(name: &str, default_mib: usize) -> usize {
        std::env::var(name)
            .ok()
            .and_then(|value| value.trim().parse::<usize>().ok())
            .unwrap_or(default_mib)
            .saturating_mul(1024 * 1024)
    }
    static LIMITS: std::sync::OnceLock<(usize, usize, usize)> = std::sync::OnceLock::new();
    *LIMITS.get_or_init(|| {
        let origin = env_mib("NOC_STORAGE_ORIGIN_QUOTA_MB", 5);
        let total = env_mib("NOC_STORAGE_TOTAL_QUOTA_MB", 50);
        let item = std::env::var("NOC_STORAGE_ITEM_QUOTA_KB")
            .ok()
            .and_then(|value| value.trim().parse::<usize>().ok())
            .unwrap_or(1024)
            .saturating_mul(1024);
        (origin, total, item)
    })
}

fn local_storage() -> &'static std::sync::Mutex<StorageStore> {
    static STORE: std::sync::OnceLock<std::sync::Mutex<StorageStore>> = std::sync::OnceLock::new();
    STORE.get_or_init(|| {
        let mut store = StorageStore::default();
        store.load_persisted();
        std::sync::Mutex::new(store)
    })
}

fn storage_origin(base_url: Option<&str>) -> String {
    base_url
        .and_then(|base| url::Url::parse(base).ok())
        .map(|url| url.origin().ascii_serialization())
        .unwrap_or_else(|| "https://example.invalid".to_string())
}

/// One process-wide blocking client so page/script/module fetches reuse the
/// connection pool and TLS sessions across navigations and Back. The cookie
/// jar is shared with the async fetch client so session cookies persist across
/// pages and between document and `fetch()` requests.
fn max_redirects() -> usize {
    std::env::var("NOC_MAX_REDIRECTS")
        .ok()
        .and_then(|value| value.trim().parse::<usize>().ok())
        .unwrap_or(10)
}

/// Redirect policy shared by all Rust HTTP clients: bounds hops and re-checks
/// the native ad/tracker plus origin/private-network policy on every hop.
fn browser_redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= max_redirects() {
            return attempt.error(std::io::Error::other("too many redirects"));
        }
        let target = attempt.url().as_str();
        if let Some(reason) = crate::security::request_blocked_reason(target) {
            return attempt.error(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                reason,
            ));
        }
        attempt.follow()
    })
}

fn max_concurrent_fetches() -> usize {
    std::env::var("NOC_FETCH_MAX_CONCURRENT")
        .ok()
        .and_then(|value| value.trim().parse::<usize>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(64)
}

pub(crate) fn shared_blocking_client() -> &'static reqwest::blocking::Client {
    static CLIENT: std::sync::OnceLock<reqwest::blocking::Client> = std::sync::OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::blocking::Client::builder()
            .use_rustls_tls()
            .user_agent(BROWSER_USER_AGENT)
            .cookie_provider(std::sync::Arc::clone(cookie_jar()))
            .redirect(browser_redirect_policy())
            .build()
            .expect("build shared blocking HTTP client")
    })
}

// ─── Event Loop ──────────────────────────────────────────────────────────────

struct PendingTimer {
    id: usize,
    due: Instant,
    callback: Persistent<Function<'static>>,
    interval: Option<Duration>,
}

struct PendingFetch {
    on_resolve: Persistent<Function<'static>>,
    on_reject: Persistent<Function<'static>>,
    cancel: Option<tokio::sync::oneshot::Sender<()>>,
}

struct PendingRead {
    stream_id: usize,
    on_resolve: Persistent<Function<'static>>,
    on_reject: Persistent<Function<'static>>,
}

enum WsCommand {
    Text(String),
    Close(Option<u16>, String),
}

struct PendingWebSocket {
    on_event: Persistent<Function<'static>>,
    send: tokio::sync::mpsc::UnboundedSender<WsCommand>,
}

type FetchResult = Result<
    (
        u16,
        String,
        usize,
        tokio::sync::mpsc::UnboundedSender<usize>,
        String,
        bool,
    ),
    String,
>;

pub(crate) enum LoopMsg {
    FetchHeaders {
        id: usize,
        result: FetchResult,
    },
    StreamChunk {
        read_id: usize,
        stream_id: usize,
        result: Result<Option<String>, String>,
    },
    WebSocketEvent {
        id: usize,
        json: String,
    },
    WorkerMessage {
        id: usize,
        json: String,
    },
    WorkerError {
        id: usize,
        message: String,
    },
    WorkerClosed {
        id: usize,
    },
}

struct EventLoopState {
    next_id: usize,
    timers: Vec<PendingTimer>,
    fetches: HashMap<usize, PendingFetch>,
    streams: HashMap<usize, tokio::sync::mpsc::UnboundedSender<usize>>,
    reads: HashMap<usize, PendingRead>,
    websockets: HashMap<usize, PendingWebSocket>,
    workers: std::collections::HashSet<usize>,
    /// Timer ids cleared while their interval callback was executing.
    cancelled: std::collections::HashSet<usize>,
}

impl EventLoopState {
    fn new() -> Self {
        Self {
            next_id: 1,
            timers: Vec::new(),
            fetches: HashMap::new(),
            streams: HashMap::new(),
            reads: HashMap::new(),
            websockets: HashMap::new(),
            workers: std::collections::HashSet::new(),
            cancelled: std::collections::HashSet::new(),
        }
    }
}

// ─── Web Crypto (ECDSA P-256 + SHA-256) ─────────────────────────────────────

enum CryptoKeyMaterial {
    Private(SigningKey),
    Public(VerifyingKey),
}

struct CryptoKeyEntry {
    material: CryptoKeyMaterial,
    extractable: bool,
    usages: Vec<String>,
}

/// Rust-side registry for opaque `CryptoKey` handles. Private key material never
/// crosses into JS; the JS object only holds an integer id and metadata.
pub struct CryptoState {
    next_id: u64,
    keys: HashMap<u64, CryptoKeyEntry>,
}

impl CryptoState {
    pub fn new() -> Self {
        Self {
            next_id: 1,
            keys: HashMap::new(),
        }
    }
}

impl Default for CryptoState {
    fn default() -> Self {
        Self::new()
    }
}

fn crypto_error(name: &str, message: &str) -> String {
    serde_json::json!({
        "error": { "name": name, "message": message }
    })
    .to_string()
}

fn parse_crypto_bytes(json: &str) -> Result<Vec<u8>, String> {
    serde_json::from_str::<Vec<u8>>(json).map_err(|e| format!("invalid byte array: {e}"))
}

/// Install the `__crypto_*__` bridges used by the JS `crypto.subtle` mock.
pub fn install_crypto_bridges(ctx: &Ctx<'_>, state: Rc<RefCell<CryptoState>>) -> QjsResult<()> {
    let globals = ctx.globals();

    {
        let state = Rc::clone(&state);
        globals.set(
            "__crypto_generate_ecdsa__",
            Function::new(
                ctx.clone(),
                move |extractable: bool, usages_json: String| -> String {
                    let usages: Vec<String> =
                        serde_json::from_str(&usages_json).unwrap_or_default();
                    let signing = SigningKey::random(&mut OsRng);
                    let verifying = VerifyingKey::from(&signing);
                    let mut st = state.borrow_mut();
                    let private_id = st.next_id;
                    st.next_id += 1;
                    let public_id = st.next_id;
                    st.next_id += 1;
                    st.keys.insert(
                        private_id,
                        CryptoKeyEntry {
                            material: CryptoKeyMaterial::Private(signing),
                            extractable,
                            usages: usages
                                .iter()
                                .filter(|u| u.as_str() == "sign")
                                .cloned()
                                .collect(),
                        },
                    );
                    st.keys.insert(
                        public_id,
                        CryptoKeyEntry {
                            material: CryptoKeyMaterial::Public(verifying),
                            extractable,
                            usages: usages
                                .iter()
                                .filter(|u| u.as_str() == "verify")
                                .cloned()
                                .collect(),
                        },
                    );
                    serde_json::json!({
                        "privateId": private_id,
                        "publicId": public_id,
                    })
                    .to_string()
                },
            )?,
        )?;
    }

    {
        let state = Rc::clone(&state);
        globals.set(
            "__crypto_sign__",
            Function::new(
                ctx.clone(),
                move |key_id: u64, data_json: String| -> String {
                    let data = match parse_crypto_bytes(&data_json) {
                        Ok(v) => v,
                        Err(e) => return crypto_error("DataError", &e),
                    };
                    let st = state.borrow();
                    let entry = match st.keys.get(&key_id) {
                        Some(e) => e,
                        None => return crypto_error("InvalidAccessError", "unknown CryptoKey"),
                    };
                    match &entry.material {
                        CryptoKeyMaterial::Private(signing)
                            if entry.usages.iter().any(|u| u == "sign") =>
                        {
                            let signature: Signature = signing.sign(&data);
                            serde_json::json!({ "bytes": signature.to_bytes().to_vec() })
                                .to_string()
                        }
                        _ => crypto_error("InvalidAccessError", "key is not a signing key"),
                    }
                },
            )?,
        )?;
    }

    {
        let state = Rc::clone(&state);
        globals.set(
            "__crypto_verify__",
            Function::new(
                ctx.clone(),
                move |key_id: u64, signature_json: String, data_json: String| -> String {
                    let signature_bytes = match parse_crypto_bytes(&signature_json) {
                        Ok(v) => v,
                        Err(e) => return crypto_error("DataError", &e),
                    };
                    let data = match parse_crypto_bytes(&data_json) {
                        Ok(v) => v,
                        Err(e) => return crypto_error("DataError", &e),
                    };
                    let st = state.borrow();
                    let entry = match st.keys.get(&key_id) {
                        Some(e) => e,
                        None => return crypto_error("InvalidAccessError", "unknown CryptoKey"),
                    };
                    match &entry.material {
                        CryptoKeyMaterial::Public(verifying)
                            if entry.usages.iter().any(|u| u == "verify") =>
                        {
                            let ok = Signature::from_slice(&signature_bytes)
                                .map(|sig| verifying.verify(&data, &sig).is_ok())
                                .unwrap_or(false);
                            serde_json::json!({ "ok": ok }).to_string()
                        }
                        _ => crypto_error("InvalidAccessError", "key is not a verification key"),
                    }
                },
            )?,
        )?;
    }

    globals.set(
        "__crypto_digest__",
        Function::new(ctx.clone(), |data_json: String| -> String {
            match parse_crypto_bytes(&data_json) {
                Ok(data) => {
                    let digest = Sha256::digest(&data);
                    serde_json::json!({ "bytes": digest.to_vec() }).to_string()
                }
                Err(e) => crypto_error("DataError", &e),
            }
        })?,
    )?;

    {
        let state = Rc::clone(&state);
        globals.set(
            "__crypto_export__",
            Function::new(
                ctx.clone(),
                move |key_id: u64, extractable: bool, format: String| -> String {
                    let st = state.borrow();
                    match st.keys.get(&key_id) {
                        Some(entry) if entry.extractable && extractable => crypto_error(
                            "NotSupportedError",
                            &format!("exportKey('{}') is not implemented", format),
                        ),
                        Some(_) => crypto_error("InvalidAccessError", "key is not extractable"),
                        None => crypto_error("InvalidAccessError", "unknown CryptoKey"),
                    }
                },
            )?,
        )?;
    }

    Ok(())
}

// ─── HTML helpers ────────────────────────────────────────────────────────────

/// Collect inline <script> bodies in document order (skips `src=` external scripts).
pub fn collect_scripts(handle: &Handle, scripts: &mut Vec<String>) {
    match &handle.data {
        NodeData::Element { name, attrs, .. } if &*name.local == "script" => {
            let has_src = attrs.borrow().iter().any(|a| &*a.name.local == "src");
            if !has_src {
                let mut body = String::new();
                for child in handle.children.borrow().iter() {
                    extract_text_flat(child, &mut body);
                }
                if !body.trim().is_empty() {
                    scripts.push(body);
                }
            }
            // never recurse into <script> children
        }
        _ => {
            for child in handle.children.borrow().iter() {
                collect_scripts(child, scripts);
            }
        }
    }
}

/// Strip active/global nodes from an embedded frame document before importing
/// its body into the parent DOM for Text/Visual/Reader projection.
fn strip_embedded_active_nodes(document: &mut crate::dom::Document, node: crate::dom::NodeId) {
    let children = document
        .children(node)
        .map(|children| children.to_vec())
        .unwrap_or_default();
    for child in children {
        let active = document.node(child).ok().is_some_and(|node| {
            matches!(
                node.kind(),
                crate::dom::NodeKind::Element(element)
                    if matches!(
                        element.tag_name.as_str(),
                        "script" | "style" | "link" | "base" | "meta" | "title" | "template"
                    )
            )
        });
        if active {
            let _ = document.remove_child(node, child);
        } else {
            strip_embedded_active_nodes(document, child);
        }
    }
}

#[derive(Clone, Debug)]
struct FrameSeed {
    markup: String,
    url: String,
}

fn url_origin(url: &str) -> String {
    url::Url::parse(url)
        .map(|parsed| parsed.origin().ascii_serialization())
        .unwrap_or_else(|_| "null".to_string())
}

/// Inline static `srcdoc` and same/cross-origin `src` iframe bodies into the
/// shared DOM so Text/Visual/Reader projections can show their content. Scripts
/// and stylesheets are stripped from the host copy; the returned seeds let a
/// later phase run frame scripts in their own QuickJS realm.
fn hydrate_iframes(
    document: &mut crate::dom::Document,
    base_url: Option<&str>,
    load_external: bool,
) -> Vec<FrameSeed> {
    const MAX_FRAMES: usize = 8;
    const MAX_MARKUP: usize = 2 * 1024 * 1024;
    const MAX_TOTAL: usize = 4 * 1024 * 1024;
    let page_url = base_url.unwrap_or("https://example.invalid/");
    let page_origin = url_origin(page_url);
    let frames = document
        .query_selector_all(document.root(), "iframe")
        .unwrap_or_default();
    let mut seeds = Vec::new();
    let mut total = 0usize;
    for frame in frames {
        if seeds.len() >= MAX_FRAMES || total >= MAX_TOTAL {
            break;
        }
        if seeds.len() >= MAX_FRAMES || total >= MAX_TOTAL {
            break;
        }
        let srcdoc = document.get_attribute(frame, "srcdoc").ok().flatten();
        let mut markup = srcdoc;
        let mut frame_url = page_url.to_string();
        let mut frame_origin = page_origin.clone();
        if markup.is_none() && load_external {
            let src = document
                .get_attribute(frame, "src")
                .ok()
                .flatten()
                .unwrap_or_default();
            let src = src.trim();
            if !src.is_empty() {
                if let Some(base) = base_url {
                    let resolved = if let Some(base_path) = base.strip_prefix("file://") {
                        std::path::Path::new(base_path)
                            .parent()
                            .map(|dir| format!("file://{}", dir.join(src).display()))
                            .unwrap_or_else(|| src.to_string())
                    } else {
                        url::Url::parse(base)
                            .and_then(|base_url| base_url.join(src))
                            .map(|url| url.to_string())
                            .unwrap_or_else(|_| src.to_string())
                    };
                    // Frames are navigations, not CORS subresources: render
                    // same- and cross-origin frame bodies statically (scripts
                    // and stylesheets are stripped below). Native policy and
                    // tracker blocking still apply via http_get_text_cached.
                    frame_url = resolved.clone();
                    frame_origin = url_origin(&resolved);
                    if let Some(path) = resolved.strip_prefix("file://") {
                        if let Ok(text) = std::fs::read_to_string(path) {
                            markup = Some(text);
                        }
                    } else if let Ok(text) =
                        http_get_text_cached(shared_blocking_client(), &resolved)
                    {
                        markup = Some(text);
                    }
                }
            }
        }
        let Some(markup) = markup else {
            continue;
        };
        if markup.len() > MAX_MARKUP || total + markup.len() > MAX_TOTAL {
            continue;
        }
        let Ok(mut parsed) = crate::dom::parse_html(&markup) else {
            continue;
        };
        let parsed_root = parsed.root();
        strip_embedded_active_nodes(&mut parsed, parsed_root);
        let Some(html_element) = parsed.document_element() else {
            continue;
        };
        let existing = document
            .children(frame)
            .map(|children| children.to_vec())
            .unwrap_or_default();
        for child in existing {
            let _ = document.remove_child(frame, child);
        }
        if let Ok(imported) = document.import_node(&parsed, html_element, true) {
            if document.append_child(frame, imported).is_ok() {
                let _ = document.set_attribute(frame, "data-noc-frame-origin", &frame_origin);
                let _ = document.set_attribute(frame, "data-noc-frame-url", &frame_url);
                seeds.push(FrameSeed {
                    markup: markup.clone(),
                    url: frame_url,
                });
                total += markup.len();
            }
        }
    }
    seeds
}

fn execute_frame_realms(
    ctx: &Ctx<'_>,
    seeds: &[FrameSeed],
    client: &reqwest::blocking::Client,
) -> anyhow::Result<()> {
    if seeds.is_empty() {
        return Ok(());
    }
    let handles_json = ctx.eval::<String, _>(
        "JSON.stringify(document.querySelectorAll('iframe').map(function (f) { return f.__handle__; }))",
    )?;
    let handles: Vec<f64> = serde_json::from_str(&handles_json).unwrap_or_default();
    for (index, seed) in seeds.iter().enumerate() {
        let Some(&handle) = handles.get(index) else {
            continue;
        };
        let runtime = new_js_runtime()?;
        let frame_context = Context::full(&runtime)?;
        let messages: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
        frame_context.with(|frame_ctx| -> anyhow::Result<()> {
            install_crypto_bridges(&frame_ctx, Rc::new(RefCell::new(CryptoState::new())))?;
            let for_native = Rc::clone(&messages);
            frame_ctx.globals().set(
                "__native_frame_post_message__",
                Function::new(frame_ctx.clone(), move |json: String| {
                    for_native.borrow_mut().push(json);
                })?,
            )?;
            let frame_document = Rc::new(RefCell::new(crate::dom::parse_html(&seed.markup)?));
            crate::dom::install_dom_bindings_with_css(&frame_ctx, frame_document, "")?;
            let bootstrap = format!(
                "{}\n{}\n{}\n{}",
                "globalThis.__native_set_timeout__ = function () { return 0; }; \
                 globalThis.__native_set_interval__ = function () { return 0; }; \
                 globalThis.__native_clear_timer__ = function () {}; \
                 globalThis.__console_log__ = function () {};",
                include_str!("dom/rust_runtime_shim.js"),
                include_str!("dom/rust_runtime_compat.js"),
                "globalThis.parent = { postMessage: function (data, origin) { \
                     __native_frame_post_message__(JSON.stringify({ data: data, origin: String(origin || '*') })); \
                 }, focus: function () {}, blur: function () {} }; \
                 globalThis.top = globalThis.parent; globalThis.frameElement = null;"
            );
            if let Err(error) = frame_ctx.eval::<(), _>(bootstrap) {
                eprintln!(
                    "[frame realm] bootstrap failed: {}",
                    qjs_error_string(&frame_ctx, error)
                );
                return Ok(());
            }
            let set_base = format!("__set_location_base__({})", js_string_literal(&seed.url));
            let _ = frame_ctx.eval::<(), _>(set_base);
            let dom = parse_document(RcDom::default(), Default::default())
                .from_utf8()
                .read_from(&mut seed.markup.as_bytes())?;
            let mut scripts = Vec::new();
            collect_script_tags(&dom.document, &mut scripts);
            let report = execute_script_tags(&frame_ctx, &scripts, &seed.url, client, false, None);
            if report.oom || report.timed_out {
                eprintln!("[frame realm] script budget exhausted for {}", seed.url);
            }
            let pending = messages.borrow().clone();
            let body_html = frame_ctx
                .eval::<String, _>(
                    "document.body ? (function () { \
                         var clone = document.body.cloneNode(true); \
                         var active = clone.querySelectorAll('script, style, link, base, meta'); \
                         for (var i = active.length - 1; i >= 0; i--) active[i].remove(); \
                         return clone.innerHTML; \
                     })() : ''",
                )
                .unwrap_or_default();
            let _ = ctx.eval::<(), _>(format!("__rust_document_clear__({handle})"));
            let write = format!(
                "__rust_document_write_html__({}, {})",
                handle,
                js_string_literal(&body_html)
            );
            let _ = ctx.eval::<(), _>(write);
            for json in pending {
                let deliver = format!(
                    "__noc_deliver_frame_message__({}, {})",
                    handle,
                    js_string_literal(&json)
                );
                let _ = ctx.eval::<(), _>(deliver);
            }
            Ok(())
        })?;
    }
    Ok(())
}

/// Collect the contents of all `<style type="text/css">` tags in document order.
pub fn collect_styles(handle: &Handle, out: &mut String) {
    match &handle.data {
        NodeData::Element { name, attrs, .. } if &*name.local == "style" => {
            let is_css = attrs
                .borrow()
                .iter()
                .find(|a| &*a.name.local == "type")
                .map(|a| a.value.eq_ignore_ascii_case("text/css"))
                .unwrap_or(true);
            if is_css {
                let mut body = String::new();
                for child in handle.children.borrow().iter() {
                    extract_text_flat(child, &mut body);
                }
                out.push_str(&body);
                out.push('\n');
            }
        }
        _ => {
            for child in handle.children.borrow().iter() {
                collect_styles(child, out);
            }
        }
    }
}

/// Collect `href`s of `<link rel="stylesheet">` tags in document order.
pub fn collect_stylesheet_links(handle: &Handle, out: &mut Vec<String>) {
    match &handle.data {
        NodeData::Element { name, attrs, .. } if &*name.local == "link" => {
            let attrs = attrs.borrow();
            let is_stylesheet = attrs
                .iter()
                .find(|a| &*a.name.local == "rel")
                .map(|a| {
                    a.value
                        .split_ascii_whitespace()
                        .any(|p| p.eq_ignore_ascii_case("stylesheet"))
                })
                .unwrap_or(false);
            if !is_stylesheet {
                return;
            }
            if attrs.iter().any(|a| &*a.name.local == "disabled") {
                return;
            }
            let wrong_type = attrs
                .iter()
                .find(|a| &*a.name.local == "type")
                .map(|a| {
                    let t = a.value.trim();
                    !t.is_empty() && !t.eq_ignore_ascii_case("text/css")
                })
                .unwrap_or(false);
            if wrong_type {
                return;
            }
            // Only apply screen/all styles. Media queries are not evaluated, so
            // print-only sheets (which often hide everything) must be skipped.
            let wrong_media = attrs
                .iter()
                .find(|a| &*a.name.local == "media")
                .map(|a| {
                    !a.value.split(',').map(str::trim).any(|part| {
                        part.is_empty()
                            || part.eq_ignore_ascii_case("all")
                            || part.eq_ignore_ascii_case("screen")
                    })
                })
                .unwrap_or(false);
            if wrong_media {
                return;
            }
            if let Some(href) = attrs.iter().find(|a| &*a.name.local == "href") {
                if !href.value.trim().is_empty() {
                    out.push(href.value.to_string());
                }
            }
        }
        _ => {
            for child in handle.children.borrow().iter() {
                collect_stylesheet_links(child, out);
            }
        }
    }
}

/// Collect visible text nodes, skipping script/style/noscript subtrees.
pub fn collect_visible_text(handle: &Handle, out: &mut Vec<String>) {
    match &handle.data {
        NodeData::Text { contents } => {
            let t = contents.borrow().to_string();
            let t = t.trim().to_string();
            if !t.is_empty() {
                out.push(t);
            }
        }
        NodeData::Element { name, .. } => {
            let tag: &str = &name.local;
            if matches!(tag, "script" | "style" | "noscript") {
                return;
            }
            for child in handle.children.borrow().iter() {
                collect_visible_text(child, out);
            }
        }
        _ => {
            for child in handle.children.borrow().iter() {
                collect_visible_text(child, out);
            }
        }
    }
}

/// Extract all descendant text nodes into a flat string (used to read <script> bodies).
pub fn extract_text_flat(handle: &Handle, out: &mut String) {
    if let NodeData::Text { contents } = &handle.data {
        out.push_str(&contents.borrow().to_string());
    }
    for child in handle.children.borrow().iter() {
        extract_text_flat(child, out);
    }
}

// ─── URL bridge ──────────────────────────────────────────────────────────────

/// Parse `input` (optionally relative to `base`) with the `url` crate and return
/// a JSON object consumed by the JS `URL` constructor.
pub fn url_parse_json(input: &str, base: Option<&str>) -> String {
    let parsed = match url::Url::parse(input) {
        Ok(u) => Ok(u),
        Err(_) => match base {
            Some(base) => url::Url::parse(base).and_then(|b| b.join(input)),
            None => url::Url::parse(input),
        },
    };

    match parsed {
        Ok(u) => {
            let search = u.query().map(|q| format!("?{}", q)).unwrap_or_default();
            let hash = u.fragment().map(|f| format!("#{}", f)).unwrap_or_default();
            let hostname = u.host_str().unwrap_or("").to_string();
            let host = match u.port() {
                Some(port) => format!("{}:{}", hostname, port),
                None => hostname.clone(),
            };
            serde_json::json!({
                "href": u.as_str(),
                "pathname": u.path(),
                "search": search,
                "hostname": hostname,
                "origin": u.origin().ascii_serialization(),
                "protocol": format!("{}:", u.scheme()),
                "host": host,
                "port": u.port().map(|p| p.to_string()).unwrap_or_default(),
                "hash": hash,
            })
            .to_string()
        }
        Err(e) => serde_json::json!({ "error": format!("Invalid URL: {}", e) }).to_string(),
    }
}

// ─── Recursive ES module loader ─────────────────────────────────────────────

/// Hard limits for recursive module fetching, so a pathological dependency
/// graph stops instead of running unbounded.
#[derive(Debug, Clone)]
pub struct ModuleBudget {
    pub max_modules: usize,
    pub max_total_bytes: usize,
    pub max_depth: usize,
}

impl Default for ModuleBudget {
    fn default() -> Self {
        Self {
            max_modules: 300,
            max_total_bytes: 64 * 1024 * 1024,
            max_depth: 48,
        }
    }
}

/// Read `NOC_MODULE_BUDGET_MODULES/BYTES/DEPTH` overrides, falling back to the
/// default budget. Shared by the probe and the interactive session.
pub fn module_budget_from_env() -> ModuleBudget {
    let default = ModuleBudget::default();
    ModuleBudget {
        max_modules: std::env::var("NOC_MODULE_BUDGET_MODULES")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(default.max_modules),
        max_total_bytes: std::env::var("NOC_MODULE_BUDGET_BYTES")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(default.max_total_bytes),
        max_depth: std::env::var("NOC_MODULE_BUDGET_DEPTH")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(default.max_depth),
    }
}

/// One successfully fetched module.
#[derive(Debug, Clone)]
pub struct ModuleLoadRecord {
    pub url: String,
    pub bytes: usize,
    pub depth: usize,
}

/// Shared state for the resolver/loader pair, readable by the probe after
/// evaluation. `cache` makes a module imported from two places fetch once.
#[derive(Debug, Default)]
pub struct ModuleLoaderState {
    pub loaded: Vec<ModuleLoadRecord>,
    pub total_bytes: usize,
    pub max_depth: usize,
    pub stopped_reason: Option<String>,
    cache: HashMap<String, String>,
    depth: HashMap<String, usize>,
}

impl ModuleLoaderState {
    pub fn cached(&self, url: &str) -> Option<&str> {
        self.cache.get(url).map(String::as_str)
    }

    pub fn depth_of(&self, url: &str) -> Option<usize> {
        self.depth.get(url).copied()
    }
}

/// Resolves module specifiers against the importing module's URL (or the page
/// URL for top-level inline modules) using the `url` crate.
pub struct UrlResolver {
    state: Rc<RefCell<ModuleLoaderState>>,
    page_url: String,
}

impl Resolver for UrlResolver {
    fn resolve<'js>(
        &mut self,
        _ctx: &Ctx<'js>,
        base: &str,
        name: &str,
        _attributes: Option<ImportAttributes<'js>>,
    ) -> QjsResult<String> {
        let base_url = if base.starts_with("http://")
            || base.starts_with("https://")
            || base.starts_with("file://")
        {
            base.to_string()
        } else {
            self.page_url.clone()
        };

        let resolved = url::Url::parse(&base_url)
            .and_then(|b| b.join(name))
            .map(|u| u.to_string())
            .map_err(|e| {
                QjsError::new_resolving_message(
                    base,
                    name,
                    format!("cannot resolve '{}' against '{}': {}", name, base, e),
                )
            })?;

        let mut state = self.state.borrow_mut();
        let depth = state.depth.get(base).copied().unwrap_or(0) + 1;
        state.depth.entry(resolved.clone()).or_insert(depth);
        state.max_depth = state.max_depth.max(depth);
        Ok(resolved)
    }
}

/// Fetches module sources synchronously over HTTP and declares them in QuickJS.
/// QuickJS recursively invokes this loader for each nested import; the cache in
/// [`ModuleLoaderState`] guarantees one fetch per resolved URL.
pub struct HttpModuleLoader {
    client: reqwest::blocking::Client,
    state: Rc<RefCell<ModuleLoaderState>>,
    budget: ModuleBudget,
}

impl HttpModuleLoader {
    fn budget_error(&self, name: &str, reason: String) -> QjsError {
        self.state.borrow_mut().stopped_reason = Some(reason.clone());
        QjsError::new_loading_message(name, reason)
    }
}

impl Loader for HttpModuleLoader {
    fn load<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        name: &str,
        _attributes: Option<ImportAttributes<'js>>,
    ) -> QjsResult<Module<'js, Declared>> {
        let cached = self.state.borrow().cache.get(name).cloned();
        let source = if let Some(source) = cached {
            source
        } else if let Some(source) = module_cache_get(name) {
            let mut state = self.state.borrow_mut();
            let depth = state.depth.get(name).copied().unwrap_or(0);
            if state.total_bytes + source.len() > self.budget.max_total_bytes
                || state.loaded.len() >= self.budget.max_modules
            {
                source
            } else {
                state.total_bytes += source.len();
                state.max_depth = state.max_depth.max(depth);
                state.loaded.push(ModuleLoadRecord {
                    url: name.to_string(),
                    bytes: source.len(),
                    depth,
                });
                state.cache.insert(name.to_string(), source.clone());
                source
            }
        } else {
            {
                let state = self.state.borrow();
                if let Some(reason) = &state.stopped_reason {
                    return Err(QjsError::new_loading_message(name, reason.clone()));
                }
                if state.loaded.len() >= self.budget.max_modules {
                    let reason = format!(
                        "module budget exceeded: {} modules fetched (limit {})",
                        state.loaded.len(),
                        self.budget.max_modules
                    );
                    drop(state);
                    return Err(self.budget_error(name, reason));
                }
                let depth = state.depth.get(name).copied().unwrap_or(0);
                if depth > self.budget.max_depth {
                    let reason = format!(
                        "module depth {} exceeds limit {} at {}",
                        depth, self.budget.max_depth, name
                    );
                    drop(state);
                    return Err(self.budget_error(name, reason));
                }
                if state.total_bytes >= self.budget.max_total_bytes {
                    let reason = format!(
                        "module byte budget exceeded: {} bytes (limit {})",
                        state.total_bytes, self.budget.max_total_bytes
                    );
                    drop(state);
                    return Err(self.budget_error(name, reason));
                }
            }

            let fetch_started = Instant::now();
            let body = http_get_text_cached(&self.client, name)
                .map_err(|e| QjsError::new_loading_message(name, format!("fetch error: {e}")))?;
            module_cache_put(name, &body);
            // Blocking host I/O inside eval must not consume the JS budget.
            extend_script_budget(fetch_started.elapsed());
            if std::env::var_os("NOC_TRACE_TIMING").is_some() {
                eprintln!(
                    "[noc-timing] module fetch {:>7.1} ms ({} bytes) {}",
                    fetch_started.elapsed().as_secs_f64() * 1000.0,
                    body.len(),
                    name
                );
            }

            let mut state = self.state.borrow_mut();
            let depth = state.depth.get(name).copied().unwrap_or(0);
            if state.total_bytes + body.len() > self.budget.max_total_bytes {
                let reason = format!(
                    "module byte budget exceeded after fetching {} (depth {}): {} + {} > {} bytes",
                    name,
                    depth,
                    state.total_bytes,
                    body.len(),
                    self.budget.max_total_bytes
                );
                drop(state);
                return Err(self.budget_error(name, reason));
            }
            state.total_bytes += body.len();
            state.max_depth = state.max_depth.max(depth);
            state.loaded.push(ModuleLoadRecord {
                url: name.to_string(),
                bytes: body.len(),
                depth,
            });
            state.cache.insert(name.to_string(), body.clone());
            body
        };

        let source = rewrite_control_flow_regexes(&source);
        let module = Module::declare(ctx.clone(), name, source)?;
        set_module_meta_url(&module, name)?;
        Ok(module)
    }
}

fn module_prefetch_threads() -> usize {
    std::env::var("NOC_MODULE_PREFETCH_THREADS")
        .ok()
        .and_then(|value| value.trim().parse::<usize>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(8)
}

fn module_prefetch_enabled() -> bool {
    !matches!(
        std::env::var("NOC_MODULE_PREFETCH").as_deref(),
        Ok("0") | Ok("false")
    )
}

/// Extract static `import`/`export ... from` specifiers without a full JS
/// parser. Comments and ordinary string literals are skipped; false positives
/// only cause an extra bounded fetch, and false negatives fall back to the
/// synchronous loader.
fn extract_module_specifiers(source: &str) -> Vec<String> {
    fn is_ident_start(byte: u8) -> bool {
        byte.is_ascii_alphabetic() || byte == b'_' || byte == b'$'
    }
    fn is_ident(byte: u8) -> bool {
        byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'$'
    }
    fn quoted(bytes: &[u8], start: usize) -> Option<(String, usize)> {
        let quote = bytes[start];
        if quote != b'\'' && quote != b'"' {
            return None;
        }
        let mut out = String::new();
        let mut i = start + 1;
        while i < bytes.len() {
            match bytes[i] {
                b'\\' if i + 1 < bytes.len() => {
                    out.push(bytes[i + 1] as char);
                    i += 2;
                }
                byte if byte == quote => return Some((out, i + 1)),
                byte => {
                    out.push(byte as char);
                    i += 1;
                }
            }
        }
        None
    }

    let bytes = source.as_bytes();
    let mut specifiers = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'/' && i + 1 < bytes.len() {
            if bytes[i + 1] == b'/' {
                i += 2;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            if bytes[i + 1] == b'*' {
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += 1;
                }
                i = (i + 2).min(bytes.len());
                continue;
            }
        }
        if bytes[i] == b'\'' || bytes[i] == b'"' || bytes[i] == b'`' {
            let quote = bytes[i];
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i += 2;
                    continue;
                }
                if bytes[i] == quote {
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        if !is_ident_start(bytes[i]) {
            i += 1;
            continue;
        }
        let start = i;
        i += 1;
        while i < bytes.len() && is_ident(bytes[i]) {
            i += 1;
        }
        let word = &source[start..i];
        if word != "import" && word != "export" {
            continue;
        }
        let mut j = i;
        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
            j += 1;
        }
        if j < bytes.len() && (bytes[j] == b'\'' || bytes[j] == b'"') {
            if let Some((specifier, end)) = quoted(bytes, j) {
                specifiers.push(specifier);
                i = end;
                continue;
            }
        }
        if word == "import" && j < bytes.len() && bytes[j] == b'(' {
            j += 1;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if let Some((specifier, end)) = quoted(bytes, j) {
                specifiers.push(specifier);
                i = end;
                continue;
            }
        }
        // `import ... from 'x'` / `export ... from 'x'`: scan a bounded
        // distance for the `from` keyword and its quoted specifier.
        let limit = (j + 4096).min(bytes.len());
        let mut k = j;
        while k < limit {
            if is_ident_start(bytes[k]) {
                let word_start = k;
                k += 1;
                while k < limit && is_ident(bytes[k]) {
                    k += 1;
                }
                if &source[word_start..k] == "from" {
                    let mut q = k;
                    while q < limit && bytes[q].is_ascii_whitespace() {
                        q += 1;
                    }
                    if let Some((specifier, end)) = quoted(bytes, q) {
                        specifiers.push(specifier);
                        k = end;
                    }
                    break;
                }
                continue;
            }
            k += 1;
        }
        i = i.max(k);
    }
    specifiers.sort();
    specifiers.dedup();
    specifiers
}

fn fetch_module_batch(
    client: &reqwest::blocking::Client,
    items: Vec<(String, usize)>,
) -> Vec<(String, usize, Result<String, String>)> {
    if items.is_empty() {
        return Vec::new();
    }
    let threads = module_prefetch_threads().min(items.len()).max(1);
    std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(threads);
        for thread_index in 0..threads {
            let chunk: Vec<(String, usize)> = items
                .iter()
                .enumerate()
                .filter(|(index, _)| index % threads == thread_index)
                .map(|(_, item)| item.clone())
                .collect();
            let client = client.clone();
            handles.push(scope.spawn(move || {
                let mut out = Vec::with_capacity(chunk.len());
                for (url, depth) in chunk {
                    let result = http_get_text_cached(&client, &url).map_err(|e| e.to_string());
                    out.push((url, depth, result));
                }
                out
            }));
        }
        let mut out = Vec::with_capacity(items.len());
        for handle in handles {
            if let Ok(chunk) = handle.join() {
                out.extend(chunk);
            }
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    })
}

/// Prefetch the static module graph in parallel before QuickJS evaluates the
/// entry module. The synchronous loader still owns correctness/budget checks;
/// this only fills its source cache. Dynamic imports and false negatives fall
/// back to the serial loader.
pub fn prefetch_module_graph(
    state: &Rc<RefCell<ModuleLoaderState>>,
    client: &reqwest::blocking::Client,
    budget: &ModuleBudget,
    page_url: &str,
    entry_name: &str,
    entry_source: &str,
) {
    if !module_prefetch_enabled() || budget.max_modules == 0 {
        return;
    }
    let started = Instant::now();
    let mut scheduled: std::collections::HashSet<String> = {
        let state = state.borrow();
        state.cache.keys().cloned().collect()
    };
    scheduled.insert(entry_name.to_string());
    let mut frontier = vec![(entry_name.to_string(), entry_source.to_string(), 0usize)];
    let mut fetched_modules = 0usize;
    let mut fetched_bytes = 0usize;

    while !frontier.is_empty() {
        let mut candidates: Vec<(String, usize)> = Vec::new();
        let mut seen_this_level = std::collections::HashSet::new();
        for (parent_name, source, parent_depth) in frontier {
            let base = if parent_name.starts_with("http://")
                || parent_name.starts_with("https://")
                || parent_name.starts_with("file://")
            {
                parent_name.clone()
            } else {
                page_url.to_string()
            };
            let depth = parent_depth + 1;
            if depth > budget.max_depth {
                continue;
            }
            for specifier in extract_module_specifiers(&source) {
                if specifier.starts_with("data:")
                    || specifier.starts_with("javascript:")
                    || specifier.starts_with("node:")
                {
                    continue;
                }
                let Ok(resolved) = url::Url::parse(&base).and_then(|base| base.join(&specifier))
                else {
                    continue;
                };
                if !matches!(resolved.scheme(), "http" | "https" | "file") {
                    continue;
                }
                let resolved = resolved.to_string();
                if scheduled.contains(&resolved) || !seen_this_level.insert(resolved.clone()) {
                    continue;
                }
                candidates.push((resolved, depth));
            }
        }
        if candidates.is_empty() {
            break;
        }
        let mut results = Vec::with_capacity(candidates.len());
        let mut to_fetch = Vec::new();
        for (url, depth) in candidates {
            if let Some(body) = module_cache_get(&url) {
                results.push((url, depth, Ok(body)));
            } else {
                to_fetch.push((url, depth));
            }
        }
        results.extend(fetch_module_batch(client, to_fetch));
        let mut next = Vec::new();
        for (url, depth, result) in results {
            let Ok(body) = result else {
                continue;
            };
            module_cache_put(&url, &body);
            let mut state = state.borrow_mut();
            if state.loaded.len() >= budget.max_modules
                || state.total_bytes + body.len() > budget.max_total_bytes
            {
                break;
            }
            scheduled.insert(url.clone());
            state.depth.entry(url.clone()).or_insert(depth);
            state.max_depth = state.max_depth.max(depth);
            state.total_bytes += body.len();
            state.loaded.push(ModuleLoadRecord {
                url: url.clone(),
                bytes: body.len(),
                depth,
            });
            state.cache.insert(url.clone(), body.clone());
            fetched_modules += 1;
            fetched_bytes += body.len();
            next.push((url, body, depth));
        }
        frontier = next;
    }

    if std::env::var_os("NOC_TRACE_TIMING").is_some() && fetched_modules > 0 {
        eprintln!(
            "[noc-timing] module prefetch {} modules / {} bytes in {:.1} ms",
            fetched_modules,
            fetched_bytes,
            started.elapsed().as_secs_f64() * 1000.0
        );
    }
}

fn module_cache_limit_bytes() -> usize {
    std::env::var("NOC_MODULE_CACHE_MB")
        .ok()
        .and_then(|value| value.trim().parse::<usize>().ok())
        .filter(|value| *value > 0)
        .map(|mb| mb.saturating_mul(1024 * 1024))
        .unwrap_or(64 * 1024 * 1024)
}

#[derive(Default)]
struct ModuleSourceCache {
    entries: HashMap<String, (String, u64)>,
    total_bytes: usize,
    clock: u64,
}

fn module_cache() -> &'static std::sync::Mutex<ModuleSourceCache> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<ModuleSourceCache>> =
        std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(ModuleSourceCache::default()))
}

fn module_cache_get(url: &str) -> Option<String> {
    let mut cache = module_cache().lock().ok()?;
    cache.clock += 1;
    let clock = cache.clock;
    let entry = cache.entries.get_mut(url)?;
    entry.1 = clock;
    Some(entry.0.clone())
}

fn module_cache_put(url: &str, body: &str) {
    if matches!(
        std::env::var("NOC_MODULE_CACHE").as_deref(),
        Ok("0") | Ok("false")
    ) {
        return;
    }
    let limit = module_cache_limit_bytes();
    if limit == 0 || body.len() > limit / 4 {
        return;
    }
    let Ok(mut cache) = module_cache().lock() else {
        return;
    };
    cache.clock += 1;
    let clock = cache.clock;
    if let Some((old, _)) = cache.entries.remove(url) {
        cache.total_bytes = cache.total_bytes.saturating_sub(old.len());
    }
    cache.total_bytes += body.len();
    cache
        .entries
        .insert(url.to_string(), (body.to_string(), clock));
    while cache.total_bytes > limit {
        let Some(oldest) = cache
            .entries
            .iter()
            .min_by_key(|(_, (_, used))| *used)
            .map(|(key, _)| key.clone())
        else {
            break;
        };
        if let Some((old, _)) = cache.entries.remove(&oldest) {
            cache.total_bytes = cache.total_bytes.saturating_sub(old.len());
        }
    }
}

/// Set `import.meta.url` on a declared module.
///
/// rquickjs's `Module::declare` does not populate `import.meta`, unlike the
/// `qjs` CLI helper `js_module_set_import_meta()`. QuickJS exposes
/// `JS_GetImportMeta` and rquickjs wraps it as [`Module::meta`], so the loader
/// (and the probe's top-level module) can set the URL explicitly.
pub fn set_module_meta_url<'js>(module: &Module<'js, Declared>, url: &str) -> QjsResult<()> {
    let meta = module.meta()?;
    meta.set("url", url)?;
    Ok(())
}

/// Install the recursive HTTP module loader on a runtime and return its shared
/// state so the caller can report module depth/size after evaluation.
pub fn install_module_loader(
    rt: &Runtime,
    page_url: &str,
    client: reqwest::blocking::Client,
    budget: ModuleBudget,
) -> Rc<RefCell<ModuleLoaderState>> {
    let state = Rc::new(RefCell::new(ModuleLoaderState::default()));
    let resolver = UrlResolver {
        state: Rc::clone(&state),
        page_url: page_url.to_string(),
    };
    let loader = HttpModuleLoader {
        client,
        state: Rc::clone(&state),
        budget,
    };
    rt.set_loader(resolver, loader);
    state
}

// ─── Utility ─────────────────────────────────────────────────────────────────

/// Escape a Rust string for direct embedding inside a JS double-quoted string literal.
pub fn js_string_literal(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str(r#"\""#),
            '\\' => out.push_str(r#"\\"#),
            '\n' => out.push_str(r#"\n"#),
            '\r' => out.push_str(r#"\r"#),
            '\t' => out.push_str(r#"\t"#),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

// ─── Error / callee extraction ───────────────────────────────────────────────

fn is_js_keyword(word: &str) -> bool {
    matches!(
        word,
        "if" | "for"
            | "while"
            | "switch"
            | "catch"
            | "function"
            | "return"
            | "typeof"
            | "new"
            | "delete"
            | "void"
            | "in"
            | "of"
            | "do"
            | "else"
            | "with"
            | "instanceof"
            | "yield"
            | "await"
            | "throw"
            | "case"
            | "var"
            | "let"
            | "const"
            | "class"
            | "extends"
            | "super"
            | "this"
            | "null"
            | "true"
            | "false"
            | "break"
            | "continue"
            | "debugger"
            | "default"
            | "export"
            | "import"
            | "try"
            | "finally"
    )
}

/// Walk backwards from a `(` and return the callee token, rejecting keywords.
fn callee_before_paren(line: &str, paren_idx: usize) -> Option<String> {
    let before_paren = line[..paren_idx].trim_end();
    let callee: String = before_paren
        .chars()
        .rev()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '$' | '.'))
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();

    if callee.is_empty() || is_js_keyword(&callee) {
        None
    } else {
        Some(callee)
    }
}

/// Extract the callee name/property from JS source using a QuickJS stack frame.
///
/// QuickJS reports 0-based columns. The previous probe code subtracted 1, which
/// shifted the lookup one character left; on minified code that landed on an
/// earlier `if (` and reported `not a function: if`. We now try the reported
/// column (and a 1-based fallback) and reject JS keywords, returning `None` when
/// no real callee can be resolved.
pub fn extract_callee_from_source(code: &str, stack: &str) -> Option<String> {
    // Stack line looks like: "    at <anonymous> (eval_script:1:3533)".
    let first_line = stack.lines().next()?;
    let loc = match (first_line.rfind('('), first_line.rfind(')')) {
        (Some(start), Some(end)) if end > start => &first_line[start + 1..end],
        _ => first_line,
    };
    let mut parts = loc.rsplit(':');
    let col: usize = parts.next()?.parse().ok()?;
    let line_num: usize = parts.next()?.parse().ok()?;

    let line = code.lines().nth(line_num.saturating_sub(1))?;
    if line.is_empty() {
        return None;
    }
    let col0 = col.min(line.len());

    let mut candidates = Vec::new();
    for base in [col0, col0.saturating_sub(1)] {
        let search_end = (base + 200).min(line.len());
        if let Some(offset) = line[base..search_end].find('(') {
            candidates.push(base + offset);
        }
        if let Some(idx) = line[..base].rfind('(') {
            candidates.push(idx);
        }
    }
    candidates.sort_unstable();
    candidates.dedup();
    candidates.sort_by_key(|idx| idx.abs_diff(col0));

    for paren_idx in candidates {
        if let Some(callee) = callee_before_paren(line, paren_idx) {
            return Some(callee);
        }
    }
    None
}

// ─── Core pipeline ───────────────────────────────────────────────────────────

/// Run the full NOC pipeline on an HTML string.
/// Returns the final `document.body.innerText` after all synchronous scripts,
/// microtasks, and wall-clock `setTimeout` callbacks have completed.
pub fn run_pipeline(html: &str) -> anyhow::Result<String> {
    let html = html.to_owned();
    run_with_pipeline_stack(move || Ok(run_pipeline_inner(&html, None)?.0))
}

/// Run the pipeline and return the crude rendered visible text (Track F).
pub fn run_pipeline_render(html: &str) -> anyhow::Result<String> {
    let html = html.to_owned();
    run_with_pipeline_stack(move || Ok(run_pipeline_inner(&html, None)?.1))
}

fn run_with_pipeline_stack<T, F>(f: F) -> anyhow::Result<T>
where
    T: Send + 'static,
    F: FnOnce() -> anyhow::Result<T> + Send + 'static,
{
    let handle = std::thread::Builder::new()
        .name("noc-pipeline".to_string())
        .stack_size(PIPELINE_THREAD_STACK_SIZE)
        .spawn(f)
        .map_err(|e| anyhow::anyhow!("failed to spawn pipeline thread: {e}"))?;
    match handle.join() {
        Ok(result) => result,
        Err(_) => Err(anyhow::anyhow!("pipeline thread panicked")),
    }
}

/// Run a live interactive page through the same engine as the one-shot
/// pipeline. The caller is responsible for running this on a large-stack
/// thread. `extra_js` is appended after the shared DOM mock/bootstrap.
pub fn run_interactive_page(
    html: &str,
    base_url: &str,
    driver: &mut dyn InteractiveDriver,
    extra_js: &str,
) -> anyhow::Result<Option<String>> {
    let (_text, _rendered, navigation) = run_pipeline_inner_ext(
        html,
        Some(base_url),
        true,
        Some(extra_js),
        Some(driver),
        Some(std::time::Duration::from_secs(2)),
    )?;
    Ok(navigation)
}

#[derive(Debug, Clone)]
struct ScriptTag {
    script_type: Option<String>,
    src: Option<String>,
    inline_body: Option<String>,
    defer: bool,
}

fn collect_script_tags(handle: &Handle, out: &mut Vec<ScriptTag>) {
    match &handle.data {
        NodeData::Element { name, attrs, .. } if &*name.local == "script" => {
            let borrowed = attrs.borrow();
            let src = borrowed
                .iter()
                .find(|a| &*a.name.local == "src")
                .map(|a| a.value.to_string());
            let script_type = borrowed
                .iter()
                .find(|a| &*a.name.local == "type")
                .map(|a| a.value.to_string());
            // `defer` only applies to external classic scripts; module scripts
            // are always deferred regardless of the attribute.
            let defer = src.is_some() && borrowed.iter().any(|a| &*a.name.local == "defer");
            if src.is_some() {
                out.push(ScriptTag {
                    script_type,
                    src,
                    inline_body: None,
                    defer,
                });
            } else {
                let mut body = String::new();
                for child in handle.children.borrow().iter() {
                    extract_text_flat(child, &mut body);
                }
                if !body.trim().is_empty() {
                    out.push(ScriptTag {
                        script_type,
                        src: None,
                        inline_body: Some(body),
                        defer: false,
                    });
                }
            }
        }
        _ => {
            for child in handle.children.borrow().iter() {
                collect_script_tags(child, out);
            }
        }
    }
}

fn is_non_js_script_type(script_type: Option<&str>) -> bool {
    match script_type.map(|s| s.trim().to_ascii_lowercase()) {
        None => false,
        Some(t) if t.is_empty() => false,
        Some(t) => matches!(
            t.as_str(),
            "application/json"
                | "application/ld+json"
                | "application/prs.init-data+json"
                | "speculationrules"
                | "importmap"
                | "text/template"
                | "text/plain"
        ),
    }
}

fn should_eval_as_module(script_type: Option<&str>, code: &str) -> bool {
    if let Some(t) = script_type {
        if t.trim().eq_ignore_ascii_case("module") {
            return true;
        }
    }
    let head = code.trim_start();
    head.starts_with("import ")
        || head.starts_with("import{")
        || head.starts_with("import\"")
        || head.starts_with("import'")
        || head.starts_with("export ")
        || head.starts_with("export{")
        || head.starts_with("export default")
}

fn qjs_error_string(ctx: &Ctx<'_>, error: rquickjs::Error) -> String {
    format!("{}", rquickjs::CaughtError::from_error(ctx, error))
}

fn record_module_error(ctx: &Ctx<'_>, url: &str, message: &str) {
    let code = format!(
        "try {{ __noc_record_error__({}, {}) }} catch (e) {{}}",
        js_string_literal(url),
        js_string_literal(message)
    );
    let _ = ctx.eval::<(), _>(code);
}

#[derive(Default)]
struct ScriptReport {
    oom: bool,
    timed_out: bool,
}

/// Page-readiness budget for asynchronously evaluating module scripts
/// (top-level await and async module graphs). `NOC_MODULE_SETTLE_MS=0` skips
/// the wait; rejected modules never block and a module still pending at the
/// deadline is recorded and reported rather than hanging the page.
fn module_settle_budget() -> std::time::Duration {
    let ms = std::env::var("NOC_MODULE_SETTLE_MS")
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .unwrap_or(1000);
    std::time::Duration::from_millis(ms)
}

fn pending_module_count(ctx: &Ctx<'_>) -> usize {
    ctx.eval::<i32, _>("__noc_pending_module_count__()")
        .map(|count| count.max(0) as usize)
        .unwrap_or(0)
}

fn rust_visible_inner_text(document: &crate::dom::Document, id: crate::dom::NodeId) -> String {
    use crate::dom::node::NodeKind;
    let Ok(node) = document.node(id) else {
        return String::new();
    };
    match node.kind() {
        NodeKind::Text(text) => text.clone(),
        NodeKind::Element(element) => {
            if matches!(
                element.tag_name.as_str(),
                "script" | "style" | "noscript" | "template" | "head" | "title" | "meta" | "link"
            ) {
                return String::new();
            }
            let mut out = String::new();
            for child in node.children() {
                out.push_str(&rust_visible_inner_text(document, *child));
            }
            out
        }
        NodeKind::Document | NodeKind::DocumentFragment | NodeKind::ShadowRoot(_) => {
            let mut out = String::new();
            for child in node.children() {
                out.push_str(&rust_visible_inner_text(document, *child));
            }
            out
        }
        _ => String::new(),
    }
}

/// Work around a QuickJS lexer edge case where a regex literal used as the
/// single-statement body of `if`/`for`/`while`/`with` (for example
/// `if (x) /re/.test(x)`) can be re-lexed as division when the containing
/// function is compiled/evaluated. Wrapping just those regex literals in
/// parentheses is semantics-preserving and avoids the parser error without
/// touching strings, comments, templates, or division expressions.
fn rewrite_control_flow_regexes(source: &str) -> String {
    fn is_ident_start(byte: u8) -> bool {
        byte.is_ascii_alphabetic() || byte == b'_' || byte == b'$'
    }
    fn is_ident(byte: u8) -> bool {
        byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'$'
    }
    fn regex_end(bytes: &[u8], start: usize) -> Option<(usize, usize)> {
        // `start` points at the opening '/'. Returns (index after flags, end of
        // literal including flags).
        let mut i = start + 1;
        let mut in_class = false;
        let mut escaped = false;
        while i < bytes.len() {
            let byte = bytes[i];
            if escaped {
                escaped = false;
                i += 1;
                continue;
            }
            if byte == b'\\' {
                escaped = true;
                i += 1;
                continue;
            }
            if byte == b'\n' || byte == b'\r' {
                return None;
            }
            if in_class {
                if byte == b']' {
                    in_class = false;
                }
            } else if byte == b'[' {
                in_class = true;
            } else if byte == b'/' {
                i += 1;
                while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                    i += 1;
                }
                return Some((i, i));
            }
            i += 1;
        }
        None
    }

    let bytes = source.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len() + 16);
    let mut i = 0usize;
    let mut pending_control = false;
    let mut paren_stack: Vec<bool> = Vec::new();
    let mut after_control_close = false;
    let mut changed = false;
    while i < bytes.len() {
        let byte = bytes[i];
        if byte.is_ascii_whitespace() {
            out.push(byte);
            i += 1;
            continue;
        }
        // Comments.
        if byte == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            let end = bytes[i..]
                .iter()
                .position(|b| *b == b'\n')
                .map(|offset| i + offset)
                .unwrap_or(bytes.len());
            out.extend_from_slice(&bytes[i..end]);
            i = end;
            continue;
        }
        if byte == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            let end = bytes[i + 2..]
                .windows(2)
                .position(|window| window == b"*/")
                .map(|offset| i + 2 + offset + 2)
                .unwrap_or(bytes.len());
            out.extend_from_slice(&bytes[i..end]);
            i = end;
            continue;
        }
        // Strings.
        if byte == b'\'' || byte == b'"' {
            let quote = byte;
            let start = i;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i = (i + 2).min(bytes.len());
                    continue;
                }
                if bytes[i] == quote {
                    i += 1;
                    break;
                }
                i += 1;
            }
            out.extend_from_slice(&bytes[start..i]);
            after_control_close = false;
            pending_control = false;
            continue;
        }
        // Template literals (skipped as a unit; nested `${}` expressions are
        // rare in generated code and this pass is only a conservative fix-up).
        if byte == b'`' {
            let start = i;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i = (i + 2).min(bytes.len());
                    continue;
                }
                if bytes[i] == b'`' {
                    i += 1;
                    break;
                }
                if bytes[i] == b'$' && i + 1 < bytes.len() && bytes[i + 1] == b'{' {
                    // Skip a balanced interpolation.
                    i += 2;
                    let mut depth = 1i32;
                    while i < bytes.len() && depth > 0 {
                        if bytes[i] == b'{' {
                            depth += 1;
                        } else if bytes[i] == b'}' {
                            depth -= 1;
                        } else if bytes[i] == b'`' {
                            i += 1;
                            while i < bytes.len() {
                                if bytes[i] == b'\\' {
                                    i = (i + 2).min(bytes.len());
                                    continue;
                                }
                                if bytes[i] == b'`' {
                                    break;
                                }
                                i += 1;
                            }
                        }
                        i += 1;
                    }
                    continue;
                }
                i += 1;
            }
            out.extend_from_slice(&bytes[start..i]);
            after_control_close = false;
            pending_control = false;
            continue;
        }
        if byte == b'/' {
            if let Some((end, _)) = regex_end(bytes, i) {
                let wrap = after_control_close;
                if wrap {
                    out.push(b'(');
                    changed = true;
                }
                out.extend_from_slice(&bytes[i..end]);
                if wrap {
                    out.push(b')');
                }
                i = end;
                after_control_close = false;
                pending_control = false;
                continue;
            }
            out.push(byte);
            i += 1;
            after_control_close = false;
            pending_control = false;
            continue;
        }
        if is_ident_start(byte) {
            let start = i;
            i += 1;
            while i < bytes.len() && is_ident(bytes[i]) {
                i += 1;
            }
            let word = &source[start..i];
            out.extend_from_slice(&bytes[start..i]);
            let is_control = matches!(word, "if" | "for" | "while" | "with");
            if is_control {
                pending_control = true;
            } else if !(pending_control && word == "await") {
                pending_control = false;
            }
            after_control_close = false;
            continue;
        }
        if byte.is_ascii_digit() {
            let start = i;
            i += 1;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric()
                    || bytes[i] == b'.'
                    || bytes[i] == b'_'
                    || ((bytes[i] == b'+' || bytes[i] == b'-')
                        && i > start
                        && (bytes[i - 1] == b'e' || bytes[i - 1] == b'E')))
            {
                i += 1;
            }
            out.extend_from_slice(&bytes[start..i]);
            after_control_close = false;
            pending_control = false;
            continue;
        }
        match byte {
            b'(' => {
                paren_stack.push(pending_control);
                pending_control = false;
                after_control_close = false;
            }
            b')' => {
                let control = paren_stack.pop().unwrap_or(false);
                after_control_close = control;
                pending_control = false;
            }
            b'[' => {
                after_control_close = false;
                pending_control = false;
            }
            b']' | b'.' => {
                after_control_close = false;
                pending_control = false;
            }
            b'{' => {
                after_control_close = false;
                pending_control = false;
            }
            b'}' => {
                after_control_close = false;
                pending_control = false;
            }
            b';' | b',' | b':' | b'?' | b'=' | b'!' | b'&' | b'|' | b'^' | b'~' | b'+' | b'-'
            | b'*' | b'%' | b'<' | b'>' => {
                after_control_close = false;
                pending_control = false;
            }
            _ => {
                after_control_close = false;
                pending_control = false;
            }
        }
        out.push(byte);
        i += 1;
    }
    // Every transformed byte is ASCII-inserted into valid UTF-8 source.
    if changed {
        String::from_utf8_lossy(&out).into_owned()
    } else {
        source.to_string()
    }
}

fn execute_script_tags(
    ctx: &Ctx<'_>,
    scripts: &[ScriptTag],
    page_url: &str,
    client: &reqwest::blocking::Client,
    load_external: bool,
    module_state: Option<&Rc<RefCell<ModuleLoaderState>>>,
) -> ScriptReport {
    let trace = std::env::var_os("NOC_TRACE_TIMING").is_some();
    let mut report = ScriptReport::default();
    // Browsers run classic, non-deferred scripts while parsing, then deferred
    // classic and module scripts in document order. All HTML is already parsed
    // here, but the ordering still matters: deferred modules may depend on
    // globals initialized by later inline classic scripts.
    let is_deferred = |script: &ScriptTag| {
        script.defer
            || script
                .script_type
                .as_deref()
                .map(|kind| kind.trim().eq_ignore_ascii_case("module"))
                .unwrap_or(false)
    };
    let order: Vec<usize> = (0..scripts.len())
        .filter(|index| !is_deferred(&scripts[*index]))
        .chain((0..scripts.len()).filter(|index| is_deferred(&scripts[*index])))
        .collect();
    for i in order {
        let script = &scripts[i];
        if is_non_js_script_type(script.script_type.as_deref()) {
            continue;
        }
        let (name, code, src_for_current) = if let Some(src) = &script.src {
            if !load_external {
                continue;
            }
            let full = match url::Url::parse(page_url).and_then(|b| b.join(src)) {
                Ok(u) => u.to_string(),
                Err(_) => src.to_string(),
            };
            let fetch_start = std::time::Instant::now();
            let fetched = if let Some(cached) = module_cache_get(&full) {
                Ok(cached)
            } else {
                http_get_text_cached(client, &full).map_err(|e| e.to_string())
            };
            match fetched {
                Ok(body) => {
                    module_cache_put(&full, &body);
                    if trace {
                        eprintln!(
                            "[noc-timing] script #{} fetch {:>7.1} ms ({} bytes) {}",
                            i + 1,
                            fetch_start.elapsed().as_secs_f64() * 1000.0,
                            body.len(),
                            full
                        );
                    }
                    (full.clone(), body, Some(full))
                }
                Err(e) => {
                    eprintln!("[noc-spike] script fetch failed: {e}");
                    continue;
                }
            }
        } else {
            (
                format!("{}#inline-{}", page_url, i + 1),
                script.inline_body.clone().unwrap_or_default(),
                None,
            )
        };
        if code.trim().is_empty() {
            continue;
        }
        eprintln!("[noc-spike] executing script #{}", i + 1);
        let enter = if let Some(src) = &src_for_current {
            format!("__enter_script__({}, null)", js_string_literal(src))
        } else {
            format!("__enter_script__(null, {})", js_string_literal(&code))
        };
        let _ = ctx.eval::<rquickjs::Value, _>(enter);
        let as_module = should_eval_as_module(script.script_type.as_deref(), &code);
        let code = if as_module {
            rewrite_control_flow_regexes(&code)
        } else {
            code
        };
        if as_module {
            if let Some(state) = module_state {
                prefetch_module_graph(
                    state,
                    client,
                    &module_budget_from_env(),
                    page_url,
                    &name,
                    &code,
                );
            }
        }
        let _budget = ScriptBudgetGuard::arm_load();
        let eval_start = std::time::Instant::now();
        if as_module {
            match Module::declare(ctx.clone(), name.clone(), code.clone()) {
                Ok(module) => {
                    let _ = set_module_meta_url(&module, &name);
                    match module.eval() {
                        Ok((_module, promise)) => {
                            let _ = ctx.drain_jobs();
                            if matches!(promise.state(), rquickjs::promise::PromiseState::Pending) {
                                // Top-level await / async module: do not block here.
                                // The event loop will resolve it, and the JS watcher
                                // records/logs a later rejection.
                                if let Err(e) = ctx.globals().set("__noc_module_promise__", promise)
                                {
                                    eprintln!("[noc-spike] module promise bind error: {e}");
                                } else {
                                    let code = format!(
                                        "__watch_module_promise__({}, __noc_module_promise__)",
                                        js_string_literal(&name)
                                    );
                                    if let Err(e) = ctx.eval::<(), _>(code) {
                                        eprintln!(
                                            "[noc-spike] module promise watch error: {}",
                                            qjs_error_string(ctx, e)
                                        );
                                    }
                                }
                            } else if let Err(e) = promise.finish::<rquickjs::Value>() {
                                let text = qjs_error_string(ctx, e);
                                report.oom |= is_heap_oom(&text);
                                record_module_error(ctx, &name, &text);
                                eprintln!("[noc-spike] module promise error: {}", text);
                            }
                        }
                        Err(e) => {
                            let text = qjs_error_string(ctx, e);
                            report.oom |= is_heap_oom(&text);
                            record_module_error(ctx, &name, &text);
                            eprintln!("[noc-spike] module eval error: {}", text);
                        }
                    }
                }
                Err(e) => {
                    let text = qjs_error_string(ctx, e);
                    report.oom |= is_heap_oom(&text);
                    record_module_error(ctx, &name, &text);
                    eprintln!("[noc-spike] module declare error: {}", text);
                }
            }
        } else {
            let mut opts = EvalOptions::default();
            opts.strict = false;
            if let Err(e) = ctx.eval_with_options::<rquickjs::Value, _>(code.clone(), opts) {
                let text = qjs_error_string(ctx, e);
                report.oom |= is_heap_oom(&text);
                eprintln!("[noc-spike] script #{} error: {}", i + 1, text);
            }
        }
        let _ = ctx.eval::<(), _>("__clear_current_script__()");
        if trace {
            eprintln!(
                "[noc-timing] script #{} eval  {:>7.1} ms ({})",
                i + 1,
                eval_start.elapsed().as_secs_f64() * 1000.0,
                if as_module { "module" } else { "classic" }
            );
        }
        let _ = ctx.drain_jobs();
        if budget_tripped() {
            report.timed_out = true;
            break;
        }
    }
    report
}

fn pump_events(
    ctx: &Ctx<'_>,
    event_loop: &Rc<RefCell<EventLoopState>>,
    loop_rx: &mut tokio::sync::mpsc::UnboundedReceiver<LoopMsg>,
    tokio_rt: &tokio::runtime::Runtime,
    max_steps: Option<usize>,
    max_duration: Option<std::time::Duration>,
    max_timer_wait: Option<std::time::Duration>,
) -> anyhow::Result<()> {
    enum LoopEvent {
        Timer(usize),
        Msg(LoopMsg),
    }
    let cap = max_duration.map(|d| tokio::time::Instant::now() + d);
    let mut steps = 0usize;
    loop {
        if max_steps.is_some_and(|max| steps >= max) {
            break;
        }
        let (has_io, next_timer_info) = {
            let state = event_loop.borrow();
            if state.timers.is_empty()
                && state.fetches.is_empty()
                && state.reads.is_empty()
                && state.workers.is_empty()
            {
                break;
            }
            (
                !state.fetches.is_empty() || !state.reads.is_empty() || !state.workers.is_empty(),
                state
                    .timers
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, t)| (t.due, t.id))
                    .map(|(i, t)| (i, t.due)),
            )
        };
        if let (Some(horizon), Some((_, due))) = (max_timer_wait, next_timer_info) {
            if !has_io && due > std::time::Instant::now() + horizon {
                // Leave far-future timers pending instead of blocking the TUI.
                break;
            }
        }

        let event = tokio_rt.block_on(async {
            match (next_timer_info, cap) {
                (Some((idx, due)), Some(cap)) => {
                    let deadline = tokio::time::Instant::from_std(due);
                    tokio::select! {
                        biased;
                        Some(msg) = loop_rx.recv() => Some(LoopEvent::Msg(msg)),
                        _ = tokio::time::sleep_until(deadline) => Some(LoopEvent::Timer(idx)),
                        _ = tokio::time::sleep_until(cap) => None,
                    }
                }
                (Some((idx, due)), None) => {
                    let deadline = tokio::time::Instant::from_std(due);
                    Some(tokio::select! {
                        biased;
                        Some(msg) = loop_rx.recv() => LoopEvent::Msg(msg),
                        _ = tokio::time::sleep_until(deadline) => LoopEvent::Timer(idx),
                    })
                }
                (None, Some(cap)) => tokio::select! {
                    biased;
                    Some(msg) = loop_rx.recv() => Some(LoopEvent::Msg(msg)),
                    _ = tokio::time::sleep_until(cap) => None,
                },
                (None, None) => loop_rx.recv().await.map(LoopEvent::Msg),
            }
        });
        let Some(event) = event else { break };
        match event {
            LoopEvent::Timer(idx) => {
                let PendingTimer {
                    id: timer_id,
                    callback,
                    interval,
                    ..
                } = event_loop.borrow_mut().timers.remove(idx);
                match callback.clone().restore(ctx) {
                    Ok(func) => {
                        if std::env::var_os("NOC_TRACE_EVENTS").is_some() {
                            eprintln!("[noc-timer] fire #{timer_id}");
                        }
                        let (result, tripped) =
                            call_with_budget(|| func.call::<_, rquickjs::Value>(()));
                        if tripped {
                            return Err(page_unresponsive_error("timer callback"));
                        }
                        if let Err(e) = result {
                            eprintln!(
                                "[noc-spike] timer #{} error: {}",
                                timer_id,
                                qjs_error_string(ctx, e)
                            );
                        }
                    }
                    Err(e) => eprintln!("[noc-spike] timer #{} restore error: {}", timer_id, e),
                }
                if let Some(interval) = interval {
                    let mut state = event_loop.borrow_mut();
                    if !state.cancelled.remove(&timer_id) {
                        state.timers.push(PendingTimer {
                            id: timer_id,
                            due: Instant::now() + interval,
                            callback,
                            interval: Some(interval),
                        });
                    }
                }
            }
            LoopEvent::Msg(LoopMsg::FetchHeaders { id, result }) => {
                let pending = event_loop.borrow_mut().fetches.remove(&id);
                if let Some(pending) = pending {
                    match result {
                        Ok((status, headers_json, stream_id, cmd_tx, final_url, redirected)) => {
                            event_loop.borrow_mut().streams.insert(stream_id, cmd_tx);
                            if let Ok(func) = pending.on_resolve.restore(ctx) {
                                let (result, tripped) = call_with_budget(|| {
                                    func.call::<_, rquickjs::Value>((
                                        status,
                                        headers_json,
                                        stream_id,
                                        final_url,
                                        redirected,
                                    ))
                                });
                                if tripped {
                                    return Err(page_unresponsive_error("fetch callback"));
                                }
                                if let Err(e) = result {
                                    eprintln!("[noc-spike] fetch #{} resolve error: {}", id, e);
                                }
                            }
                        }
                        Err(err) => {
                            eprintln!("[noc-spike] fetch #{} failed: {}", id, err);
                            if let Ok(func) = pending.on_reject.restore(ctx) {
                                let (result, tripped) =
                                    call_with_budget(|| func.call::<_, rquickjs::Value>((err,)));
                                if tripped {
                                    return Err(page_unresponsive_error("fetch rejection"));
                                }
                                if let Err(e) = result {
                                    eprintln!("[noc-spike] fetch #{} reject error: {}", id, e);
                                }
                            }
                        }
                    }
                }
            }
            LoopEvent::Msg(LoopMsg::StreamChunk {
                read_id,
                stream_id,
                result,
            }) => {
                let pending = event_loop.borrow_mut().reads.remove(&read_id);
                if let Some(pending) = pending {
                    let _ = pending.stream_id;
                    match result {
                        Ok(Some(chunk)) => {
                            if let Ok(func) = pending.on_resolve.restore(ctx) {
                                let (result, tripped) = call_with_budget(|| {
                                    func.call::<_, rquickjs::Value>((false, chunk))
                                });
                                if tripped {
                                    return Err(page_unresponsive_error("stream callback"));
                                }
                                if let Err(e) = result {
                                    eprintln!(
                                        "[noc-spike] stream #{} read error: {}",
                                        stream_id, e
                                    );
                                }
                            }
                        }
                        Ok(None) => {
                            event_loop.borrow_mut().streams.remove(&stream_id);
                            if let Ok(func) = pending.on_resolve.restore(ctx) {
                                let (result, tripped) = call_with_budget(|| {
                                    func.call::<_, rquickjs::Value>((true, rquickjs::Undefined))
                                });
                                if tripped {
                                    return Err(page_unresponsive_error("stream eof callback"));
                                }
                                if let Err(e) = result {
                                    eprintln!("[noc-spike] stream #{} eof error: {}", stream_id, e);
                                }
                            }
                        }
                        Err(err) => {
                            event_loop.borrow_mut().streams.remove(&stream_id);
                            if let Ok(func) = pending.on_reject.restore(ctx) {
                                let (result, tripped) =
                                    call_with_budget(|| func.call::<_, rquickjs::Value>((err,)));
                                if tripped {
                                    return Err(page_unresponsive_error("stream rejection"));
                                }
                                if let Err(e) = result {
                                    eprintln!(
                                        "[noc-spike] stream #{} reject error: {}",
                                        stream_id, e
                                    );
                                }
                            }
                        }
                    }
                }
            }
            LoopEvent::Msg(LoopMsg::WebSocketEvent { id, json }) => {
                let callback = event_loop
                    .borrow()
                    .websockets
                    .get(&id)
                    .map(|socket| socket.on_event.clone());
                if let Some(callback) = callback {
                    if let Ok(func) = callback.restore(ctx) {
                        let (result, tripped) =
                            call_with_budget(|| func.call::<_, rquickjs::Value>((json.clone(),)));
                        if tripped {
                            return Err(page_unresponsive_error("websocket callback"));
                        }
                        if let Err(e) = result {
                            eprintln!("[noc-spike] websocket #{} callback error: {}", id, e);
                        }
                    }
                }
                if json.contains("\"type\":\"close\"") || json.contains("\"type\":\"error\"") {
                    event_loop.borrow_mut().websockets.remove(&id);
                }
            }
            LoopEvent::Msg(LoopMsg::WorkerMessage { id, json }) => {
                if std::env::var_os("NOC_TRACE_WORKERS").is_some() {
                    eprintln!("[noc-spike] worker #{id} deliver {json}");
                }
                let code = format!(
                    "__noc_worker_deliver__({}, {})",
                    id,
                    js_string_literal(&json)
                );
                if let Err(e) = eval_void_with_budget(ctx, &code) {
                    eprintln!("[noc-spike] worker #{id} delivery error: {e}");
                }
            }
            LoopEvent::Msg(LoopMsg::WorkerError { id, message }) => {
                let code = format!(
                    "__noc_worker_error__({}, {})",
                    id,
                    js_string_literal(&message)
                );
                let _ = eval_void_with_budget(ctx, &code);
            }
            LoopEvent::Msg(LoopMsg::WorkerClosed { id }) => {
                event_loop.borrow_mut().workers.remove(&id);
                let _ = crate::worker::terminate_worker(id);
                let code = format!("__noc_worker_closed__({id})");
                let _ = eval_void_with_budget(ctx, &code);
            }
        }
        if let Err(e) = drain_jobs_with_budget(ctx) {
            if is_page_unresponsive(&e) {
                return Err(e);
            }
            eprintln!("[noc-spike] microtask error: {e}");
        }
        steps += 1;
    }
    Ok(())
}

pub trait InteractiveDriver {
    /// Called once the DOM is parsed and synchronous scripts have run, but
    /// before the (bounded) timer/fetch settle. Drivers can send a cheap
    /// preview snapshot here so the UI paints before slow modules finish.
    fn on_preview(&mut self, _ctx: &Ctx<'_>) -> anyhow::Result<()> {
        Ok(())
    }

    /// Attach the live Rust document and collected stylesheet so thin clients
    /// can request Visual/Reader projections without reimplementing DOM/CSS.
    fn bind_page(&mut self, _document: Rc<RefCell<crate::dom::Document>>, _css_text: String) {}

    fn on_ready(
        &mut self,
        ctx: &Ctx<'_>,
        navigation: &Rc<RefCell<Option<String>>>,
        pump: &mut dyn FnMut() -> anyhow::Result<()>,
    ) -> anyhow::Result<()>;
}

fn run_pipeline_inner(
    html: &str,
    base_url: Option<&str>,
) -> anyhow::Result<(String, String, Option<String>)> {
    run_pipeline_inner_ext(html, base_url, base_url.is_some(), None, None, None)
}

fn run_pipeline_inner_ext(
    html: &str,
    base_url: Option<&str>,
    load_external: bool,
    extra_js: Option<&str>,
    mut driver: Option<&mut dyn InteractiveDriver>,
    settle_budget: Option<std::time::Duration>,
) -> anyhow::Result<(String, String, Option<String>)> {
    // Timers/microtasks that run before `load` are startup work, not an
    // interactive command. Give them the larger load budget; the guard is
    // dropped once the load event has fired.
    let initial_load_phase = InitialLoadPhaseGuard::enter();
    let mut document = crate::dom::parse_html(html)
        .map_err(|error| anyhow::anyhow!("Rust DOM parse failed: {error}"))?;
    let frame_seeds = hydrate_iframes(&mut document, base_url, load_external);
    let rust_doc = Rc::new(RefCell::new(document));
    let rust_initial_revision = rust_doc.borrow().revision();
    // Opt-in phase profiler: `NOC_TRACE_TIMING=1` separates parsing, script
    // fetch/eval, settle, module wait, readiness, and rendering. It is
    // diagnostic only and never changes behavior.
    let trace_timing = std::env::var_os("NOC_TRACE_TIMING").is_some();
    let timing_start = std::time::Instant::now();
    macro_rules! phase {
        ($label:expr) => {
            if trace_timing {
                eprintln!(
                    "[noc-timing] {:>8.1} ms  {}",
                    timing_start.elapsed().as_secs_f64() * 1000.0,
                    $label
                );
            }
        };
    }

    // ── 1. Parse HTML ─────────────────────────────────────────────────────────
    eprintln!("[noc-spike] parsing HTML ({} bytes)", html.len());
    let dom: RcDom = parse_document(RcDom::default(), Default::default())
        .from_utf8()
        .read_from(&mut html.as_bytes())?;
    phase!("parse HTML");

    // ── 2. Collect scripts + static visible text ──────────────────────────────
    let mut scripts: Vec<ScriptTag> = Vec::new();
    collect_script_tags(&dom.document, &mut scripts);
    eprintln!("[noc-spike] found {} script tag(s)", scripts.len());

    let mut visible_parts: Vec<String> = Vec::new();
    collect_visible_text(&dom.document, &mut visible_parts);
    let static_text = if !frame_seeds.is_empty() {
        let document = rust_doc.borrow();
        let root = document.root();
        let body = document
            .query_selector(root, "body")
            .ok()
            .flatten()
            .unwrap_or(root);
        rust_visible_inner_text(&document, body)
    } else {
        visible_parts.join(" ")
    };
    phase!("collect static text/scripts");

    let mut css_text = String::new();
    collect_styles(&dom.document, &mut css_text);
    let mut import_budget = 0usize;
    if load_external {
        css_text = expand_css_imports(&css_text, base_url, 0, &mut import_budget);
        let mut links = Vec::new();
        collect_stylesheet_links(&dom.document, &mut links);
        let mut fetched = 0usize;
        let mut fetched_bytes = 0usize;
        for href in links {
            if fetched >= 16 || fetched_bytes >= 8 * 1024 * 1024 {
                break;
            }
            let full = match base_url {
                Some(base) => url::Url::parse(base)
                    .and_then(|b| b.join(&href))
                    .map(|u| u.to_string())
                    .unwrap_or_else(|_| href.clone()),
                None => href.clone(),
            };
            if !(full.starts_with("http://")
                || full.starts_with("https://")
                || full.starts_with("file://"))
            {
                continue;
            }
            match fetch_css_text(&full) {
                Ok(css) => {
                    if css.len() > 2 * 1024 * 1024 {
                        eprintln!("[noc-spike] stylesheet too large, skipped: {}", full);
                        continue;
                    }
                    fetched += 1;
                    fetched_bytes += css.len();
                    let custom_properties_import_guard = &mut import_budget;
                    let expanded =
                        expand_css_imports(&css, Some(&full), 0, custom_properties_import_guard);
                    css_text.push('\n');
                    css_text.push_str(&expanded);
                    css_text.push('\n');
                }
                Err(e) => {
                    eprintln!("[noc-spike] stylesheet fetch failed: {}: {e:#}", full)
                }
            }
        }
    }

    // ── 3. Set up QuickJS context + single-threaded Tokio event loop ────────
    let tokio_rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let tokio_handle = tokio_rt.handle().clone();
    // The async client is per pipeline/runtime: sharing one across short-lived
    // runtimes (as tests do) can strand pooled connections, while the blocking
    // client below owns its own runtime and is safe to share process-wide.
    let http_client_no_cookies = reqwest::Client::builder()
        .use_rustls_tls()
        .user_agent(BROWSER_USER_AGENT)
        .redirect(browser_redirect_policy())
        .build()?;
    // `redirect: manual` client. The JS fetch layer follows redirects itself
    // so it can enforce CORS, credential, and method rules per hop. Async fetch
    // attaches/stores cookies explicitly so SameSite request context is applied.
    let http_client_manual_no_cookies = reqwest::Client::builder()
        .use_rustls_tls()
        .user_agent(BROWSER_USER_AGENT)
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let script_client = shared_blocking_client().clone();
    let (loop_tx, mut loop_rx) = tokio::sync::mpsc::unbounded_channel::<LoopMsg>();

    let rt = new_js_runtime()?;
    let _module_state = if load_external {
        Some(install_module_loader(
            &rt,
            base_url.unwrap_or("https://example.invalid/"),
            script_client.clone(),
            module_budget_from_env(),
        ))
    } else {
        None
    };
    let ctx = Context::full(&rt)?;
    let event_loop = Rc::new(RefCell::new(EventLoopState::new()));
    let navigation: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let interactive = driver.is_some();

    let heap_limit = js_heap_limit_bytes();
    let pipeline_result: anyhow::Result<(String, String)> = ctx.with(
        |ctx| -> anyhow::Result<(String, String)> {
            let globals = ctx.globals();

            install_crypto_bridges(&ctx, Rc::new(RefCell::new(CryptoState::new())))?;

            {
                let navigation = Rc::clone(&navigation);
                globals.set(
                    "__native_navigate__",
                    Function::new(ctx.clone(), move |url: String| {
                        *navigation.borrow_mut() = Some(url);
                    })?,
                )?;
            }

            // Bridge: console.log → eprintln
            globals.set(
                "__console_log__",
                Function::new(ctx.clone(), |msg: String| {
                    eprintln!("[js console] {}", msg);
                })?,
            )?;

            // Persistent localStorage, scoped to the page origin. The store is
            // process-wide so it survives navigation within one NOC session.
            // Inline `run_pipeline(html)` has no origin and keeps the mock's
            // per-context in-memory store instead.
            if let Some(base) = base_url {
                let origin = storage_origin(Some(base));
                let get_origin = origin.clone();
                globals.set(
                    "__storage_get__",
                    Function::new(ctx.clone(), move |key: String| -> Option<String> {
                        local_storage()
                            .lock()
                            .ok()
                            .and_then(|store| store.get(&get_origin, &key).cloned())
                    })?,
                )?;
                let set_origin = origin.clone();
                globals.set(
                    "__storage_set__",
                    Function::new(ctx.clone(), move |key: String, value: String| -> bool {
                        let ok = local_storage()
                            .lock()
                            .map(|mut store| store.set(&set_origin, &key, value))
                            .unwrap_or(false);
                        if ok {
                            persist_local_storage();
                        }
                        ok
                    })?,
                )?;
                let remove_origin = origin.clone();
                globals.set(
                    "__storage_remove__",
                    Function::new(ctx.clone(), move |key: String| {
                        if let Ok(mut store) = local_storage().lock() {
                            store.remove(&remove_origin, &key);
                        }
                        persist_local_storage();
                    })?,
                )?;
                let clear_origin = origin.clone();
                globals.set(
                    "__storage_clear__",
                    Function::new(ctx.clone(), move || {
                        if let Ok(mut store) = local_storage().lock() {
                            store.clear(&clear_origin);
                        }
                        persist_local_storage();
                    })?,
                )?;
                let keys_origin = origin.clone();
                globals.set(
                    "__storage_keys__",
                    Function::new(ctx.clone(), move || -> String {
                        let keys: Vec<String> = local_storage()
                            .lock()
                            .map(|store| store.keys(&keys_origin))
                            .unwrap_or_default();
                        serde_json::to_string(&keys).unwrap_or_else(|_| "[]".to_string())
                    })?,
                )?;
            }

            // Bridge: document.cookie reads and writes use the shared HTTP jar.
            // The getter hides HttpOnly cookies, as browsers do.
            if let Some(base) = base_url {
                if let Ok(page_url) = url::Url::parse(base) {
                    let set_url = page_url.clone();
                    globals.set(
                        "__native_cookie_set__",
                        Function::new(ctx.clone(), move |value: String| {
                            cookie_jar().add_cookie_str(&value, &set_url);
                        })?,
                    )?;
                    globals.set(
                        "__native_cookie_get__",
                        Function::new(ctx.clone(), move || -> String {
                            cookie_jar().document_cookie(&page_url)
                        })?,
                    )?;
                }
            }

            // Bridge: __url_parse__(input, base) -> JSON from Rust's `url` crate.
            globals.set(
                "__url_parse__",
                Function::new(
                    ctx.clone(),
                    |input: String, base: Option<String>| -> String {
                        url_parse_json(&input, base.as_deref())
                    },
                )?,
            )?;

            // Bridge: __perf_now__() -> monotonic milliseconds since pipeline start.
            {
                let perf_start = Instant::now();
                globals.set(
                    "__perf_now__",
                    Function::new(ctx.clone(), move || -> f64 {
                        perf_start.elapsed().as_secs_f64() * 1000.0
                    })?,
                )?;
            }

            // Bridge: setTimeout(fn, ms) → records (callback, Instant::now() + ms)
            {
                let el_state = Rc::clone(&event_loop);
                globals.set(
                    "__native_set_timeout__",
                    Function::new(
                        ctx.clone(),
                        move |callback: Function<'_>, delay_ms: rquickjs::Value<'_>| {
                            let ms = delay_ms.as_number().unwrap_or(0.0).max(0.0) as u64;
                            let due = Instant::now() + Duration::from_millis(ms);
                            let cb_ctx = callback.ctx().clone();
                            let persistent_cb = Persistent::save(&cb_ctx, callback);

                            let mut state = el_state.borrow_mut();
                            let id = state.next_id;
                            state.next_id += 1;
                            state.timers.push(PendingTimer {
                                id,
                                due,
                                callback: persistent_cb,
                                interval: None,
                            });
                            id
                        },
                    )?,
                )?;
            }

            // Bridge: setInterval(fn, ms) → repeating timer
            {
                let el_state = Rc::clone(&event_loop);
                globals.set(
                    "__native_set_interval__",
                    Function::new(
                        ctx.clone(),
                        move |callback: Function<'_>, delay_ms: rquickjs::Value<'_>| {
                            let ms = delay_ms.as_number().unwrap_or(0.0).max(0.0) as u64;
                            let interval = Duration::from_millis(ms.max(1));
                            let due = Instant::now() + interval;
                            let cb_ctx = callback.ctx().clone();
                            let persistent_cb = Persistent::save(&cb_ctx, callback);

                            let mut state = el_state.borrow_mut();
                            let id = state.next_id;
                            state.next_id += 1;
                            state.timers.push(PendingTimer {
                                id,
                                due,
                                callback: persistent_cb,
                                interval: Some(interval),
                            });
                            id
                        },
                    )?,
                )?;
            }

            // Bridge: clearTimeout/clearInterval(id) → removes pending timer
            {
                let el_state = Rc::clone(&event_loop);
                globals.set(
                    "clearTimeout",
                    Function::new(ctx.clone(), move |id: rquickjs::Value<'_>| {
                        if let Some(target_id) = id.as_number().map(|n| n.max(0.0) as usize) {
                            let mut state = el_state.borrow_mut();
                            state.timers.retain(|t| t.id != target_id);
                            state.cancelled.insert(target_id);
                        }
                    })?,
                )?;
            }
            {
                let el_state = Rc::clone(&event_loop);
                globals.set(
                    "clearInterval",
                    Function::new(ctx.clone(), move |id: rquickjs::Value<'_>| {
                        if let Some(target_id) = id.as_number().map(|n| n.max(0.0) as usize) {
                            let mut state = el_state.borrow_mut();
                            state.timers.retain(|t| t.id != target_id);
                            state.cancelled.insert(target_id);
                        }
                    })?,
                )?;
            }

            // Bridge: __native_load_script__(url, callback)
            // Dynamic <script src> insertion must behave like a browser script:
            // no CORS check, redirects followed, and the source cached. Fetching
            // here (synchronously, like static script tags) avoids applying the
            // fetch() CORS model to third-party scripts.
            {
                let client = script_client.clone();
                globals.set(
                    "__native_load_script__",
                    Function::new(
                        ctx.clone(),
                        move |url: String, callback: Function<'_>| {
                            let result: Result<String, String> =
                                if let Some(cached) = module_cache_get(&url) {
                                    Ok(cached)
                                } else {
                                    http_get_text_cached(&client, &url)
                                        .map_err(|e| e.to_string())
                                };
                            match result {
                                Ok(body) => {
                                    module_cache_put(&url, &body);
                                    let _ = callback
                                        .call::<_, rquickjs::Value>((true, body));
                                }
                                Err(e) => {
                                    let _ = callback.call::<_, rquickjs::Value>((
                                        false,
                                        e,
                                    ));
                                }
                            }
                        },
                    )?,
                )?;
            }

            // Bridge: dedicated Web Workers. The page-side Worker object is
            // registered by the DOM template; these bridges only manage the
            // thread/channel and event-loop bookkeeping.
            {
                let el_state = Rc::clone(&event_loop);
                let loop_tx = loop_tx.clone();
                globals.set(
                    "__native_worker_create__",
                    Function::new(
                        ctx.clone(),
                        move |url: String, _module: bool| -> usize {
                            let id = crate::worker::next_worker_id();
                            el_state.borrow_mut().workers.insert(id);
                            if !crate::worker::spawn_worker(id, url, loop_tx.clone()) {
                                el_state.borrow_mut().workers.remove(&id);
                                let _ = loop_tx.send(crate::LoopMsg::WorkerError {
                                    id,
                                    message: "failed to spawn worker thread".to_string(),
                                });
                            }
                            id
                        },
                    )?,
                )?;
            }
            globals.set(
                "__native_worker_post__",
                Function::new(ctx.clone(), move |id: usize, json: String| {
                    let _ = crate::worker::post_worker(id, json);
                })?,
            )?;
            {
                let el_state = Rc::clone(&event_loop);
                globals.set(
                    "__native_worker_terminate__",
                    Function::new(ctx.clone(), move |id: usize| {
                        let _ = crate::worker::terminate_worker(id);
                        el_state.borrow_mut().workers.remove(&id);
                    })?,
                )?;
            }

            // Bridge: __native_fetch__(url, on_resolve, on_reject)
            // Spawns an async reqwest GET on the single-threaded Tokio runtime.
            // Resolves as soon as HTTP headers arrive, handing JS a stream_id backed
            // by reqwest::Response::bytes_stream().
            {
                let el_state = Rc::clone(&event_loop);
                let no_cookies = http_client_no_cookies.clone();
                let manual_no_cookies = http_client_manual_no_cookies.clone();
                let handle = tokio_handle.clone();
                let tx = loop_tx.clone();
                globals.set(
                    "__native_fetch__",
                    Function::new(
                        ctx.clone(),
                        move |url: String,
                              method: String,
                              headers_json: String,
                              body: Option<String>,
                              options: i64,
                              on_resolve: Function<'_>,
                              on_reject: Function<'_>| {
                            let use_cookies = options & 1 != 0;
                            let follow_redirects = options & 2 != 0;
                            let cross_site = options & 4 != 0;
                            let resolve_ctx = on_resolve.ctx().clone();
                            let reject_ctx = on_reject.ctx().clone();
                            let p_resolve = Persistent::save(&resolve_ctx, on_resolve);
                            let p_reject = Persistent::save(&reject_ctx, on_reject);
                            let method = reqwest::Method::from_bytes(method.as_bytes())
                                .unwrap_or(reqwest::Method::GET);
                            let method_label = method.to_string();
                            let url_label = url.clone();
                            let headers: HashMap<String, String> =
                                serde_json::from_str(&headers_json).unwrap_or_default();

                            let mut state = el_state.borrow_mut();
                            let id = state.next_id;
                            state.next_id += 1;
                            let stream_id = state.next_id;
                            state.next_id += 1;
                            let over_limit = state.fetches.len() >= max_concurrent_fetches();
                            let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel::<()>();
                            state.fetches.insert(
                                id,
                                PendingFetch {
                                    on_resolve: p_resolve,
                                    on_reject: p_reject,
                                    cancel: if over_limit { None } else { Some(cancel_tx) },
                                },
                            );
                            drop(state);

                            if over_limit {
                                let _ = tx.send(LoopMsg::FetchHeaders {
                                    id,
                                    result: Err(format!(
                                        "Too many concurrent requests (limit {})",
                                        max_concurrent_fetches()
                                    )),
                                });
                                return id;
                            }

                            let client = if follow_redirects {
                                no_cookies.clone()
                            } else {
                                manual_no_cookies.clone()
                            };
                            let tx = tx.clone();
                            let stream_handle = handle.clone();
                            handle.spawn(async move {
                                if let Some(reason) = crate::security::request_blocked_reason(&url) {
                                    let _ = tx.send(LoopMsg::FetchHeaders {
                                        id,
                                        result: Err(format!("TypeError: {reason}")),
                                    });
                                    return;
                                }
                                let cookie_url = url::Url::parse(&url).ok();
                                let mut request = client.request(method, &url);
                                if use_cookies {
                                    if let Some(cookie_url) = &cookie_url {
                                        if let Some(cookie) = cookie_jar()
                                            .request_cookie_header_for(cookie_url, cross_site)
                                        {
                                            request = request.header("cookie", cookie);
                                        }
                                    }
                                }
                                for (name, value) in headers {
                                    request = request.header(name, value);
                                }
                                if let Some(body) = body {
                                    request = request.body(body);
                                }
                                let response = tokio::select! {
                                    result = request.send() => Some(result),
                                    _ = cancel_rx => None,
                                };
                                let Some(response) = response else {
                                    let _ = tx.send(LoopMsg::FetchHeaders {
                                        id,
                                        result: Err(
                                            "AbortError: The operation was aborted.".to_string(),
                                        ),
                                    });
                                    return;
                                };
                                match response {
                                    Ok(resp) => {
                                        if use_cookies {
                                            if let Some(cookie_url) = &cookie_url {
                                                cookie_jar().store_response_headers(
                                                    resp.headers(),
                                                    cookie_url,
                                                );
                                            }
                                        }
                                        let status = resp.status().as_u16();
                                        let final_url = resp.url().to_string();
                                        let was_redirected = final_url != url_label;
                                        if std::env::var_os("NOC_TRACE_FETCH").is_some() {
                                            eprintln!(
                                                "[fetch] {} {} -> {}",
                                                method_label, url_label, status
                                            );
                                        }
                                        let headers_json = serde_json::to_string(
                                            &resp
                                                .headers()
                                                .iter()
                                                .map(|(name, value)| {
                                                    (
                                                        name.as_str().to_string(),
                                                        value.to_str().unwrap_or("").to_string(),
                                                    )
                                                })
                                                .collect::<HashMap<_, _>>(),
                                        )
                                        .unwrap_or_else(|_| "{}".to_string());
                                        let (cmd_tx, mut cmd_rx) =
                                            tokio::sync::mpsc::unbounded_channel::<usize>();
                                        let chunk_tx = tx.clone();
                                        let mut decoder =
                                            HttpStreamDecoder::from_headers(resp.headers());
                                        stream_handle.spawn(async move {
                                            let mut stream = resp.bytes_stream();
                                            let mut finished = false;
                                            let mut utf8 = Utf8StreamDecoder::default();
                                            while let Some(read_id) = cmd_rx.recv().await {
                                                let result = if finished {
                                                    Ok(None)
                                                } else {
                                                    loop {
                                                        match stream.next().await {
                                                            Some(Ok(bytes)) => {
                                                                match decoder.push(&bytes) {
                                                                    Ok(decoded) if decoded.is_empty() => continue,
                                                                    Ok(decoded) => {
                                                                        let text = utf8.push(&decoded);
                                                                        if text.is_empty() {
                                                                            continue;
                                                                        }
                                                                        break Ok(Some(text));
                                                                    }
                                                                    Err(e) => break Err(e.to_string()),
                                                                }
                                                            }
                                                            Some(Err(e)) => break Err(e.to_string()),
                                                            None => {
                                                                finished = true;
                                                                match decoder.finish() {
                                                                    Ok(decoded) => {
                                                                        let mut text =
                                                                            utf8.push(&decoded);
                                                                        text.push_str(&utf8.finish());
                                                                        if text.is_empty() {
                                                                            break Ok(None);
                                                                        }
                                                                        break Ok(Some(text));
                                                                    }
                                                                    Err(e) => break Err(e.to_string()),
                                                                }
                                                            }
                                                        }
                                                    }
                                                };
                                                let _ = chunk_tx.send(LoopMsg::StreamChunk {
                                                    read_id,
                                                    stream_id,
                                                    result,
                                                });
                                            }
                                        });
                                        let _ = tx.send(LoopMsg::FetchHeaders {
                                            id,
                                            result: Ok((
                                                status,
                                                headers_json,
                                                stream_id,
                                                cmd_tx,
                                                final_url,
                                                was_redirected,
                                            )),
                                        });
                                    }
                                    Err(e) => {
                                        if std::env::var_os("NOC_TRACE_FETCH").is_some() {
                                            eprintln!(
                                                "[fetch] {} {} -> error: {}",
                                                method_label, url_label, e
                                            );
                                        }
                                        let _ = tx.send(LoopMsg::FetchHeaders {
                                            id,
                                            result: Err(e.to_string()),
                                        });
                                    }
                                }
                            });
                            id
                        },
                    )?,
                )?;
            }

            // Bridge: __native_fetch_abort__(id) cancels a pending request.
            {
                let el_state = Rc::clone(&event_loop);
                globals.set(
                    "__native_fetch_abort__",
                    Function::new(ctx.clone(), move |id: usize| {
                        if let Some(pending) = el_state.borrow_mut().fetches.remove(&id) {
                            if let Some(cancel) = pending.cancel {
                                let _ = cancel.send(());
                            }
                        }
                    })?,
                )?;
            }

            // Bridge: WebSocket connect/send/close. Each socket runs on the
            // page's tokio runtime; events are marshalled back as JSON.
            {
                let el_state = Rc::clone(&event_loop);
                let handle = tokio_handle.clone();
                let tx = loop_tx.clone();
                let origin = base_url
                    .and_then(|base| url::Url::parse(base).ok())
                    .map(|url| url.origin().ascii_serialization())
                    .unwrap_or_else(|| "https://example.invalid".to_string());
                globals.set(
                    "__native_ws_connect__",
                    Function::new(ctx.clone(), move |url: String, on_event: Function<'_>| -> usize {
                        let mut state = el_state.borrow_mut();
                        let id = state.next_id;
                        state.next_id += 1;
                        let cb_ctx = on_event.ctx().clone();
                        let persistent = Persistent::save(&cb_ctx, on_event);
                        let (cmd_tx, mut cmd_rx) =
                            tokio::sync::mpsc::unbounded_channel::<WsCommand>();
                        state.websockets.insert(
                            id,
                            PendingWebSocket {
                                on_event: persistent,
                                send: cmd_tx,
                            },
                        );
                        drop(state);

                        let tx = tx.clone();
                        let origin = origin.clone();
                        handle.spawn(async move {
                            use tokio_tungstenite::tungstenite::client::IntoClientRequest;
                            use tokio_tungstenite::tungstenite::Message;

                            let send_event = |json: String| {
                                let _ = tx.send(LoopMsg::WebSocketEvent { id, json });
                            };
                            if let Some(reason) = crate::security::request_blocked_reason(&url) {
                                send_event(
                                    serde_json::json!({
                                        "type": "error",
                                        "message": reason
                                    })
                                    .to_string(),
                                );
                                return;
                            }
                            let mut request = match url.as_str().into_client_request() {
                                Ok(request) => request,
                                Err(e) => {
                                    send_event(
                                        serde_json::json!({
                                            "type": "error",
                                            "message": e.to_string()
                                        })
                                        .to_string(),
                                    );
                                    return;
                                }
                            };
                            if let Ok(value) =
                                reqwest::header::HeaderValue::from_str(&origin)
                            {
                                request.headers_mut().insert("origin", value);
                            }
                            match tokio_tungstenite::connect_async(request).await {
                                Ok((stream, _response)) => {
                                    send_event("{\"type\":\"open\"}".to_string());
                                    let (mut write, mut read) = stream.split();
                                    loop {
                                        tokio::select! {
                                            command = cmd_rx.recv() => {
                                                match command {
                                                    Some(WsCommand::Text(text)) => {
                                                        if let Err(e) =
                                                            write.send(Message::Text(text.into())).await
                                                        {
                                                            send_event(
                                                                serde_json::json!({
                                                                    "type": "error",
                                                                    "message": e.to_string()
                                                                })
                                                                .to_string(),
                                                            );
                                                            break;
                                                        }
                                                    }
                                                    Some(WsCommand::Close(code, reason)) => {
                                                        let frame = tokio_tungstenite::tungstenite::protocol::CloseFrame {
                                                            code: code
                                                                .unwrap_or(1000)
                                                                .into(),
                                                            reason: reason.into(),
                                                        };
                                                        let _ = write
                                                            .send(Message::Close(Some(frame)))
                                                            .await;
                                                        break;
                                                    }
                                                    None => break,
                                                }
                                            }
                                            message = read.next() => {
                                                match message {
                                                    Some(Ok(Message::Text(text))) => {
                                                        send_event(
                                                            serde_json::json!({
                                                                "type": "message",
                                                                "data": text.to_string()
                                                            })
                                                            .to_string(),
                                                        );
                                                    }
                                                    Some(Ok(Message::Binary(bytes))) => {
                                                        send_event(
                                                            serde_json::json!({
                                                                "type": "message",
                                                                "data": String::from_utf8_lossy(&bytes)
                                                            })
                                                            .to_string(),
                                                        );
                                                    }
                                                    Some(Ok(Message::Ping(payload))) => {
                                                        let _ = write.send(Message::Pong(payload)).await;
                                                    }
                                                    Some(Ok(Message::Close(frame))) => {
                                                        let code = frame
                                                            .as_ref()
                                                            .map(|frame| u16::from(frame.code))
                                                            .unwrap_or(1000);
                                                        let reason = frame
                                                            .as_ref()
                                                            .map(|frame| frame.reason.to_string())
                                                            .unwrap_or_default();
                                                        send_event(
                                                            serde_json::json!({
                                                                "type": "close",
                                                                "code": code,
                                                                "reason": reason,
                                                                "wasClean": true
                                                            })
                                                            .to_string(),
                                                        );
                                                        break;
                                                    }
                                                    Some(Ok(_)) => {}
                                                    Some(Err(e)) => {
                                                        send_event(
                                                            serde_json::json!({
                                                                "type": "error",
                                                                "message": e.to_string()
                                                            })
                                                            .to_string(),
                                                        );
                                                        break;
                                                    }
                                                    None => {
                                                        send_event(
                                                            "{\"type\":\"close\",\"code\":1006,\"reason\":\"\",\"wasClean\":false}".to_string(),
                                                        );
                                                        break;
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                                Err(e) => {
                                    send_event(
                                        serde_json::json!({
                                            "type": "error",
                                            "message": e.to_string()
                                        })
                                        .to_string(),
                                    );
                                    send_event(
                                        "{\"type\":\"close\",\"code\":1006,\"reason\":\"\",\"wasClean\":false}".to_string(),
                                    );
                                }
                            }
                        });
                        id
                    })?,
                )?;
            }
            {
                let el_state = Rc::clone(&event_loop);
                globals.set(
                    "__native_ws_send__",
                    Function::new(ctx.clone(), move |id: usize, text: String| {
                        if let Some(socket) = el_state.borrow().websockets.get(&id) {
                            let _ = socket.send.send(WsCommand::Text(text));
                        }
                    })?,
                )?;
            }
            {
                let el_state = Rc::clone(&event_loop);
                globals.set(
                    "__native_ws_close__",
                    Function::new(ctx.clone(), move |id: usize, code: i32, reason: String| {
                        let send = el_state
                            .borrow()
                            .websockets
                            .get(&id)
                            .map(|socket| socket.send.clone());
                        if let Some(send) = send {
                            let _ = send.send(WsCommand::Close(
                                u16::try_from(code).ok(),
                                reason,
                            ));
                        }
                    })?,
                )?;
            }

            // Bridge: __native_stream_read__(stream_id, on_resolve, on_reject)
            // Requests the next chunk from an active response.bytes_stream().
            {
                let el_state = Rc::clone(&event_loop);
                globals.set(
                    "__native_stream_read__",
                    Function::new(
                        ctx.clone(),
                        move |stream_id: usize,
                              on_resolve: Function<'_>,
                              on_reject: Function<'_>| {
                            let resolve_ctx = on_resolve.ctx().clone();
                            let reject_ctx = on_reject.ctx().clone();
                            let p_resolve = Persistent::save(&resolve_ctx, on_resolve);
                            let p_reject = Persistent::save(&reject_ctx, on_reject);

                            let mut state = el_state.borrow_mut();
                            let read_id = state.next_id;
                            state.next_id += 1;

                            if let Some(cmd_tx) = state.streams.get(&stream_id).cloned() {
                                state.reads.insert(
                                    read_id,
                                    PendingRead {
                                        stream_id,
                                        on_resolve: p_resolve,
                                        on_reject: p_reject,
                                    },
                                );
                                let _ = cmd_tx.send(read_id);
                            } else if let Ok(func) = p_resolve.restore(&resolve_ctx) {
                                // Stream already closed/EOF -> resolve immediately with (true, undefined)
                                let _ =
                                    func.call::<_, rquickjs::Value>((true, rquickjs::Undefined));
                            }
                        },
                    )?,
                )?;
            }

            // ── 4. Bootstrap: shared DOM mock hydrated with the parsed page ──────
            let fetch_shim = r#"
function Headers(init) {
    if (!(this instanceof Headers)) return new Headers(init);
    this._map = {};
    if (!init) return;
    if (init instanceof Headers) {
        init.forEach(function (value, name) { this.append(name, value); }, this);
        return;
    }
    if (typeof init === 'object' && typeof init[Symbol.iterator] === 'function') {
        var it = init[Symbol.iterator]();
        var step;
        while (!(step = it.next()).done) this.append(step.value[0], step.value[1]);
        return;
    }
    if (typeof init === 'object') {
        for (var name in init) {
            if (Object.prototype.hasOwnProperty.call(init, name)) this.append(name, init[name]);
        }
    }
}
Headers.prototype.append = function (name, value) {
    name = String(name).toLowerCase();
    value = String(value);
    if (Object.prototype.hasOwnProperty.call(this._map, name)) {
        this._map[name] += ', ' + value;
    } else {
        this._map[name] = value;
    }
};
Headers.prototype.set = function (name, value) { this._map[String(name).toLowerCase()] = String(value); };
Headers.prototype.get = function (name) {
    name = String(name).toLowerCase();
    return Object.prototype.hasOwnProperty.call(this._map, name) ? this._map[name] : null;
};
Headers.prototype.has = function (name) {
    return Object.prototype.hasOwnProperty.call(this._map, String(name).toLowerCase());
};
Headers.prototype.delete = function (name) { delete this._map[String(name).toLowerCase()]; };
Headers.prototype.forEach = function (callback, thisArg) {
    for (var name in this._map) {
        if (Object.prototype.hasOwnProperty.call(this._map, name)) callback.call(thisArg, this._map[name], name, this);
    }
};
Headers.prototype.entries = function () {
    var pairs = [];
    for (var name in this._map) {
        if (Object.prototype.hasOwnProperty.call(this._map, name)) pairs.push([name, this._map[name]]);
    }
    return pairs[Symbol.iterator]();
};
Headers.prototype.keys = function () {
    var keys = [];
    for (var name in this._map) if (Object.prototype.hasOwnProperty.call(this._map, name)) keys.push(name);
    return keys[Symbol.iterator]();
};
Headers.prototype.values = function () {
    var values = [];
    for (var name in this._map) if (Object.prototype.hasOwnProperty.call(this._map, name)) values.push(this._map[name]);
    return values[Symbol.iterator]();
};
Headers.prototype[Symbol.iterator] = Headers.prototype.entries;

function Request(input, init) {
    if (!(this instanceof Request)) return new Request(input, init);
    init = init || {};
    if (input instanceof Request) {
        this.url = input.url;
        this.method = init.method ? String(init.method).toUpperCase() : input.method;
        this.headers = new Headers(init.headers === undefined ? input.headers : init.headers);
        this.body = init.body === undefined ? input.body : init.body;
        this.credentials = init.credentials || input.credentials;
        this.mode = init.mode || input.mode;
        this.cache = init.cache || input.cache;
        this.redirect = init.redirect || input.redirect;
        this.referrer = init.referrer || input.referrer;
        this.signal = init.signal || input.signal;
    } else {
        this.url = new URL(String(input), location.href).href;
        this.method = String(init.method || 'GET').toUpperCase();
        this.headers = new Headers(init.headers);
        this.body = init.body === undefined ? null : init.body;
        this.credentials = init.credentials || 'same-origin';
        this.mode = init.mode || 'cors';
        this.cache = init.cache || 'default';
        this.redirect = init.redirect || 'follow';
        this.referrer = init.referrer || 'about:client';
        this.signal = init.signal || null;
    }
}
Request.prototype.clone = function () { return new Request(this); };

function Response(body, init) {
    if (!(this instanceof Response)) return new Response(body, init);
    init = init || {};
    this.status = init.status === undefined ? 200 : Number(init.status);
    this.statusText = init.statusText === undefined ? '' : String(init.statusText);
    this.ok = this.status >= 200 && this.status < 300;
    this.headers = new Headers(init.headers);
    this.url = init.url || '';
    this.redirected = !!init.redirected;
    this.type = init.type || 'default';
    this.bodyUsed = false;
    this._bodyText = null;
    this._bodyBytes = null;
    this._bodyStream = null;
    this._textPromise = null;
    this.body = null;
    if (body !== undefined && body !== null) {
        if (typeof body === 'string') {
            this._bodyText = body;
        } else if (body && typeof body.getReader === 'function') {
            this._bodyStream = body;
        } else if (typeof Blob !== 'undefined' && body instanceof Blob) {
            this._bodyBytes = body._bytes;
        } else if (typeof ArrayBuffer !== 'undefined' && body instanceof ArrayBuffer) {
            this._bodyBytes = new Uint8Array(body);
        } else if (typeof ArrayBuffer !== 'undefined' && ArrayBuffer.isView && ArrayBuffer.isView(body)) {
            this._bodyBytes = new Uint8Array(body.buffer, body.byteOffset, body.byteLength);
        } else {
            this._bodyText = String(body);
        }
        if (this._bodyStream !== null) {
            this.body = this._bodyStream;
        } else {
            var self = this;
            this.body = new ReadableStream({
                start: function (controller) {
                    if (self._bodyText !== null) controller.enqueue(self._bodyText);
                    else if (self._bodyBytes !== null) controller.enqueue(new TextDecoder('utf-8').decode(self._bodyBytes));
                    controller.close();
                }
            });
        }
    }
}
Response.prototype.clone = function () {
    var copy = new Response(null, {
        status: this.status,
        statusText: this.statusText,
        headers: this.headers,
        url: this.url,
        redirected: this.redirected,
        type: this.type
    });
    copy._bodyText = this._bodyText;
    copy._bodyBytes = this._bodyBytes;
    if (this._bodyText !== null || this._bodyBytes !== null) {
        var source = this;
        copy.body = new ReadableStream({
            start: function (controller) {
                if (source._bodyText !== null) controller.enqueue(source._bodyText);
                else controller.enqueue(new TextDecoder('utf-8').decode(source._bodyBytes));
                controller.close();
            }
        });
    } else {
        copy.body = this.body;
    }
    return copy;
};
Response.prototype.text = function () {
    var self = this;
    if (this._bodyText !== null) {
        this.bodyUsed = true;
        return Promise.resolve(this._bodyText);
    }
    if (!this.body) return Promise.resolve('');
    if (this._textPromise) return this._textPromise;
    var reader = this.body.getReader();
    var chunks = [];
    var decoder = new TextDecoder('utf-8');
    function normalize(value) {
        if (typeof value === 'string') return value;
        if (value === undefined || value === null) return '';
        return decoder.decode(value);
    }
    function pump() {
        return reader.read().then(function (res) {
            if (res.done) {
                self.bodyUsed = true;
                self._bodyText = chunks.join('');
                return self._bodyText;
            }
            chunks.push(normalize(res.value));
            return pump();
        });
    }
    this._textPromise = pump();
    return this._textPromise;
};
Response.prototype.json = function () {
    return this.text().then(function (text) { return JSON.parse(text); });
};
Response.prototype.arrayBuffer = function () {
    return this.text().then(function (text) { return new TextEncoder().encode(text).buffer; });
};
Response.prototype.blob = function () {
    return this.text().then(function (text) { return new Blob([text]); });
};
Response.error = function () {
    var response = new Response(null, { status: 0, statusText: '' });
    response.ok = false;
    response.type = 'error';
    return response;
};
Response.json = function (data, init) {
    init = init || {};
    var headers = init.headers || {};
    if (!(headers instanceof Headers)) {
        headers = new Headers(headers);
    }
    if (!headers.has('Content-Type')) headers.set('Content-Type', 'application/json');
    init.headers = headers;
    return new Response(JSON.stringify(data), init);
};
Response.redirect = function (url, status) {
    status = status === undefined ? 302 : Number(status);
    return new Response(null, { status: status, headers: { Location: String(url) } });
};

// ── Cache API (per-origin, persisted through localStorage) ──────────────────
var __caches__ = {};
function __cache_url__(input) {
    if (input && typeof input === 'object') {
        if (input.url) return __resolve_document_url__(String(input.url));
        if (input.href) return String(input.href);
    }
    return __resolve_document_url__(String(input));
}
function __cache_request_parts__(input) {
    var url = __cache_url__(input);
    var method = 'GET';
    var headers = {};
    if (input && typeof input === 'object') {
        if (input.method) method = String(input.method).toUpperCase();
        if (input.headers && typeof input.headers.forEach === 'function') {
            input.headers.forEach(function (value, name) {
                headers[String(name).toLowerCase()] = String(value);
            });
        } else if (input.headers) {
            for (var name in input.headers) {
                if (Object.prototype.hasOwnProperty.call(input.headers, name)) {
                    headers[String(name).toLowerCase()] = String(input.headers[name]);
                }
            }
        }
    }
    return { url: url, method: method, headers: headers, key: method + ' ' + url };
}
function __cache_search_key__(url) {
    var cut = url.indexOf('?');
    return cut === -1 ? url : url.slice(0, cut);
}
function __cache_vary_matches__(entry, headers) {
    var vary = entry.vary || [];
    for (var i = 0; i < vary.length; i++) {
        var name = String(vary[i]).trim().toLowerCase();
        if (!name) continue;
        if ((headers[name] || '') !== ((entry.varyHeaders || {})[name] || '')) return false;
    }
    return true;
}
function __cache_storage_key__(name) { return '__noc_cache__:' + name; }
function Cache(name) {
    this._name = String(name);
    this._entries = {};
    try {
        var raw = localStorage.getItem(__cache_storage_key__(this._name));
        if (raw) this._entries = JSON.parse(raw) || {};
    } catch (e) { this._entries = {}; }
}
Cache.prototype._save = function () {
    try {
        localStorage.setItem(__cache_storage_key__(this._name), JSON.stringify(this._entries));
    } catch (e) {}
};
Cache.prototype.put = function (request, response) {
    var self = this;
    var parts = __cache_request_parts__(request);
    if (parts.method !== 'GET') {
        return Promise.reject(new TypeError('Cache.put: only GET requests can be cached'));
    }
    return Promise.resolve(response).then(function (res) {
        if (!res) throw new TypeError('Cache.put: no response');
        var bodyPromise = res.clone ? res.clone().text() : res.text();
        return Promise.resolve(bodyPromise).then(function (body) {
            var headers = {};
            if (res.headers && res.headers._map) headers = res.headers._map;
            var vary = [];
            var varyHeader = res.headers && res.headers.get ? res.headers.get('vary') : '';
            if (varyHeader) {
                vary = String(varyHeader).split(',').map(function (name) {
                    return name.trim().toLowerCase();
                }).filter(function (name) { return name.length > 0; });
            }
            self._entries[parts.key] = {
                url: parts.url,
                method: parts.method,
                status: res.status === undefined ? 200 : Number(res.status),
                statusText: res.statusText || '',
                headers: headers,
                vary: vary,
                varyHeaders: parts.headers,
                body: body === undefined ? '' : String(body)
            };
            self._save();
        });
    });
};
Cache.prototype.add = function (request) {
    return fetch(request).then(function (response) { return this.put(request, response); }.bind(this));
};
Cache.prototype.addAll = function (requests) {
    var self = this;
    return Promise.all(requests.map(function (request) { return self.add(request); }));
};
Cache.prototype.match = function (request, options) {
    options = options || {};
    var parts = __cache_request_parts__(request);
    var wantedUrl = options.ignoreSearch ? __cache_search_key__(parts.url) : parts.url;
    var self = this;
    var keys = Object.keys(this._entries);
    for (var i = 0; i < keys.length; i++) {
        var entry = this._entries[keys[i]];
        var entryUrl = options.ignoreSearch ? __cache_search_key__(entry.url) : entry.url;
        if (entryUrl !== wantedUrl) continue;
        if (!options.ignoreMethod && entry.method !== parts.method) continue;
        if (!options.ignoreVary && !__cache_vary_matches__(entry, parts.headers)) continue;
        return Promise.resolve(new Response(entry.body, {
            status: entry.status,
            statusText: entry.statusText,
            headers: new Headers(entry.headers)
        }));
    }
    return Promise.resolve(undefined);
};
Cache.prototype.matchAll = function (request, options) {
    if (request === undefined) {
        var self = this;
        return Promise.all(Object.keys(this._entries).map(function (key) {
            return self.match(self._entries[key], options);
        }));
    }
    return this.match(request, options).then(function (response) {
        return response === undefined ? [] : [response];
    });
};
Cache.prototype.delete = function (request, options) {
    options = options || {};
    var parts = __cache_request_parts__(request);
    var keys = Object.keys(this._entries);
    for (var i = 0; i < keys.length; i++) {
        var entry = this._entries[keys[i]];
        var url = options.ignoreSearch ? __cache_search_key__(entry.url) : entry.url;
        var wanted = options.ignoreSearch ? __cache_search_key__(parts.url) : parts.url;
        if (url !== wanted || (!options.ignoreMethod && entry.method !== parts.method)) continue;
        delete this._entries[keys[i]];
        this._save();
        return Promise.resolve(true);
    }
    return Promise.resolve(false);
};
Cache.prototype.keys = function (options) {
    options = options || {};
    var self = this;
    return Promise.resolve(Object.keys(this._entries).map(function (key) {
        var entry = self._entries[key];
        return {
            url: options.ignoreSearch ? __cache_search_key__(entry.url) : entry.url,
            method: entry.method,
            headers: new Headers(entry.varyHeaders || {})
        };
    }));
};
var caches = {
    _open: {},
    open: function (name) {
        name = String(name);
        if (!this._open[name]) this._open[name] = new Cache(name);
        return Promise.resolve(this._open[name]);
    },
    has: function (name) {
        name = String(name);
        return Promise.resolve(!!localStorage.getItem(__cache_storage_key__(name)));
    },
    delete: function (name) {
        name = String(name);
        var existed = !!localStorage.getItem(__cache_storage_key__(name));
        localStorage.removeItem(__cache_storage_key__(name));
        delete this._open[name];
        return Promise.resolve(existed);
    },
    keys: function () {
        var names = [];
        for (var i = 0; i < localStorage.length; i++) {
            var key = localStorage.key(i);
            if (key && key.indexOf('__noc_cache__:') === 0) {
                names.push(key.slice('__noc_cache__:'.length));
            }
        }
        return Promise.resolve(names);
    },
    match: function (request) {
        var self = this;
        return this.keys().then(function (names) {
            var index = 0;
            function next() {
                if (index >= names.length) return undefined;
                var cache = self._open[names[index++]] || new Cache(names[index - 1]);
                return cache.match(request).then(function (response) {
                    return response === undefined ? next() : response;
                });
            }
            return next();
        });
    }
};

// ── IndexedDB (basic object-store subset, persisted in localStorage) ────────
function __idb_clone__(value) {
    if (value === undefined) return undefined;
    return JSON.parse(JSON.stringify(value));
}
function __idb_save__(db) {
    try {
        localStorage.setItem('__noc_idb__:' + db.name, JSON.stringify({
            version: db.version,
            stores: db._stores
        }));
    } catch (e) {}
}
function __idb_event__(type, target) {
    return {
        type: type, target: target, currentTarget: target,
        preventDefault: function () {}
    };
}
function __idb_dispatch__(request, type) {
    var event = __idb_event__(type, request);
    var handler = request['on' + type];
    if (typeof handler === 'function') {
        try { handler.call(request, event); }
        catch (e) { if (typeof __console_log__ === 'function') __console_log__('[idb handler error] ' + e); }
    }
    var listeners = (request._listeners && request._listeners[type]) || [];
    for (var i = 0; i < listeners.length; i++) {
        try { listeners[i].call(request, event); }
        catch (e) { if (typeof __console_log__ === 'function') __console_log__('[idb listener error] ' + e); }
    }
}
function IDBRequest() {
    this.result = undefined;
    this.error = null;
    this.readyState = 'pending';
    this.onsuccess = null;
    this.onerror = null;
    this._listeners = {};
}
IDBRequest.prototype.addEventListener = function (type, fn) {
    type = String(type);
    if (!this._listeners[type]) this._listeners[type] = [];
    this._listeners[type].push(fn);
};
IDBRequest.prototype.removeEventListener = function (type, fn) {
    var list = this._listeners[String(type)];
    if (!list) return;
    var idx = list.indexOf(fn);
    if (idx >= 0) list.splice(idx, 1);
};
IDBRequest.prototype._succeed = function (value) {
    this.result = value;
    this.readyState = 'done';
    __idb_dispatch__(this, 'success');
};
IDBRequest.prototype._fail = function (error) {
    this.error = error;
    this.readyState = 'done';
    __idb_dispatch__(this, 'error');
};
function IDBOpenDBRequest() {
    IDBRequest.call(this);
    this.onupgradeneeded = null;
    this.onblocked = null;
}
IDBOpenDBRequest.prototype = Object.create(IDBRequest.prototype);
IDBOpenDBRequest.prototype.constructor = IDBOpenDBRequest;

function IDBDatabase(name, version) {
    this.name = String(name);
    this.version = version || 1;
    this._stores = {};
    this.onversionchange = null;
    this.onclose = null;
}
IDBDatabase.prototype.objectStoreNames = function () {
    var names = Object.keys(this._stores);
    names.contains = function (name) { return this.indexOf(String(name)) !== -1; };
    return names;
};
Object.defineProperty(IDBDatabase.prototype, 'objectStoreNames', {
    configurable: true,
    get: function () {
        var names = Object.keys(this._stores);
        names.contains = function (name) { return this.indexOf(String(name)) !== -1; };
        return names;
    }
});
IDBDatabase.prototype.createObjectStore = function (name, options) {
    name = String(name);
    options = options || {};
    if (!this._stores[name]) {
        this._stores[name] = {
            keyPath: options.keyPath === undefined ? null : options.keyPath,
            autoIncrement: !!options.autoIncrement,
            records: {},
            indexes: {}
        };
    }
    __idb_save__(this);
    return new IDBObjectStore(this, name);
};
IDBDatabase.prototype.deleteObjectStore = function (name) {
    delete this._stores[String(name)];
    __idb_save__(this);
};
IDBDatabase.prototype.transaction = function (names, mode) {
    return new IDBTransaction(this, names, mode || 'readonly');
};
IDBDatabase.prototype.close = function () {
    if (typeof this.onclose === 'function') this.onclose(__idb_event__('close', this));
};

function IDBTransaction(db, names, mode) {
    this.db = db;
    this.mode = mode;
    this._names = typeof names === 'string' ? [names] : (names || []);
    this.oncomplete = null;
    this.onerror = null;
    this.onabort = null;
    this.error = null;
    this._listeners = {};
    this._pending = 0;
    this._completionScheduled = false;
    this._aborted = false;
    this._snapshot = mode === 'readonly'
        ? null
        : JSON.parse(JSON.stringify(db._stores || {}));
}
IDBTransaction.prototype.addEventListener = function (type, fn) {
    type = String(type);
    if (!this._listeners[type]) this._listeners[type] = [];
    this._listeners[type].push(fn);
};
IDBTransaction.prototype.removeEventListener = function (type, fn) {
    var list = this._listeners[String(type)] || [];
    var idx = list.indexOf(fn);
    if (idx >= 0) list.splice(idx, 1);
};
IDBTransaction.prototype._begin = function () {
    this._pending += 1;
};
IDBTransaction.prototype._end = function () {
    this._pending = Math.max(0, this._pending - 1);
    if (this._pending === 0 && !this._completionScheduled) {
        var self = this;
        this._completionScheduled = true;
        setTimeout(function () {
            self._completionScheduled = false;
            if (self._pending === 0 && !self._aborted) {
                __idb_dispatch__(self, 'complete');
            }
        }, 0);
    }
};
IDBTransaction.prototype.objectStore = function (name) {
    return new IDBObjectStore(this.db, String(name), this);
};
IDBTransaction.prototype.abort = function () {
    if (this._aborted) return;
    this._aborted = true;
    this.error = new Error('AbortError');
    if (this._snapshot !== null && this._snapshot !== undefined) {
        this.db._stores = JSON.parse(JSON.stringify(this._snapshot));
        __idb_save__(this.db);
    }
    __idb_dispatch__(this, 'abort');
};
IDBTransaction.prototype.commit = function () {};

function __idb_sorted_keys__(records) {
    var keys = Object.keys(records);
    keys.sort(function (a, b) {
        var na = Number(a), nb = Number(b);
        if (!isNaN(na) && !isNaN(nb)) return na - nb;
        return a < b ? -1 : a > b ? 1 : 0;
    });
    return keys;
}
function IDBKeyRange(lower, upper, lowerOpen, upperOpen) {
    this.lower = lower === undefined ? null : lower;
    this.upper = upper === undefined ? null : upper;
    this.lowerOpen = !!lowerOpen;
    this.upperOpen = !!upperOpen;
    this.__idb_range__ = true;
}
IDBKeyRange.only = function (value) { return new IDBKeyRange(value, value, false, false); };
IDBKeyRange.lowerBound = function (value, open) { return new IDBKeyRange(value, null, !!open, true); };
IDBKeyRange.upperBound = function (value, open) { return new IDBKeyRange(null, value, true, !!open); };
IDBKeyRange.bound = function (lower, upper, lowerOpen, upperOpen) {
    return new IDBKeyRange(lower, upper, !!lowerOpen, !!upperOpen);
};
function __idb_compare_keys__(a, b) {
    var na = Number(a), nb = Number(b);
    if (!isNaN(na) && !isNaN(nb)) return na < nb ? -1 : na > nb ? 1 : 0;
    a = String(a); b = String(b);
    return a < b ? -1 : a > b ? 1 : 0;
}
function __idb_key_in_range__(key, range) {
    if (range.lower !== null && range.lower !== undefined) {
        var cmp = __idb_compare_keys__(key, range.lower);
        if (cmp < 0 || (cmp === 0 && range.lowerOpen)) return false;
    }
    if (range.upper !== null && range.upper !== undefined) {
        var cmp2 = __idb_compare_keys__(key, range.upper);
        if (cmp2 > 0 || (cmp2 === 0 && range.upperOpen)) return false;
    }
    return true;
}

function IDBObjectStore(db, name, transaction) {
    this.db = db;
    this.name = String(name);
    this.transaction = transaction || {
        db: db,
        mode: 'readwrite',
        error: null,
        oncomplete: null,
        onerror: null,
        onabort: null,
        _listeners: {},
        _begin: function () {},
        _end: function () {},
        commit: function () {},
        abort: function () {}
    };
    var meta = db._stores[this.name] || { keyPath: null, autoIncrement: false, records: {} };
    this.keyPath = meta.keyPath;
    this.autoIncrement = !!meta.autoIncrement;
}
IDBObjectStore.prototype._meta = function () {
    if (!this.db._stores[this.name]) {
        this.db._stores[this.name] = { keyPath: this.keyPath, autoIncrement: this.autoIncrement, records: {}, indexes: {} };
    }
    var meta = this.db._stores[this.name];
    if (!meta.indexes) meta.indexes = {};
    return meta;
};
function __idb_extract_key__(value, keyPath) {
    if (keyPath === null || keyPath === undefined || !value || typeof value !== 'object') return undefined;
    if (Array.isArray(keyPath)) {
        var out = [];
        for (var ai = 0; ai < keyPath.length; ai++) {
            var part = __idb_extract_key__(value, keyPath[ai]);
            if (part === undefined) return undefined;
            out.push(part);
        }
        return out;
    }
    var parts = String(keyPath).split('.');
    var current = value;
    for (var i = 0; i < parts.length; i++) {
        if (current === null || current === undefined) return undefined;
        current = current[parts[i]];
    }
    return current;
}
function __idb_index_entries__(storeMeta, indexMeta, query, reverse, unique) {
    var entries = [];
    var keys = __idb_sorted_keys__(storeMeta.records);
    for (var i = 0; i < keys.length; i++) {
        var primary = keys[i];
        var value = storeMeta.records[primary];
        var indexKey = __idb_extract_key__(value, indexMeta.keyPath);
        if (indexKey === undefined) continue;
        if (query !== undefined && query !== null) {
            if (typeof query === 'object' && query.__idb_range__) {
                if (!__idb_key_in_range__(indexKey, query)) continue;
            } else if (__idb_compare_keys__(indexKey, query) !== 0) {
                continue;
            }
        }
        entries.push({ indexKey: indexKey, primaryKey: primary, value: value });
    }
    entries.sort(function (a, b) {
        var cmp = __idb_compare_keys__(a.indexKey, b.indexKey);
        return cmp !== 0 ? cmp : __idb_compare_keys__(a.primaryKey, b.primaryKey);
    });
    if (reverse) entries.reverse();
    if (unique) {
        var seen = {};
        var deduped = [];
        for (var j = 0; j < entries.length; j++) {
            var marker = typeof entries[j].indexKey + ':' + String(entries[j].indexKey);
            if (seen[marker]) continue;
            seen[marker] = true;
            deduped.push(entries[j]);
        }
        entries = deduped;
    }
    return entries;
}
function IDBIndex(store, name) {
    this.objectStore = store;
    this.name = String(name);
    var meta = store._meta().indexes[this.name] || { keyPath: null, unique: false, multiEntry: false };
    this.keyPath = meta.keyPath;
    this.unique = !!meta.unique;
    this.multiEntry = !!meta.multiEntry;
}
IDBIndex.prototype._meta = function () {
    return this.objectStore._meta().indexes[this.name] || { keyPath: this.keyPath, unique: this.unique, multiEntry: this.multiEntry };
};
IDBIndex.prototype._request = function (fn) {
    return this.objectStore._request(fn);
};
IDBIndex.prototype.get = function (key) {
    var self = this;
    return this._request(function () {
        var entries = __idb_index_entries__(self.objectStore._meta(), self._meta(), key, false, false);
        return entries.length ? __idb_clone__(entries[0].value) : undefined;
    });
};
IDBIndex.prototype.getKey = function (key) {
    var self = this;
    return this._request(function () {
        var entries = __idb_index_entries__(self.objectStore._meta(), self._meta(), key, false, false);
        return entries.length ? entries[0].primaryKey : undefined;
    });
};
IDBIndex.prototype.getAll = function (query) {
    var self = this;
    return this._request(function () {
        var entries = __idb_index_entries__(self.objectStore._meta(), self._meta(), query, false, false);
        return entries.map(function (entry) { return __idb_clone__(entry.value); });
    });
};
IDBIndex.prototype.getAllKeys = function (query) {
    var self = this;
    return this._request(function () {
        var entries = __idb_index_entries__(self.objectStore._meta(), self._meta(), query, false, false);
        return entries.map(function (entry) { return entry.primaryKey; });
    });
};
IDBIndex.prototype.count = function (query) {
    var self = this;
    return this._request(function () {
        return __idb_index_entries__(self.objectStore._meta(), self._meta(), query, false, false).length;
    });
};
IDBIndex.prototype.openCursor = function (query, direction) {
    var self = this;
    var store = this.objectStore;
    var request = new IDBRequest();
    var tx = store.transaction;
    if (tx && tx._begin) tx._begin();
    var dir = String(direction || 'next');
    var reverse = dir === 'prev' || dir === 'prevunique';
    var unique = dir === 'nextunique' || dir === 'prevunique';
    var entries = null;
    var index = 0;
    function step() {
        if (entries === null) {
            entries = __idb_index_entries__(store._meta(), self._meta(), query, reverse, unique);
        }
        if (index >= entries.length) {
            request._succeed(null);
            if (tx && tx._end) tx._end();
            return;
        }
        var entry = entries[index++];
        var cursor = {
            key: entry.indexKey,
            primaryKey: entry.primaryKey,
            direction: dir,
            value: __idb_clone__(entry.value),
            continue: function () { setTimeout(step, 0); },
            advance: function (count) { index += Math.max(0, (Number(count) || 1) - 1); setTimeout(step, 0); },
            delete: function () { return store.delete(entry.primaryKey); },
            update: function (value) { return store.put(value, entry.primaryKey); }
        };
        request._succeed(cursor);
    }
    setTimeout(step, 0);
    return request;
};
IDBIndex.prototype.openKeyCursor = function (query, direction) {
    return this.openCursor(query, direction);
};
Object.defineProperty(IDBObjectStore.prototype, 'indexNames', {
    configurable: true,
    get: function () { return Object.keys(this._meta().indexes || {}); }
});
IDBObjectStore.prototype.createIndex = function (name, keyPath, options) {
    name = String(name);
    options = options || {};
    var meta = this._meta();
    if (meta.indexes[name]) throw new Error('ConstraintError: index already exists');
    meta.indexes[name] = {
        keyPath: keyPath,
        unique: !!options.unique,
        multiEntry: !!options.multiEntry
    };
    __idb_save__(this.db);
    return new IDBIndex(this, name);
};
IDBObjectStore.prototype.deleteIndex = function (name) {
    delete this._meta().indexes[String(name)];
    __idb_save__(this.db);
};
IDBObjectStore.prototype.index = function (name) {
    name = String(name);
    if (!this._meta().indexes[name]) throw new Error('NotFoundError: index not found');
    return new IDBIndex(this, name);
};
IDBObjectStore.prototype._request = function (fn) {
    var request = new IDBRequest();
    var tx = this.transaction;
    if (tx && tx._begin) tx._begin();
    try {
        setTimeout(function () {
            try {
                var value = fn();
                request._succeed(value);
                if (tx && tx._end) tx._end();
            } catch (e) {
                request._fail(e);
                if (tx && tx._snapshot !== null && tx._snapshot !== undefined) tx.abort();
                else if (tx && tx._end) tx._end();
            }
        }, 0);
    } catch (e) {
        request._fail(e);
        if (tx && tx._snapshot !== null && tx._snapshot !== undefined) tx.abort();
        else if (tx && tx._end) tx._end();
    }
    return request;
};
IDBObjectStore.prototype.put = function (value, key) {
    var self = this;
    return this._request(function () {
        var meta = self._meta();
        var recordKey = key;
        if (meta.keyPath !== null && value && typeof value === 'object') recordKey = value[meta.keyPath];
        if ((recordKey === undefined || recordKey === null) && meta.autoIncrement) {
            recordKey = Object.keys(meta.records).length + 1;
        }
        if (recordKey === undefined || recordKey === null) throw new Error('DataError: no key');
        meta.records[String(recordKey)] = __idb_clone__(value);
        __idb_save__(self.db);
        return recordKey;
    });
};
IDBObjectStore.prototype.add = function (value, key) {
    var self = this;
    return this._request(function () {
        var meta = self._meta();
        var recordKey = key;
        if (meta.keyPath !== null && value && typeof value === 'object') recordKey = value[meta.keyPath];
        if ((recordKey === undefined || recordKey === null) && meta.autoIncrement) {
            recordKey = Object.keys(meta.records).length + 1;
        }
        if (recordKey === undefined || recordKey === null) throw new Error('DataError: no key');
        if (Object.prototype.hasOwnProperty.call(meta.records, String(recordKey))) {
            throw new Error('ConstraintError: key already exists');
        }
        meta.records[String(recordKey)] = __idb_clone__(value);
        __idb_save__(self.db);
        return recordKey;
    });
};
IDBObjectStore.prototype.get = function (key) {
    var self = this;
    return this._request(function () {
        return __idb_clone__(self._meta().records[String(key)]);
    });
};
IDBObjectStore.prototype.getAll = function (query) {
    var self = this;
    return this._request(function () {
        var meta = self._meta();
        var keys = __idb_sorted_keys__(meta.records);
        if (query !== undefined && query !== null) {
            if (typeof query === 'object' && query.__idb_range__) {
                keys = keys.filter(function (key) { return __idb_key_in_range__(key, query); });
            } else {
                keys = keys.filter(function (key) { return __idb_compare_keys__(key, query) === 0; });
            }
        }
        return keys.map(function (key) { return __idb_clone__(meta.records[key]); });
    });
};
IDBObjectStore.prototype.delete = function (key) {
    var self = this;
    return this._request(function () {
        delete self._meta().records[String(key)];
        __idb_save__(self.db);
    });
};
IDBObjectStore.prototype.clear = function () {
    var self = this;
    return this._request(function () {
        self._meta().records = {};
        __idb_save__(self.db);
    });
};
IDBObjectStore.prototype.count = function (query) {
    var self = this;
    return this._request(function () {
        var keys = Object.keys(self._meta().records);
        if (query === undefined || query === null) return keys.length;
        if (typeof query === 'object' && query.__idb_range__) {
            return keys.filter(function (key) { return __idb_key_in_range__(key, query); }).length;
        }
        return Object.prototype.hasOwnProperty.call(self._meta().records, String(query)) ? 1 : 0;
    });
};
IDBObjectStore.prototype.getAllKeys = function () {
    var self = this;
    return this._request(function () {
        return __idb_sorted_keys__(self._meta().records);
    });
};
IDBObjectStore.prototype.getKey = function (key) {
    var self = this;
    return this._request(function () {
        var records = self._meta().records;
        return Object.prototype.hasOwnProperty.call(records, String(key)) ? key : undefined;
    });
};
IDBObjectStore.prototype.openCursor = function (query, direction) {
    var self = this;
    var request = new IDBRequest();
    var tx = this.transaction;
    if (tx && tx._begin) tx._begin();
    var dir = String(direction || 'next');
    var reverse = dir === 'prev' || dir === 'prevunique';
    var unique = dir === 'nextunique' || dir === 'prevunique';
    var keys = null;
    var index = 0;
    function step() {
        if (keys === null) {
            keys = __idb_sorted_keys__(self._meta().records);
            if (reverse) keys.reverse();
            if (query !== undefined && query !== null) {
                if (typeof query === 'object' && query.__idb_range__) {
                    keys = keys.filter(function (key) { return __idb_key_in_range__(key, query); });
                } else {
                    keys = keys.filter(function (key) { return __idb_compare_keys__(key, query) === 0; });
                }
            }
            if (unique) {
                var seen = {};
                keys = keys.filter(function (key) {
                    var marker = typeof key + ':' + String(key);
                    if (seen[marker]) return false;
                    seen[marker] = true;
                    return true;
                });
            }
        }
        if (index >= keys.length) {
            request._succeed(null);
            if (tx && tx._end) tx._end();
            return;
        }
        var key = keys[index++];
        var records = self._meta().records;
        var cursor = {
            key: key,
            primaryKey: key,
            direction: dir,
            value: __idb_clone__(records[String(key)]),
            continue: function () { setTimeout(step, 0); },
            advance: function (count) { index += Math.max(0, (Number(count) || 1) - 1); setTimeout(step, 0); },
            delete: function () { return self.delete(key); },
            update: function (value) { return self.put(value, key); }
        };
        request._succeed(cursor);
    }
    setTimeout(step, 0);
    return request;
};

var indexedDB = {
    open: function (name, version) {
        name = String(name);
        var request = new IDBOpenDBRequest();
        setTimeout(function () {
            var upgradeBackup;
            try {
                var raw = localStorage.getItem('__noc_idb__:' + name);
                var stored = raw ? JSON.parse(raw) : null;
                var db = new IDBDatabase(name, version || (stored && stored.version) || 1);
                if (stored) {
                    db._stores = stored.stores || {};
                    db.version = stored.version || db.version;
                }
                var upgrade = !stored || (version && Number(version) > db.version);
                if (upgrade) {
                    upgradeBackup = raw;
                    var oldVersion = stored ? (stored.version || 0) : 0;
                    if (version && Number(version) > db.version) db.version = Number(version);
                    request.result = db;
                    var event = __idb_event__('upgradeneeded', request);
                    event.oldVersion = oldVersion;
                    event.newVersion = db.version;
                    var handler = request.onupgradeneeded;
                    if (typeof handler === 'function') handler.call(request, event);
                    var listeners = request._listeners.upgradeneeded || [];
                    for (var i = 0; i < listeners.length; i++) listeners[i].call(request, event);
                    __idb_save__(db);
                }
                request.result = db;
                request._succeed(db);
            } catch (e) {
                if (upgradeBackup !== undefined) {
                    if (upgradeBackup === null) localStorage.removeItem('__noc_idb__:' + name);
                    else localStorage.setItem('__noc_idb__:' + name, upgradeBackup);
                }
                request._fail(e);
            }
        }, 0);
        return request;
    },
    deleteDatabase: function (name) {
        name = String(name);
        var request = new IDBRequest();
        setTimeout(function () {
            try {
                localStorage.removeItem('__noc_idb__:' + name);
                request._succeed(undefined);
            } catch (e) { request._fail(e); }
        }, 0);
        return request;
    },
    databases: function () {
        var out = [];
        for (var i = 0; i < localStorage.length; i++) {
            var key = localStorage.key(i);
            if (key && key.indexOf('__noc_idb__:') === 0) {
                try {
                    var data = JSON.parse(localStorage.getItem(key));
                    out.push({ name: key.slice('__noc_idb__:'.length), version: data.version || 1 });
                } catch (e) {}
            }
        }
        return Promise.resolve(out);
    }
};

var __noc_pending_modules__ = [];
function __watch_module_promise__(url, promise) {
    var entry = { url: String(url || ''), settled: false, rejected: false };
    __noc_pending_modules__.push(entry);
    Promise.resolve(promise).then(function () {
        entry.settled = true;
    }, function (e) {
        entry.settled = true;
        entry.rejected = true;
        var text = e && e.message
            ? ((e.name ? e.name + ': ' : '') + e.message)
            : String(e);
        __noc_record_error__(url, text);
        if (typeof __console_log__ === 'function') {
            __console_log__('[module async error] ' + url + ': ' + text);
        }
    });
}

function __noc_pending_module_count__() {
    var pending = 0;
    for (var i = 0; i < __noc_pending_modules__.length; i++) {
        if (!__noc_pending_modules__[i].settled) pending++;
    }
    return pending;
}

function __noc_rejected_module_count__() {
    var rejected = 0;
    for (var i = 0; i < __noc_pending_modules__.length; i++) {
        if (__noc_pending_modules__[i].rejected) rejected++;
    }
    return rejected;
}

function __response_from_native__(status, headersJson, streamId, finalUrl, redirected) {
    var response = new Response(null, {
        status: status,
        headers: JSON.parse(headersJson || '{}'),
        url: finalUrl || '',
        redirected: !!redirected
    });
    response.body = __readable_stream_from_native__(streamId);
    return response;
}

var __CORS_SAFELISTED_HEADERS__ = {
    'accept': 1, 'accept-language': 1, 'content-language': 1,
    'content-type': 1, 'range': 1
};
var __CORS_SAFELISTED_RESPONSE_HEADERS__ = {
    'cache-control': 1, 'content-language': 1, 'content-length': 1,
    'content-type': 1, 'expires': 1, 'last-modified': 1, 'pragma': 1
};
function __fetch_origin__(url) {
    try { return new URL(String(url)).origin; } catch (e) { return 'null'; }
}
function __fetch_scheme__(url) {
    try { return new URL(String(url)).protocol; } catch (e) { return ''; }
}
function __cors_simple_method__(method) {
    method = String(method).toUpperCase();
    return method === 'GET' || method === 'HEAD' || method === 'POST';
}
function __cors_simple_header__(name, value) {
    name = String(name).toLowerCase();
    if (!__CORS_SAFELISTED_HEADERS__[name]) return false;
    if (name !== 'content-type') return true;
    value = String(value).toLowerCase().split(';')[0].trim();
    return value === 'application/x-www-form-urlencoded'
        || value === 'multipart/form-data'
        || value === 'text/plain';
}
function __start_native_fetch__(url, method, headers, body, useCookies, followRedirects, crossSite) {
    var control = { id: 0 };
    control.promise = new Promise(function (resolve, reject) {
        control.id = __native_fetch__(
            url,
            method,
            JSON.stringify(headers),
            body,
            (useCookies ? 1 : 0)
                | (followRedirects ? 2 : 0)
                | (crossSite ? 4 : 0),
            function (status, headersJson, streamId, finalUrl, redirected) {
                resolve(__response_from_native__(
                    status, headersJson, streamId, finalUrl, redirected
                ));
            },
            function (errMsg) {
                reject(new Error(errMsg));
            }
        );
    });
    return control;
}
function __cors_preflight__(url, method, headers) {
    var names = [];
    for (var name in headers) {
        if (!Object.prototype.hasOwnProperty.call(headers, name)) continue;
        if (name === 'origin') continue;
        if (!__cors_simple_header__(name, headers[name])) {
            names.push(name);
        }
    }
    var preflight = {
        origin: location.origin,
        'access-control-request-method': method
    };
    if (names.length) preflight['access-control-request-headers'] = names.join(',');
    return __start_native_fetch__(url, 'OPTIONS', preflight, null, false, false, false).promise
        .then(function (response) {
            var allowOrigin = response.headers.get('access-control-allow-origin');
            if (allowOrigin !== '*' && allowOrigin !== location.origin) {
                throw new TypeError('CORS preflight: origin not allowed');
            }
            var allowMethods = (response.headers.get('access-control-allow-methods') || '')
                .toLowerCase().split(',').map(function (s) { return s.trim(); });
            if (allowMethods.indexOf('*') === -1
                && allowMethods.indexOf(String(method).toLowerCase()) === -1) {
                throw new TypeError('CORS preflight: method not allowed');
            }
            var allowHeaders = (response.headers.get('access-control-allow-headers') || '')
                .toLowerCase().split(',').map(function (s) { return s.trim(); });
            for (var i = 0; i < names.length; i++) {
                if (allowHeaders.indexOf('*') === -1
                    && allowHeaders.indexOf(names[i].toLowerCase()) === -1) {
                    throw new TypeError('CORS preflight: header not allowed: ' + names[i]);
                }
            }
            return true;
        });
}
function __cors_validate_redirect__(response, credentialsInclude) {
    var allowOrigin = response.headers.get('access-control-allow-origin');
    if (allowOrigin !== '*' && allowOrigin !== location.origin) {
        throw new TypeError('CORS redirect: origin not allowed');
    }
    if (credentialsInclude) {
        if (allowOrigin === '*') throw new TypeError('CORS redirect: wildcard with credentials');
        if (response.headers.get('access-control-allow-credentials') !== 'true') {
            throw new TypeError('CORS redirect: credentials not allowed');
        }
    }
}
function __cors_validate_response__(response, credentialsInclude) {
    var allowOrigin = response.headers.get('access-control-allow-origin');
    if (allowOrigin !== '*' && allowOrigin !== location.origin) {
        throw new TypeError('CORS: origin not allowed');
    }
    if (credentialsInclude) {
        if (allowOrigin === '*') throw new TypeError('CORS: wildcard origin with credentials');
        if (response.headers.get('access-control-allow-credentials') !== 'true') {
            throw new TypeError('CORS: credentials not allowed');
        }
    }
    var exposed = (response.headers.get('access-control-expose-headers') || '')
        .toLowerCase().split(',').map(function (s) { return s.trim(); });
    var filtered = {};
    response.headers.forEach(function (value, name) {
        if (__CORS_SAFELISTED_RESPONSE_HEADERS__[name]
            || name.indexOf('access-control-') === 0
            || exposed.indexOf(name) !== -1
            || exposed.indexOf('*') !== -1) {
            filtered[name] = value;
        }
    });
    response.headers = new Headers(filtered);
}

function fetch(input, init) {
    var request = input instanceof Request ? input : new Request(input, init);
    if (typeof __service_worker_intercept_fetch__ === 'function') {
        var intercepted = __service_worker_intercept_fetch__(request);
        if (intercepted) {
            return intercepted.then(function (response) {
                if (response) return response;
                return __noc_fetch_base__(input, init);
            });
        }
    }
    return __noc_fetch_base__(input, init);
}

function __noc_fetch_base__(input, init) {
    var request = input instanceof Request ? input : new Request(input, init);
    return new Promise(function (resolve, reject) {
        var scheme = __fetch_scheme__(request.url);
        if (scheme !== 'http:' && scheme !== 'https:') {
            reject(new TypeError('fetch: unsupported URL scheme ' + (scheme || '(invalid)')));
            return;
        }
        if (__url_blocked_by_policy__(request.url)) {
            reject(new TypeError('fetch: blocked by navigation policy'));
            return;
        }

        var credentials = request.credentials || 'same-origin';

        var headers = {};
        request.headers.forEach(function (value, name) {
            if (name !== 'cookie' && name !== 'host') headers[name] = value;
        });
        var body = null;
        if (request.body !== null && request.body !== undefined
            && request.method !== 'GET' && request.method !== 'HEAD') {
            if (typeof request.body === 'string') {
                body = request.body;
            } else if (typeof URLSearchParams !== 'undefined' && request.body instanceof URLSearchParams) {
                headers['content-type'] = 'application/x-www-form-urlencoded;charset=UTF-8';
                body = request.body.toString();
            } else if (typeof FormData !== 'undefined' && request.body instanceof FormData) {
                var boundary = '----nocform' + Math.random().toString(16).slice(2);
                var parts = [];
                function escapePart(text) {
                    return String(text).replace(/\r?\n/g, ' ').replace(/"/g, '%22');
                }
                for (var ei = 0; ei < request.body._entries.length; ei++) {
                    var entry = request.body._entries[ei];
                    var name = escapePart(entry[0]);
                    var value = entry[1];
                    parts.push('--' + boundary + '\r\n');
                    if (typeof Blob !== 'undefined' && value instanceof Blob) {
                        var filename = escapePart(value.name || 'blob');
                        parts.push('Content-Disposition: form-data; name="' + name
                            + '"; filename="' + filename + '"\r\n');
                        parts.push('Content-Type: ' + (value.type || 'application/octet-stream')
                            + '\r\n\r\n');
                        parts.push(new TextDecoder('utf-8').decode(value._bytes || new Uint8Array()));
                        parts.push('\r\n');
                    } else {
                        parts.push('Content-Disposition: form-data; name="' + name + '"\r\n\r\n');
                        parts.push(String(value));
                        parts.push('\r\n');
                    }
                }
                parts.push('--' + boundary + '--\r\n');
                body = parts.join('');
                headers['content-type'] = 'multipart/form-data; boundary=' + boundary;
            } else if (typeof Blob !== 'undefined' && request.body instanceof Blob) {
                body = new TextDecoder('utf-8').decode(request.body._bytes);
            } else {
                body = String(request.body);
            }
        }

        var controls = [];
        var settled = false;
        var signal = request.signal;
        function cleanup() {
            if (signal) signal.removeEventListener('abort', onAbort);
        }
        function finishResolve(response) {
            if (settled) return;
            settled = true;
            cleanup();
            resolve(response);
        }
        function finishReject(error) {
            if (settled) return;
            settled = true;
            cleanup();
            reject(error);
        }
        function onAbort() {
            for (var i = 0; i < controls.length; i++) {
                if (controls[i].id) __native_fetch_abort__(controls[i].id);
            }
            finishReject(__abort_error__(signal.reason));
        }
        if (signal && signal.aborted) {
            finishReject(__abort_error__(signal.reason));
            return;
        }
        if (signal) signal.addEventListener('abort', onAbort);

        var maxRedirects = typeof __noc_max_redirects__ === 'number'
            ? __noc_max_redirects__ : 10;
        var currentUrl = request.url;
        var currentMethod = request.method;
        var currentBody = body;
        var redirects = 0;
        var redirected = false;

        function isRedirect(status) {
            return status === 301 || status === 302 || status === 303
                || status === 307 || status === 308;
        }
        function finalize(response, enforce) {
            var reqSame = !__cors_enabled__ || __fetch_origin__(currentUrl) === location.origin;
            var include = reqSame ? credentials !== 'omit' : credentials === 'include';
            if (enforce && request.mode !== 'no-cors') {
                __cors_validate_response__(response, include);
            }
            response.url = currentUrl;
            response.redirected = redirected;
            return response;
        }
        function attempt() {
            var reqSame = !__cors_enabled__ || __fetch_origin__(currentUrl) === location.origin;
            var enforce = __cors_enabled__ && !reqSame;
            var include = reqSame ? credentials !== 'omit' : credentials === 'include';
            var attemptHeaders = {};
            for (var name in headers) {
                if (Object.prototype.hasOwnProperty.call(headers, name)) {
                    attemptHeaders[name] = headers[name];
                }
            }
            if (enforce && request.mode !== 'no-cors') {
                attemptHeaders.origin = location.origin;
            }
            var simpleReq = __cors_simple_method__(currentMethod);
            if (simpleReq) {
                for (var headerName in attemptHeaders) {
                    if (headerName === 'origin') continue;
                    if (!__cors_simple_header__(headerName, attemptHeaders[headerName])) {
                        simpleReq = false;
                        break;
                    }
                }
            }
            var preflight = (enforce && request.mode !== 'no-cors' && !simpleReq)
                ? __cors_preflight__(currentUrl, currentMethod, attemptHeaders)
                : Promise.resolve(true);
            return preflight.then(function () {
                // Real pages follow redirects in JS to enforce CORS and
                // credential/method rules on every hop. Inline/test pipelines
                // keep native following for compatibility.
                var follow = !__cors_enabled__;
                var crossSite = __cors_enabled__ && !reqSame;
                var control = __start_native_fetch__(
                    currentUrl, currentMethod, attemptHeaders, currentBody, include, follow,
                    crossSite
                );
                controls.push(control);
                return control.promise;
            }).then(function (response) {
                if (__cors_enabled__ && isRedirect(response.status)
                    && request.redirect !== 'manual') {
                    if (request.redirect === 'error') {
                        throw new TypeError('fetch: redirect blocked');
                    }
                    var locationHeader = response.headers.get('location');
                    if (!locationHeader) return finalize(response, enforce);
                    if (enforce && request.mode !== 'no-cors') {
                        __cors_validate_redirect__(response, include);
                    }
                    redirects++;
                    if (redirects > maxRedirects) {
                        throw new TypeError('fetch: too many redirects');
                    }
                    var next;
                    try {
                        next = new URL(locationHeader, currentUrl).href;
                    } catch (e) {
                        throw new TypeError('fetch: invalid redirect URL');
                    }
                    var nextScheme = __fetch_scheme__(next);
                    if (nextScheme !== 'http:' && nextScheme !== 'https:') {
                        throw new TypeError('fetch: unsupported redirect scheme');
                    }
                    if (__url_blocked_by_policy__(next)) {
                        throw new TypeError('fetch: redirect blocked by policy');
                    }
                    if (response.status === 303
                        || ((response.status === 301 || response.status === 302)
                            && currentMethod === 'POST')) {
                        currentMethod = 'GET';
                        currentBody = null;
                        delete headers['content-type'];
                        delete headers['content-length'];
                    }
                    currentUrl = next;
                    redirected = true;
                    return attempt();
                }
                return finalize(response, enforce);
            });
        }
        attempt().then(finishResolve, finishReject);
    });
}

function WebSocket(url, protocols) {
    if (!(this instanceof WebSocket)) return new WebSocket(url, protocols);
    var parsed;
    try {
        parsed = new URL(String(url), location.href);
    } catch (e) {
        var syntax = new Error('WebSocket: invalid URL');
        syntax.name = 'SyntaxError';
        throw syntax;
    }
    if (parsed.protocol !== 'ws:' && parsed.protocol !== 'wss:') {
        var scheme = new Error('WebSocket: URL scheme must be ws or wss');
        scheme.name = 'SyntaxError';
        throw scheme;
    }
    if (__url_blocked_by_policy__(parsed.href)) {
        var blocked = new Error('WebSocket: blocked by navigation policy');
        blocked.name = 'SecurityError';
        throw blocked;
    }
    this.url = parsed.href;
    this.readyState = WebSocket.CONNECTING;
    this.bufferedAmount = 0;
    this.extensions = '';
    this.protocol = '';
    this.binaryType = 'blob';
    this.onopen = null;
    this.onmessage = null;
    this.onerror = null;
    this.onclose = null;
    var self = this;
    this._id = __native_ws_connect__(this.url, function (json) {
        var data;
        try { data = JSON.parse(json); } catch (e) { return; }
        if (data.type === 'open') self.readyState = WebSocket.OPEN;
        var event;
        if (data.type === 'message') {
            event = new MessageEvent('message', { data: data.data });
        } else if (data.type === 'close') {
            self.readyState = WebSocket.CLOSED;
            event = new Event('close');
            event.code = data.code === undefined ? 1006 : data.code;
            event.reason = data.reason || '';
            event.wasClean = !!data.wasClean;
        } else if (data.type === 'error') {
            self.readyState = WebSocket.CLOSED;
            event = new Event('error');
            event.message = data.message || '';
        } else {
            event = new Event(data.type);
        }
        self.dispatchEvent(event);
    });
}
WebSocket.prototype = Object.create(EventTarget.prototype);
WebSocket.prototype.constructor = WebSocket;
WebSocket.CONNECTING = 0;
WebSocket.OPEN = 1;
WebSocket.CLOSING = 2;
WebSocket.CLOSED = 3;
WebSocket.prototype.CONNECTING = 0;
WebSocket.prototype.OPEN = 1;
WebSocket.prototype.CLOSING = 2;
WebSocket.prototype.CLOSED = 3;
WebSocket.prototype.dispatchEvent = function (event) {
    var handler = this['on' + event.type];
    if (typeof handler === 'function') {
        try { handler.call(this, event); } catch (e) {}
    }
    return EventTarget.prototype.dispatchEvent.call(this, event);
};
WebSocket.prototype.send = function (data) {
    if (this.readyState !== WebSocket.OPEN) {
        var error = new Error('WebSocket is not open');
        error.name = 'InvalidStateError';
        throw error;
    }
    __native_ws_send__(this._id, String(data));
};
WebSocket.prototype.close = function (code, reason) {
    if (this.readyState >= WebSocket.CLOSING) return;
    this.readyState = WebSocket.CLOSING;
    __native_ws_close__(
        this._id,
        code === undefined ? 1000 : Number(code),
        reason === undefined ? '' : String(reason)
    );
};
"#;
            crate::dom::install_dom_bindings_with_css(&ctx, rust_doc.clone(), &css_text).map_err(
                |error| anyhow::anyhow!("Rust DOM binding install failed: {error}"),
            )?;
            let bootstrap = format!(
                "{}\n{}\n{}\n{}",
                include_str!("dom/rust_runtime_shim.js"),
                include_str!("dom/rust_runtime_compat.js"),
                fetch_shim,
                extra_js.unwrap_or("")
            );

            if let Err(error) = ctx.eval::<(), _>(bootstrap) {
                let message = qjs_error_string(&ctx, error);
                eprintln!("[bootstrap error] {message}");
                return Err(anyhow::anyhow!("bootstrap failed: {message}"));
            }
            phase!("bootstrap JS");
            {
                let allowed: Vec<String> = std::env::var("NOC_ALLOWED_ORIGINS")
                    .unwrap_or_default()
                    .split(',')
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(str::to_string)
                    .collect();
                globals.set(
                    "__noc_allowed_origins_json__",
                    serde_json::to_string(&allowed).unwrap_or_else(|_| "[]".to_string()),
                )?;
                let _ = ctx.eval::<(), _>(
                    "__noc_allowed_origins__ = JSON.parse(__noc_allowed_origins_json__);",
                );
                globals.set(
                    "__noc_block_private__",
                    std::env::var_os("NOC_BLOCK_PRIVATE_NETWORK").is_some(),
                )?;
                globals.set("__noc_max_redirects__", max_redirects() as i64)?;
            }
            if std::env::var_os("NOC_TRACE_EVENTS").is_some() {
                let _ = ctx.eval::<(), _>("globalThis.__noc_event_trace__ = true;");
            }

            if let Some(base) = base_url {
                let expr = format!("__set_location_base__({})", js_string_literal(base));
                ctx.eval::<(), _>(expr)?;
            }

            // ── 5. Run inline scripts (synchronous) ───────────────────────────────
            // All classic inline scripts share this one QuickJS context and run in
            // document order, like a real page load. Classic scripts are evaluated
            // in sloppy mode (rquickjs defaults to strict), so browser-style
            // implicit globals such as `$RB = []` work as they do on the web.
            // `execute_script_tags` returns a ScriptReport. The pre-report
            // boolean only meant "heap exhausted"; both fatal outcomes are now
            // explicit, and neither field is ignored.
            let script_report = execute_script_tags(
                &ctx,
                &scripts,
                base_url.unwrap_or("https://example.invalid/"),
                &script_client,
                load_external,
                _module_state.as_ref(),
            );
            if script_report.timed_out {
                return Err(page_unresponsive_error("script execution"));
            }
            if script_report.oom {
                return Err(page_too_heavy_error("script execution stopped"));
            }
            phase!("synchronous scripts");

            // Frame scripts run after host scripts so listeners registered during
            // page load receive their postMessage events. Each frame has its own
            // QuickJS realm and DOM; the resulting body snapshot is written back
            // into the shared frame subtree for every projection.
            if let Err(error) = execute_frame_realms(&ctx, &frame_seeds, &script_client) {
                eprintln!("[frame realm] {error}");
            }
            phase!("frame realms");

            // ── 6. Single-threaded Tokio event loop (current_thread) ──────────────
            // Drain any microtasks scheduled by synchronous scripts first.
            log_unless_unresponsive(
                drain_jobs_with_budget(&ctx),
                "microtask",
            )?;

            // Parsing and synchronous script execution are done; fire the page
            // lifecycle event before timers/fetches run.
            log_unless_unresponsive(
                eval_void_with_budget(&ctx, "__fire_dom_content_loaded__()"),
                "DOMContentLoaded",
            )?;
            log_unless_unresponsive(
                drain_jobs_with_budget(&ctx),
                "microtask",
            )?;

            // Paint the static shell now instead of leaving the TUI on a blank
            // "Loading" screen while slow modules/fetches settle.
            phase!("DOMContentLoaded");
            if let Some(driver) = driver.as_mut() {
                driver.bind_page(rust_doc.clone(), css_text.clone());
                if let Err(e) = driver.on_preview(&ctx) {
                    eprintln!("[noc-spike] preview error: {e}");
                }
            }

            // A module script is complete only when its evaluation promise has
            // settled: imported modules have finished executing, top-level
            // await has resumed, and errors have propagated. Browsers delay the
            // `load` event until deferred/module scripts execute; NOC does the
            // same, bounded by `NOC_MODULE_SETTLE_MS`. Rejections do not block,
            // and a module still pending at the deadline is reported rather
            // than hanging the page.
            let module_deadline = std::time::Instant::now() + module_settle_budget();

            pump_events(
                &ctx,
                &event_loop,
                &mut loop_rx,
                &tokio_rt,
                None,
                settle_budget,
                if interactive {
                    Some(std::time::Duration::from_millis(100))
                } else {
                    None
                },
            )?;
            phase!("initial settle");

            let mut pending_modules = pending_module_count(&ctx);
            if pending_modules > 0 {
                eprintln!(
                    "[noc-spike] waiting for {pending_modules} async module(s) before load (budget {} ms)",
                    module_settle_budget().as_millis()
                );
            }
            while pending_modules > 0 && std::time::Instant::now() < module_deadline {
                let remaining = module_deadline.saturating_duration_since(std::time::Instant::now());
                let slice = remaining.min(std::time::Duration::from_millis(50));
                pump_events(
                    &ctx,
                    &event_loop,
                    &mut loop_rx,
                    &tokio_rt,
                    Some(200),
                    Some(slice),
                    Some(slice.min(std::time::Duration::from_millis(20))),
                )?;
                log_unless_unresponsive(
                    drain_jobs_with_budget(&ctx),
                    "microtask",
                )?;
                pending_modules = pending_module_count(&ctx);
            }
            if pending_modules > 0 {
                let message = format!(
                    "module evaluation still pending after {} ms; firing load",
                    module_settle_budget().as_millis()
                );
                eprintln!("[noc-spike] {message}");
                let code = format!(
                    "try {{ __noc_record_error__('module-settle-deadline', {}) }} catch (e) {{}}",
                    js_string_literal(&message)
                );
                let _ = ctx.eval::<(), _>(code);
            }
            phase!("modules settled");

            // The initial pass (parsing, scripts, timers, fetches, streams) is
            // settled; fire load once.
            log_unless_unresponsive(
                eval_void_with_budget(&ctx, "__fire_load__()"),
                "load",
            )?;
            log_unless_unresponsive(
                drain_jobs_with_budget(&ctx),
                "microtask",
            )?;
            phase!("load event");
            drop(initial_load_phase);

            if let Some(driver) = driver {
                let mut pump = || {
                    pump_events(
                        &ctx,
                        &event_loop,
                        &mut loop_rx,
                        &tokio_rt,
                        Some(200),
                        Some(std::time::Duration::from_millis(30)),
                        Some(std::time::Duration::from_millis(30)),
                    )
                };
                driver.on_ready(&ctx, &navigation, &mut pump)?;
            }
            phase!("interactive ready");

            // ── 7. Read back final innerText + rendered visible text ─────────────
            let (result, rendered) = {
                let document = rust_doc.borrow();
                let root = document.root();
                let body = document
                    .query_selector(root, "body")
                    .ok()
                    .flatten()
                    .unwrap_or(root);
                // An untouched page keeps the originally collected static
                // visible text (which includes the document title); once
                // scripts mutate the DOM, read visible body text excluding
                // scripts/styles/templates.
                let result = if document.revision() == rust_initial_revision {
                    static_text.clone()
                } else {
                    rust_visible_inner_text(&document, body)
                };
                let stylesheet = crate::dom::parse_stylesheet(&css_text);
                let tree = crate::dom::layout_document(&document, &stylesheet, (1200, 800));
                let rendered = tree.to_text_lines().join("\n");
                (result, rendered)
            };
            phase!("final render");
            Ok((result, rendered))
        },
    );
    if trace_timing {
        eprintln!(
            "[noc-timing] {:>8.1} ms  runtime teardown (heap peak {} KiB)",
            timing_start.elapsed().as_secs_f64() * 1000.0,
            heap_used(&rt) / 1024
        );
    }

    // A pending async module promise must not keep the QuickJS runtime alive
    // past teardown, on success or error. Release it while the context exists.
    let _ = ctx.with(|ctx| -> anyhow::Result<()> {
        let _ = ctx.eval::<(), _>(
            "try { delete globalThis.__noc_module_promise__; delete globalThis.__noc_pending_modules__; } catch (e) {}",
        );
        Ok(())
    });

    // JS globals hold `Rc` clones of the event loop, so pending timers/fetches
    // would keep their `Persistent` callbacks alive past context teardown
    // (QuickJS asserts if the GC object list is non-empty) and across page
    // navigations. Release them explicitly while the context is still alive.
    // Worker threads are independent runtimes; stop only this page's workers
    // before the page runtime and its event-loop sender disappear.
    {
        let ids: Vec<usize> = event_loop.borrow().workers.iter().copied().collect();
        for id in ids {
            let _ = crate::worker::terminate_worker(id);
        }
    }
    {
        let mut state = event_loop.borrow_mut();
        state.timers.clear();
        state.fetches.clear();
        state.reads.clear();
        state.streams.clear();
        state.workers.clear();
        state.websockets.clear();
        state.cancelled.clear();
    }
    rt.run_gc();

    let (final_text, final_rendered): (String, String) = match pipeline_result {
        Ok(value) => value,
        Err(e) => {
            return Err(heap_error_if_exhausted(e, heap_used(&rt), heap_limit));
        }
    };

    let navigation_target = navigation.borrow().clone();
    Ok((final_text, final_rendered, navigation_target))
}

/// Convenience wrapper: load HTML from a file:// or HTTP URL, then run the pipeline.
pub fn run_pipeline_from_url(url: &str) -> anyhow::Result<String> {
    let url = url.to_owned();
    run_with_pipeline_stack(move || run_from_url(&url, false))
}

/// Run with simplified same-process navigation and return the rendered text.
pub fn run_pipeline_render_from_url(url: &str) -> anyhow::Result<String> {
    let url = url.to_owned();
    run_with_pipeline_stack(move || run_from_url(&url, true))
}

fn run_from_url(url: &str, rendered: bool) -> anyhow::Result<String> {
    let client = shared_blocking_client();
    let mut current = url.to_string();
    let mut last_text = String::new();

    // Simplified same-process navigation: location.href assignments are
    // recorded and re-fetched, up to a small cap. There is no back/forward
    // history or bfcache yet.
    for _ in 0..5 {
        eprintln!("[noc-spike] fetching {}", current);
        let html = if current.starts_with("file://") {
            let path = current.trim_start_matches("file://");
            std::fs::read_to_string(path)?
        } else {
            http_get_text_cached(client, &current)?
        };
        let (text, render, navigation) = run_pipeline_inner(&html, Some(&current))?;
        last_text = if rendered { render } else { text };
        match navigation {
            Some(next) if next != current => current = next,
            _ => break,
        }
    }

    Ok(last_text)
}

#[cfg(test)]
mod heap_tests {
    use super::{describe_pipeline_error, heap_error_if_exhausted, new_js_runtime_with_heap};
    use rquickjs::{CatchResultExt, Context};

    #[test]
    fn js_heap_limit_stops_allocation_without_crashing() {
        let rt = new_js_runtime_with_heap(1024 * 1024).expect("runtime");
        let ctx = Context::full(&rt).expect("context");
        let errored = ctx.with(|ctx| {
            ctx.eval::<(), _>(
                "var a = []; for (var i = 0; i < 200000; i++) a.push(new Array(2000).join('x'));",
            )
            .catch(&ctx)
            .is_err()
        });
        assert!(errored, "allocation past the 1 MiB cap must throw");
        let used = (rt.memory_usage().memory_used_size.max(0) as usize)
            .max(rt.memory_usage().malloc_size.max(0) as usize);
        assert!(
            used <= 8 * 1024 * 1024,
            "heap should stay near the cap, used {used} bytes"
        );
    }

    #[test]
    fn tight_synchronous_loop_is_interrupted_and_recoverable() {
        super::set_script_budget_override(Some(100));
        let result = super::run_pipeline_inner(
            "<!DOCTYPE html><html><body><script>for (;;) {}</script></body></html>",
            None,
        );
        super::set_script_budget_override(None);
        let err = result.expect_err("tight loop must be interrupted");
        let text = format!("{err:#}");
        assert!(
            text.contains("page unresponsive"),
            "expected page unresponsive, got: {text}"
        );
    }

    #[test]
    fn exhausted_heap_maps_to_page_too_heavy() {
        let mapped = heap_error_if_exhausted(anyhow::anyhow!("Error: "), 1024 * 1024, 1024 * 1024);
        let message = mapped.to_string();
        assert!(message.starts_with("page too heavy:"), "{message}");

        let small = heap_error_if_exhausted(anyhow::anyhow!("ordinary error"), 1024, 1024 * 1024);
        assert_eq!(small.to_string(), "ordinary error");

        let described = describe_pipeline_error(&anyhow::anyhow!("Error: out of memory"));
        assert!(described.starts_with("page too heavy:"), "{described}");
        assert!(described.contains("NOC_JS_HEAP_MB"), "{described}");
    }
}

#[cfg(test)]
mod callee_tests {
    use super::extract_callee_from_source;

    #[test]
    fn minified_call_resolves_to_real_callee_not_if() {
        // QuickJS reports a 0-based column. Column 28 points at `c` in `c()`.
        let code = "function a(b){if(b){var c=1;c()}}a(1);";
        assert_eq!(
            extract_callee_from_source(code, "    at a (eval_script:1:28)"),
            Some("c".to_string())
        );
    }

    #[test]
    fn simple_and_member_calls_resolve() {
        assert_eq!(
            extract_callee_from_source("var x = 3; x();", "    at <eval> (eval_script:1:11)"),
            Some("x".to_string())
        );
        assert_eq!(
            extract_callee_from_source("var o = {}; o.nope();", "    at <eval> (eval_script:1:14)"),
            Some("o.nope".to_string())
        );
    }

    #[test]
    fn keyword_operand_is_rejected() {
        assert_eq!(
            extract_callee_from_source("new (3)();", "    at <eval> (eval_script:1:4)"),
            None
        );
    }

    #[test]
    fn unresolvable_callee_returns_none() {
        assert_eq!(
            extract_callee_from_source("a[b]();", "    at <eval> (eval_script:1:2)"),
            None
        );
    }
}

#[cfg(test)]
mod css_import_tests {
    use super::*;

    #[test]
    fn parses_import_targets_and_expands_file_imports() {
        assert_eq!(
            css_import_spans("@import \"a.css\"; p { color: red; } @import url(b.css) screen;"),
            vec![(0, 16, "a.css".to_string()), (35, 61, "b.css".to_string())]
        );
        let dir = std::env::temp_dir().join(format!(
            "noc-css-import-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let child = dir.join("child.css");
        let parent = dir.join("parent.css");
        std::fs::write(&child, ".imported { color: #112233; }").unwrap();
        std::fs::write(&parent, "@import \"child.css\";\n.local { color: red; }").unwrap();
        let css = std::fs::read_to_string(&parent).unwrap();
        let mut budget = 0usize;
        let expanded = expand_css_imports(
            &css,
            Some(&format!("file://{}", parent.display())),
            0,
            &mut budget,
        );
        assert!(expanded.contains(".imported"), "{expanded}");
        assert!(expanded.contains(".local"), "{expanded}");
        assert!(!expanded.contains("@import"), "{expanded}");
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[cfg(test)]
mod cookie_tests {
    use super::NocCookieStore;
    use url::Url;

    #[test]
    fn document_cookie_visiblity_attributes_and_matching() {
        let store = NocCookieStore::default();
        let http = Url::parse("http://example.com/app/page").expect("http url");
        let https = Url::parse("https://example.com/app/page").expect("https url");

        store.add_cookie_str("plain=1; Path=/", &http);
        store.add_cookie_str("secret=1; Path=/; HttpOnly", &http);
        store.add_cookie_str("secure=1; Path=/; Secure", &http);
        store.add_cookie_str("scoped=1; Path=/other", &http);
        store.add_cookie_str("dom=1; Path=/; Domain=example.com", &http);

        let js = store.document_cookie(&http);
        assert!(js.contains("plain=1"), "{js}");
        assert!(js.contains("dom=1"), "{js}");
        // HttpOnly is invisible to document.cookie but still sent on requests.
        assert!(!js.contains("secret=1"), "{js}");
        // Secure cookies are invisible and not sent over public HTTP.
        assert!(!js.contains("secure=1"), "{js}");
        // Path matching.
        assert!(!js.contains("scoped=1"), "{js}");

        let request = store.request_cookie_header(&http).expect("request header");
        assert!(request.contains("plain=1"), "{request}");
        assert!(request.contains("secret=1"), "{request}");
        assert!(!request.contains("secure=1"), "{request}");

        // HTTPS exposes and sends the Secure cookie.
        let https_js = store.document_cookie(&https);
        assert!(https_js.contains("secure=1"), "{https_js}");
        let https_request = store.request_cookie_header(&https).expect("https header");
        assert!(https_request.contains("secure=1"), "{https_request}");

        // Path-scoped cookie becomes visible on its own path.
        let scoped_url = Url::parse("http://example.com/other/page").expect("scoped url");
        assert!(store.document_cookie(&scoped_url).contains("scoped=1"));

        // Domain-scoped cookies do not leak to other hosts.
        let other = Url::parse("http://other.test/").expect("other url");
        assert!(!store.document_cookie(&other).contains("dom=1"));

        // Max-Age=0 deletes.
        store.add_cookie_str("gone=1; Path=/", &http);
        assert!(store.document_cookie(&http).contains("gone=1"));
        store.add_cookie_str("gone=; Path=/; Max-Age=0", &http);
        assert!(
            !store.document_cookie(&http).contains("gone="),
            "{}",
            store.document_cookie(&http)
        );
    }

    #[test]
    fn samesite_cookies_remain_visible_same_origin() {
        let store = NocCookieStore::default();
        let url = Url::parse("https://example.com/").expect("url");
        store.add_cookie_str("ss=strict; Path=/; SameSite=Strict", &url);
        assert!(store.document_cookie(&url).contains("ss=strict"));
        assert!(store
            .request_cookie_header(&url)
            .expect("header")
            .contains("ss=strict"));
    }

    #[test]
    fn persistent_cookies_roundtrip_through_a_profile_file() {
        let path = std::env::temp_dir().join(format!(
            "noc-cookie-profile-{}.json",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let url = Url::parse("https://example.com/app").expect("url");
        let store = NocCookieStore::default();
        store.add_cookie_str("saved=1; Path=/; Max-Age=3600", &url);
        store.save_to(&path);
        assert!(path.exists());

        let restored = NocCookieStore::default();
        restored.load_from(&path);
        assert!(restored.document_cookie(&url).contains("saved=1"));
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(test)]
mod storage_tests {
    use super::StorageStore;

    #[test]
    fn origin_separation_and_clear_are_exact() {
        let mut store = StorageStore::default();
        assert!(store.set("https://a.test", "k", "a".to_string()));
        assert!(store.set("https://b.test", "k", "b".to_string()));
        assert_eq!(
            store.get("https://a.test", "k").map(String::as_str),
            Some("a")
        );
        assert_eq!(
            store.get("https://b.test", "k").map(String::as_str),
            Some("b")
        );

        let mut keys = store.keys("https://a.test");
        keys.sort();
        assert_eq!(keys, vec!["k".to_string()]);

        store.clear("https://a.test");
        assert!(store.get("https://a.test", "k").is_none());
        assert_eq!(
            store.get("https://b.test", "k").map(String::as_str),
            Some("b")
        );
    }

    #[test]
    fn replacement_remove_and_quotas_reclaim_bytes() {
        let mut store = StorageStore::default();
        let origin = "https://quota.test";
        assert!(store.set(origin, "k", "12345".to_string()));
        // Replacing a smaller value keeps quota accounting consistent.
        assert!(store.set(origin, "k", "x".to_string()));
        assert!(store.set(origin, "k2", "yy".to_string()));
        store.remove(origin, "k");
        assert!(store.get(origin, "k").is_none());
        assert_eq!(store.total_bytes, origin.len() + "k2".len() + 2);

        // A single item above the 1 MiB item quota is rejected atomically.
        let big = "x".repeat(2 * 1024 * 1024);
        assert!(!store.set(origin, "too-big", big));
        assert!(store.get(origin, "too-big").is_none());

        // The 5 MiB per-origin quota accepts five ~900 KiB items, not six.
        let mut accepted = 0;
        for i in 0..6 {
            let value = "y".repeat(900 * 1024);
            if store.set(origin, &format!("f{i}"), value) {
                accepted += 1;
            }
        }
        assert_eq!(accepted, 5, "per-origin quota was not enforced");
    }

    #[test]
    fn local_storage_roundtrips_through_a_profile_file() {
        let path = std::env::temp_dir().join(format!(
            "noc-storage-profile-{}.json",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let mut store = StorageStore::default();
        assert!(store.set("https://example.com", "theme", "dark".to_string()));
        store.save_to(&path);
        assert!(path.exists());

        let mut restored = StorageStore::default();
        restored.load_from(&path);
        assert_eq!(
            restored
                .get("https://example.com", "theme")
                .map(String::as_str),
            Some("dark")
        );
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(test)]
mod http_cache_tests {
    use super::{cache_control_max_age, response_is_cacheable};
    use reqwest::header::{HeaderMap, HeaderValue};

    #[test]
    fn cache_control_and_vary_are_honoured() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "cache-control",
            HeaderValue::from_static("public, max-age=60"),
        );
        assert_eq!(cache_control_max_age(&headers), Some(60));
        assert!(response_is_cacheable(&headers));

        let mut no_store = HeaderMap::new();
        no_store.insert("cache-control", HeaderValue::from_static("no-store"));
        assert!(!response_is_cacheable(&no_store));

        let mut vary_cookie = HeaderMap::new();
        vary_cookie.insert("vary", HeaderValue::from_static("Cookie"));
        vary_cookie.insert("etag", HeaderValue::from_static("\"abc\""));
        assert!(!response_is_cacheable(&vary_cookie));
    }

    #[test]
    fn stale_entry_is_revalidated_with_etag() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let address = listener.local_addr().expect("addr");
        let saw_conditional = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&saw_conditional);
        let server = std::thread::spawn(move || {
            for request_index in 0..2 {
                let (mut stream, _) = listener.accept().expect("accept");
                let mut data = Vec::new();
                let mut buf = [0u8; 1024];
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
                let request = String::from_utf8_lossy(&data);
                if request_index == 1 {
                    assert!(
                        request
                            .to_ascii_lowercase()
                            .contains("if-none-match: \"v1\""),
                        "second request was not conditional: {request}"
                    );
                    flag.store(true, Ordering::SeqCst);
                    let _ = stream.write_all(
                        b"HTTP/1.1 304 Not Modified\r\nETag: \"v1\"\r\nCache-Control: max-age=0\r\nConnection: close\r\n\r\n",
                    );
                } else {
                    let _ = stream.write_all(
                        b"HTTP/1.1 200 OK\r\nETag: \"v1\"\r\nCache-Control: max-age=0\r\nConnection: close\r\nContent-Length: 11\r\n\r\ncached-body",
                    );
                }
            }
        });

        let dir = std::env::temp_dir().join(format!(
            "noc-http-cache-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("cache dir");
        let cache = std::sync::Mutex::new(super::HttpCache {
            dir: Some(dir.clone()),
            max_bytes: 1024 * 1024,
        });
        let client = reqwest::blocking::Client::new();
        let url = format!("http://{address}/asset.js");
        let first = super::http_get_text_cached_in(&client, &url, &cache).expect("first");
        let second = super::http_get_text_cached_in(&client, &url, &cache).expect("second");
        assert_eq!(first, "cached-body");
        assert_eq!(second, "cached-body");
        server.join().expect("server");
        assert!(saw_conditional.load(Ordering::SeqCst));
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[cfg(test)]
mod rust_dom_pipeline_tests {
    use super::run_pipeline_inner_ext;

    #[test]
    fn iframe_srcdoc_runs_in_its_own_realm() {
        let html = r#"<html><body><iframe srcdoc="<p>Inside frame</p><script>
            document.body.textContent = 'frame script ran';
            try { parent.document.body.textContent = 'HOST_LEAK'; } catch (e) {}
        </script>"></iframe></body></html>"#;
        let (text, rendered, _) =
            run_pipeline_inner_ext(html, None, false, None, None, None).expect("pipeline");
        assert!(text.contains("frame script ran"), "text was {text:?}");
        assert!(
            rendered.contains("frame script ran"),
            "rendered was {rendered:?}"
        );
        assert!(!rendered.contains("HOST_LEAK"), "rendered was {rendered:?}");
    }

    #[test]
    fn rust_dom_pipeline_runs_inline_script_and_layout() {
        let html = r#"<html><body><div id="app"></div><script>
            document.getElementById('app').textContent = 'hello-rust-dom';
        </script></body></html>"#;
        let (text, rendered, _) =
            run_pipeline_inner_ext(html, None, false, None, None, None).expect("rust DOM pipeline");
        assert!(text.contains("hello-rust-dom"), "text was {text:?}");
        assert!(
            rendered.contains("hello-rust-dom"),
            "rendered was {rendered:?}"
        );
    }
}
