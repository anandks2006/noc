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

pub mod dom;
pub mod interactive;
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

thread_local! {
    static RUST_DOM_FORCE: Cell<bool> = const { Cell::new(false) };
}

fn rust_dom_enabled() -> bool {
    if RUST_DOM_FORCE.with(|c| c.get()) {
        return true;
    }
    if let Some(value) = std::env::var_os("NOC_RUST_DOM") {
        return value != "0";
    }
    // The Rust DOM is the default engine. `NOC_JS_MOCK=1` temporarily
    // restores the legacy JS DOM while the migration cleanup lands.
    std::env::var_os("NOC_JS_MOCK").is_none()
}

#[cfg(test)]
pub(crate) fn set_rust_dom_force(active: bool) {
    RUST_DOM_FORCE.with(|c| c.set(active));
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
        SCRIPT_DEADLINE_MS.with(|c| {
            c.set(deadline.saturating_add(elapsed.as_millis() as u64))
        });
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
pub fn install_rejection_tracker(
    rt: &Runtime,
) -> std::sync::Arc<std::sync::atomic::AtomicUsize> {
    let count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = std::sync::Arc::clone(&count);
    rt.set_host_promise_rejection_tracker(Some(Box::new(
        move |_ctx, _promise, reason, handled| {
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
            eprintln!("[js unhandled rejection] {text}");
        },
    )));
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
    if lower.contains("out of memory") || lower.contains("memory limit") || lower.contains("heap limit")
    {
        return page_too_heavy_error(&text).to_string();
    }
    text
}

const BROWSER_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36";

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
    if let Some(vary) = headers.get(reqwest::header::VARY).and_then(|v| v.to_str().ok()) {
        let vary = vary.to_ascii_lowercase();
        if vary.contains('*')
            || vary.contains("cookie")
            || vary.contains("authorization")
        {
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
fn http_get_text_cached(
    client: &reqwest::blocking::Client,
    url: &str,
) -> anyhow::Result<String> {
    http_get_text_cached_in(client, url, http_cache())
}

fn http_get_text_cached_in(
    client: &reqwest::blocking::Client,
    url: &str,
    cache: &std::sync::Mutex<HttpCache>,
) -> anyhow::Result<String> {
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
    let body = response.text()?;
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
        if let Ok(loaded) =
            cookie_store::CookieStore::load_json(std::io::BufReader::new(file))
        {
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
                matches!(
                    cookie.same_site(),
                    None | Some(cookie::SameSite::None)
                )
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
    static JAR: std::sync::OnceLock<std::sync::Arc<NocCookieStore>> =
        std::sync::OnceLock::new();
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
    static STORE: std::sync::OnceLock<std::sync::Mutex<StorageStore>> =
        std::sync::OnceLock::new();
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
            .redirect(reqwest::redirect::Policy::limited(max_redirects()))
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

// ─── Parsed DOM registry ────────────────────────────────────────────────────

/// The kind of node in the server-parsed HTML tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeKind {
    Element,
    Text,
    Comment,
}

/// A single node from the server-parsed HTML tree.
///
/// These records are injected into the JS bootstrap so `document.getElementById`,
/// `document.querySelector`, `getAttribute`, `dataset`, sibling/parent traversal,
/// and text/comment `.data` all see the real page source instead of only elements
/// created later by scripts. `parent`/`children` are indices into the same slice,
/// preserving the actual tree shape (including text and comment nodes).
#[derive(Debug, Clone)]
pub struct NodeRecord {
    pub kind: NodeKind,
    pub tag: String,
    pub id: Option<String>,
    pub attrs: Vec<(String, String)>,
    pub data: String,
    pub parent: Option<usize>,
    pub children: Vec<usize>,
}

fn collect_child_nodes(handle: &Handle, parent: Option<usize>, out: &mut Vec<NodeRecord>) {
    for child in handle.children.borrow().iter() {
        match &child.data {
            NodeData::Element {
                name,
                attrs,
                template_contents,
                ..
            } => {
                let idx = out.len();
                let tag: String = name.local.to_string();
                let is_template = tag == "template";
                let attrs_vec: Vec<(String, String)> = attrs
                    .borrow()
                    .iter()
                    .map(|a| (a.name.local.to_string(), a.value.to_string()))
                    .collect();
                let id = attrs_vec
                    .iter()
                    .find(|(n, _)| n == "id")
                    .map(|(_, v)| v.clone());
                out.push(NodeRecord {
                    kind: NodeKind::Element,
                    tag,
                    id,
                    attrs: attrs_vec,
                    data: String::new(),
                    parent,
                    children: Vec::new(),
                });
                if let Some(p) = parent {
                    out[p].children.push(idx);
                }
                if is_template {
                    // Template children live in a separate contents document.
                    if let Some(contents) = template_contents.borrow().as_ref() {
                        collect_child_nodes(contents, Some(idx), out);
                    }
                } else {
                    collect_child_nodes(child, Some(idx), out);
                }
            }
            NodeData::Text { contents } => {
                let idx = out.len();
                out.push(NodeRecord {
                    kind: NodeKind::Text,
                    tag: "#text".to_string(),
                    id: None,
                    attrs: Vec::new(),
                    data: contents.borrow().to_string(),
                    parent,
                    children: Vec::new(),
                });
                if let Some(p) = parent {
                    out[p].children.push(idx);
                }
            }
            NodeData::Comment { contents } => {
                let idx = out.len();
                out.push(NodeRecord {
                    kind: NodeKind::Comment,
                    tag: "#comment".to_string(),
                    id: None,
                    attrs: Vec::new(),
                    data: contents.to_string(),
                    parent,
                    children: Vec::new(),
                });
                if let Some(p) = parent {
                    out[p].children.push(idx);
                }
            }
            NodeData::Document => collect_child_nodes(child, parent, out),
            _ => {}
        }
    }
}

/// Walk the html5ever tree in document order and collect every element, text,
/// and comment node, including parent/child links.
pub fn collect_node_records(handle: &Handle, out: &mut Vec<NodeRecord>) {
    collect_child_nodes(handle, None, out);
}

/// Serialize node records as a JavaScript array literal.
pub fn node_records_to_js(records: &[NodeRecord]) -> String {
    let mut out = String::from("[");
    for (i, record) in records.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        let kind = match record.kind {
            NodeKind::Element => "element",
            NodeKind::Text => "text",
            NodeKind::Comment => "comment",
        };
        out.push_str("{kind:");
        out.push_str(&js_string_literal(kind));
        out.push_str(",tag:");
        out.push_str(&js_string_literal(&record.tag));
        out.push_str(",id:");
        match &record.id {
            Some(id) => out.push_str(&js_string_literal(id)),
            None => out.push_str("null"),
        }
        out.push_str(",attrs:{");
        for (j, (name, value)) in record.attrs.iter().enumerate() {
            if j > 0 {
                out.push(',');
            }
            out.push_str(&js_string_literal(name));
            out.push(':');
            out.push_str(&js_string_literal(value));
        }
        out.push_str("},data:");
        out.push_str(&js_string_literal(&record.data));
        out.push_str(",parent:");
        match record.parent {
            Some(p) => out.push_str(&p.to_string()),
            None => out.push_str("null"),
        }
        out.push_str(",children:[");
        for (j, child) in record.children.iter().enumerate() {
            if j > 0 {
                out.push(',');
            }
            out.push_str(&child.to_string());
        }
        out.push_str("]}");
    }
    out.push(']');
    out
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
            max_modules: 100,
            max_total_bytes: 20 * 1024 * 1024,
            max_depth: 32,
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
            let body = http_get_text_cached(&self.client, name).map_err(|e| {
                QjsError::new_loading_message(name, format!("fetch error: {e}"))
            })?;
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
                    let result = http_get_text_cached(&client, &url)
                        .map_err(|e| e.to_string());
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
                let Ok(resolved) = url::Url::parse(&base)
                    .and_then(|base| base.join(&specifier))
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
    cache.entries.insert(url.to_string(), (body.to_string(), clock));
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

// ─── DOM mock JS ─────────────────────────────────────────────────────────────

/// The shared DOM/document mock used by both the pipeline and the real-site probe.
///
/// `node_records_js` must be a JS array literal produced by
/// [`node_records_to_js`]. `initial_text` is the static visible text used as the
/// initial body text (pass `""` for the probe, which does not read it back).
/// `css_text` is the concatenated contents of `<style>` tags.
pub fn dom_mock_js(node_records_js: &str, initial_text: &str, css_text: &str) -> String {
    DOM_MOCK_TEMPLATE
        .replace("__INITIAL_TEXT__", &js_string_literal(initial_text))
        .replace("__NODE_RECORDS__", node_records_js)
        .replace("__INITIAL_CSS__", &js_string_literal(css_text))
}

const DOM_MOCK_TEMPLATE: &str = r##"
var __inner_text__ = __INITIAL_TEXT__;
var __inner_text_dirty__ = false;
var __event_listeners__ = {};
var __document_listeners__ = {};
var __performance_marks__ = [];
var __perf_time_origin__ = null;
var __created_elements__ = [];
var __body__ = null;
var __document_element__ = null;
var __head__ = null;
var __ready_state__ = 'loading';
var __active_element__ = null;
var __dom_content_loaded_fired__ = false;
var __load_fired__ = false;
// Module failures are observable to page code (and logged), not silently lost.
var __noc_errors__ = [];
function __noc_record_error__(url, message) {
    __noc_errors__.push({ url: String(url || ''), message: String(message || '') });
    if (typeof __console_log__ === 'function') {
        __console_log__('[module error] ' + (url || '') + ': ' + message);
    }
}

function __kebab_attr__(name) {
    return String(name).replace(/[A-Z]/g, function (m) { return '-' + m.toLowerCase(); });
}
function __camel_attr__(name) {
    return String(name).replace(/-([a-z])/g, function (_, c) { return c.toUpperCase(); });
}
function __node_type__(tag) {
    if (tag === '#text') return 3;
    if (tag === '#comment') return 8;
    if (tag === '#fragment') return 11;
    return 1;
}

// ── DOM interface constructors / prototype chain ────────────────────────────
// These exist so `instanceof HTMLDivElement`, `instanceof HTMLElement`,
// `instanceof Node`, etc. work on mock elements like they do in a browser.
function EventTarget() {
    if (!(this instanceof EventTarget)) return new EventTarget();
    this._listeners = {};
}
function Node() {}
Node.prototype = Object.create(EventTarget.prototype);
Node.prototype.constructor = Node;
Node.ELEMENT_NODE = 1;
Node.ATTRIBUTE_NODE = 2;
Node.TEXT_NODE = 3;
Node.CDATA_SECTION_NODE = 4;
Node.ENTITY_REFERENCE_NODE = 5;
Node.ENTITY_NODE = 6;
Node.PROCESSING_INSTRUCTION_NODE = 7;
Node.COMMENT_NODE = 8;
Node.DOCUMENT_NODE = 9;
Node.DOCUMENT_TYPE_NODE = 10;
Node.DOCUMENT_FRAGMENT_NODE = 11;
Node.NOTATION_NODE = 12;
Node.DOCUMENT_POSITION_DISCONNECTED = 1;
Node.DOCUMENT_POSITION_PRECEDING = 2;
Node.DOCUMENT_POSITION_FOLLOWING = 4;
Node.DOCUMENT_POSITION_CONTAINS = 8;
Node.DOCUMENT_POSITION_CONTAINED_BY = 16;
Node.DOCUMENT_POSITION_IMPLEMENTATION_SPECIFIC = 32;

function Element() {}
Element.prototype = Object.create(Node.prototype);
Element.prototype.constructor = Element;
Element.prototype.attachShadow = function (init) {
    if (!init || (init.mode !== 'open' && init.mode !== 'closed')) {
        throw new TypeError("attachShadow: mode must be 'open' or 'closed'");
    }
    if (this._shadow_root) {
        throw new Error('attachShadow: shadow root already attached');
    }
    var root = __make_element__('#fragment', {}, '');
    Object.setPrototypeOf(root, ShadowRoot.prototype);
    root.host = this;
    root.mode = init.mode;
    root.delegatesFocus = !!init.delegatesFocus;
    root.slotAssignment = init.slotAssignment || 'named';
    root._parent = null;
    this._shadow_root = root;
    return root;
};

function HTMLElement() {
    // Called by class-based custom elements via super(). Initialise the mock
    // element internals so constructors can use this.setAttribute()/etc.
    if (!this || this === globalThis) return;
    if (!Object.prototype.hasOwnProperty.call(this, '_attrs')) {
        this._tag = 'div';
        this._attrs = {};
        this._text = '';
        this._children = [];
        this._parent = null;
        this._listeners = {};
        this._dataset_proxy = null;
        this._class_list = null;
        this._value = null;
        this._checked = null;
        this._selected = null;
        this._style_proxy = null;
        this._style_cache = null;
        this._style_cache_version = -1;
        this._content = null;
        this._shadow_root = null;
    }
}
HTMLElement.prototype = Object.create(Element.prototype);
HTMLElement.prototype.constructor = HTMLElement;

function HTMLUnknownElement() {}
HTMLUnknownElement.prototype = Object.create(HTMLElement.prototype);
HTMLUnknownElement.prototype.constructor = HTMLUnknownElement;

function Text() {}
Text.prototype = Object.create(Node.prototype);
Text.prototype.constructor = Text;

function Comment() {}
Comment.prototype = Object.create(Node.prototype);
Comment.prototype.constructor = Comment;

function DocumentFragment() {}
DocumentFragment.prototype = Object.create(Node.prototype);
DocumentFragment.prototype.constructor = DocumentFragment;

function ShadowRoot() {}
ShadowRoot.prototype = Object.create(DocumentFragment.prototype);
ShadowRoot.prototype.constructor = ShadowRoot;

function Document() {}
Document.prototype = Object.create(Node.prototype);
Document.prototype.constructor = Document;

function HTMLDocument() {}
HTMLDocument.prototype = Object.create(Document.prototype);
HTMLDocument.prototype.constructor = HTMLDocument;

function Window() {}
Window.prototype = Object.create(EventTarget.prototype);
Window.prototype.constructor = Window;

function __html_element_class__(name, parent) {
    var ctor = function () {};
    ctor.prototype = Object.create((parent || HTMLElement).prototype);
    ctor.prototype.constructor = ctor;
    return ctor;
}
var HTMLDivElement = __html_element_class__('HTMLDivElement');
var HTMLSpanElement = __html_element_class__('HTMLSpanElement');
var HTMLInputElement = __html_element_class__('HTMLInputElement');
var HTMLIFrameElement = __html_element_class__('HTMLIFrameElement');
var HTMLAnchorElement = __html_element_class__('HTMLAnchorElement');
var HTMLButtonElement = __html_element_class__('HTMLButtonElement');
var HTMLFormElement = __html_element_class__('HTMLFormElement');
var HTMLSelectElement = __html_element_class__('HTMLSelectElement');
var HTMLTextAreaElement = __html_element_class__('HTMLTextAreaElement');
var HTMLImageElement = __html_element_class__('HTMLImageElement');
var HTMLCanvasElement = __html_element_class__('HTMLCanvasElement');
var HTMLMediaElement = __html_element_class__('HTMLMediaElement');
var HTMLVideoElement = __html_element_class__('HTMLVideoElement', HTMLMediaElement);
var HTMLAudioElement = __html_element_class__('HTMLAudioElement', HTMLMediaElement);
var HTMLBodyElement = __html_element_class__('HTMLBodyElement');
var HTMLHeadElement = __html_element_class__('HTMLHeadElement');
var HTMLHtmlElement = __html_element_class__('HTMLHtmlElement');
var HTMLTitleElement = __html_element_class__('HTMLTitleElement');
var HTMLMetaElement = __html_element_class__('HTMLMetaElement');
var HTMLLinkElement = __html_element_class__('HTMLLinkElement');
var HTMLScriptElement = __html_element_class__('HTMLScriptElement');
var HTMLStyleElement = __html_element_class__('HTMLStyleElement');
var HTMLParagraphElement = __html_element_class__('HTMLParagraphElement');
var HTMLHeadingElement = __html_element_class__('HTMLHeadingElement');
var HTMLUListElement = __html_element_class__('HTMLUListElement');
var HTMLOListElement = __html_element_class__('HTMLOListElement');
var HTMLOptionElement = __html_element_class__('HTMLOptionElement');
var HTMLLIElement = __html_element_class__('HTMLLIElement');
var HTMLLabelElement = __html_element_class__('HTMLLabelElement');
var HTMLBRElement = __html_element_class__('HTMLBRElement');
var HTMLHRElement = __html_element_class__('HTMLHRElement');
var HTMLPreElement = __html_element_class__('HTMLPreElement');
var HTMLTableElement = __html_element_class__('HTMLTableElement');
var HTMLTableRowElement = __html_element_class__('HTMLTableRowElement');
var HTMLTableCellElement = __html_element_class__('HTMLTableCellElement');
var HTMLTableSectionElement = __html_element_class__('HTMLTableSectionElement');
var HTMLSourceElement = __html_element_class__('HTMLSourceElement');
var HTMLBaseElement = __html_element_class__('HTMLBaseElement');
var SVGElement = __html_element_class__('SVGElement', Element);

var __HTML_INTERFACE_BY_TAG__ = {
    a: HTMLAnchorElement, audio: HTMLAudioElement, body: HTMLBodyElement,
    base: HTMLBaseElement,
    br: HTMLBRElement, button: HTMLButtonElement, canvas: HTMLCanvasElement,
    div: HTMLDivElement, form: HTMLFormElement, h1: HTMLHeadingElement,
    h2: HTMLHeadingElement, h3: HTMLHeadingElement, h4: HTMLHeadingElement,
    h5: HTMLHeadingElement, h6: HTMLHeadingElement, head: HTMLHeadElement,
    hr: HTMLHRElement, html: HTMLHtmlElement, iframe: HTMLIFrameElement,
    img: HTMLImageElement, input: HTMLInputElement, label: HTMLLabelElement,
    li: HTMLLIElement, link: HTMLLinkElement, meta: HTMLMetaElement,
    ol: HTMLOListElement, option: HTMLOptionElement, p: HTMLParagraphElement, pre: HTMLPreElement,
    script: HTMLScriptElement, select: HTMLSelectElement, span: HTMLSpanElement,
    source: HTMLSourceElement,
    style: HTMLStyleElement, table: HTMLTableElement, tbody: HTMLTableSectionElement,
    td: HTMLTableCellElement, textarea: HTMLTextAreaElement,
    th: HTMLTableCellElement, thead: HTMLTableSectionElement,
    title: HTMLTitleElement, tr: HTMLTableRowElement, ul: HTMLUListElement,
    video: HTMLVideoElement, svg: SVGElement
};
function __interface_for_tag__(tag) {
    if (tag === '#text') return Text;
    if (tag === '#comment') return Comment;
    if (tag === '#fragment') return DocumentFragment;
    return __HTML_INTERFACE_BY_TAG__[tag] || HTMLUnknownElement;
}

// ── Reflected HTML attributes ────────────────────────────────────────────────
// Real pages read and write DOM properties such as `script.src`, `a.href`,
// `form.action`, and `img.width`. These reflect their attributes, and URL
// properties return an absolute URL resolved against document.baseURI.
function __document_base_url__() {
    try {
        var base = __query_selector__(null, 'base[href]');
        if (base) {
            var href = base.getAttribute('href');
            if (href !== null && href !== '') {
                return new URL(href, __location_state__.href).href;
            }
        }
    } catch (e) {}
    return __location_state__.href;
}
function __resolve_document_url__(value) {
    if (value === null || value === undefined || value === '') return '';
    var text = String(value);
    try {
        return new URL(text, __document_base_url__()).href;
    } catch (e) {
        return text;
    }
}
function __def_reflect__(proto, name, attr, kind, fallback) {
    Object.defineProperty(proto, name, {
        configurable: true,
        enumerable: true,
        get: function () {
            var value = this.getAttribute(attr);
            if (value === null) return fallback;
            if (kind === 'bool') return true;
            if (kind === 'long') {
                var n = parseInt(value, 10);
                return isNaN(n) ? fallback : n;
            }
            if (kind === 'double') {
                var d = parseFloat(value);
                return isNaN(d) ? fallback : d;
            }
            return value;
        },
        set: function (value) {
            if (kind === 'bool') {
                if (value) this.setAttribute(attr, '');
                else this.removeAttribute(attr);
                return;
            }
            if (value === null || value === undefined) {
                this.removeAttribute(attr);
                return;
            }
            this.setAttribute(attr, String(value));
        }
    });
}
function __def_url_prop__(proto, name, attr, fallback) {
    Object.defineProperty(proto, name, {
        configurable: true,
        enumerable: true,
        get: function () {
            var value = this.getAttribute(attr);
            if (value === null) return fallback;
            return __resolve_document_url__(value);
        },
        set: function (value) {
            if (value === null || value === undefined) this.removeAttribute(attr);
            else this.setAttribute(attr, String(value));
        }
    });
}
function __def_reflect_many__(proto, kind, entries) {
    for (var i = 0; i < entries.length; i++) {
        __def_reflect__(proto, entries[i][0], entries[i][1] || entries[i][0], kind, entries[i][2]);
    }
}
function __def_url_many__(proto, entries) {
    for (var i = 0; i < entries.length; i++) {
        __def_url_prop__(proto, entries[i][0], entries[i][1] || entries[i][0], entries[i][2]);
    }
}

// Generic HTMLElement attributes.
__def_reflect_many__(HTMLElement.prototype, 'string', [
    ['title'], ['lang'], ['dir'], ['accessKey'], ['role']
]);
__def_reflect_many__(HTMLElement.prototype, 'bool', [
    ['draggable'], ['spellcheck'], ['translate'], ['inert'], ['autofocus']
]);
Object.defineProperty(HTMLElement.prototype, 'tabIndex', {
    configurable: true, enumerable: true,
    get: function () {
        var value = this.getAttribute('tabindex');
        if (value === null) return this.hasAttribute('href') ? 0 : -1;
        var n = parseInt(value, 10);
        return isNaN(n) ? -1 : n;
    },
    set: function (value) { this.setAttribute('tabindex', String(parseInt(value, 10) || 0)); }
});

__def_url_many__(HTMLScriptElement.prototype, [['src']]);
__def_reflect_many__(HTMLScriptElement.prototype, 'string', [
    ['charset'], ['crossOrigin', 'crossorigin'], ['integrity'], ['nonce'],
    ['referrerPolicy', 'referrerpolicy'], ['event'], ['htmlFor', 'for']
]);
__def_reflect_many__(HTMLScriptElement.prototype, 'bool', [['async'], ['defer'], ['noModule', 'nomodule']]);
Object.defineProperty(HTMLScriptElement.prototype, 'text', {
    configurable: true, enumerable: true,
    get: function () { return this.textContent; },
    set: function (value) { this.textContent = String(value); }
});

__def_url_many__(HTMLAnchorElement.prototype, [['href']]);
__def_reflect_many__(HTMLAnchorElement.prototype, 'string', [
    ['target'], ['rel'], ['download'], ['hreflang'], ['type'],
    ['referrerPolicy', 'referrerpolicy'], ['ping']
]);
Object.defineProperty(HTMLAnchorElement.prototype, 'text', {
    configurable: true, enumerable: true,
    get: function () { return this.textContent; },
    set: function (value) { this.textContent = String(value); }
});
['protocol', 'host', 'hostname', 'port', 'pathname', 'search', 'hash', 'origin'].forEach(function (part) {
    Object.defineProperty(HTMLAnchorElement.prototype, part, {
        configurable: true, enumerable: true,
        get: function () {
            var raw = this.getAttribute('href');
            if (raw === null) return part === 'origin' ? __location_state__.origin : '';
            try { return new URL(raw, __document_base_url__())[part]; } catch (e) { return ''; }
        }
    });
});

__def_url_many__(HTMLImageElement.prototype, [['src']]);
__def_reflect_many__(HTMLImageElement.prototype, 'string', [
    ['alt', 'alt', ''], ['srcset', 'srcset', ''], ['sizes', 'sizes', ''],
    ['crossOrigin', 'crossorigin', ''], ['loading', 'loading', ''],
    ['decoding', 'decoding', ''], ['useMap', 'usemap', ''],
    ['referrerPolicy', 'referrerpolicy', '']
]);
__def_reflect_many__(HTMLImageElement.prototype, 'bool', [['isMap', 'ismap']]);
__def_reflect_many__(HTMLImageElement.prototype, 'long', [['width', 'width', 0], ['height', 'height', 0]]);
Object.defineProperties(HTMLImageElement.prototype, {
    currentSrc: { configurable: true, enumerable: true, get: function () {
        var raw = this.getAttribute('src');
        return raw === null ? '' : __resolve_document_url__(raw);
    } },
    complete: { configurable: true, enumerable: true, get: function () {
        return this._complete !== false;
    } },
    naturalWidth: { configurable: true, enumerable: true, get: function () { return this.width; } },
    naturalHeight: { configurable: true, enumerable: true, get: function () { return this.height; } },
    decode: { configurable: true, enumerable: true, value: function () { return Promise.resolve(); } }
});

__def_url_many__(HTMLLinkElement.prototype, [['href']]);
__def_reflect_many__(HTMLLinkElement.prototype, 'string', [
    ['rel'], ['type'], ['media'], ['as'], ['crossOrigin', 'crossorigin'],
    ['integrity'], ['referrerPolicy', 'referrerpolicy'], ['sizes']
]);
__def_reflect_many__(HTMLLinkElement.prototype, 'bool', [['disabled']]);

__def_url_many__(HTMLIFrameElement.prototype, [['src']]);
__def_reflect_many__(HTMLIFrameElement.prototype, 'string', [
    ['srcdoc'], ['name'], ['width'], ['height'], ['allow'],
    ['referrerPolicy', 'referrerpolicy'], ['loading'], ['title']
]);
__def_reflect_many__(HTMLIFrameElement.prototype, 'bool', [['allowFullscreen', 'allowfullscreen']]);
Object.defineProperties(HTMLIFrameElement.prototype, {
    contentWindow: { configurable: true, enumerable: true, get: function () { return null; } },
    contentDocument: { configurable: true, enumerable: true, get: function () { return null; } }
});

__def_reflect_many__(HTMLFormElement.prototype, 'string', [
    ['method', 'method', 'get'], ['enctype', 'enctype', 'application/x-www-form-urlencoded'],
    ['target', 'target', ''], ['acceptCharset', 'accept-charset', ''], ['name', 'name', '']
]);
__def_reflect_many__(HTMLFormElement.prototype, 'bool', [['noValidate', 'novalidate']]);
Object.defineProperty(HTMLFormElement.prototype, 'action', {
    configurable: true, enumerable: true,
    get: function () {
        var raw = this.getAttribute('action');
        return raw === null ? __document_base_url__() : __resolve_document_url__(raw);
    },
    set: function (value) { this.setAttribute('action', String(value)); }
});

__def_url_many__(HTMLInputElement.prototype, [['src'], ['formAction', 'formaction']]);
__def_reflect_many__(HTMLInputElement.prototype, 'string', [
    ['alt', 'alt', ''], ['placeholder', 'placeholder', ''],
    ['pattern', 'pattern', ''], ['min', 'min', ''], ['max', 'max', ''],
    ['step', 'step', ''], ['accept', 'accept', ''], ['autocomplete', 'autocomplete', ''],
    ['formMethod', 'formmethod', ''], ['formEnctype', 'formenctype', ''],
    ['formTarget', 'formtarget', '']
]);
__def_reflect_many__(HTMLInputElement.prototype, 'bool', [
    ['readOnly', 'readonly'], ['required'], ['multiple'], ['formNoValidate', 'formnovalidate']
]);
__def_reflect_many__(HTMLInputElement.prototype, 'long', [
    ['minLength', 'minlength', -1], ['maxLength', 'maxlength', -1], ['size', 'size', 20]
]);

__def_reflect_many__(HTMLTextAreaElement.prototype, 'string', [
    ['placeholder', 'placeholder', ''], ['wrap', 'wrap', 'soft'],
    ['autocomplete', 'autocomplete', '']
]);
__def_reflect_many__(HTMLTextAreaElement.prototype, 'bool', [['readOnly', 'readonly'], ['required']]);
__def_reflect_many__(HTMLTextAreaElement.prototype, 'long', [
    ['rows', 'rows', 2], ['cols', 'cols', 20],
    ['minLength', 'minlength', -1], ['maxLength', 'maxlength', -1]
]);

__def_url_many__(HTMLButtonElement.prototype, [['formAction', 'formaction']]);
__def_reflect_many__(HTMLButtonElement.prototype, 'string', [
    ['value', 'value', ''], ['formMethod', 'formmethod', ''],
    ['formEnctype', 'formenctype', ''], ['formTarget', 'formtarget', '']
]);
__def_reflect_many__(HTMLButtonElement.prototype, 'bool', [['formNoValidate', 'formnovalidate']]);

__def_url_many__(HTMLMediaElement.prototype, [['src'], ['poster']]);
__def_reflect_many__(HTMLMediaElement.prototype, 'string', [
    ['preload', 'preload', 'auto'], ['crossOrigin', 'crossorigin', '']
]);
__def_reflect_many__(HTMLMediaElement.prototype, 'bool', [
    ['autoplay'], ['loop'], ['controls'], ['defaultMuted', 'muted'], ['playsInline', 'playsinline']
]);
__def_reflect_many__(HTMLMediaElement.prototype, 'double', [['volume', 'volume', 1], ['playbackRate', 'playbackrate', 1]]);
Object.defineProperties(HTMLMediaElement.prototype, {
    paused: { configurable: true, enumerable: true, get: function () { return this._paused !== false; } },
    muted: {
        configurable: true, enumerable: true,
        get: function () { return this._muted !== null && this._muted !== undefined ? !!this._muted : this.hasAttribute('muted'); },
        set: function (value) { this._muted = !!value; }
    },
    ended: { configurable: true, enumerable: true, get: function () { return false; } },
    readyState: { configurable: true, enumerable: true, get: function () { return 0; } },
    networkState: { configurable: true, enumerable: true, get: function () { return 0; } },
    duration: { configurable: true, enumerable: true, get: function () { return NaN; } },
    currentTime: {
        configurable: true, enumerable: true,
        get: function () { return this._currentTime || 0; },
        set: function (value) { this._currentTime = Number(value) || 0; }
    },
    currentSrc: { configurable: true, enumerable: true, get: function () {
        var raw = this.getAttribute('src');
        return raw === null ? '' : __resolve_document_url__(raw);
    } }
});
HTMLMediaElement.prototype.play = function () { this._paused = false; return Promise.resolve(); };
HTMLMediaElement.prototype.pause = function () { this._paused = true; };
HTMLMediaElement.prototype.load = function () {};
HTMLMediaElement.prototype.canPlayType = function () { return ''; };

__def_url_many__(HTMLSourceElement.prototype, [['src']]);
__def_reflect_many__(HTMLSourceElement.prototype, 'string', [
    ['type'], ['srcset'], ['sizes'], ['media']
]);

__def_url_many__(HTMLBaseElement.prototype, [['href']]);
__def_reflect_many__(HTMLBaseElement.prototype, 'string', [['target']]);

__def_reflect_many__(HTMLMetaElement.prototype, 'string', [
    ['name'], ['content'], ['httpEquiv', 'http-equiv'], ['charset'], ['media']
]);

__def_reflect_many__(HTMLLabelElement.prototype, 'string', [['htmlFor', 'for']]);

__def_reflect_many__(HTMLOptionElement.prototype, 'string', [['label']]);
__def_reflect_many__(HTMLOptionElement.prototype, 'bool', [['defaultSelected', 'selected'], ['disabled']]);
Object.defineProperty(HTMLOptionElement.prototype, 'text', {
    configurable: true, enumerable: true,
    get: function () { return this.textContent; },
    set: function (value) { this.textContent = String(value); }
});

function __option_is_selected__(opt) {
    if (opt._selected !== null) return !!opt._selected;
    if (opt.hasAttribute('selected')) return true;
    var sel = opt._parent;
    while (sel && sel._tag !== 'select') sel = sel._parent;
    if (!sel) return false;
    var opts = sel._children.filter(function (c) { return c && c._tag === 'option'; });
    for (var i = 0; i < opts.length; i++) {
        if (opts[i] !== opt && (opts[i]._selected === true || opts[i].hasAttribute('selected'))) return false;
    }
    return opts.length > 0 && opts[0] === opt;
}
function __select_selected_option__(sel) {
    var opts = sel._children.filter(function (c) { return c && c._tag === 'option'; });
    for (var i = 0; i < opts.length; i++) if (__option_is_selected__(opts[i])) return opts[i];
    return null;
}

function __make_element_full__(tag, attrs, text) {
    var el = {
        _tag: String(tag).toLowerCase(),
        _attrs: {},
        _text: (text === undefined || text === null) ? '' : String(text),
        _children: [],
        _parent: null,
        _listeners: {},
        _dataset_proxy: null,
        _class_list: null,
        _value: null,
        _checked: null,
        _selected: null,
        _style_proxy: null,
        _style_cache: null,
        _style_cache_version: -1,
        _content: null,
        _shadow_root: null,

        get shadowRoot() {
            return this._shadow_root && this._shadow_root.mode === 'open'
                ? this._shadow_root
                : null;
        },
        getRootNode: function (_options) {
            var node = this;
            while (node._parent) node = node._parent;
            return node === __document_element__ ? document : node;
        },
        assignedNodes: function (options) {
            if (this._tag !== 'slot') return [];
            var root = this.getRootNode();
            var host = root && root.host;
            if (!host) return [];
            var name = this.getAttribute('name') || '';
            var out = [];
            for (var i = 0; i < host._children.length; i++) {
                var child = host._children[i];
                if (child.nodeType === 1 && child._tag === 'slot') continue;
                var slotName = child.nodeType === 1 ? (child.getAttribute('slot') || '') : '';
                if (slotName === name) out.push(child);
            }
            return out;
        },
        assignedElements: function (options) {
            return this.assignedNodes(options).filter(function (node) {
                return node.nodeType === 1;
            });
        },

        get content() {
            if (this._tag !== 'template') return undefined;
            if (!this._content) {
                this._content = __make_element__('#fragment', {}, '');
                this._content._parent = null;
            }
            return this._content;
        },
        cloneNode: function (deep) { return __clone_node__(this, !!deep); },

        // Lazily wrap `style` so `el.style.display = ...` participates in
        // background-change detection without paying for a Proxy per node.
        get style() {
            if (!this._style_proxy) {
                var owner = this;
                function cssTextOf(target) {
                    var css = '';
                    for (var key in target) {
                        if (!Object.prototype.hasOwnProperty.call(target, key)) continue;
                        var name = String(key).replace(/[A-Z]/g, function (m) {
                            return '-' + m.toLowerCase();
                        });
                        css += name + ': ' + String(target[key]) + '; ';
                    }
                    return css.trim();
                }
                function syncStyle(target) {
                    var css = cssTextOf(target);
                    if (css) owner.setAttribute('style', css);
                    else owner.removeAttribute('style');
                }
                this._style_proxy = new Proxy({}, {
                    get: function (target, prop) {
                        if (prop === 'setProperty') {
                            return function (name, value, _priority) {
                                target[String(name)] = String(value);
                                __dom_version__++;
                                syncStyle(target);
                            };
                        }
                        if (prop === 'removeProperty') {
                            return function (name) {
                                var old = target[String(name)];
                                delete target[String(name)];
                                __dom_version__++;
                                syncStyle(target);
                                return old === undefined ? '' : String(old);
                            };
                        }
                        if (prop === 'getPropertyValue') {
                            return function (name) {
                                var value = target[String(name)];
                                return value === undefined ? '' : String(value);
                            };
                        }
                        if (prop === 'getPropertyPriority') return function () { return ''; };
                        if (prop === 'item') {
                            return function (index) {
                                var keys = Object.keys(target);
                                return keys[index] === undefined ? '' : keys[index];
                            };
                        }
                        if (prop === 'length') return Object.keys(target).length;
                        if (prop === 'cssText') return cssTextOf(target);
                        return target[prop];
                    },
                    set: function (target, prop, value) {
                        if (prop === 'cssText') {
                            for (var key in target) {
                                if (Object.prototype.hasOwnProperty.call(target, key)) delete target[key];
                            }
                            var parts = String(value).split(';');
                            for (var i = 0; i < parts.length; i++) {
                                var colon = parts[i].indexOf(':');
                                if (colon < 0) continue;
                                var name = parts[i].slice(0, colon).trim();
                                if (name) target[name] = parts[i].slice(colon + 1).trim();
                            }
                            owner.setAttribute('style', String(value));
                            __dom_version__++;
                            return true;
                        }
                        target[prop] = value;
                        __dom_version__++;
                        syncStyle(target);
                        return true;
                    },
                    deleteProperty: function (target, prop) {
                        delete target[prop];
                        __dom_version__++;
                        syncStyle(target);
                        return true;
                    }
                });
            }
            return this._style_proxy;
        },

        get attributes() {
            var owner = this;
            function attrAt(index) {
                var names = Object.keys(owner._attrs);
                if (index < 0 || index >= names.length) return null;
                var name = names[index];
                var value = owner._attrs[name];
                return {
                    name: name,
                    nodeName: name,
                    nodeValue: value,
                    value: value,
                    specified: true
                };
            }
            return new Proxy({}, {
                get: function (_target, prop) {
                    if (prop === 'length') return Object.keys(owner._attrs).length;
                    if (prop === 'item') return function (index) { return attrAt(Number(index)); };
                    if (prop === 'getNamedItem') {
                        return function (name) {
                            name = String(name);
                            var names = Object.keys(owner._attrs);
                            return names.indexOf(name) === -1 ? null : attrAt(names.indexOf(name));
                        };
                    }
                    if (typeof Symbol !== 'undefined' && prop === Symbol.iterator) {
                        return function () {
                            var list = [];
                            var count = Object.keys(owner._attrs).length;
                            for (var i = 0; i < count; i++) list.push(attrAt(i));
                            return list[Symbol.iterator]();
                        };
                    }
                    if (prop === 'forEach') {
                        return function (callback, thisArg) {
                            var count = Object.keys(owner._attrs).length;
                            for (var i = 0; i < count; i++) callback.call(thisArg, attrAt(i), i, owner.attributes);
                        };
                    }
                    if (typeof prop === 'string' && /^\d+$/.test(prop)) return attrAt(Number(prop));
                    return undefined;
                },
                ownKeys: function () {
                    var keys = [];
                    var count = Object.keys(owner._attrs).length;
                    for (var i = 0; i < count; i++) keys.push(String(i));
                    return keys;
                },
                getOwnPropertyDescriptor: function (_target, prop) {
                    if (prop === 'length') {
                        return {
                            configurable: true,
                            enumerable: false,
                            value: Object.keys(owner._attrs).length
                        };
                    }
                    if (typeof prop === 'string' && /^\d+$/.test(prop)) {
                        var value = attrAt(Number(prop));
                        if (value) return { configurable: true, enumerable: true, value: value };
                    }
                    return undefined;
                }
            });
        },
        getAttributeNames: function () {
            var out = [];
            for (var name in this._attrs) {
                if (Object.prototype.hasOwnProperty.call(this._attrs, name)) out.push(name);
            }
            return out;
        },
        hasAttributes: function () { return this.getAttributeNames().length > 0; },
        getAttributeNode: function (name) {
            name = String(name);
            return this.hasAttribute(name)
                ? { name: name, nodeName: name, nodeValue: this.getAttribute(name), value: this.getAttribute(name) }
                : null;
        },
        setAttributeNode: function (attr) {
            if (!attr) return null;
            var name = attr.name || attr.nodeName;
            var old = this.getAttributeNode(name);
            this.setAttribute(name, attr.value === undefined ? attr.nodeValue : attr.value);
            return old;
        },
        removeAttributeNode: function (attr) {
            if (!attr) throw new Error('removeAttributeNode: null attribute');
            var name = attr.name || attr.nodeName;
            if (!this.hasAttribute(name)) throw new Error('removeAttributeNode: attribute not found');
            this.removeAttribute(name);
            return attr;
        },
        get relList() {
            var owner = this;
            function tokens() {
                return String(owner.getAttribute('rel') || '').split(/\s+/).filter(Boolean);
            }
            return (function () {
                var result = {
                get length() { return tokens().length; },
                item: function (index) { return tokens()[index] || null; },
                contains: function (token) { return tokens().indexOf(String(token)) !== -1; },
                supports: function (feature) {
                    var known = [
                        'preload', 'modulepreload', 'prefetch', 'stylesheet', 'icon',
                        'manifest', 'dns-prefetch', 'preconnect', 'alternate'
                    ];
                    return known.indexOf(String(feature).toLowerCase()) !== -1;
                },
                add: function () {
                    var list = tokens();
                    for (var i = 0; i < arguments.length; i++) {
                        var token = String(arguments[i]);
                        if (list.indexOf(token) === -1) list.push(token);
                    }
                    owner.setAttribute('rel', list.join(' '));
                },
                remove: function () {
                    var list = tokens();
                    for (var i = 0; i < arguments.length; i++) {
                        var idx = list.indexOf(String(arguments[i]));
                        if (idx !== -1) list.splice(idx, 1);
                    }
                    owner.setAttribute('rel', list.join(' '));
                },
                toggle: function (token, force) {
                    var has = this.contains(token);
                    var want = force === undefined ? !has : !!force;
                    if (want && !has) this.add(token);
                    else if (!want && has) this.remove(token);
                    return want;
                },
                forEach: function (callback, thisArg) {
                    var list = tokens();
                    for (var i = 0; i < list.length; i++) callback.call(thisArg, list[i], i, this);
                },
                entries: function () { return tokens().entries(); },
                keys: function () { return tokens().keys(); },
                values: function () { return tokens().values(); },
                toString: function () { return tokens().join(' '); }
                };
                if (typeof Symbol !== 'undefined' && Symbol.iterator) result[Symbol.iterator] = result.values;
                return result;
            })();
        },
        get id() { return this.getAttribute('id') || ''; },
        set id(v) { this.setAttribute('id', v); },
        get className() { return this.getAttribute('class') || ''; },
        set className(v) { this.setAttribute('class', v); },
        get nodeType() { return __node_type__(this._tag); },
        get nodeName() {
            if (this._tag === '#text' || this._tag === '#comment') return this._tag;
            if (this._tag === '#fragment') return '#document-fragment';
            return this._tag.toUpperCase();
        },
        get tagName() {
            if (this._tag === '#text' || this._tag === '#comment') return this._tag;
            return this._tag.toUpperCase();
        },
        get parentNode() { return this._parent; },
        get parentElement() { return this._parent && this._parent.nodeType === 1 ? this._parent : null; },
        get ownerDocument() { return document; },
        get firstChild() { return this._children.length ? this._children[0] : null; },
        get lastChild() { return this._children.length ? this._children[this._children.length - 1] : null; },
        get nextSibling() {
            if (!this._parent) return null;
            var sibs = this._parent._children;
            var idx = sibs.indexOf(this);
            return idx >= 0 && idx + 1 < sibs.length ? sibs[idx + 1] : null;
        },
        get previousSibling() {
            if (!this._parent) return null;
            var sibs = this._parent._children;
            var idx = sibs.indexOf(this);
            return idx > 0 ? sibs[idx - 1] : null;
        },
        get childNodes() { return this._children.slice(); },
        get children() { return this._children.filter(function (c) { return c && c.nodeType === 1; }); },
        get data() { return this._text; },
        set data(v) {
            var old = this._text;
            this._text = String(v);
            if (this._tag === '#text' || this._tag === '#comment') {
                __mo_queue__(this, 'characterData', null, old, null, null);
            }
        },
        get nodeValue() {
            return (this._tag === '#text' || this._tag === '#comment') ? this._text : null;
        },
        set nodeValue(v) {
            if (this._tag === '#text' || this._tag === '#comment') {
                var old = this._text;
                this._text = String(v);
                __mo_queue__(this, 'characterData', null, old, null, null);
            }
        },
        get textContent() {
            if (this._tag === '#text' || this._tag === '#comment') return this._text;
            if (!this._children.length) return this._text;
            var s = '';
            for (var i = 0; i < this._children.length; i++) {
                s += this._children[i].textContent;
            }
            return s;
        },
        set textContent(v) {
            var newText = String(v);
            var oldText = this._text;
            var oldChildren = this._children.slice();
            for (var i = 0; i < this._children.length; i++) this._children[i]._parent = null;
            this._children = [];
            this._text = newText;
            if (this._tag === '#text' || this._tag === '#comment') {
                __mo_queue__(this, 'characterData', null, oldText, null, null);
            } else {
                var added = [];
                if (newText !== '') {
                    var textNode = __make_text_node__(newText);
                    textNode._parent = this;
                    this._children.push(textNode);
                    added.push(textNode);
                }
                if (added.length || oldChildren.length) {
                    __mo_queue__(this, 'childList', null, null, added, oldChildren);
                }
            }
            this._style_cache_version = -1;
            if (this === __body__) { __inner_text__ = this._text; }
        },
        get innerText() {
            if (this === __body__) return __sync_inner_text__();
            return this.textContent;
        },
        set innerText(v) { this.textContent = v; },
        get innerHTML() { return this._children.length ? __serialize_children__(this) : this._text; },
        set innerHTML(v) {
            var fragment = __parse_html_fragment__(String(v));
            var target = this._tag === 'template' ? this.content : this;
            var oldChildren = target._children.slice();
            for (var i = 0; i < oldChildren.length; i++) oldChildren[i]._parent = null;
            target._children = [];
            target._text = '';
            var children = fragment._children.slice();
            for (var j = 0; j < children.length; j++) {
                children[j]._parent = target;
                target._children.push(children[j]);
            }
            fragment._children = [];
            if (oldChildren.length || children.length) {
                __mo_queue__(target, 'childList', null, null, children, oldChildren);
            }
        },

        get type() {
            if (this._tag === 'input') return this._attrs.type || 'text';
            if (this._tag === 'button') return this._attrs.type || 'submit';
            if (this._tag === 'select') return this._attrs.multiple !== undefined ? 'select-multiple' : 'select-one';
            if (this._tag === 'textarea') return 'textarea';
            return '';
        },
        set type(v) { this._attrs.type = String(v); },
        get name() { return this._attrs.name || ''; },
        set name(v) { this._attrs.name = String(v); },
        get disabled() { return this.hasAttribute('disabled'); },
        set disabled(v) { if (v) this.setAttribute('disabled', ''); else this.removeAttribute('disabled'); },
        get isContentEditable() {
            var node = this;
            while (node && node.nodeType === 1) {
                var value = node.getAttribute('contenteditable');
                if (value !== null) {
                    return String(value).toLowerCase() !== 'false';
                }
                node = node._parent;
            }
            return false;
        },
        get hidden() { return this.hasAttribute('hidden'); },
        set hidden(v) { if (v) this.setAttribute('hidden', ''); else this.removeAttribute('hidden'); },
        get checked() {
            if (this._tag !== 'input' || (this._attrs.type !== 'checkbox' && this._attrs.type !== 'radio')) return false;
            return this._checked !== null ? !!this._checked : this.hasAttribute('checked');
        },
        set checked(v) { this._checked = !!v; },
        get value() {
            if (this._tag === 'select') {
                var sel = __select_selected_option__(this);
                return sel ? sel.value : '';
            }
            if (this._tag === 'option') {
                if (this._value !== null) return this._value;
                return this._attrs.value !== undefined ? this._attrs.value : this.textContent;
            }
            if (this._tag === 'textarea') {
                return this._value !== null ? this._value : this.textContent;
            }
            if (this._tag === 'input') {
                if (this._value !== null) return this._value;
                return this._attrs.value !== undefined ? this._attrs.value : '';
            }
            return this._value !== null ? this._value : (this._attrs.value || '');
        },
        set value(v) {
            if (this._tag === 'select') {
                var opts = this.options;
                var found = false;
                for (var i = 0; i < opts.length; i++) {
                    opts[i]._selected = (opts[i].value === String(v));
                    if (opts[i]._selected) found = true;
                }
                if (!found) for (var j = 0; j < opts.length; j++) opts[j]._selected = false;
                return;
            }
            this._value = String(v);
        },
        get selected() {
            if (this._tag !== 'option') return false;
            return __option_is_selected__(this);
        },
        set selected(v) {
            if (this._tag !== 'option') return;
            this._selected = !!v;
            if (v) {
                var sel = this._parent;
                while (sel && sel._tag !== 'select') sel = sel._parent;
                if (sel && sel._attrs.multiple === undefined) {
                    var opts = sel.options;
                    for (var i = 0; i < opts.length; i++) {
                        if (opts[i] !== this) opts[i]._selected = false;
                    }
                }
            }
        },
        get selectedIndex() {
            if (this._tag !== 'select') return -1;
            var opts = this.options;
            for (var i = 0; i < opts.length; i++) if (opts[i].selected) return i;
            return -1;
        },
        set selectedIndex(v) {
            if (this._tag !== 'select') return;
            var opts = this.options;
            var idx = Number(v);
            for (var i = 0; i < opts.length; i++) opts[i]._selected = (i === idx);
        },
        get options() {
            if (this._tag !== 'select') return [];
            return this._children.filter(function (c) { return c && c._tag === 'option'; });
        },
        get form() {
            var p = this._parent;
            while (p) {
                if (p._tag === 'form') return p;
                p = p._parent;
            }
            return null;
        },

        getAttribute: function (name) {
            name = String(name);
            return Object.prototype.hasOwnProperty.call(this._attrs, name) ? this._attrs[name] : null;
        },
        setAttribute: function (name, value) {
            name = String(name);
            var old = Object.prototype.hasOwnProperty.call(this._attrs, name) ? this._attrs[name] : null;
            this._attrs[name] = String(value);
            __mo_queue__(this, 'attributes', name, old, null, null);
            __notify_attribute__(this, name, old, this._attrs[name]);
        },
        removeAttribute: function (name) {
            name = String(name);
            if (!Object.prototype.hasOwnProperty.call(this._attrs, name)) return;
            var old = this._attrs[name];
            delete this._attrs[name];
            __mo_queue__(this, 'attributes', name, old, null, null);
            __notify_attribute__(this, name, old, null);
        },
        hasAttribute: function (name) { return Object.prototype.hasOwnProperty.call(this._attrs, String(name)); },
        getAttributeNames: function () { return Object.keys(this._attrs); },

        get dataset() {
            var self = this;
            if (!this._dataset_proxy) {
                this._dataset_proxy = new Proxy({}, {
                    get: function (_target, prop) {
                        if (typeof prop !== 'string') return undefined;
                        var attr = 'data-' + __kebab_attr__(prop);
                        return Object.prototype.hasOwnProperty.call(self._attrs, attr) ? self._attrs[attr] : undefined;
                    },
                    set: function (_target, prop, value) {
                        if (typeof prop === 'string') self.setAttribute('data-' + __kebab_attr__(prop), value);
                        return true;
                    },
                    has: function (_target, prop) {
                        return typeof prop === 'string' && Object.prototype.hasOwnProperty.call(self._attrs, 'data-' + __kebab_attr__(prop));
                    },
                    deleteProperty: function (_target, prop) {
                        if (typeof prop === 'string') self.removeAttribute('data-' + __kebab_attr__(prop));
                        return true;
                    },
                    ownKeys: function () {
                        return Object.keys(self._attrs)
                            .filter(function (k) { return k.indexOf('data-') === 0; })
                            .map(function (k) { return __camel_attr__(k.slice(5)); });
                    },
                    getOwnPropertyDescriptor: function (_target, prop) {
                        if (typeof prop !== 'string') return undefined;
                        var attr = 'data-' + __kebab_attr__(prop);
                        if (!Object.prototype.hasOwnProperty.call(self._attrs, attr)) return undefined;
                        return { value: self._attrs[attr], writable: true, enumerable: true, configurable: true };
                    }
                });
            }
            return this._dataset_proxy;
        },

        get classList() {
            var self = this;
            if (!this._class_list) {
                this._class_list = {
                    _get: function () { return (self.getAttribute('class') || '').split(/\s+/).filter(Boolean); },
                    _set: function (list) { self.setAttribute('class', list.join(' ')); },
                    contains: function (c) { return this._get().indexOf(String(c)) !== -1; },
                    add: function () {
                        var l = this._get();
                        for (var i = 0; i < arguments.length; i++) {
                            var c = String(arguments[i]);
                            if (l.indexOf(c) === -1) l.push(c);
                        }
                        this._set(l);
                    },
                    remove: function () {
                        var args = Array.prototype.map.call(arguments, String);
                        this._set(this._get().filter(function (c) { return args.indexOf(c) === -1; }));
                    },
                    toggle: function (c, force) {
                        c = String(c);
                        var has = this.contains(c);
                        var want = force === undefined ? !has : !!force;
                        if (want && !has) this.add(c);
                        else if (!want && has) this.remove(c);
                        return want;
                    },
                    replace: function (oldToken, newToken) {
                        oldToken = String(oldToken);
                        newToken = String(newToken);
                        var l = this._get();
                        var idx = l.indexOf(oldToken);
                        if (idx === -1) return false;
                        if (oldToken !== newToken) {
                            var existing = l.indexOf(newToken);
                            if (existing === -1) l[idx] = newToken;
                            else l.splice(idx, 1);
                            this._set(l);
                        }
                        return true;
                    },
                    item: function (i) { return this._get()[i] || null; },
                    get length() { return this._get().length; },
                    forEach: function (callback, thisArg) {
                        var list = this._get();
                        for (var i = 0; i < list.length; i++) {
                            callback.call(thisArg, list[i], i, self);
                        }
                    },
                    entries: function () { return this._get().entries(); },
                    keys: function () { return this._get().keys(); },
                    values: function () { return this._get().values(); },
                    toString: function () { return this._get().join(' '); }
                };
                if (typeof Symbol !== 'undefined' && Symbol.iterator) {
                    this._class_list[Symbol.iterator] = this._class_list.values;
                }
                Object.defineProperty(this._class_list, 'value', {
                    configurable: true,
                    get: function () { return self.getAttribute('class') || ''; },
                    set: function (v) { self.setAttribute('class', String(v)); }
                });
                if (typeof Proxy !== 'undefined') {
                    var target = this._class_list;
                    this._class_list = new Proxy(target, {
                        get: function (t, prop) {
                            if (typeof prop === 'string' && /^(0|[1-9]\d*)$/.test(prop)) {
                                var list = (self.getAttribute('class') || '').split(/\s+/).filter(Boolean);
                                return list[Number(prop)];
                            }
                            return t[prop];
                        },
                        has: function (t, prop) {
                            if (typeof prop === 'string' && /^(0|[1-9]\d*)$/.test(prop)) {
                                return Number(prop) < (self.getAttribute('class') || '').split(/\s+/).filter(Boolean).length;
                            }
                            return prop in t;
                        }
                    });
                }
            }
            return this._class_list;
        },

        appendChild: function (child) {
            if (!child) return child;
            if (child._tag === '#fragment') {
                var fragChildren = child._children.slice();
                for (var fi = 0; fi < fragChildren.length; fi++) {
                    this.appendChild(fragChildren[fi]);
                }
                child._children = [];
                return child;
            }
            // Real DOM insertBefore/appendChild move a node: it is first removed
            // from its current parent. Without this, React 19's SSR reveal loop
            // (`for (; e.firstChild; ) f.insertBefore(e.firstChild, c)`) never
            // terminates because e.firstChild is never detached.
            if (child._parent && child._parent._children) {
                var oldIdx = child._parent._children.indexOf(child);
                if (oldIdx >= 0) {
                    var oldParent = child._parent;
                    __mo_queue__(oldParent, 'childList', null, null, [], [child]);
                    oldParent._children.splice(oldIdx, 1);
                }
            }
            this._children.push(child);
            if (child._parent !== undefined) child._parent = this;
            __mo_queue__(this, 'childList', null, null, [child], []);
            __notify_connected__(child);
            return child;
        },
        remove: function () {
            if (this._parent) this._parent.removeChild(this);
        },
        removeChild: function (child) {
            var idx = this._children.indexOf(child);
            if (idx >= 0) {
                __mo_queue__(this, 'childList', null, null, [], [child]);
                __notify_disconnected__(child);
                this._children.splice(idx, 1);
                if (child._parent !== undefined) child._parent = null;
            }
            return child;
        },
        insertBefore: function (child, ref) {
            if (!child) return child;
            if (child === ref) return child;
            if (child._tag === '#fragment') {
                var fragChildren = child._children.slice();
                for (var fi = 0; fi < fragChildren.length; fi++) {
                    this.insertBefore(fragChildren[fi], ref);
                }
                child._children = [];
                return child;
            }
            // Detach from the old parent first so this is a move, not a copy.
            if (child._parent && child._parent._children) {
                var oldIdx = child._parent._children.indexOf(child);
                if (oldIdx >= 0) {
                    var oldParent = child._parent;
                    __mo_queue__(oldParent, 'childList', null, null, [], [child]);
                    oldParent._children.splice(oldIdx, 1);
                }
            }
            var idx = ref ? this._children.indexOf(ref) : -1;
            if (idx < 0) this._children.push(child);
            else this._children.splice(idx, 0, child);
            if (child._parent !== undefined) child._parent = this;
            __mo_queue__(this, 'childList', null, null, [child], []);
            __notify_connected__(child);
            return child;
        },
        replaceChild: function (newChild, oldChild) {
            if (!oldChild || oldChild._parent !== this) return oldChild;
            if (newChild === oldChild) return oldChild;
            this.insertBefore(newChild, oldChild);
            this.removeChild(oldChild);
            return oldChild;
        },
        append: function () {
            for (var i = 0; i < arguments.length; i++) {
                this.appendChild(__node_arg__(arguments[i]));
            }
        },
        prepend: function () {
            var first = this.firstChild;
            for (var i = 0; i < arguments.length; i++) {
                this.insertBefore(__node_arg__(arguments[i]), first);
            }
        },
        before: function () {
            var parent = this._parent;
            if (!parent) return;
            for (var i = 0; i < arguments.length; i++) {
                parent.insertBefore(__node_arg__(arguments[i]), this);
            }
        },
        after: function () {
            var parent = this._parent;
            if (!parent) return;
            var ref = this.nextSibling;
            for (var i = 0; i < arguments.length; i++) {
                parent.insertBefore(__node_arg__(arguments[i]), ref);
            }
        },
        addEventListener: function (type, fn, options) {
            __add_listener__(this, type, fn, options);
        },
        removeEventListener: function (type, fn) {
            __remove_listener__(this, type, fn);
        },
        dispatchEvent: function (event) {
            return __dispatch_event__(this, event);
        },
        querySelector: function (sel) { return __query_selector__(this, sel); },
        querySelectorAll: function (sel) { return __query_selector_all__(this, sel); },
        matches: function (selector) { return __selector_matches__(this, selector); },
        webkitMatchesSelector: function (selector) { return __selector_matches__(this, selector); },
        closest: function (selector) {
            var node = this;
            while (node && node.nodeType === 1) {
                if (__selector_matches__(node, selector)) return node;
                node = node._parent;
            }
            return null;
        },
        toggleAttribute: function (name, force) {
            name = String(name);
            var has = this.hasAttribute(name);
            var want = force === undefined ? !has : !!force;
            if (want && !has) this.setAttribute(name, '');
            else if (!want && has) this.removeAttribute(name);
            return want;
        },
        get localName() { return this._tag; },
        get namespaceURI() {
            return this._tag === '#fragment' ? null : 'http://www.w3.org/1999/xhtml';
        },
        get isConnected() {
            var root = this.getRootNode();
            return root === document || (root && root.nodeType === 9);
        },
        get slot() { return this.getAttribute('slot') || ''; },
        set slot(value) { this.setAttribute('slot', value); },
        get assignedSlot() { return null; },
        get offsetParent() { return null; },
        get offsetWidth() { return 0; },
        get offsetHeight() { return 0; },
        get offsetTop() { return 0; },
        get offsetLeft() { return 0; },
        get clientWidth() { return 0; },
        get clientHeight() { return 0; },
        get clientTop() { return 0; },
        get clientLeft() { return 0; },
        get scrollWidth() { return 0; },
        get scrollHeight() { return 0; },
        get scrollTop() { return this._scrollTop || 0; },
        set scrollTop(value) { this._scrollTop = Number(value) || 0; },
        get scrollLeft() { return this._scrollLeft || 0; },
        set scrollLeft(value) { this._scrollLeft = Number(value) || 0; },
        getBoundingClientRect: function () {
            return { x: 0, y: 0, top: 0, left: 0, right: 0, bottom: 0, width: 0, height: 0 };
        },
        getClientRects: function () { return []; },
        scrollIntoView: function () {},
        scrollTo: function () {},
        scrollBy: function () {},
        checkVisibility: function () { return true; },
        animate: function () {
            return {
                finished: Promise.resolve(),
                cancel: function () {},
                play: function () {},
                pause: function () {},
                reverse: function () {},
                finish: function () {},
                onfinish: null
            };
        },
        getAnimations: function () { return []; },
        focus: function () {
            if (__active_element__ === this) return;
            var prev = __active_element__;
            __active_element__ = this;
            if (prev) {
                __dispatch_event__(prev, new Event('blur', { bubbles: false }));
                __dispatch_event__(prev, new Event('focusout', { bubbles: true }));
            }
            __dispatch_event__(this, new Event('focus', { bubbles: false }));
            __dispatch_event__(this, new Event('focusin', { bubbles: true }));
        },
        blur: function () {
            if (__active_element__ !== this) return;
            __active_element__ = null;
            __dispatch_event__(this, new Event('blur', { bubbles: false }));
            __dispatch_event__(this, new Event('focusout', { bubbles: true }));
        },
        click: function () {
            __dispatch_event__(this, new MouseEvent('click', { bubbles: true, cancelable: true, button: 0 }));
        }
    };
    if (attrs) {
        for (var k in attrs) {
            if (Object.prototype.hasOwnProperty.call(attrs, k)) el._attrs[k] = String(attrs[k]);
        }
    }
    var elCtor = __interface_for_tag__(el._tag);
    if (elCtor && elCtor.prototype) Object.setPrototypeOf(el, elCtor.prototype);
    if (__custom_elements__ && __custom_elements__[el._tag]) {
        return __upgrade_element__(el);
    }
    return el;
}

// Build the element prototype once. Every node then allocates only its data
// fields; methods/getters live on Node.prototype instead of being copied into
// every element object. This cuts per-node memory and GC work substantially.
(function install_element_template() {
    var template = __make_element_full__('div', {}, '');
    var dataFields = {
        _tag: 1, _attrs: 1, _text: 1, _children: 1, _parent: 1,
        _listeners: 1, _dataset_proxy: 1, _class_list: 1, _value: 1,
        _checked: 1, _selected: 1, _style_proxy: 1, _style_cache: 1,
        _style_cache_version: 1, _content: 1, _shadow_root: 1
    };
    var names = Object.getOwnPropertyNames(template);
    var prototypes = [
        Node.prototype,
        Element.prototype,
        HTMLElement.prototype,
        Text.prototype,
        Comment.prototype
    ];
    for (var p = 0; p < prototypes.length; p++) {
        var proto = prototypes[p];
        if (!proto) continue;
        for (var i = 0; i < names.length; i++) {
            var name = names[i];
            if (dataFields[name] || name === 'constructor') continue;
            if (Object.getOwnPropertyDescriptor(proto, name)) continue;
            var descriptor = Object.getOwnPropertyDescriptor(template, name);
            if (!descriptor) continue;
            try { Object.defineProperty(proto, name, descriptor); } catch (e) {}
        }
    }
})();

function __make_element__(tag, attrs, text) {
    var tagName = String(tag).toLowerCase();
    var el = Object.create(__interface_for_tag__(tagName).prototype);
    el._tag = tagName;
    el._attrs = {};
    el._text = (text === undefined || text === null) ? '' : String(text);
    el._children = [];
    el._parent = null;
    el._listeners = {};
    el._dataset_proxy = null;
    el._class_list = null;
    el._value = null;
    el._checked = null;
    el._selected = null;
    el._style_proxy = null;
    el._style_cache = null;
    el._style_cache_version = -1;
    el._content = null;
    el._shadow_root = null;
    if (attrs) {
        for (var key in attrs) {
            if (Object.prototype.hasOwnProperty.call(attrs, key)) {
                el._attrs[key] = String(attrs[key]);
            }
        }
    }
    if (__custom_elements__ && __custom_elements__[tagName]) {
        return __upgrade_element__(el);
    }
    return el;
}

function __make_text_node__(text) {
    var node = __make_element__('#text', {}, text);
    return node;
}
function __make_comment_node__(text) {
    var node = __make_element__('#comment', {}, text);
    return node;
}

// A small HTML fragment parser for runtime `innerHTML` and `<template>`.
// It is intentionally limited but handles nested tags, quoted/boolean
// attributes, comments, raw-text elements, entities, and void elements, which
// is what Svelte-style template cloning needs.
var __VOID_TAGS__ = {
    area: 1, base: 1, br: 1, col: 1, embed: 1, hr: 1, img: 1,
    input: 1, link: 1, meta: 1, param: 1, source: 1, track: 1, wbr: 1
};
function __decode_entities__(text) {
    return String(text)
        .replace(/&lt;/g, '<')
        .replace(/&gt;/g, '>')
        .replace(/&quot;/g, '"')
        .replace(/&#39;/g, "'")
        .replace(/&#x27;/g, "'")
        .replace(/&amp;/g, '&');
}
function __append_parsed_node__(parent, node) {
    node._parent = parent;
    parent._children.push(node);
}
function __sync_inner_text__() {
    if (!__inner_text_dirty__) return __inner_text__;
    var body = __body__ || null;
    if (!body && typeof document !== 'undefined') body = document.body;
    if (body) {
        body._text = __inner_text_from_node__(body);
        __inner_text__ = body._text;
    }
    __inner_text_dirty__ = false;
    return __inner_text__;
}
function __inner_text_from_node__(node) {
    if (!node) return '';
    if (node.nodeType === 3) return node._text || '';
    if (node.nodeType !== 1) return '';
    var tag = node._tag;
    if (tag === 'script' || tag === 'style' || tag === 'noscript'
        || tag === 'template' || tag === 'head' || tag === 'title'
        || tag === 'meta' || tag === 'link') return '';
    if (node._children && node._children.length) {
        var out = '';
        for (var i = 0; i < node._children.length; i++) {
            out += __inner_text_from_node__(node._children[i]);
        }
        return out;
    }
    return node._text || '';
}
function __read_inner_text__() {
    return __sync_inner_text__();
}
function __append_parsed_text__(parent, text) {
    if (text === '') return;
    __append_parsed_node__(parent, __make_text_node__(__decode_entities__(text)));
}
function __parse_html_fragment__(html) {
    html = String(html);
    var root = __make_element__('#fragment', {}, '');
    var stack = [root];
    var lower = html.toLowerCase();
    var i = 0;
    while (i < html.length) {
        var lt = html.indexOf('<', i);
        if (lt < 0) {
            __append_parsed_text__(stack[stack.length - 1], html.slice(i));
            break;
        }
        if (lt > i) __append_parsed_text__(stack[stack.length - 1], html.slice(i, lt));
        if (html.substr(lt, 4) === '<!--') {
            var commentEnd = html.indexOf('-->', lt + 4);
            if (commentEnd < 0) commentEnd = html.length;
            __append_parsed_node__(
                stack[stack.length - 1],
                __make_comment_node__(html.slice(lt + 4, commentEnd))
            );
            i = commentEnd + 3;
            continue;
        }
        if (html[lt + 1] === '!' || html[lt + 1] === '?') {
            var declEnd = html.indexOf('>', lt);
            i = declEnd < 0 ? html.length : declEnd + 1;
            continue;
        }
        if (html[lt + 1] === '/') {
            var closeEnd = html.indexOf('>', lt);
            if (closeEnd < 0) break;
            var closeName = html.slice(lt + 2, closeEnd).trim().toLowerCase();
            for (var s = stack.length - 1; s > 0; s--) {
                if (stack[s]._tag === closeName) {
                    stack.length = s;
                    break;
                }
            }
            i = closeEnd + 1;
            continue;
        }

        var j = lt + 1;
        var quote = null;
        for (; j < html.length; j++) {
            var ch = html[j];
            if (quote) {
                if (ch === quote) quote = null;
                continue;
            }
            if (ch === '"' || ch === "'") {
                quote = ch;
                continue;
            }
            if (ch === '>') break;
        }
        var tagText = html.slice(lt + 1, j);
        var selfClose = /\/\s*$/.test(tagText);
        if (selfClose) tagText = tagText.replace(/\/\s*$/, '');
        var tagMatch = /^([a-zA-Z][\w:-]*)/.exec(tagText);
        if (!tagMatch) {
            i = j + 1;
            continue;
        }
        var tag = tagMatch[1].toLowerCase();
        var attrs = {};
        var attrText = tagText.slice(tagMatch[0].length);
        var attrRe = /([^\s=\/>]+)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+)))?/g;
        var attrMatch;
        while ((attrMatch = attrRe.exec(attrText))) {
            var attrName = attrMatch[1].toLowerCase();
            var attrValue = attrMatch[2] !== undefined ? attrMatch[2]
                : attrMatch[3] !== undefined ? attrMatch[3]
                : attrMatch[4] !== undefined ? attrMatch[4]
                : '';
            attrs[attrName] = __decode_entities__(attrValue);
        }

        var el = __make_element__(tag, attrs, '');
        __append_parsed_node__(stack[stack.length - 1], el);

        if (tag === 'script' || tag === 'style' || tag === 'textarea' || tag === 'title') {
            var rawClose = lower.indexOf('</' + tag, j + 1);
            if (rawClose >= 0) {
                el._text = html.slice(j + 1, rawClose);
                if (tag === 'textarea') el._value = el._text;
                var rawEnd = html.indexOf('>', rawClose);
                i = rawEnd < 0 ? html.length : rawEnd + 1;
                continue;
            }
        }
        if (!selfClose && !__VOID_TAGS__[tag]) stack.push(el);
        i = j + 1;
    }
    return root;
}
function __serialize_children__(node) {
    var out = '';
    for (var i = 0; i < node._children.length; i++) {
        var child = node._children[i];
        if (child._tag === '#text') {
            out += child._text.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
        } else if (child._tag === '#comment') {
            out += '<!--' + child._text + '-->';
        } else {
            out += '<' + child._tag;
            for (var name in child._attrs) {
                if (!Object.prototype.hasOwnProperty.call(child._attrs, name)) continue;
                out += ' ' + name + '="' + String(child._attrs[name]).replace(/"/g, '&quot;') + '"';
            }
            out += '>';
            if (!__VOID_TAGS__[child._tag]) {
                out += __serialize_children__(child) + '</' + child._tag + '>';
            }
        }
    }
    return out;
}
function __clone_node__(node, deep) {
    var clone;
    if (node._tag === '#text') {
        clone = __make_text_node__(node._text);
    } else if (node._tag === '#comment') {
        clone = __make_comment_node__(node._text);
    } else {
        clone = __make_element__(node._tag, {}, '');
        clone._attrs = {};
        for (var name in node._attrs) {
            if (Object.prototype.hasOwnProperty.call(node._attrs, name)) {
                clone._attrs[name] = node._attrs[name];
            }
        }
        if (node._tag === 'input' || node._tag === 'textarea' || node._tag === 'select') {
            clone._value = node.value;
            clone._checked = node.checked;
        }
    }
    if (deep && node._children && node._children.length) {
        for (var i = 0; i < node._children.length; i++) {
            var child = __clone_node__(node._children[i], true);
            child._parent = clone;
            clone._children.push(child);
        }
    }
    if (deep && node._tag === 'template' && node._content) {
        clone._content = __clone_node__(node._content, true);
        clone._content._parent = null;
    }
    return clone;
}

// Browser DOM accessors live on Node/Element/Text prototypes. Some libraries
// (notably Svelte 5) feature-detect with
// `Object.getOwnPropertyDescriptor(Node.prototype, 'firstChild').get`.
// NOC's mock installs accessors per node object, so mirror the same descriptor
// functions onto the prototypes. Instance accessors still shadow these, so
// behaviour is unchanged.
(function install_node_prototype_accessors() {
    var names = [
        'firstChild', 'lastChild', 'nextSibling', 'previousSibling',
        'parentNode', 'parentElement', 'ownerDocument',
        'nodeType', 'nodeName', 'tagName',
        'textContent', 'childNodes', 'children'
    ];
    function install(proto) {
        if (!proto) return;
        var sample = __make_element__('div', {}, 'sample');
        var text = __make_text_node__('x');
        text._parent = sample;
        sample._children = [text];
        for (var i = 0; i < names.length; i++) {
            var name = names[i];
            if (Object.getOwnPropertyDescriptor(proto, name)) continue;
            var descriptor = Object.getOwnPropertyDescriptor(sample, name);
            if (descriptor) {
                try { Object.defineProperty(proto, name, descriptor); } catch (e) {}
            }
        }
    }
    install(Node.prototype);
    install(Element.prototype);
    install(Text.prototype);
    install(Comment.prototype);
    install(Document.prototype);
    install(DocumentFragment.prototype);
})();

// Expose the mock element methods on HTMLElement.prototype so class-based
// custom elements can call this.setAttribute() inside their constructors.
(function install_element_methods_on_prototype() {
    var sample = __make_element__('div', {}, '');
    var names = Object.getOwnPropertyNames(sample);
    for (var i = 0; i < names.length; i++) {
        var name = names[i];
        if (name === 'constructor' || name.charAt(0) === '_') continue;
        if (Object.getOwnPropertyDescriptor(HTMLElement.prototype, name)) continue;
        var descriptor = Object.getOwnPropertyDescriptor(sample, name);
        if (!descriptor) continue;
        if (typeof descriptor.value === 'function' || descriptor.get || descriptor.set) {
            try { Object.defineProperty(HTMLElement.prototype, name, descriptor); } catch (e) {}
        }
    }
})();

var __custom_elements__ = {};
var __custom_waiters__ = {};
function __node_is_connected__(node) {
    var current = node;
    while (current) {
        if (current === document || current === __body__ || current === __document_element__) {
            return true;
        }
        current = current._parent;
    }
    return false;
}
function __call_custom__(el, name, arg1, arg2, arg3) {
    if (!el || typeof el[name] !== 'function') return;
    try {
        el[name](arg1, arg2, arg3);
    } catch (e) {
        if (typeof __console_log__ === 'function') {
            __console_log__('[custom element error] ' + name + ': ' + e
                + (e && e.stack ? '\n' + e.stack : ''));
        }
    }
}
// Runtime-inserted scripts (webpack chunk loading, third-party tags) run when
// they become connected. Parsed scripts are pre-marked in the bootstrap and are
// executed by the pipeline, so they never re-run here.
function __script_finish__(node, ok, error) {
    node._script_started = true;
    if (!ok && typeof __console_log__ === 'function') {
        __console_log__('[script load error] ' + (node.getAttribute('src') || '(inline)')
            + (error ? ': ' + error : ''));
    }
    __dispatch_event__(node, new Event(ok ? 'load' : 'error', { bubbles: false }));
}
function __maybe_execute_script__(node) {
    if (!node || node._tag !== 'script' || node._script_started) return;
    if (!__node_is_connected__(node)) return;
    node._script_started = true;
    var src = node.getAttribute('src');
    var type = String(node.getAttribute('type') || '').trim().toLowerCase();
    if (src === null || src === '') {
        var code = node.textContent;
        if (code && code.trim()) {
            try {
                (0, eval)(code);
            } catch (e) {
                __script_finish__(node, false, e && e.message ? e.message : String(e));
                return;
            }
        }
        __script_finish__(node, true);
        return;
    }
    var url = __resolve_document_url__(src);
    if (type === 'module') {
        import(url).then(function () {
            __script_finish__(node, true);
        }, function (e) {
            __script_finish__(node, false, e && e.message ? e.message : String(e));
        });
        return;
    }
    if (typeof __native_load_script__ === 'function') {
        __native_load_script__(url, function (ok, body) {
            setTimeout(function () {
                if (!ok) {
                    __script_finish__(node, false, body);
                    return;
                }
                try {
                    (0, eval)(body);
                } catch (e) {
                    __script_finish__(node, false, e && e.message ? e.message : String(e));
                    return;
                }
                __script_finish__(node, true);
            }, 0);
        });
        return;
    }
    fetch(url, { credentials: 'same-origin' }).then(function (response) {
        if (!response.ok) throw new Error('HTTP ' + response.status);
        return response.text();
    }).then(function (code) {
        try {
            (0, eval)(code);
        } catch (e) {
            __script_finish__(node, false, e && e.message ? e.message : String(e));
            return;
        }
        __script_finish__(node, true);
    }).catch(function (e) {
        __script_finish__(node, false, e && e.message ? e.message : String(e));
    });
}

function __notify_connected__(node) {
    if (!node) return;
    if (node._tag === 'script') __maybe_execute_script__(node);
    if (node._upgraded && !node._connected && __node_is_connected__(node)) {
        node._connected = true;
        __call_custom__(node, 'connectedCallback');
    }
    for (var i = 0; i < (node._children || []).length; i++) {
        __notify_connected__(node._children[i]);
    }
}
function __notify_disconnected__(node) {
    if (!node) return;
    if (node._upgraded && node._connected) {
        node._connected = false;
        __call_custom__(node, 'disconnectedCallback');
    }
    for (var i = 0; i < (node._children || []).length; i++) {
        __notify_disconnected__(node._children[i]);
    }
}
function __notify_attribute__(node, name, oldValue, newValue) {
    if (!node || !node._upgraded) return;
    var ctor = node.constructor;
    var observed = ctor && ctor.observedAttributes;
    if (!observed || observed.indexOf(String(name)) === -1) return;
    __call_custom__(node, 'attributeChangedCallback', String(name), oldValue, newValue);
}
function __upgrade_in_place__(node) {
    if (!node || node.nodeType !== 1) return;
    var ctor = __custom_elements__[node._tag];
    if (ctor && !node._upgraded) {
        try {
            Object.setPrototypeOf(node, ctor.prototype);
            node._upgraded = true;
            if (__node_is_connected__(node)) {
                node._connected = true;
                __call_custom__(node, 'connectedCallback');
            }
        } catch (e) {}
    }
    for (var i = 0; i < (node._children || []).length; i++) {
        __upgrade_in_place__(node._children[i]);
    }
}
function __upgrade_element__(el) {
    if (!el || !__custom_elements__) return el;
    var ctor = __custom_elements__[el._tag];
    if (!ctor) return el;
    try {
        var instance = Reflect.construct(ctor, []);
        var names = Object.getOwnPropertyNames(el);
        for (var i = 0; i < names.length; i++) {
            var name = names[i];
            if (name === '_attrs' || name === '_tag') continue;
            if (name.charAt(0) !== '_' && Object.prototype.hasOwnProperty.call(instance, name)) {
                continue;
            }
            var descriptor = Object.getOwnPropertyDescriptor(el, name);
            try { Object.defineProperty(instance, name, descriptor); } catch (e) {}
        }
        instance._tag = el._tag;
        instance._attrs = Object.assign({}, el._attrs, instance._attrs || {});
        instance._upgraded = true;
        instance._connected = false;
        return instance;
    } catch (e) {
        if (typeof __console_log__ === 'function') {
            __console_log__('[custom element construct error] ' + el._tag + ': ' + e);
        }
        el._upgraded = true;
        return el;
    }
}
var customElements = {
    define: function (name, ctor) {
        name = String(name);
        if (!/^[a-z][a-z0-9._-]*-[a-z0-9._-]*$/.test(name)) {
            var error = new Error('customElements.define: invalid name');
            error.name = 'SyntaxError';
            throw error;
        }
        if (__custom_elements__[name]) {
            throw new Error('customElements.define: ' + name + ' is already defined');
        }
        __custom_elements__[name] = ctor;
        var waiters = __custom_waiters__[name] || [];
        __custom_waiters__[name] = [];
        for (var i = 0; i < waiters.length; i++) waiters[i](ctor);
        if (document && document.body) __upgrade_in_place__(document.body);
    },
    get: function (name) {
        return __custom_elements__[String(name)];
    },
    whenDefined: function (name) {
        name = String(name);
        if (__custom_elements__[name]) return Promise.resolve(__custom_elements__[name]);
        return new Promise(function (resolve) {
            if (!__custom_waiters__[name]) __custom_waiters__[name] = [];
            __custom_waiters__[name].push(resolve);
        });
    },
    upgrade: function (root) {
        __upgrade_in_place__(root || document.body);
    }
};
function __node_arg__(value) {
    if (typeof value === 'string' || typeof value === 'number') {
        return __make_text_node__(String(value));
    }
    return value;
}

// ── MutationObserver ────────────────────────────────────────────────────────
// Scope: childList, attributes, and characterData for direct targets plus a
// basic `subtree` ancestor walk. Delivery is a Promise microtask, reusing the
// same queue that fetch/promise continuations already use.
var __mutation_observers__ = [];
var __mutation_microtask_scheduled__ = false;
// Monotonic counter bumped on every tree/style mutation, even when no
// MutationObserver is registered. The interactive driver uses it to decide
// whether a background change needs a fresh snapshot.
var __dom_version__ = 0;

function MutationRecord(type, target, addedNodes, removedNodes, attributeName, oldValue, previousSibling, nextSibling) {
    this.type = type;
    this.target = target;
    this.addedNodes = addedNodes || [];
    this.removedNodes = removedNodes || [];
    this.previousSibling = previousSibling || null;
    this.nextSibling = nextSibling || null;
    this.attributeName = attributeName || null;
    this.attributeNamespace = null;
    this.oldValue = oldValue === undefined ? null : oldValue;
}
MutationRecord.prototype.constructor = MutationRecord;

function __mo_normalize_options__(options) {
    options = options || {};
    var o = {
        childList: !!options.childList,
        attributes: options.attributes,
        characterData: options.characterData,
        subtree: !!options.subtree,
        attributeOldValue: !!options.attributeOldValue,
        characterDataOldValue: !!options.characterDataOldValue,
        attributeFilter: null
    };
    if (options.attributeFilter !== undefined && options.attributeFilter !== null) {
        o.attributeFilter = Array.prototype.map.call(options.attributeFilter, String);
    }
    if (o.attributes === undefined) {
        o.attributes = !!(o.attributeOldValue || o.attributeFilter);
    } else {
        o.attributes = !!o.attributes;
    }
    if (o.characterData === undefined) {
        o.characterData = !!o.characterDataOldValue;
    } else {
        o.characterData = !!o.characterData;
    }
    if (!o.childList && !o.attributes && !o.characterData) {
        throw new TypeError('MutationObserver.observe: at least one of childList, attributes, or characterData must be true');
    }
    return o;
}

function __mo_has_ancestor__(node, ancestor) {
    if (ancestor === document) {
        // Document observation should match nodes actually attached to the
        // document tree, not detached fragments.
        var root = node;
        while (root && root._parent) root = root._parent;
        return node === document || root === document.documentElement || root === document.body;
    }
    var p = node ? node._parent : null;
    while (p) {
        if (p === ancestor) return true;
        p = p._parent;
    }
    return false;
}

function __mo_entry_matches__(entry, target, type, attributeName) {
    if (target !== entry.target && !(entry.options.subtree && __mo_has_ancestor__(target, entry.target))) {
        return false;
    }
    if (type === 'childList') return entry.options.childList;
    if (type === 'characterData') return entry.options.characterData;
    if (type === 'attributes') {
        if (!entry.options.attributes) return false;
        if (entry.options.attributeFilter && entry.options.attributeFilter.indexOf(attributeName) === -1) return false;
        return true;
    }
    return false;
}

function __mo_schedule__() {
    if (__mutation_microtask_scheduled__) return;
    __mutation_microtask_scheduled__ = true;
    Promise.resolve().then(function () {
        __mutation_microtask_scheduled__ = false;
        var observers = __mutation_observers__.slice();
        for (var i = 0; i < observers.length; i++) observers[i]._deliver();
    });
}

function __mo_queue__(target, type, attributeName, oldValue, addedNodes, removedNodes) {
    __dom_version__++;
    __inner_text_dirty__ = true;
    if (!__mutation_observers__.length) return;
    var prev = null;
    var next = null;
    if (type === 'childList' && target && target._children) {
        var first = (addedNodes && addedNodes.length)
            ? addedNodes[0]
            : ((removedNodes && removedNodes.length) ? removedNodes[0] : null);
        if (first) {
            var idx = target._children.indexOf(first);
            if (idx > 0) prev = target._children[idx - 1];
            if (idx >= 0 && idx + 1 < target._children.length) next = target._children[idx + 1];
        }
    }
    var queued = false;
    for (var i = 0; i < __mutation_observers__.length; i++) {
        var obs = __mutation_observers__[i];
        for (var j = 0; j < obs._targets.length; j++) {
            var entry = obs._targets[j];
            if (!__mo_entry_matches__(entry, target, type, attributeName)) continue;
            var useOld = type === 'attributes'
                ? entry.options.attributeOldValue
                : (type === 'characterData' ? entry.options.characterDataOldValue : false);
            obs._records.push(new MutationRecord(
                type,
                target,
                addedNodes ? addedNodes.slice() : [],
                removedNodes ? removedNodes.slice() : [],
                attributeName || null,
                useOld ? oldValue : null,
                prev,
                next
            ));
            queued = true;
        }
    }
    if (queued) __mo_schedule__();
}

function MutationObserver(callback) {
    if (!(this instanceof MutationObserver)) return new MutationObserver(callback);
    if (typeof callback !== 'function') throw new TypeError('MutationObserver callback must be a function');
    this._callback = callback;
    this._targets = [];
    this._records = [];
}
MutationObserver.prototype.observe = function (target, options) {
    if (!target || typeof target !== 'object' || target.nodeType === undefined) {
        throw new TypeError('MutationObserver.observe target must be a Node');
    }
    var normalized = __mo_normalize_options__(options);
    var replaced = false;
    for (var i = 0; i < this._targets.length; i++) {
        if (this._targets[i].target === target) {
            this._targets[i].options = normalized;
            replaced = true;
            break;
        }
    }
    if (!replaced) this._targets.push({ target: target, options: normalized });
    if (__mutation_observers__.indexOf(this) === -1) __mutation_observers__.push(this);
};
MutationObserver.prototype.disconnect = function () {
    this._targets = [];
    this._records = [];
    var idx = __mutation_observers__.indexOf(this);
    if (idx >= 0) __mutation_observers__.splice(idx, 1);
};
MutationObserver.prototype.takeRecords = function () {
    var records = this._records;
    this._records = [];
    return records;
};
MutationObserver.prototype._deliver = function () {
    if (!this._records.length) return;
    var records = this._records;
    this._records = [];
    try {
        this._callback.call(this, records, this);
    } catch (e) {
        if (typeof __console_log__ === 'function') {
            __console_log__('[mutation observer error] ' + e + '\n' + (e && e.stack ? e.stack : ''));
        }
    }
};

// ── IntersectionObserver / ResizeObserver (viewport is the whole layout) ─────
function __observer_entry__(target, ratio) {
    var rect = {
        x: 0, y: 0, top: 0, left: 0, right: 1200, bottom: 800,
        width: 1200, height: 800, toJSON: function () { return this; }
    };
    return {
        target: target,
        isIntersecting: ratio > 0,
        intersectionRatio: ratio,
        boundingClientRect: rect,
        intersectionRect: rect,
        rootBounds: rect,
        contentRect: rect,
        time: (typeof performance !== 'undefined' && performance.now) ? performance.now() : 0
    };
}

function IntersectionObserver(callback, options) {
    if (!(this instanceof IntersectionObserver)) return new IntersectionObserver(callback, options);
    if (typeof callback !== 'function') throw new TypeError('IntersectionObserver callback must be a function');
    this._callback = callback;
    this._options = options || {};
    this._targets = [];
    this._scheduled = false;
}
IntersectionObserver.prototype.observe = function (target) {
    if (!target) return;
    if (this._targets.indexOf(target) === -1) this._targets.push(target);
    this._schedule();
};
IntersectionObserver.prototype.unobserve = function (target) {
    var idx = this._targets.indexOf(target);
    if (idx !== -1) this._targets.splice(idx, 1);
};
IntersectionObserver.prototype.disconnect = function () { this._targets = []; };
IntersectionObserver.prototype.takeRecords = function () { return []; };
IntersectionObserver.prototype._schedule = function () {
    if (this._scheduled) return;
    this._scheduled = true;
    var self = this;
    setTimeout(function () {
        self._scheduled = false;
        if (!self._targets.length) return;
        var entries = [];
        for (var i = 0; i < self._targets.length; i++) {
            entries.push(__observer_entry__(self._targets[i], 1));
        }
        try { self._callback.call(self, entries, self); } catch (e) {
            if (typeof __console_log__ === 'function') __console_log__('[intersection observer error] ' + e);
        }
    }, 0);
};

function ResizeObserver(callback) {
    if (!(this instanceof ResizeObserver)) return new ResizeObserver(callback);
    if (typeof callback !== 'function') throw new TypeError('ResizeObserver callback must be a function');
    this._callback = callback;
    this._targets = [];
    this._scheduled = false;
}
ResizeObserver.prototype.observe = function (target) {
    if (!target) return;
    if (this._targets.indexOf(target) === -1) this._targets.push(target);
    this._schedule();
};
ResizeObserver.prototype.unobserve = function (target) {
    var idx = this._targets.indexOf(target);
    if (idx !== -1) this._targets.splice(idx, 1);
};
ResizeObserver.prototype.disconnect = function () { this._targets = []; };
ResizeObserver.prototype._schedule = function () {
    if (this._scheduled) return;
    this._scheduled = true;
    var self = this;
    setTimeout(function () {
        self._scheduled = false;
        if (!self._targets.length) return;
        var entries = [];
        for (var i = 0; i < self._targets.length; i++) {
            entries.push(__observer_entry__(self._targets[i], 1));
        }
        try { self._callback.call(self, entries, self); } catch (e) {
            if (typeof __console_log__ === 'function') __console_log__('[resize observer error] ' + e);
        }
    }, 0);
};

// ── DOMParser ───────────────────────────────────────────────────────────────
function __make_parsed_document__(markup) {
    var fragment = __parse_html_fragment__(String(markup));
    var doc = __make_element__('html', {}, '');
    Object.setPrototypeOf(doc, HTMLDocument.prototype);
    doc._tag = '#document';
    doc._children = [];
    doc._parent = null;
    Object.defineProperty(doc, 'nodeType', { configurable: true, value: 9 });
    Object.defineProperty(doc, 'nodeName', { configurable: true, value: '#document' });
    var root = null;
    var children = fragment._children.slice();
    for (var i = 0; i < children.length; i++) {
        if (children[i] && children[i]._tag === 'html') { root = children[i]; break; }
    }
    if (!root) {
        root = __make_element__('html', {}, '');
        for (var j = 0; j < children.length; j++) {
            children[j]._parent = root;
            root._children.push(children[j]);
        }
    }
    root._parent = doc;
    doc._children.push(root);
    var head = null;
    var body = null;
    for (var k = 0; k < root._children.length; k++) {
        if (root._children[k]._tag === 'head') head = root._children[k];
        if (root._children[k]._tag === 'body') body = root._children[k];
    }
    if (!head) { head = __make_element__('head', {}, ''); head._parent = root; root._children.unshift(head); }
    if (!body) { body = __make_element__('body', {}, ''); body._parent = root; root._children.push(body); }
    Object.defineProperties(doc, {
        documentElement: { configurable: true, value: root },
        head: { configurable: true, value: head },
        body: { configurable: true, value: body },
        URL: { configurable: true, value: __location_state__.href },
        baseURI: { configurable: true, get: function () { return __document_base_url__(); } },
        querySelector: { configurable: true, value: function (sel) { return __query_selector__(doc, sel); } },
        querySelectorAll: { configurable: true, value: function (sel) { return __query_selector_all__(doc, sel); } },
        getElementById: { configurable: true, value: function (id) {
            id = String(id);
            function find(node) {
                if (!node) return null;
                if (node._tag && node._tag !== '#text' && node._tag !== '#comment'
                    && node.getAttribute && node.getAttribute('id') === id) return node;
                for (var i = 0; i < (node._children || []).length; i++) {
                    var found = find(node._children[i]);
                    if (found) return found;
                }
                return null;
            }
            return find(doc);
        } },
        createElement: { configurable: true, value: function (tag) { return __make_element__(tag, {}, ''); } },
        createTextNode: { configurable: true, value: function (text) { return __make_text_node__(text); } }
    });
    return doc;
}
function DOMParser() {
    if (!(this instanceof DOMParser)) return new DOMParser();
}
DOMParser.prototype.parseFromString = function (markup, _type) {
    return __make_parsed_document__(markup);
};

// ── Dedicated Web Workers (classic scripts, JSON messages) ──────────────────
var __workers__ = {};
function Worker(url, options) {
    if (!(this instanceof Worker)) return new Worker(url, options);
    this.onmessage = null;
    this.onerror = null;
    this.onclose = null;
    this._listeners = {};
    this._closed = false;
    this._id = __native_worker_create__(
        __resolve_document_url__(String(url)),
        !!(options && options.type === 'module')
    );
    __workers__[this._id] = this;
}
Worker.prototype.postMessage = function (value) {
    if (this._closed) return;
    var json;
    try { json = JSON.stringify(value); }
    catch (e) { throw new Error('DataCloneError: ' + e); }
    if (json === undefined) throw new Error('DataCloneError: value is not cloneable');
    __native_worker_post__(this._id, json);
};
Worker.prototype.terminate = function () {
    if (this._closed) return;
    this._closed = true;
    __native_worker_terminate__(this._id);
    delete __workers__[this._id];
};
Worker.prototype.addEventListener = function (type, fn, options) {
    __add_listener__(this, type, fn, options);
};
Worker.prototype.removeEventListener = function (type, fn, options) {
    __remove_listener__(this, type, fn, options);
};
function __noc_worker_deliver__(id, json) {
    var worker = __workers__[id];
    if (!worker) return;
    var data;
    try { data = JSON.parse(json); } catch (e) { data = json; }
    var event = { type: 'message', data: data, target: worker, currentTarget: worker };
    __call_listeners__(worker, event, 'target');
    if (typeof worker.onmessage === 'function') {
        try { worker.onmessage.call(worker, event); }
        catch (e) { if (typeof __console_log__ === 'function') __console_log__('[worker message error] ' + e); }
    }
}
function __noc_worker_error__(id, message) {
    var worker = __workers__[id];
    if (!worker) return;
    var event = {
        type: 'error', message: String(message), target: worker,
        currentTarget: worker, preventDefault: function () {}
    };
    __call_listeners__(worker, event, 'target');
    if (typeof worker.onerror === 'function') {
        try { worker.onerror.call(worker, event); }
        catch (e) { if (typeof __console_log__ === 'function') __console_log__('[worker error handler] ' + e); }
    }
}
function __noc_worker_closed__(id) {
    var worker = __workers__[id];
    if (!worker) return;
    worker._closed = true;
    var event = { type: 'close', target: worker, currentTarget: worker };
    __call_listeners__(worker, event, 'target');
    if (typeof worker.onclose === 'function') {
        try { worker.onclose.call(worker, event); } catch (e) {}
    }
}

function __get_element_by_id__(id) {
    id = String(id);
    for (var i = 0; i < __created_elements__.length; i++) {
        if (__created_elements__[i].getAttribute('id') === id) return __created_elements__[i];
    }
    return null;
}

function __element_matches__(el, selector) {
    return __selector_matches__(el, selector);
}

function __query_selector_all__(root, selector) {
    var out = [];
    var parts = __split_selector_list__(selector);
    var scoped = !!root && root !== document && (root.nodeType === 1 || root.nodeType === 11);
    function visit(node) {
        if (!node || !node._children) return;
        for (var i = 0; i < node._children.length; i++) {
            var child = node._children[i];
            if (!child || child.nodeType !== 1) continue;
            if (__element_matches__(child, selector) && out.indexOf(child) === -1) out.push(child);
            visit(child);
        }
    }
    if (scoped) {
        visit(root);
        return out;
    }
    for (var p = 0; p < parts.length; p++) {
        var sel = parts[p].trim();
        if (!sel) continue;
        if (sel.charAt(0) === '#') {
            var found = __get_element_by_id__(sel.slice(1));
            if (found && out.indexOf(found) === -1) out.push(found);
            continue;
        }
        for (var i = 0; i < __created_elements__.length; i++) {
            var el = __created_elements__[i];
            if (__element_matches__(el, sel) && out.indexOf(el) === -1) out.push(el);
        }
    }
    return out;
}
function __query_selector__(root, selector) {
    var all = __query_selector_all__(root, selector);
    return all.length ? all[0] : null;
}

// ── Hydrate the registry from the server-parsed HTML ─────────────────────────
// Two passes: create every node first, then wire parent/child links so
// previousSibling/nextSibling/firstChild see the real document tree.
var __parsed_nodes__ = __NODE_RECORDS__;
var __nodes__ = [];
for (var __pi = 0; __pi < __parsed_nodes__.length; __pi++) {
    var __rec = __parsed_nodes__[__pi];
    var __pnode;
    if (__rec.kind === 'text') __pnode = __make_text_node__(__rec.data);
    else if (__rec.kind === 'comment') __pnode = __make_comment_node__(__rec.data);
    else __pnode = __make_element__(__rec.tag, __rec.attrs, '');
    __pnode._children = [];
    __pnode._parent = null;
    if (__rec.id && !__pnode.getAttribute('id')) __pnode.setAttribute('id', __rec.id);
    __nodes__.push(__pnode);
    __created_elements__.push(__pnode);
    if (__pnode._tag === 'body' && !__body__) __body__ = __pnode;
    if (__pnode._tag === 'html' && !__document_element__) __document_element__ = __pnode;
    if (__pnode._tag === 'head' && !__head__) __head__ = __pnode;
}
for (var __pi = 0; __pi < __parsed_nodes__.length; __pi++) {
    var __rec = __parsed_nodes__[__pi];
    var __pnode = __nodes__[__pi];
    if (__rec.parent !== null && __rec.parent !== undefined) __pnode._parent = __nodes__[__rec.parent];
    for (var __ci = 0; __ci < __rec.children.length; __ci++) {
        __pnode._children.push(__nodes__[__rec.children[__ci]]);
    }
}
// Parsed <template> children live in `template.content`, not in the tree.
for (var __ti = 0; __ti < __nodes__.length; __ti++) {
    var __tpl = __nodes__[__ti];
    if (__tpl._tag === 'template') {
        var __tpl_content = __tpl.content;
        for (var __tj = 0; __tj < __tpl._children.length; __tj++) {
            __tpl._children[__tj]._parent = __tpl_content;
            __tpl_content._children.push(__tpl._children[__tj]);
        }
        __tpl._children = [];
    }
}
if (!__body__) {
    __body__ = __make_element__('body', {}, '');
    __created_elements__.push(__body__);
}
__body__._text = __inner_text__;
if (!__document_element__) __document_element__ = __body__;
if (!__head__) __head__ = __make_element__('head', {}, '');

// ── document.currentScript tracking ─────────────────────────────────────────
var __script_elements__ = [];
for (var __si = 0; __si < __nodes__.length; __si++) {
    if (__nodes__[__si]._tag === 'script') {
        __nodes__[__si]._script_started = true;
        __script_elements__.push(__nodes__[__si]);
    }
}
var __current_script_element__ = null;
var __script_cursor__ = 0;

function __enter_script__(src, body) {
    __current_script_element__ = null;
    var total = __script_elements__.length;
    if (!total) return null;
    var srcText = (src === null || src === undefined) ? null : String(src);
    var bodyText = (body === null || body === undefined) ? null : String(body);
    for (var offset = 0; offset < total; offset++) {
        var idx = (__script_cursor__ + offset) % total;
        var el = __script_elements__[idx];
        if (el._script_used) continue;
        var elSrc = el.getAttribute('src');
        var matches = false;
        if (srcText !== null) {
            matches = elSrc !== null && (
                elSrc === srcText ||
                (elSrc.length <= srcText.length && srcText.slice(srcText.length - elSrc.length) === elSrc)
            );
        } else if (bodyText !== null) {
            matches = String(el.textContent).trim() === bodyText.trim();
        }
        if (matches) {
            el._script_used = true;
            __current_script_element__ = el;
            __script_cursor__ = idx + 1;
            return el;
        }
    }
    return null;
}
function __clear_current_script__() { __current_script_element__ = null; }

// ── Cookies (shared HTTP jar when a real origin exists) ─────────────────────
var __cookies__ = {};
function __cookie_get__() {
    if (typeof __native_cookie_get__ === 'function') {
        try { return String(__native_cookie_get__()); } catch (e) {}
    }
    var now = Date.now();
    var parts = [];
    for (var name in __cookies__) {
        if (!Object.prototype.hasOwnProperty.call(__cookies__, name)) continue;
        var c = __cookies__[name];
        if (c.expiresAt !== null && c.expiresAt <= now) {
            delete __cookies__[name];
            continue;
        }
        parts.push(name + '=' + c.value);
    }
    return parts.join('; ');
}
function __cookie_set__(str) {
    if (typeof __native_cookie_set__ === 'function') {
        __native_cookie_set__(String(str));
    }
    var parts = String(str).split(';');
    var first = parts.shift() || '';
    var eq = first.indexOf('=');
    if (eq < 0) return;
    var name = first.slice(0, eq).trim();
    var value = first.slice(eq + 1).trim();
    if (!name) return;

    var expiresAt = null;
    var maxAge = null;
    for (var i = 0; i < parts.length; i++) {
        var attr = parts[i].trim();
        var aeq = attr.indexOf('=');
        if (aeq < 0) continue;
        var key = attr.slice(0, aeq).trim().toLowerCase();
        var val = attr.slice(aeq + 1).trim();
        if (key === 'max-age') {
            var seconds = Number(val);
            if (!isNaN(seconds)) maxAge = seconds;
        } else if (key === 'expires') {
            var when = Date.parse(val);
            if (!isNaN(when)) expiresAt = when;
        }
    }
    if (maxAge !== null) {
        expiresAt = maxAge <= 0 ? 0 : Date.now() + maxAge * 1000;
    }
    if (expiresAt !== null && expiresAt <= Date.now()) {
        delete __cookies__[name];
        return;
    }
    __cookies__[name] = { value: value, expiresAt: expiresAt };
}

// ── Events (bubble phase only; capture is ignored) ──────────────────────────
function Event(type, options) {
    options = options || {};
    this.type = String(type);
    this.bubbles = !!options.bubbles;
    this.cancelable = !!options.cancelable;
    this.composed = !!options.composed;
    this.defaultPrevented = false;
    this.target = null;
    this.currentTarget = null;
    this.eventPhase = 0;
    this._stop = false;
    this._stopImmediate = false;
}
Object.defineProperty(Event.prototype, 'cancelBubble', {
    configurable: true,
    get: function () { return this._stop; },
    set: function (value) { if (value) this._stop = true; }
});
Object.defineProperty(Event.prototype, 'returnValue', {
    configurable: true,
    get: function () { return !this.defaultPrevented; },
    set: function (value) { if (!value) this.preventDefault(); }
});
Event.prototype.preventDefault = function () {
    if (this.cancelable) this.defaultPrevented = true;
};
Event.prototype.stopPropagation = function () { this._stop = true; };
Event.prototype.stopImmediatePropagation = function () {
    this._stop = true;
    this._stopImmediate = true;
};
Event.prototype.composedPath = function () {
    if (this._path) return this._path.slice();
    var path = [];
    var node = this.target;
    while (node) {
        path.push(node);
        if (node === document) node = window;
        else if (node === window || node === globalThis) node = null;
        else node = node._parent || (node === __document_element__ ? document : null);
    }
    return path;
};

EventTarget.prototype.addEventListener = function (type, fn, options) {
    __add_listener__(this, type, fn, options);
};
EventTarget.prototype.removeEventListener = function (type, fn) {
    __remove_listener__(this, type, fn);
};
EventTarget.prototype.dispatchEvent = function (event) {
    return __dispatch_event__(this, event);
};

function CustomEvent(type, options) {
    Event.call(this, type, options);
    this.detail = options && options.detail;
}
CustomEvent.prototype = Object.create(Event.prototype);
CustomEvent.prototype.constructor = CustomEvent;

function MouseEvent(type, options) {
    Event.call(this, type, options);
    options = options || {};
    this.clientX = options.clientX || 0;
    this.clientY = options.clientY || 0;
    this.button = options.button || 0;
}
MouseEvent.prototype = Object.create(Event.prototype);
MouseEvent.prototype.constructor = MouseEvent;

function KeyboardEvent(type, options) {
    Event.call(this, type, options);
    options = options || {};
    this.key = options.key === undefined ? '' : String(options.key);
    this.code = options.code === undefined ? this.key : String(options.code);
    this.keyCode = options.keyCode === undefined ? 0 : Number(options.keyCode);
    this.which = options.which === undefined ? this.keyCode : Number(options.which);
    this.altKey = !!options.altKey;
    this.ctrlKey = !!options.ctrlKey;
    this.metaKey = !!options.metaKey;
    this.shiftKey = !!options.shiftKey;
    this.repeat = !!options.repeat;
}
KeyboardEvent.prototype = Object.create(Event.prototype);
KeyboardEvent.prototype.constructor = KeyboardEvent;

function MessageEvent(type, options) {
    Event.call(this, type, options);
    options = options || {};
    this.data = options.data === undefined ? null : options.data;
    this.origin = options.origin === undefined ? '' : String(options.origin);
    this.lastEventId = options.lastEventId === undefined ? '' : String(options.lastEventId);
    this.source = options.source === undefined ? null : options.source;
    this.ports = options.ports || [];
}
MessageEvent.prototype = Object.create(Event.prototype);
MessageEvent.prototype.constructor = MessageEvent;
MessageEvent.prototype.initMessageEvent = function (type, bubbles, cancelable, data, origin, lastEventId, source, ports) {
    this.type = String(type);
    this.bubbles = !!bubbles;
    this.cancelable = !!cancelable;
    this.data = data === undefined ? null : data;
    this.origin = origin === undefined ? '' : String(origin);
    this.lastEventId = lastEventId === undefined ? '' : String(lastEventId);
    this.source = source === undefined ? null : source;
    this.ports = ports || [];
};

function ErrorEvent(type, options) {
    Event.call(this, type, options);
    options = options || {};
    this.message = options.message === undefined ? '' : String(options.message);
    this.filename = options.filename === undefined ? '' : String(options.filename);
    this.lineno = options.lineno === undefined ? 0 : Number(options.lineno);
    this.colno = options.colno === undefined ? 0 : Number(options.colno);
    this.error = options.error === undefined ? null : options.error;
}
ErrorEvent.prototype = Object.create(Event.prototype);
ErrorEvent.prototype.constructor = ErrorEvent;

function PromiseRejectionEvent(type, options) {
    Event.call(this, type, options);
    options = options || {};
    this.promise = options.promise === undefined ? null : options.promise;
    this.reason = options.reason;
}
PromiseRejectionEvent.prototype = Object.create(Event.prototype);
PromiseRejectionEvent.prototype.constructor = PromiseRejectionEvent;

function __listener_list__(target, type) {
    if (target === document) {
        if (!__document_listeners__[type]) __document_listeners__[type] = [];
        return __document_listeners__[type];
    }
    if (target === window || target === globalThis) {
        if (!__event_listeners__[type]) __event_listeners__[type] = [];
        return __event_listeners__[type];
    }
    if (!target._listeners) target._listeners = {};
    if (!target._listeners[type]) target._listeners[type] = [];
    return target._listeners[type];
}

function __add_listener__(target, type, fn, options) {
    if (!fn) return;
    type = String(type);
    var list = __listener_list__(target, type);
    var capture = options === true || !!(options && options.capture);
    for (var i = 0; i < list.length; i++) {
        if (list[i].fn === fn && list[i].capture === capture) return;
    }
    list.push({
        fn: fn,
        once: !!(options && options.once),
        capture: capture,
        passive: !!(options && options.passive)
    });
}

function __remove_listener__(target, type, fn, options) {
    type = String(type);
    var list = __listener_list__(target, type);
    var capture = options === true || !!(options && options.capture);
    for (var i = list.length - 1; i >= 0; i--) {
        if (list[i].fn === fn && list[i].capture === capture) list.splice(i, 1);
    }
}

function __call_listeners__(target, event, phase) {
    var list = __listener_list__(target, event.type).slice();
    for (var i = 0; i < list.length; i++) {
        var entry = list[i];
        if (phase === 'capture' && !entry.capture) continue;
        if (phase === 'bubble' && entry.capture) continue;
        if (entry.once) __remove_listener__(target, event.type, entry.fn, entry);
        try {
            if (typeof entry.fn === 'function') entry.fn.call(target, event);
            else if (entry.fn && typeof entry.fn.handleEvent === 'function') entry.fn.handleEvent(event);
        } catch (e) {
            if (typeof __console_log__ === 'function') __console_log__('[listener error] ' + e + '\n' + (e && e.stack ? e.stack : ''));
        }
        if (event._stopImmediate) break;
    }
}

function __dispatch_event__(target, event) {
    if (!event || !event.type) return true;
    event._stop = false;
    event._stopImmediate = false;
    if (event.target === null || event.target === undefined) event.target = target;
    var path = [];
    var node = target;
    while (node) {
        path.push(node);
        if (node === document) node = window;
        else if (node === window || node === globalThis) node = null;
        else {
            var parent = node.parentNode;
            if (parent) node = parent;
            else if (node === __document_element__) node = document;
            else node = null;
        }
    }
    event._path = path;
    // Capture phase: window -> ... -> parent. The target is handled once.
    for (var ci = path.length - 1; ci >= 1; ci--) {
        event.currentTarget = path[ci];
        event.eventPhase = ci === 0 ? 2 : 1;
        if (typeof __noc_event_trace__ !== 'undefined') {
            var __clist = __listener_list__(path[ci], event.type);
            __console_log__('[event capture] ' + event.type + ' -> ' + (path[ci]._tag || path[ci].nodeName || '?')
                + ' (' + __clist.length + ' listeners)');
        }
        __call_listeners__(path[ci], event, 'capture');
        if (event._stop) break;
    }
    if (!event._stop) {
        event.currentTarget = target;
        event.eventPhase = 2;
        if (typeof __noc_event_trace__ !== 'undefined') {
            var __tlist = __listener_list__(target, event.type);
            __console_log__('[event] ' + event.type + ' -> ' + (target._tag || target.nodeName || '?')
                + ' (' + __tlist.length + ' listeners)');
        }
        __call_listeners__(target, event, 'target');
    }
    if (!event._stop && event.bubbles) {
        for (var bi = 1; bi < path.length; bi++) {
            event.currentTarget = path[bi];
            event.eventPhase = 3;
            if (typeof __noc_event_trace__ !== 'undefined') {
                var __blist = __listener_list__(path[bi], event.type);
                __console_log__('[event bubble] ' + event.type + ' -> ' + (path[bi]._tag || path[bi].nodeName || '?')
                    + ' (' + __blist.length + ' listeners)');
            }
            __call_listeners__(path[bi], event, 'bubble');
            if (event._stop) break;
        }
    }
    event.currentTarget = null;
    event.eventPhase = 0;
    return !event.defaultPrevented;
}

function __fire_dom_content_loaded__() {
    if (__dom_content_loaded_fired__) return;
    __dom_content_loaded_fired__ = true;
    __ready_state__ = 'interactive';
    __dispatch_event__(document, new Event('DOMContentLoaded', { bubbles: true }));
}
function __fire_load__() {
    if (__load_fired__) return;
    __load_fired__ = true;
    __ready_state__ = 'complete';
    __dispatch_event__(window, new Event('load', { bubbles: false }));
}

// ── Minimal CSS: combinators, specificity, :nth-child, custom properties ────
// Deferred: full cascade/importance, media queries, pseudo-elements.
function __parse_css_declarations__(text) {
    var out = {};
    var parts = String(text).split(';');
    for (var i = 0; i < parts.length; i++) {
        var part = parts[i];
        var idx = part.indexOf(':');
        if (idx < 0) continue;
        var prop = part.slice(0, idx).trim().toLowerCase();
        if (!prop) continue;
        var val = part.slice(idx + 1).replace(/!important\s*$/i, '').trim();
        // Keep the two properties the renderer uses plus custom properties.
        if (prop === 'display' || prop === 'visibility' || prop.indexOf('--') === 0) {
            out[prop] = val;
        }
    }
    return out;
}

function __split_top_level__(text, separator) {
    var out = [];
    var buf = '';
    var depth = 0;
    var quote = null;
    text = String(text);
    for (var i = 0; i < text.length; i++) {
        var ch = text.charAt(i);
        if (quote) {
            buf += ch;
            if (ch === quote) quote = null;
            continue;
        }
        if (ch === '"' || ch === "'") {
            quote = ch;
            buf += ch;
            continue;
        }
        if (ch === '(' || ch === '[') {
            depth++;
            buf += ch;
            continue;
        }
        if (ch === ')' || ch === ']') {
            if (depth > 0) depth--;
            buf += ch;
            continue;
        }
        if (depth === 0 && ch === separator) {
            out.push(buf);
            buf = '';
            continue;
        }
        buf += ch;
    }
    out.push(buf);
    return out;
}
function __split_selector_list__(text) {
    return __split_top_level__(text, ',').map(function (part) {
        return part.trim();
    }).filter(function (part) {
        return part.length > 0;
    });
}
function __css_split_selector__(selector) {
    var text = String(selector).trim();
    var parts = [];
    var buf = '';
    var pending = ' ';
    var depth = 0;
    var quote = null;
    function flush() {
        var compound = buf.trim();
        if (!compound) return;
        parts.push({
            compound: compound,
            combinator: parts.length === 0 ? null : pending
        });
        buf = '';
        pending = ' ';
    }
    for (var i = 0; i < text.length; i++) {
        var ch = text.charAt(i);
        if (quote) {
            buf += ch;
            if (ch === quote) quote = null;
            continue;
        }
        if (ch === '"' || ch === "'") {
            quote = ch;
            buf += ch;
            continue;
        }
        if (ch === '(' || ch === '[') {
            depth++;
            buf += ch;
            continue;
        }
        if (ch === ')' || ch === ']') {
            if (depth > 0) depth--;
            buf += ch;
            continue;
        }
        if (depth === 0) {
            if (/\s/.test(ch)) {
                if (buf.trim()) flush();
                continue;
            }
            if (ch === '>' || ch === '+' || ch === '~') {
                if (buf.trim()) flush();
                pending = ch;
                continue;
            }
        }
        buf += ch;
    }
    flush();
    return parts;
}

function __attr_selector_matches__(el, text) {
    var m = String(text).trim().match(/^([\w:-]+)\s*(?:([~|^$*]?=)\s*(.*))?$/);
    if (!m) return false;
    var name = m[1];
    if (!el.hasAttribute(name)) return false;
    if (!m[2]) return true;
    var want = String(m[3]).trim().replace(/^["']|["']$/g, '');
    var val = String(el.getAttribute(name));
    var op = m[2];
    if (op === '=') return val === want;
    if (op === '^=') return want.length > 0 && val.indexOf(want) === 0;
    if (op === '$=') return want.length > 0 && val.length >= want.length && val.slice(-want.length) === want;
    if (op === '*=') return want.length > 0 && val.indexOf(want) !== -1;
    if (op === '~=') return want.length > 0 && val.split(/\s+/).indexOf(want) !== -1;
    if (op === '|=') return val === want || val.indexOf(want + '-') === 0;
    return false;
}

function __element_siblings__(el) {
    if (!el._parent || !el._parent._children) return [];
    var out = [];
    for (var i = 0; i < el._parent._children.length; i++) {
        var c = el._parent._children[i];
        if (c && c.nodeType === 1) out.push(c);
    }
    return out;
}

function __nth_matches__(index, arg) {
    if (arg === undefined || arg === null) return false;
    arg = String(arg).trim().toLowerCase();
    if (arg === 'odd') return index % 2 === 1;
    if (arg === 'even') return index % 2 === 0;
    var m = /^([+-]?\d*)n(?:([+-]\d+))?$/.exec(arg);
    if (m) {
        var a = m[1] === '' || m[1] === '+' ? 1 : (m[1] === '-' ? -1 : parseInt(m[1], 10));
        var b = m[2] ? parseInt(m[2], 10) : 0;
        if (a === 0) return index === b;
        var n = (index - b) / a;
        return n >= 0 && Math.floor(n) === n;
    }
    var num = parseInt(arg, 10);
    return !isNaN(num) && index === num;
}

function __pseudo_matches__(el, name, arg) {
    if (name === 'root') return el === document.documentElement;
    if (name === 'not') return arg !== undefined && !__selector_matches__(el, arg);
    if (name === 'is' || name === 'where') {
        if (arg === undefined) return false;
        var alternatives = __split_selector_list__(arg);
        for (var a = 0; a < alternatives.length; a++) {
            if (__selector_matches__(el, alternatives[a].trim())) return true;
        }
        return false;
    }
    if (name === 'empty') {
        for (var e = 0; e < (el._children || []).length; e++) {
            var child = el._children[e];
            if (child.nodeType === 1 || child.nodeType === 3) return false;
        }
        return true;
    }
    if (name === 'checked') return !!el.checked;
    if (name === 'disabled') return !!el.disabled;
    if (name === 'enabled') return !el.disabled;
    if (name === 'required') return el.hasAttribute('required');
    if (name === 'optional') return !el.hasAttribute('required');
    var sibs = __element_siblings__(el);
    var idx = sibs.indexOf(el);
    if (name === 'first-child') return idx === 0;
    if (name === 'last-child') return idx >= 0 && idx === sibs.length - 1;
    if (name === 'only-child') return sibs.length === 1;
    if (name === 'nth-child') return idx >= 0 && __nth_matches__(idx + 1, arg);
    if (name === 'nth-last-child') {
        return idx >= 0 && __nth_matches__(sibs.length - idx, arg);
    }
    var sameType = sibs.filter(function (node) { return node._tag === el._tag; });
    var typeIdx = sameType.indexOf(el);
    if (name === 'first-of-type') return typeIdx === 0;
    if (name === 'last-of-type') return typeIdx >= 0 && typeIdx === sameType.length - 1;
    if (name === 'only-of-type') return sameType.length === 1;
    if (name === 'nth-of-type') return typeIdx >= 0 && __nth_matches__(typeIdx + 1, arg);
    if (name === 'nth-last-of-type') {
        return typeIdx >= 0 && __nth_matches__(sameType.length - typeIdx, arg);
    }
    return false;
}

function __compound_matches__(el, compound) {
    if (!el || el.nodeType !== 1) return false;
    var rest = String(compound);
    if (!rest) return false;
    var m;
    var attrs = [];
    var attrRe = /\[([^\]]*)\]/g;
    while ((m = attrRe.exec(rest))) attrs.push(m[1]);
    rest = rest.replace(/\[[^\]]*\]/g, '');
    var pseudos = [];
    var pseudoRe = /:([\w-]+)(?:\(([^)]*)\))?/g;
    while ((m = pseudoRe.exec(rest))) pseudos.push({ name: m[1].toLowerCase(), arg: m[2] });
    rest = rest.replace(/:([\w-]+)(?:\([^)]*\))?/g, '');
    var tagMatch = rest.match(/^[a-zA-Z][\w-]*|\*/);
    if (tagMatch) {
        if (tagMatch[0] !== '*' && el._tag !== tagMatch[0].toLowerCase()) return false;
        rest = rest.slice(tagMatch[0].length);
    }
    var idRe = /#([\w-]+)/g;
    while ((m = idRe.exec(rest))) {
        if (el.getAttribute('id') !== m[1]) return false;
    }
    var clsRe = /\.([\w-]+)/g;
    while ((m = clsRe.exec(rest))) {
        if (!el.classList.contains(m[1])) return false;
    }
    for (var i = 0; i < attrs.length; i++) {
        if (!__attr_selector_matches__(el, attrs[i])) return false;
    }
    for (var j = 0; j < pseudos.length; j++) {
        if (!__pseudo_matches__(el, pseudos[j].name, pseudos[j].arg)) return false;
    }
    return true;
}

function __selector_matches__(el, selector) {
    var parts = __css_split_selector__(selector);
    if (!parts.length) return false;
    function matchAt(node, idx) {
        if (!node || node.nodeType !== 1) return false;
        if (!__compound_matches__(node, parts[idx].compound)) return false;
        if (idx === 0) return true;
        var comb = parts[idx].combinator;
        if (comb === '>') {
            return matchAt(node._parent, idx - 1);
        }
        if (comb === '+') {
            var sib = node.previousSibling;
            while (sib && sib.nodeType !== 1) sib = sib.previousSibling;
            return matchAt(sib, idx - 1);
        }
        if (comb === '~') {
            var prev = node.previousSibling;
            while (prev) {
                if (prev.nodeType === 1 && matchAt(prev, idx - 1)) return true;
                prev = prev.previousSibling;
            }
            return false;
        }
        var p = node._parent;
        while (p) {
            if (matchAt(p, idx - 1)) return true;
            p = p._parent;
        }
        return false;
    }
    return matchAt(el, parts.length - 1);
}

function __selector_specificity__(selector) {
    var a = 0, b = 0, c = 0;
    var parts = __css_split_selector__(selector);
    for (var i = 0; i < parts.length; i++) {
        var comp = parts[i].compound;
        var attrs = comp.match(/\[[^\]]*\]/g) || [];
        comp = comp.replace(/\[[^\]]*\]/g, '');
        var pseudos = comp.match(/:{1,2}[\w-]+(?:\([^)]*\))?/g) || [];
        comp = comp.replace(/:{1,2}[\w-]+(?:\([^)]*\))?/g, '');
        a += (comp.match(/#/g) || []).length;
        b += (comp.match(/\./g) || []).length + attrs.length;
        for (var j = 0; j < pseudos.length; j++) {
            if (pseudos[j].indexOf('::') !== 0) b += 1;
        }
        var tag = comp.match(/^[a-zA-Z][\w-]*/);
        if (tag) c += 1;
    }
    return a * 10000 + b * 100 + c;
}

function __css_resolve_var__(value, props, depth) {
    if (value === undefined || value === null) return '';
    var v = String(value).trim();
    if (depth > 8) return v;
    var m = /var\(\s*(--[\w-]+)\s*(?:,([^)]*))?\)/.exec(v);
    if (!m) return v;
    var replacement = Object.prototype.hasOwnProperty.call(props, m[1])
        ? props[m[1]]
        : (m[2] !== undefined ? m[2].trim() : '');
    var next = v.slice(0, m.index) + replacement + v.slice(m.index + m[0].length);
    return __css_resolve_var__(next, props, depth + 1);
}

function __css_custom_props__(el) {
    var chain = [];
    var p = el;
    while (p) {
        if (p.nodeType === 1) chain.unshift(p);
        p = p._parent;
    }
    var props = {};
    for (var ci = 0; ci < chain.length; ci++) {
        var node = chain[ci];
        var candidates = __css_candidate_rules__(el);
        for (var i = 0; i < candidates.length; i++) {
            var rule = candidates[i];
            if (!__selector_matches__(node, rule.selector)) continue;
            for (var name in rule.decls) {
                if (name.indexOf('--') === 0) props[name] = rule.decls[name];
            }
        }
        var inline = __parse_css_declarations__(node.getAttribute('style') || '');
        for (var iname in inline) {
            if (iname.indexOf('--') === 0) props[iname] = inline[iname];
        }
    }
    return props;
}

function __parse_css__(css) {
    css = String(css).replace(/\/\*[\s\S]*?\*\//g, '');
    var rules = [];
    var i = 0;
    var order = 0;
    while (i < css.length) {
        var brace = css.indexOf('{', i);
        if (brace < 0) break;
        var selectorText = css.slice(i, brace).trim();
        var depth = 1;
        var j = brace + 1;
        while (j < css.length && depth > 0) {
            var ch = css.charAt(j);
            if (ch === '{') depth++;
            else if (ch === '}') depth--;
            j++;
        }
        var body = css.slice(brace + 1, j - 1);
        i = j;
        if (!selectorText || selectorText.charAt(0) === '@') continue;
        var decls = __parse_css_declarations__(body);
        var keep = false;
        for (var prop in decls) {
            if (prop === 'display' || prop === 'visibility' || prop.indexOf('--') === 0) keep = true;
        }
        if (!keep) continue;
        var selectors = __split_selector_list__(selectorText);
        for (var s = 0; s < selectors.length; s++) {
            var sel = selectors[s].trim();
            if (!sel) continue;
            rules.push({
                selector: sel,
                decls: decls,
                specificity: __selector_specificity__(sel),
                order: order++
            });
        }
    }
    rules.sort(function (a, b) {
        return (a.specificity - b.specificity) || (a.order - b.order);
    });
    return rules;
}
var __css_rules__ = __parse_css__(__INITIAL_CSS__);
var __css_rule_index__ = (function build_css_index(rules) {
    var index = { id: {}, class: {}, tag: {}, universal: [] };
    function add(bucket, key, rule) {
        if (!index[bucket][key]) index[bucket][key] = [];
        index[bucket][key].push(rule);
    }
    for (var i = 0; i < rules.length; i++) {
        var rule = rules[i];
        var parts = __css_split_selector__(rule.selector);
        if (!parts.length) continue;
        var compound = parts[parts.length - 1].compound;
        // Do not index identifiers that only appear inside :not()/:is() args.
        var base = compound.replace(/:[\w-]+\([^)]*\)/g, '');
        var idMatch = /#([\w-]+)/.exec(base);
        var classMatches = base.match(/\.([\w-]+)/g) || [];
        var tagMatch = /^[a-zA-Z][\w-]*/.exec(base);
        var indexed = false;
        if (idMatch) {
            add('id', idMatch[1], rule);
            indexed = true;
        }
        for (var c = 0; c < classMatches.length; c++) {
            add('class', classMatches[c].slice(1), rule);
            indexed = true;
        }
        if (tagMatch) {
            add('tag', tagMatch[0].toLowerCase(), rule);
            indexed = true;
        }
        if (!indexed) index.universal.push(rule);
    }
    return index;
})(__css_rules__);

function __css_candidate_rules__(el) {
    var index = __css_rule_index__;
    if (!index) return __css_rules__;
    var out = [];
    var seen = {};
    function addAll(list) {
        if (!list) return;
        for (var i = 0; i < list.length; i++) {
            var rule = list[i];
            if (seen[rule.order]) continue;
            seen[rule.order] = true;
            out.push(rule);
        }
    }
    addAll(index.universal);
    addAll(index.tag[el._tag]);
    var id = el.getAttribute('id');
    if (id) addAll(index.id[id]);
    var classes = el.classList;
    for (var c = 0; c < classes.length; c++) {
        var className = classes.item(c);
        if (className) addAll(index.class[className]);
    }
    out.sort(function (a, b) {
        return (a.specificity - b.specificity) || (a.order - b.order);
    });
    return out;
}

function __computed_style__(el) {
    if (el._style_cache_version === __dom_version__ && el._style_cache) {
        return el._style_cache;
    }
    var props = __css_custom_props__(el);
    var display = '';
    var visibility = '';
    var candidates = __css_candidate_rules__(el);
    for (var i = 0; i < candidates.length; i++) {
        var rule = candidates[i];
        if (!__selector_matches__(el, rule.selector)) continue;
        if (rule.decls.display !== undefined) {
            display = __css_resolve_var__(rule.decls.display, props, 0);
        }
        if (rule.decls.visibility !== undefined) {
            visibility = __css_resolve_var__(rule.decls.visibility, props, 0);
        }
    }
    var inline = __parse_css_declarations__(el.getAttribute('style') || '');
    if (inline.display !== undefined) display = __css_resolve_var__(inline.display, props, 0);
    if (inline.visibility !== undefined) visibility = __css_resolve_var__(inline.visibility, props, 0);
    if (el._style_proxy) {
        if (typeof el._style_proxy.display === 'string' && el._style_proxy.display) {
            display = __css_resolve_var__(el._style_proxy.display, props, 0);
        }
        if (typeof el._style_proxy.visibility === 'string' && el._style_proxy.visibility) {
            visibility = __css_resolve_var__(el._style_proxy.visibility, props, 0);
        }
    }
    if (el.hasAttribute('hidden')) display = 'none';
    var out = {
        display: String(display || '').toLowerCase(),
        visibility: String(visibility || '').toLowerCase()
    };
    el._style_cache_version = __dom_version__;
    el._style_cache = out;
    return out;
}

var __BLOCK_TAGS__ = {
    body: 1, div: 1, p: 1, section: 1, article: 1, header: 1, footer: 1,
    main: 1, nav: 1, aside: 1, ul: 1, ol: 1, li: 1, h1: 1, h2: 1, h3: 1,
    h4: 1, h5: 1, h6: 1, form: 1, fieldset: 1, table: 1, thead: 1, tbody: 1,
    tfoot: 1, tr: 1, td: 1, th: 1, blockquote: 1, pre: 1, figure: 1,
    figcaption: 1, address: 1, hr: 1, dl: 1, dt: 1, dd: 1, details: 1,
    summary: 1, dialog: 1
};
function __render_visible_text__() {
    var out = '';
    function block_break() {
        if (!out) return;
        if (out.slice(-2) === '\n\n') return;
        out += out.charAt(out.length - 1) === '\n' ? '\n' : '\n\n';
    }
    function cell_text(node) {
        var parts = [];
        function visit(n) {
            if (!n) return;
            if (n.nodeType === 3) {
                parts.push(n._text || '');
                return;
            }
            if (n.nodeType !== 1) return;
            var st = __computed_style__(n);
            if (st.display === 'none' || st.visibility === 'hidden') return;
            for (var i = 0; i < n._children.length; i++) visit(n._children[i]);
            if (n._tag === 'br') parts.push(' ');
        }
        visit(node);
        return parts.join('').replace(/\s+/g, ' ').trim();
    }
    function list_depth_of(node) {
        var depth = 0;
        var p = node._parent;
        while (p) {
            if (p._tag === 'ul' || p._tag === 'ol') depth++;
            p = p._parent;
        }
        return depth;
    }
    function list_marker(node) {
        // U+0001 survives whitespace normalization below; it becomes two
        // spaces per nesting level at the end of the function.
        var indent = new Array(Math.max(0, list_depth_of(node) - 1) + 1).join('\u0001');
        var parent = node._parent;
        if (parent && parent._tag === 'ol') {
            var n = 0;
            for (var i = 0; i < parent._children.length; i++) {
                var c = parent._children[i];
                if (c === node) break;
                if (c.nodeType === 1 && c._tag === 'li') n++;
            }
            return indent + (n + 1) + '. ';
        }
        return indent + '- ';
    }
    function walk(node, inheritedVisibility) {
        if (!node) return;
        if (node.nodeType === 3) {
            if (inheritedVisibility !== 'hidden') out += node._text || '';
            return;
        }
        if (node.nodeType !== 1) return;
        var tag = node._tag;
        if (tag === 'script' || tag === 'style' || tag === 'noscript' ||
            tag === 'template' || tag === 'head' || tag === 'title' ||
            tag === 'meta' || tag === 'link') return;
        var style = __computed_style__(node);
        if (style.display === 'none') return;
        var visibility = style.visibility || inheritedVisibility || 'visible';
        var isBlock = __BLOCK_TAGS__[tag] === 1;
        if (tag === 'tr') {
            block_break();
            var cells = [];
            for (var ci = 0; ci < node._children.length; ci++) {
                var cell = node._children[ci];
                if (cell.nodeType === 1 && (cell._tag === 'td' || cell._tag === 'th')) {
                    var text = cell_text(cell);
                    if (text) cells.push(text);
                }
            }
            if (cells.length) out += cells.join(' | ');
            block_break();
            return;
        }
        if (isBlock) block_break();
        if (tag === 'img') {
            var altText = (node.getAttribute('alt') || '').trim();
            out += altText ? '[image: ' + altText + ']' : '[image]';
            return;
        }
        if (tag === 'li') {
            out += list_marker(node);
        } else if (/^h[1-6]$/.test(tag)) {
            out += new Array(Number(tag.charAt(1)) + 1).join('#') + ' ';
        }
        if (node._children && node._children.length) {
            for (var i = 0; i < node._children.length; i++) walk(node._children[i], visibility);
        } else if (node._text && visibility !== 'hidden') {
            out += node._text;
        }
        if (tag === 'br' && visibility !== 'hidden') out += '\n';
        if (isBlock) block_break();
    }
    walk(document.body || document.documentElement, 'visible');
    return out
        .replace(/\u00A0/g, ' ')
        .replace(/[ \t]+/g, ' ')
        .replace(/ *\n */g, '\n')
        .replace(/\n{3,}/g, '\n\n')
        .trim()
        .replace(/\u0001/g, '  ');
}

var NodeFilter = {
    FILTER_ACCEPT: 1,
    FILTER_REJECT: 2,
    FILTER_SKIP: 3,
    SHOW_ALL: 0xFFFFFFFF,
    SHOW_ELEMENT: 0x1,
    SHOW_ATTRIBUTE: 0x2,
    SHOW_TEXT: 0x4,
    SHOW_CDATA_SECTION: 0x8,
    SHOW_ENTITY_REFERENCE: 0x10,
    SHOW_ENTITY: 0x20,
    SHOW_PROCESSING_INSTRUCTION: 0x40,
    SHOW_COMMENT: 0x80,
    SHOW_DOCUMENT: 0x100,
    SHOW_DOCUMENT_TYPE: 0x200,
    SHOW_DOCUMENT_FRAGMENT: 0x400,
    SHOW_NOTATION: 0x800
};

function __node_filter_bit__(node) {
    var t = node ? node.nodeType : 0;
    if (t === 1) return NodeFilter.SHOW_ELEMENT;
    if (t === 3) return NodeFilter.SHOW_TEXT;
    if (t === 8) return NodeFilter.SHOW_COMMENT;
    if (t === 9) return NodeFilter.SHOW_DOCUMENT;
    if (t === 10) return NodeFilter.SHOW_DOCUMENT_TYPE;
    if (t === 11) return NodeFilter.SHOW_DOCUMENT_FRAGMENT;
    return 0;
}
function __node_filter_accept__(node, whatToShow, filter) {
    if (!(whatToShow & __node_filter_bit__(node))) return NodeFilter.FILTER_SKIP;
    if (!filter) return NodeFilter.FILTER_ACCEPT;
    if (typeof filter === 'function') return filter(node);
    if (filter && typeof filter.acceptNode === 'function') return filter.acceptNode(node);
    return NodeFilter.FILTER_ACCEPT;
}
function __tree_next__(node, root) {
    if (node.firstChild) return node.firstChild;
    while (node && node !== root) {
        if (node.nextSibling) return node.nextSibling;
        node = node.parentNode;
    }
    return null;
}
function __tree_prev__(node, root) {
    if (node === root) return null;
    var prev = node.previousSibling;
    if (prev) {
        while (prev.lastChild) prev = prev.lastChild;
        return prev;
    }
    return node.parentNode;
}
function __walker_rejected__(node, root, whatToShow, filter) {
    var p = node;
    while (p && p !== root) {
        if (__node_filter_accept__(p, whatToShow, filter) === NodeFilter.FILTER_REJECT) {
            return true;
        }
        p = p.parentNode;
    }
    return false;
}
function __walker_first_child__(node, whatToShow, filter) {
    var child = node.firstChild;
    while (child) {
        var r = __node_filter_accept__(child, whatToShow, filter);
        if (r === NodeFilter.FILTER_ACCEPT) return child;
        if (r === NodeFilter.FILTER_SKIP) {
            var deeper = __walker_first_child__(child, whatToShow, filter);
            if (deeper) return deeper;
        }
        child = child.nextSibling;
    }
    return null;
}
function __walker_last_child__(node, whatToShow, filter) {
    var child = node.lastChild;
    while (child) {
        var r = __node_filter_accept__(child, whatToShow, filter);
        if (r === NodeFilter.FILTER_ACCEPT) return child;
        if (r === NodeFilter.FILTER_SKIP) {
            var deeper = __walker_last_child__(child, whatToShow, filter);
            if (deeper) return deeper;
        }
        child = child.previousSibling;
    }
    return null;
}
function __walker_next_sibling__(node, root, whatToShow, filter) {
    var current = node;
    while (current && current !== root) {
        var sib = current.nextSibling;
        while (sib) {
            var r = __node_filter_accept__(sib, whatToShow, filter);
            if (r === NodeFilter.FILTER_ACCEPT) return sib;
            if (r === NodeFilter.FILTER_SKIP) {
                var deeper = __walker_first_child__(sib, whatToShow, filter);
                if (deeper) return deeper;
            }
            sib = sib.nextSibling;
        }
        var parent = current.parentNode;
        if (!parent || parent === root) break;
        if (__node_filter_accept__(parent, whatToShow, filter) === NodeFilter.FILTER_ACCEPT) break;
        current = parent;
    }
    return null;
}
function __walker_prev_sibling__(node, root, whatToShow, filter) {
    var current = node;
    while (current && current !== root) {
        var sib = current.previousSibling;
        while (sib) {
            var r = __node_filter_accept__(sib, whatToShow, filter);
            if (r === NodeFilter.FILTER_ACCEPT) return sib;
            if (r === NodeFilter.FILTER_SKIP) {
                var deeper = __walker_last_child__(sib, whatToShow, filter);
                if (deeper) return deeper;
            }
            sib = sib.previousSibling;
        }
        var parent = current.parentNode;
        if (!parent || parent === root) break;
        if (__node_filter_accept__(parent, whatToShow, filter) === NodeFilter.FILTER_ACCEPT) break;
        current = parent;
    }
    return null;
}

function TreeWalker(root, whatToShow, filter) {
    if (!(this instanceof TreeWalker)) return new TreeWalker(root, whatToShow, filter);
    if (!root) throw new TypeError('TreeWalker root is required');
    this.root = root;
    this.whatToShow = whatToShow === undefined ? NodeFilter.SHOW_ALL : (whatToShow >>> 0);
    this.filter = filter === undefined ? null : filter;
    this.currentNode = root;
}
TreeWalker.prototype.nextNode = function () {
    var node = __tree_next__(this.currentNode, this.root);
    while (node) {
        if (!__walker_rejected__(node, this.root, this.whatToShow, this.filter)
            && __node_filter_accept__(node, this.whatToShow, this.filter) === NodeFilter.FILTER_ACCEPT) {
            this.currentNode = node;
            return node;
        }
        node = __tree_next__(node, this.root);
    }
    return null;
};
TreeWalker.prototype.previousNode = function () {
    var node = __tree_prev__(this.currentNode, this.root);
    while (node) {
        if (!__walker_rejected__(node, this.root, this.whatToShow, this.filter)
            && __node_filter_accept__(node, this.whatToShow, this.filter) === NodeFilter.FILTER_ACCEPT) {
            this.currentNode = node;
            return node;
        }
        node = __tree_prev__(node, this.root);
    }
    return null;
};
TreeWalker.prototype.parentNode = function () {
    var node = this.currentNode.parentNode;
    while (node) {
        if (__node_filter_accept__(node, this.whatToShow, this.filter) === NodeFilter.FILTER_ACCEPT) {
            this.currentNode = node;
            return node;
        }
        node = node.parentNode;
    }
    return null;
};
TreeWalker.prototype.firstChild = function () {
    var node = __walker_first_child__(this.currentNode, this.whatToShow, this.filter);
    if (node) this.currentNode = node;
    return node;
};
TreeWalker.prototype.lastChild = function () {
    var node = __walker_last_child__(this.currentNode, this.whatToShow, this.filter);
    if (node) this.currentNode = node;
    return node;
};
TreeWalker.prototype.nextSibling = function () {
    var node = __walker_next_sibling__(this.currentNode, this.root, this.whatToShow, this.filter);
    if (node) this.currentNode = node;
    return node;
};
TreeWalker.prototype.previousSibling = function () {
    var node = __walker_prev_sibling__(this.currentNode, this.root, this.whatToShow, this.filter);
    if (node) this.currentNode = node;
    return node;
};

function NodeIterator(root, whatToShow, filter) {
    if (!(this instanceof NodeIterator)) return new NodeIterator(root, whatToShow, filter);
    if (!root) throw new TypeError('NodeIterator root is required');
    this.root = root;
    this.whatToShow = whatToShow === undefined ? NodeFilter.SHOW_ALL : (whatToShow >>> 0);
    this.filter = filter === undefined ? null : filter;
    this.referenceNode = root;
    this.pointerBeforeReferenceNode = true;
}
NodeIterator.prototype.nextNode = function () {
    var node = this.pointerBeforeReferenceNode ? this.referenceNode : __tree_next__(this.referenceNode, this.root);
    while (node) {
        if (__node_filter_accept__(node, this.whatToShow, this.filter) === NodeFilter.FILTER_ACCEPT) {
            this.referenceNode = node;
            this.pointerBeforeReferenceNode = false;
            return node;
        }
        node = __tree_next__(node, this.root);
    }
    return null;
};
NodeIterator.prototype.previousNode = function () {
    var node = this.pointerBeforeReferenceNode ? __tree_prev__(this.referenceNode, this.root) : this.referenceNode;
    while (node) {
        if (__node_filter_accept__(node, this.whatToShow, this.filter) === NodeFilter.FILTER_ACCEPT) {
            this.referenceNode = node;
            this.pointerBeforeReferenceNode = true;
            return node;
        }
        node = __tree_prev__(node, this.root);
    }
    return null;
};
NodeIterator.prototype.detach = function () {};

var document = {
    nodeType: 9,
    nodeName: '#document',
    oninput: null,
    get body() { return __body__; },
    get head() { return __head__; },
    get documentElement() { return __document_element__; },
    get defaultView() { return window; },
    get readyState() { return __ready_state__; },
    get visibilityState() { return 'visible'; },
    get hidden() { return false; },
    hasFocus: function () { return true; },
    get scrollingElement() { return __document_element__ || __body__; },
    get fonts() {
        return {
            ready: Promise.resolve([]),
            status: 'loaded',
            addEventListener: function () {},
            removeEventListener: function () {},
            check: function () { return true; }
        };
    },
    get currentScript() { return __current_script_element__; },
    get activeElement() { return __active_element__ || __body__; },
    get baseURI() { return __document_base_url__(); },
    get URL() { return __location_state__.href; },
    get documentURI() { return __location_state__.href; },
    get referrer() { return ''; },
    get domain() { return __location_state__.hostname; },
    get compatMode() { return 'CSS1Compat'; },
    get characterSet() { return 'UTF-8'; },
    get charset() { return 'UTF-8'; },
    get inputEncoding() { return 'UTF-8'; },
    get contentType() { return 'text/html'; },
    get title() {
        var t = __query_selector__(null, 'title');
        return t ? t.textContent : '';
    },
    set title(v) {
        var t = __query_selector__(null, 'title');
        if (t) t.textContent = String(v);
    },
    get cookie() { return __cookie_get__(); },
    set cookie(v) { __cookie_set__(String(v)); },
    getSelection: function () { return getSelection(); },
    getElementById: function (id) { return __get_element_by_id__(id); },
    querySelector: function (sel) { return __query_selector__(null, sel); },
    querySelectorAll: function (sel) { return __query_selector_all__(null, sel); },
    getElementsByTagName: function (tag) { return __query_selector_all__(null, String(tag)); },
    getElementsByClassName: function (cls) { return __query_selector_all__(null, '.' + String(cls)); },
    createElement: function (tag) {
        var el = __make_element__(tag, {}, '');
        __created_elements__.push(el);
        return el;
    },
    createElementNS: function (_ns, tag) { return document.createElement(tag); },
    createTextNode: function (text) {
        var node = __make_text_node__(text);
        __created_elements__.push(node);
        return node;
    },
    createComment: function (text) {
        var node = __make_comment_node__(text);
        __created_elements__.push(node);
        return node;
    },
    createDocumentFragment: function () {
        var node = __make_element__('#fragment', {}, '');
        __created_elements__.push(node);
        return node;
    },
    importNode: function (node, deep) { return __clone_node__(node, !!deep); },
    createRange: function () { return new Range(); },
    createTreeWalker: function (root, whatToShow, filter) {
        return new TreeWalker(root, whatToShow, filter);
    },
    createNodeIterator: function (root, whatToShow, filter) {
        return new NodeIterator(root, whatToShow, filter);
    },
    addEventListener: function (type, fn, options) {
        __add_listener__(document, type, fn, options);
    },
    removeEventListener: function (type, fn) {
        __remove_listener__(document, type, fn);
    },
    dispatchEvent: function (event) {
        return __dispatch_event__(document, event);
    }
};

Object.setPrototypeOf(document, HTMLDocument.prototype);

var self = globalThis;
var window = globalThis;
Object.setPrototypeOf(globalThis, Window.prototype);
var innerWidth = 1200;
var innerHeight = 800;
var outerWidth = 1200;
var outerHeight = 800;
var devicePixelRatio = 1;
var scrollX = 0;
var scrollY = 0;
var pageXOffset = 0;
var pageYOffset = 0;
var screen = {
    width: 1200,
    height: 800,
    availWidth: 1200,
    availHeight: 800,
    colorDepth: 24,
    pixelDepth: 24,
    orientation: { type: 'landscape-primary', angle: 0 }
};
var visualViewport = {
    width: 1200,
    height: 800,
    offsetLeft: 0,
    offsetTop: 0,
    pageLeft: 0,
    pageTop: 0,
    scale: 1,
    addEventListener: function () {},
    removeEventListener: function () {}
};
var __location_state__ = {
    href: 'https://example.invalid/',
    protocol: 'https:',
    hostname: 'example.invalid',
    pathname: '/',
    search: '',
    hash: '',
    origin: 'https://example.invalid'
};
var __cors_enabled__ = false;
var __noc_allowed_origins__ = [];
var __noc_block_private__ = false;
function __host_is_private__(hostname) {
    var host = String(hostname || '').toLowerCase();
    if (host.charAt(0) === '[' && host.charAt(host.length - 1) === ']') {
        host = host.slice(1, -1);
    }
    if (host === 'localhost' || host === '::1' || host === '0.0.0.0') return true;
    if (/^127\./.test(host) || /^10\./.test(host) || /^192\.168\./.test(host)
        || /^169\.254\./.test(host)
        || /^172\.(1[6-9]|2[0-9]|3[01])\./.test(host)) return true;
    if (/^f[cd][0-9a-f]{2}:/.test(host) || /^fe[89ab][0-9a-f]:/.test(host)) return true;
    return false;
}
function __url_blocked_by_policy__(url) {
    var u;
    try { u = new URL(String(url)); } catch (e) { return true; }
    if (__noc_block_private__ && __host_is_private__(u.hostname)) return true;
    if (__noc_allowed_origins__.length) {
        if (__noc_allowed_origins__.indexOf('*') !== -1) return false;
        var origin = u.origin;
        if (u.protocol === 'ws:') origin = 'http://' + u.host;
        else if (u.protocol === 'wss:') origin = 'https://' + u.host;
        if (origin === location.origin) return false;
        return __noc_allowed_origins__.indexOf(origin) === -1;
    }
    return false;
}
function __apply_location_url__(value) {
    try {
        var u = new URL(String(value), __location_state__.href);
        __location_state__.href = u.href;
        __location_state__.protocol = u.protocol;
        __location_state__.hostname = u.hostname;
        __location_state__.pathname = u.pathname;
        __location_state__.search = u.search;
        __location_state__.hash = u.hash;
        __location_state__.origin = u.origin;
        return u;
    } catch (e) {
        return null;
    }
}
function __set_location_base__(href) { __cors_enabled__ = true; __apply_location_url__(href); }
function __navigate__(value) {
    var before = __location_state__.href;
    var u;
    try {
        u = new URL(String(value), before);
    } catch (e) {
        return;
    }
    if (__url_blocked_by_policy__(u.href)) {
        if (typeof __console_log__ === 'function') {
            __console_log__('[navigation blocked] policy: ' + u.href);
        }
        return;
    }
    if (u.protocol !== 'http:' && u.protocol !== 'https:') {
        // Only allow file navigation from an already-file document. This
        // blocks javascript:, data:, and remote pages reaching local files.
        if (!(u.protocol === 'file:' && __location_state__.protocol === 'file:')) {
            if (typeof __console_log__ === 'function') {
                __console_log__('[navigation blocked] unsupported scheme ' + u.protocol);
            }
            return;
        }
    }
    // Same-document fragment navigation: update history and fire hashchange,
    // but do not ask the host to reload the page.
    try {
        var oldUrl = new URL(before);
        if (oldUrl.protocol === u.protocol
            && oldUrl.host === u.host
            && oldUrl.pathname === u.pathname
            && oldUrl.search === u.search
            && before !== u.href) {
            __history_update__(__history_state__.state, '', u.href, false);
            __dispatch_event__(window, new Event('hashchange', { bubbles: false }));
            // Some history routers (React Router's hash history) listen only
            // for popstate. Fragment navigation creates a same-document history
            // entry, so mirror the traversal event too.
            var pop = new Event('popstate', { bubbles: false });
            pop.state = __history_state__.state;
            __dispatch_event__(window, pop);
            return;
        }
    } catch (e) {}
    __apply_location_url__(u.href);
    if (typeof __native_navigate__ === 'function') __native_navigate__(u.href);
    __dispatch_event__(window, new Event('navigate', { bubbles: false }));
}
var location = {
    get href() { return __location_state__.href; },
    set href(v) { __navigate__(v); },
    get protocol() { return __location_state__.protocol; },
    get hostname() { return __location_state__.hostname; },
    get pathname() { return __location_state__.pathname; },
    get search() { return __location_state__.search; },
    get hash() { return __location_state__.hash; },
    set hash(v) {
        var next = String(v);
        if (next && next.charAt(0) !== '#') next = '#' + next;
        if (!next) next = __location_state__.pathname + __location_state__.search;
        __navigate__(next);
    },
    get origin() { return __location_state__.origin; },
    assign: function (url) { __navigate__(url); },
    replace: function (url) { __navigate__(url); },
    reload: function () { __navigate__(__location_state__.href); },
    toString: function () { return __location_state__.href; }
};
var navigator = {
    userAgent: 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36 NOC/0.1',
    appName: 'Netscape',
    appCodeName: 'Mozilla',
    appVersion: '5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36',
    product: 'Gecko',
    vendor: '',
    vendorSub: '',
    language: 'en-US',
    languages: ['en-US', 'en'],
    platform: 'Win32',
    onLine: true,
    cookieEnabled: true,
    hardwareConcurrency: 4,
    deviceMemory: 8,
    maxTouchPoints: 0,
    webdriver: false,
    doNotTrack: null,
    pdfViewerEnabled: true,
    plugins: [],
    mimeTypes: [],
    userAgentData: {
        brands: [
            { brand: 'Chromium', version: '124' },
            { brand: 'Google Chrome', version: '124' },
            { brand: 'Not-A.Brand', version: '99' }
        ],
        mobile: false,
        platform: 'Windows',
        getHighEntropyValues: function () { return Promise.resolve({}); },
        toJSON: function () { return { brands: this.brands, mobile: this.mobile, platform: this.platform }; }
    },
    connection: {
        effectiveType: '4g',
        downlink: 10,
        rtt: 50,
        saveData: false,
        addEventListener: function () {},
        removeEventListener: function () {}
    },
    clipboard: {
        writeText: function () { return Promise.resolve(); },
        readText: function () { return Promise.resolve(''); }
    },
    sendBeacon: function () { return true; }
};
[
    ['self', globalThis], ['top', globalThis], ['parent', globalThis],
    ['frames', globalThis], ['name', '']
].forEach(function (entry) {
    try {
        Object.defineProperty(globalThis, entry[0], {
            configurable: true, writable: true, value: entry[1]
        });
    } catch (e) {}
});

// Some desktop-host bundles (ChatGPT's Codex build) call an optional host
// bridge method, `appInfo.getLocaleInfo()`, that the web build does not
// implement. Without it the app's error boundary renders "hit a snag". Provide
// a non-enumerable locale fallback on the prototype so the bridge sees a
// callable method without changing object key enumeration.
if (typeof Object.prototype.getLocaleInfo !== 'function') {
    try {
        Object.defineProperty(Object.prototype, 'getLocaleInfo', {
            configurable: true,
            writable: true,
            enumerable: false,
            value: function () {
                var language = (typeof navigator !== 'undefined' && navigator.language) || 'en-US';
                return { locale: language, language: language };
            }
        });
    } catch (e) {}
}
// ── Minimal Range / Selection ───────────────────────────────────────────────
// Enough for programmatic selection and getSelection().toString(). No UI.
function Range() {
    this.startContainer = null;
    this.startOffset = 0;
    this.endContainer = null;
    this.endOffset = 0;
    this.collapsed = true;
    this._selectedNode = null;
}
Range.prototype._updateCollapsed = function () {
    this.collapsed = this.startContainer === this.endContainer
        && this.startOffset === this.endOffset;
};
Range.prototype.setStart = function (node, offset) {
    this.startContainer = node;
    this.startOffset = offset || 0;
    this._selectedNode = null;
    this._updateCollapsed();
};
Range.prototype.setEnd = function (node, offset) {
    this.endContainer = node;
    this.endOffset = offset || 0;
    this._selectedNode = null;
    this._updateCollapsed();
};
Range.prototype.setStartBefore = function (node) {
    var p = node.parentNode;
    this.setStart(p, p && p._children ? p._children.indexOf(node) : 0);
};
Range.prototype.setStartAfter = function (node) {
    var p = node.parentNode;
    this.setStart(p, p && p._children ? p._children.indexOf(node) + 1 : 0);
};
Range.prototype.setEndBefore = function (node) {
    var p = node.parentNode;
    this.setEnd(p, p && p._children ? p._children.indexOf(node) : 0);
};
Range.prototype.setEndAfter = function (node) {
    var p = node.parentNode;
    this.setEnd(p, p && p._children ? p._children.indexOf(node) + 1 : 0);
};
Range.prototype.selectNode = function (node) {
    var p = node.parentNode;
    this.startContainer = p;
    this.endContainer = p;
    var idx = p && p._children ? p._children.indexOf(node) : 0;
    this.startOffset = idx;
    this.endOffset = idx + 1;
    this._selectedNode = node;
    this._updateCollapsed();
};
Range.prototype.selectNodeContents = function (node) {
    this.startContainer = node;
    this.endContainer = node;
    this.startOffset = 0;
    this.endOffset = node.childNodes ? node.childNodes.length : 0;
    this._selectedNode = node;
    this._updateCollapsed();
};
Range.prototype.collapse = function (toStart) {
    if (toStart === false) {
        this.startContainer = this.endContainer;
        this.startOffset = this.endOffset;
    } else {
        this.endContainer = this.startContainer;
        this.endOffset = this.startOffset;
    }
    this._selectedNode = null;
    this.collapsed = true;
};
Range.prototype.cloneRange = function () {
    var r = new Range();
    r.startContainer = this.startContainer;
    r.startOffset = this.startOffset;
    r.endContainer = this.endContainer;
    r.endOffset = this.endOffset;
    r.collapsed = this.collapsed;
    r._selectedNode = this._selectedNode;
    return r;
};
Range.prototype.toString = function () { return __range_string__(this); };

function __range_string__(range) {
    if (range._selectedNode) return String(range._selectedNode.textContent || '');
    var sc = range.startContainer;
    var ec = range.endContainer;
    if (!sc || !ec) return '';
    if (sc === ec) {
        if (sc.nodeType === 3) {
            return String(sc._text || '').slice(range.startOffset, range.endOffset);
        }
        if (sc.nodeType === 1 || sc.nodeType === 11) {
            var out = '';
            var kids = sc.childNodes || [];
            for (var i = range.startOffset; i < range.endOffset && i < kids.length; i++) {
                out += kids[i].textContent;
            }
            return out;
        }
        return String(sc.textContent || '');
    }
    var started = false;
    var done = false;
    var text = '';
    function visit(node) {
        if (!node || done) return;
        if (node === sc) started = true;
        if (node.nodeType === 3) {
            var value = String(node._text || '');
            var start = node === sc ? range.startOffset : 0;
            var end = node === ec ? range.endOffset : value.length;
            if (started) text += value.slice(start, end);
            if (node === ec) { done = true; return; }
        }
        if (node._children) {
            for (var i = 0; i < node._children.length; i++) visit(node._children[i]);
        }
        if (node === ec) done = true;
    }
    visit(document.documentElement || document.body);
    return text;
}

var __selection__ = {
    _range: null,
    get anchorNode() { return this._range ? this._range.startContainer : null; },
    get anchorOffset() { return this._range ? this._range.startOffset : 0; },
    get focusNode() { return this._range ? this._range.endContainer : null; },
    get focusOffset() { return this._range ? this._range.endOffset : 0; },
    get isCollapsed() { return !this._range || this._range.collapsed; },
    get rangeCount() { return this._range ? 1 : 0; },
    getRangeAt: function (i) { return i === 0 && this._range ? this._range : null; },
    removeAllRanges: function () { this._range = null; },
    addRange: function (range) { this._range = range; },
    collapse: function (node, offset) {
        var r = new Range();
        r.setStart(node, offset || 0);
        r.setEnd(node, offset || 0);
        this._range = r;
    },
    selectAllChildren: function (node) {
        var r = new Range();
        r.selectNodeContents(node);
        this._range = r;
    },
    toString: function () { return this._range ? __range_string__(this._range) : ''; }
};
function getSelection() {
    return __selection__;
}
var __history_state__ = { state: null, length: 1, entries: [], index: 0 };
function __history_ensure__() {
    var hs = __history_state__;
    if (!hs.entries.length) {
        hs.entries = [{ state: hs.state, url: __location_state__.href }];
        hs.index = 0;
        hs.length = 1;
    }
}
function __history_update__(state, title, url, replace) {
    var hs = __history_state__;
    __history_ensure__();
    hs.state = state === undefined ? null : state;
    if (url !== undefined && url !== null) __apply_location_url__(url);
    var entry = { state: hs.state, url: __location_state__.href };
    if (replace) {
        hs.entries[hs.index] = entry;
    } else {
        hs.entries = hs.entries.slice(0, hs.index + 1);
        hs.entries.push(entry);
        hs.index = hs.entries.length - 1;
    }
    hs.length = hs.entries.length;
}
function __history_go__(delta) {
    var hs = __history_state__;
    __history_ensure__();
    delta = Number(delta);
    if (!isFinite(delta)) return false;
    var target = hs.index + Math.trunc(delta);
    if (target < 0 || target >= hs.entries.length) return false;
    var oldHash = __location_state__.hash;
    hs.index = target;
    hs.state = hs.entries[target].state;
    __apply_location_url__(hs.entries[target].url);
    if (typeof __noc_event_trace__ !== 'undefined') {
        __console_log__('[history] go ' + delta + ' -> ' + __location_state__.href
            + ' idx=' + hs.index + '/' + hs.entries.length);
    }
    var event = new Event('popstate', { bubbles: false });
    event.state = hs.state;
    __dispatch_event__(window, event);
    if (oldHash !== __location_state__.hash) {
        __dispatch_event__(window, new Event('hashchange', { bubbles: false }));
    }
    return true;
}
var history = {
    get state() { return __history_state__.state; },
    get length() { return __history_state__.length; },
    pushState: function (state, title, url) { __history_update__(state, title, url, false); },
    replaceState: function (state, title, url) { __history_update__(state, title, url, true); },
    go: function (delta) { __history_go__(delta); },
    back: function () { __history_go__(-1); },
    forward: function () { __history_go__(1); }
};
var localStorage = {
    _data: {},
    getItem: function (k) {
        k = String(k);
        if (typeof __storage_get__ === 'function') {
            var value = __storage_get__(k);
            return value === undefined || value === null ? null : String(value);
        }
        return Object.prototype.hasOwnProperty.call(this._data, k) ? this._data[k] : null;
    },
    setItem: function (k, v) {
        k = String(k);
        v = String(v);
        if (typeof __storage_set__ === 'function') {
            if (__storage_set__(k, v) === false) {
                var error = new Error('localStorage quota exceeded');
                error.name = 'QuotaExceededError';
                throw error;
            }
        } else {
            this._data[k] = v;
        }
    },
    removeItem: function (k) {
        k = String(k);
        if (typeof __storage_remove__ === 'function') __storage_remove__(k);
        else delete this._data[k];
    },
    clear: function () {
        if (typeof __storage_clear__ === 'function') __storage_clear__();
        else this._data = {};
    },
    key: function (i) {
        var keys;
        if (typeof __storage_keys__ === 'function') {
            try { keys = JSON.parse(__storage_keys__()); } catch (e) { keys = []; }
        } else {
            keys = Object.keys(this._data);
        }
        i = Number(i);
        return (i >= 0 && i < keys.length && i === Math.floor(i)) ? keys[i] : null;
    },
    get length() {
        if (typeof __storage_keys__ === 'function') {
            try { return JSON.parse(__storage_keys__()).length; } catch (e) { return 0; }
        }
        return Object.keys(this._data).length;
    }
};
var sessionStorage = {
    _data: {},
    getItem: function (k) { return Object.prototype.hasOwnProperty.call(this._data, String(k)) ? this._data[String(k)] : null; },
    setItem: function (k, v) { this._data[String(k)] = String(v); },
    removeItem: function (k) { delete this._data[String(k)]; },
    clear: function () { this._data = {}; },
    key: function (i) {
        var keys = Object.keys(this._data);
        i = Number(i);
        return (i >= 0 && i < keys.length && i === Math.floor(i)) ? keys[i] : null;
    },
    get length() { return Object.keys(this._data).length; }
};

// Browser timing APIs accept a missing delay. The native bridge is strict
// about arity, so these wrappers normalise the call before it crosses the FFI.
function setTimeout(callback, delay) {
    return __native_set_timeout__(callback, delay === undefined || delay === null ? 0 : delay);
}
function setInterval(callback, delay) {
    return __native_set_interval__(callback, delay === undefined || delay === null ? 0 : delay);
}
function requestAnimationFrame(cb) { return setTimeout(cb, 16); }
function cancelAnimationFrame(id) { clearTimeout(id); }
function addEventListener(type, fn, options) {
    __add_listener__(window, type, fn, options);
}
function removeEventListener(type, fn) {
    __remove_listener__(window, type, fn);
}
function dispatchEvent(event) {
    return __dispatch_event__(window, event);
}
function __media_query_matches__(query) {
    var q = String(query || '').toLowerCase();
    var width = typeof innerWidth === 'number' ? innerWidth : 1200;
    var min = q.match(/min-width\s*:\s*(\d+(?:\.\d+)?)px/);
    if (min) return width >= parseFloat(min[1]);
    var max = q.match(/max-width\s*:\s*(\d+(?:\.\d+)?)px/);
    if (max) return width <= parseFloat(max[1]);
    if (q.indexOf('prefers-color-scheme: light') >= 0) return true;
    if (q.indexOf('prefers-color-scheme: dark') >= 0) return false;
    if (q.indexOf('prefers-reduced-motion') >= 0) return false;
    if (q.indexOf('(orientation: landscape)') >= 0) return width >= innerHeight;
    if (q.indexOf('(orientation: portrait)') >= 0) return width < innerHeight;
    return false;
}
function matchMedia(query) {
    return {
        matches: __media_query_matches__(query),
        media: String(query),
        onchange: null,
        addListener: function () {},
        removeListener: function () {},
        addEventListener: function () {},
        removeEventListener: function () {},
        dispatchEvent: function () { return true; }
    };
}
function queueMicrotask(callback) {
    Promise.resolve().then(function () { callback(); });
}
function requestIdleCallback(callback) {
    return setTimeout(function () {
        callback({ didTimeout: false, timeRemaining: function () { return 50; } });
    }, 1);
}
function cancelIdleCallback(id) { clearTimeout(id); }
function getComputedStyle(element, _pseudoElement) {
    var el = element || document.documentElement;
    var computed = typeof __computed_style__ === 'function'
        ? __computed_style__(el)
        : { display: '', visibility: '' };
    var display = computed.display;
    if (!display) {
        display = __BLOCK_TAGS__[el._tag] === 1 ? 'block' : 'inline';
        if (el._tag === 'head' || el._tag === 'script' || el._tag === 'style' || el._tag === 'title') {
            display = 'none';
        }
    }
    var visibility = computed.visibility || 'visible';
    var custom = typeof __css_custom_props__ === 'function' ? __css_custom_props__(el) : {};
    return {
        display: display,
        visibility: visibility,
        getPropertyValue: function (name) {
            name = String(name);
            if (name.indexOf('--') === 0) {
                return custom[name] === undefined ? '' : String(custom[name]);
            }
            if (name === 'display') return display;
            if (name === 'visibility') return visibility;
            return '';
        },
        getPropertyPriority: function () { return ''; },
        item: function (index) {
            var keys = Object.keys(this);
            return keys[index] || '';
        },
        get length() { return 2; }
    };
}
window.getComputedStyle = getComputedStyle;
function __crypto_error__(name, message) {
    var e = new Error(message);
    e.name = name;
    return e;
}
function __crypto_bytes__(input) {
    if (typeof input === 'string') return Array.prototype.slice.call(__encode_utf8__(input));
    var view = __to_byte_view__(input);
    if (!view) return [];
    var out = [];
    for (var i = 0; i < view.length; i++) out.push(view[i] & 0xFF);
    return out;
}
function CryptoKey(id, type, extractable, algorithm, usages) {
    if (!(this instanceof CryptoKey)) return new CryptoKey(id, type, extractable, algorithm, usages);
    this._id = id;
    this.type = type;
    this.extractable = !!extractable;
    this.algorithm = algorithm;
    this.usages = usages || [];
}
function __crypto_hash_name__(algorithm) {
    var hash = algorithm && algorithm.hash;
    if (typeof hash === 'string') return hash.toUpperCase();
    return hash && hash.name ? String(hash.name).toUpperCase() : 'SHA-256';
}
function __crypto_check_key__(key, type, usage) {
    if (!(key instanceof CryptoKey)) throw __crypto_error__('TypeError', 'key is not a CryptoKey');
    if (key.type !== type) throw __crypto_error__('InvalidAccessError', 'key type mismatch');
    if (key.usages.indexOf(usage) === -1) throw __crypto_error__('InvalidAccessError', 'key usage not allowed');
}
function __crypto_result_bytes__(raw) {
    var obj = JSON.parse(raw);
    if (obj.error) throw __crypto_error__(obj.error.name, obj.error.message);
    return new Uint8Array(obj.bytes).buffer;
}
var crypto = {
    randomUUID: function () { return '00000000-0000-4000-8000-000000000000'; },
    getRandomValues: function (a) { return a; },
    subtle: {
        generateKey: function (algorithm, extractable, usages) {
            return new Promise(function (resolve, reject) {
                try {
                    var name = algorithm && algorithm.name ? String(algorithm.name).toUpperCase() : '';
                    var curve = algorithm && algorithm.namedCurve ? String(algorithm.namedCurve).toUpperCase() : '';
                    if (name !== 'ECDSA' || curve !== 'P-256') {
                        reject(__crypto_error__('NotSupportedError', 'only ECDSA P-256 is supported'));
                        return;
                    }
                    var raw = __crypto_generate_ecdsa__(!!extractable, JSON.stringify(usages || []));
                    var obj = JSON.parse(raw);
                    if (obj.error) throw __crypto_error__(obj.error.name, obj.error.message);
                    var alg = { name: 'ECDSA', namedCurve: 'P-256' };
                    var privUsages = (usages || []).filter(function (u) { return u === 'sign'; });
                    var pubUsages = (usages || []).filter(function (u) { return u === 'verify'; });
                    resolve({
                        privateKey: new CryptoKey(obj.privateId, 'private', !!extractable, alg, privUsages),
                        publicKey: new CryptoKey(obj.publicId, 'public', !!extractable, alg, pubUsages)
                    });
                } catch (e) { reject(e); }
            });
        },
        sign: function (algorithm, key, data) {
            return new Promise(function (resolve, reject) {
                try {
                    if (__crypto_hash_name__(algorithm) !== 'SHA-256') {
                        reject(__crypto_error__('NotSupportedError', 'only SHA-256 is supported'));
                        return;
                    }
                    __crypto_check_key__(key, 'private', 'sign');
                    var raw = __crypto_sign__(key._id, JSON.stringify(__crypto_bytes__(data)));
                    resolve(__crypto_result_bytes__(raw));
                } catch (e) { reject(e); }
            });
        },
        verify: function (algorithm, key, signature, data) {
            return new Promise(function (resolve, reject) {
                try {
                    if (__crypto_hash_name__(algorithm) !== 'SHA-256') {
                        reject(__crypto_error__('NotSupportedError', 'only SHA-256 is supported'));
                        return;
                    }
                    __crypto_check_key__(key, 'public', 'verify');
                    var raw = __crypto_verify__(
                        key._id,
                        JSON.stringify(__crypto_bytes__(signature)),
                        JSON.stringify(__crypto_bytes__(data))
                    );
                    var obj = JSON.parse(raw);
                    if (obj.error) throw __crypto_error__(obj.error.name, obj.error.message);
                    resolve(!!obj.ok);
                } catch (e) { reject(e); }
            });
        },
        digest: function (algorithm, data) {
            return new Promise(function (resolve, reject) {
                try {
                    var name = typeof algorithm === 'string'
                        ? algorithm.toUpperCase()
                        : (algorithm && algorithm.name ? String(algorithm.name).toUpperCase() : '');
                    if (name !== 'SHA-256') {
                        reject(__crypto_error__('NotSupportedError', 'only SHA-256 is supported'));
                        return;
                    }
                    var raw = __crypto_digest__(JSON.stringify(__crypto_bytes__(data)));
                    resolve(__crypto_result_bytes__(raw));
                } catch (e) { reject(e); }
            });
        },
        exportKey: function (format, key) {
            return new Promise(function (resolve, reject) {
                try {
                    if (!(key instanceof CryptoKey)) {
                        reject(__crypto_error__('TypeError', 'key is not a CryptoKey'));
                        return;
                    }
                    var raw = __crypto_export__(key._id, key.extractable, String(format));
                    var obj = JSON.parse(raw);
                    if (obj.error) throw __crypto_error__(obj.error.name, obj.error.message);
                    reject(__crypto_error__('NotSupportedError', 'exportKey is not implemented'));
                } catch (e) { reject(e); }
            });
        }
    }
};

function structuredClone(value, _options) {
    var seen = [];
    function clone(v) {
        if (v === null || typeof v !== 'object') return v;
        for (var s = 0; s < seen.length; s++) {
            if (seen[s].src === v) return seen[s].dst;
        }
        var out;
        var isView = (typeof ArrayBuffer !== 'undefined' && typeof ArrayBuffer.isView === 'function' && ArrayBuffer.isView(v));
        if (v instanceof Date) {
            out = new Date(v.getTime());
        } else if (v instanceof RegExp) {
            out = new RegExp(v.source, v.flags || '');
        } else if (typeof ArrayBuffer !== 'undefined' && v instanceof ArrayBuffer) {
            out = v.slice(0);
        } else if (isView) {
            if (typeof DataView !== 'undefined' && v instanceof DataView) {
                out = new DataView(v.buffer.slice(v.byteOffset, v.byteOffset + v.byteLength));
            } else {
                out = new v.constructor(v);
            }
        } else if (Array.isArray(v)) {
            out = [];
        } else if (typeof Map !== 'undefined' && v instanceof Map) {
            out = new Map();
        } else if (typeof Set !== 'undefined' && v instanceof Set) {
            out = new Set();
        } else {
            out = Object.create(Object.getPrototypeOf(v));
        }
        seen.push({ src: v, dst: out });
        if (Array.isArray(v)) {
            for (var i = 0; i < v.length; i++) out[i] = clone(v[i]);
        } else if (typeof Map !== 'undefined' && v instanceof Map) {
            v.forEach(function (val, key) { out.set(clone(key), clone(val)); });
        } else if (typeof Set !== 'undefined' && v instanceof Set) {
            v.forEach(function (val) { out.add(clone(val)); });
        } else if (!(v instanceof Date) && !(v instanceof RegExp) && !isView &&
                   !(typeof ArrayBuffer !== 'undefined' && v instanceof ArrayBuffer)) {
            for (var key in v) {
                if (Object.prototype.hasOwnProperty.call(v, key)) out[key] = clone(v[key]);
            }
        }
        return out;
    }
    return clone(value);
}

function __abort_error__(reason) {
    if (reason !== undefined) return reason;
    var e = new Error('The operation was aborted.');
    e.name = 'AbortError';
    return e;
}

function AbortSignal() {
    if (!(this instanceof AbortSignal)) return new AbortSignal();
    this.aborted = false;
    this.reason = undefined;
    this.onabort = null;
    this._listeners = { abort: [] };
}
AbortSignal.prototype.addEventListener = function (type, fn) {
    type = String(type);
    if (!this._listeners[type]) this._listeners[type] = [];
    this._listeners[type].push(fn);
};
AbortSignal.prototype.removeEventListener = function (type, fn) {
    type = String(type);
    var list = this._listeners[type];
    if (list) this._listeners[type] = list.filter(function (f) { return f !== fn; });
};
AbortSignal.prototype.dispatchEvent = function (event) {
    var type = event && event.type;
    var list = this._listeners[type] || [];
    for (var i = 0; i < list.length; i++) list[i].call(this, event);
    return true;
};
AbortSignal.prototype.throwIfAborted = function () {
    if (this.aborted) throw this.reason;
};
AbortSignal.abort = function (reason) {
    var controller = new AbortController();
    controller.abort(reason);
    return controller.signal;
};
AbortSignal.timeout = function (ms) {
    var controller = new AbortController();
    setTimeout(function () { controller.abort(__abort_error__('TimeoutError')); }, Number(ms) || 0);
    return controller.signal;
};
AbortSignal.any = function (signals) {
    var controller = new AbortController();
    for (var i = 0; i < signals.length; i++) {
        var sig = signals[i];
        if (sig.aborted) { controller.abort(sig.reason); break; }
        (function (s) {
            s.addEventListener('abort', function () { controller.abort(s.reason); });
        })(sig);
    }
    return controller.signal;
};

function AbortController() {
    if (!(this instanceof AbortController)) return new AbortController();
    this.signal = new AbortSignal();
}
AbortController.prototype.abort = function (reason) {
    var signal = this.signal;
    if (signal.aborted) return;
    signal.aborted = true;
    signal.reason = __abort_error__(reason);
    if (typeof signal.onabort === 'function') signal.onabort.call(signal, { type: 'abort', target: signal });
    var list = signal._listeners.abort || [];
    for (var i = 0; i < list.length; i++) list[i].call(signal, { type: 'abort', target: signal });
};

function __console_format_args__(args) {
    var parts = [];
    for (var i = 0; i < args.length; i++) {
        var arg = args[i];
        if (arg && typeof arg === 'object' && typeof arg.stack === 'string') {
            var text = String(arg) + '\n' + arg.stack;
            if (arg.errors && typeof arg.errors.length === 'number') {
                for (var j = 0; j < arg.errors.length; j++) {
                    var inner = arg.errors[j];
                    text += '\n[cause ' + (j + 1) + '] ' + String(inner)
                        + (inner && inner.stack ? '\n' + inner.stack : '');
                }
            } else if (arg.cause) {
                text += '\n[cause] ' + String(arg.cause)
                    + (arg.cause.stack ? '\n' + arg.cause.stack : '');
            }
            parts.push(text);
        } else {
            try { parts.push(String(arg)); }
            catch (e) { parts.push('<unprintable>'); }
        }
    }
    return parts.join(' ');
}
var console = {
    log:   function() { __console_log__(__console_format_args__(arguments)); },
    info:  function() { __console_log__('[info] '  + __console_format_args__(arguments)); },
    debug: function() { __console_log__('[debug] ' + __console_format_args__(arguments)); },
    error: function() { __console_log__('[error] ' + __console_format_args__(arguments)); },
    warn:  function() { __console_log__('[warn] '  + __console_format_args__(arguments)); }
};

// Minimal Performance API:
//   performance.now()      -> monotonic milliseconds from the Rust `Instant` bridge
//   performance.mark(name) -> records {name, startTime} only; it deliberately has
//                             no real User Timing / navigation-timing semantics.
var performance = {
    get timeOrigin() {
        if (__perf_time_origin__ === null) {
            __perf_time_origin__ = Date.now() - performance.now();
        }
        return __perf_time_origin__;
    },
    now: function () { return __perf_now__(); },
    mark: function (name) {
        var entry = {
            name: String(name),
            entryType: 'mark',
            startTime: performance.now(),
            duration: 0
        };
        __performance_marks__.push(entry);
        return entry;
    },
    getEntriesByName: function (name) {
        return __performance_marks__.filter(function (m) { return m.name === String(name); });
    },
    clearMarks: function (name) {
        if (name === undefined) { __performance_marks__ = []; }
        else { __performance_marks__ = __performance_marks__.filter(function (m) { return m.name !== String(name); }); }
    },
    // Static zero-valued Navigation Timing. The observed caller (YouTube's
    // ytcsi) reads responseStart only for client-side instrumentation ticks, so
    // real navigation timestamps are not required for correctness.
    timing: {
        navigationStart: 0, unloadEventStart: 0, unloadEventEnd: 0,
        redirectStart: 0, redirectEnd: 0, fetchStart: 0,
        domainLookupStart: 0, domainLookupEnd: 0,
        connectStart: 0, connectEnd: 0, secureConnectionStart: 0,
        requestStart: 0, responseStart: 0, responseEnd: 0,
        domLoading: 0, domInteractive: 0,
        domContentLoadedEventStart: 0, domContentLoadedEventEnd: 0,
        domComplete: 0, loadEventStart: 0, loadEventEnd: 0
    }
};

// ── Minimal Intl (not ICU-correct; English-centric fallbacks) ───────────────
var __MONTHS_SHORT__ = ['Jan','Feb','Mar','Apr','May','Jun','Jul','Aug','Sep','Oct','Nov','Dec'];
var __MONTHS_LONG__ = ['January','February','March','April','May','June','July','August','September','October','November','December'];
var __DAYS_SHORT__ = ['Sun','Mon','Tue','Wed','Thu','Fri','Sat'];
var __DAYS_LONG__ = ['Sunday','Monday','Tuesday','Wednesday','Thursday','Friday','Saturday'];

function __pad2__(n) { return n < 10 ? '0' + n : String(n); }

function __format_number__(n, minFrac, maxFrac, grouping) {
    if (typeof n !== 'number') n = Number(n);
    if (isNaN(n)) return 'NaN';
    var negative = n < 0;
    n = Math.abs(n);
    if (!isFinite(n)) return (negative ? '-' : '') + '∞';
    maxFrac = Math.max(0, Math.min(20, maxFrac));
    minFrac = Math.max(0, Math.min(maxFrac, minFrac));
    var fixed = n.toFixed(maxFrac);
    var dot = fixed.indexOf('.');
    var intPart = dot < 0 ? fixed : fixed.slice(0, dot);
    var fracPart = dot < 0 ? '' : fixed.slice(dot + 1);
    while (fracPart.length > minFrac && fracPart.charAt(fracPart.length - 1) === '0') {
        fracPart = fracPart.slice(0, -1);
    }
    if (grouping !== false) {
        var grouped = '';
        for (var i = 0; i < intPart.length; i++) {
            if (i > 0 && (intPart.length - i) % 3 === 0) grouped += ',';
            grouped += intPart.charAt(i);
        }
        intPart = grouped;
    }
    return (negative ? '-' : '') + intPart + (fracPart ? '.' + fracPart : '');
}

var Intl = {
    Collator: function (locales, options) {
        if (!(this instanceof Intl.Collator)) return new Intl.Collator(locales, options);
        options = options || {};
        this.sensitivity = options.sensitivity || 'variant';
        this.usage = options.usage || 'sort';
        this.numeric = !!options.numeric;
        this._locale = locales === undefined ? 'en-US' : String(locales);
    },
    NumberFormat: function (locales, options) {
        if (!(this instanceof Intl.NumberFormat)) return new Intl.NumberFormat(locales, options);
        options = options || {};
        this.style = options.style || 'decimal';
        this.currency = options.currency ? String(options.currency) : undefined;
        this.useGrouping = options.useGrouping !== false;
        var defaultMin = this.style === 'currency' ? 2 : 0;
        this.minimumFractionDigits = options.minimumFractionDigits === undefined ? defaultMin : Number(options.minimumFractionDigits);
        var defaultMax = this.style === 'currency' ? 2 : (this.style === 'percent' ? 0 : 3);
        this.maximumFractionDigits = options.maximumFractionDigits === undefined ? defaultMax : Number(options.maximumFractionDigits);
        this.minimumIntegerDigits = options.minimumIntegerDigits === undefined ? 1 : Number(options.minimumIntegerDigits);
        this._locale = locales === undefined ? 'en-US' : String(locales);
    },
    DateTimeFormat: function (locales, options) {
        if (!(this instanceof Intl.DateTimeFormat)) return new Intl.DateTimeFormat(locales, options);
        this._locale = locales === undefined ? 'en-US' : String(locales);
        this.options = options || {};
    },
    PluralRules: function (locales, options) {
        if (!(this instanceof Intl.PluralRules)) return new Intl.PluralRules(locales, options);
        options = options || {};
        this.type = options.type || 'cardinal';
        this._locale = locales === undefined ? 'en-US' : String(locales);
    },
    getCanonicalLocales: function (locales) {
        __intl_canonical_depth__++;
        try {
            if (__intl_canonical_depth__ > 8) {
                throw new Error('Intl.getCanonicalLocales recursion depth exceeded');
            }
            if (locales === undefined) return [];
            if (typeof locales === 'string') return [locales];
            var out = [];
            for (var i = 0; i < locales.length; i++) out.push(String(locales[i]));
            return out;
        } finally {
            __intl_canonical_depth__--;
        }
    }
};
var __intl_canonical_depth__ = 0;
var __supported_locales_of_depth__ = 0;
function __supported_locales_of__(locales) {
    __supported_locales_of_depth__++;
    try {
        if (__supported_locales_of_depth__ > 8) {
            throw new Error('Intl.*.supportedLocalesOf recursion depth exceeded');
        }
        return Intl.getCanonicalLocales(locales);
    } finally {
        __supported_locales_of_depth__--;
    }
}
// The guarded static hooks are installed globally for the real probe. The
// depth guard turns self-referential `supportedLocalesOf` input (whose
// `toString` re-enters `supportedLocalesOf`) into a catchable JS Error instead
// of a native stack overflow. Depth 8 leaves room for legitimate nested calls
// while stopping the cycle immediately.
Intl.Collator.supportedLocalesOf = __supported_locales_of__;
Intl.NumberFormat.supportedLocalesOf = __supported_locales_of__;
Intl.DateTimeFormat.supportedLocalesOf = __supported_locales_of__;
Intl.PluralRules.supportedLocalesOf = __supported_locales_of__;

Intl.Locale = function (locale, options) {
    if (!(this instanceof Intl.Locale)) return new Intl.Locale(locale, options);
    options = options || {};
    var tag = String(locale === undefined ? 'en' : locale).replace(/_/g, '-');
    var parts = tag.split('-');
    this.language = parts[0] || 'en';
    var index = 1;
    if (parts[index] && parts[index].length === 4) {
        this.script = parts[index];
        index++;
    } else {
        this.script = undefined;
    }
    if (parts[index] && /^([A-Za-z]{2}|\d{3})$/.test(parts[index])) {
        this.region = parts[index].toUpperCase();
    } else {
        this.region = undefined;
    }
    this.baseName = this.language
        + (this.script ? '-' + this.script : '')
        + (this.region ? '-' + this.region : '');
    this.calendar = options.calendar;
    this.caseFirst = options.caseFirst;
    this.collation = options.collation;
    this.hourCycle = options.hourCycle;
    this.numeric = options.numeric;
    this.numberingSystem = options.numberingSystem;
    this.timeZone = options.timeZone;
    this.textInfo = {
        direction: ['ar', 'he', 'fa', 'ur'].indexOf(this.language) === -1 ? 'ltr' : 'rtl'
    };
};
Intl.Locale.prototype.toString = function () { return this.baseName; };
Intl.Locale.prototype.maximize = function () { return this; };
Intl.Locale.prototype.minimize = function () { return this; };
Intl.Locale.prototype.getTextInfo = function () { return this.textInfo; };
Intl.Locale.prototype.getCalendars = function () { return [this.calendar || 'gregory']; };
Intl.Locale.prototype.getCollations = function () { return [this.collation || 'default']; };
Intl.Locale.prototype.getHourCycles = function () { return [this.hourCycle || 'h12']; };
Intl.Locale.prototype.getNumberingSystems = function () { return [this.numberingSystem || 'latn']; };
Intl.Locale.prototype.getTimeZones = function () { return [this.timeZone || 'UTC']; };
Intl.Locale.prototype.getWeekInfo = function () {
    return { firstDay: 7, weekend: [6, 7], minimalDays: 1 };
};

Intl.Collator.prototype._key = function (value) {
    var s = String(value);
    if (this.sensitivity === 'base' || this.sensitivity === 'accent') s = s.toLowerCase();
    if (this.sensitivity === 'base' || this.sensitivity === 'case') {
        if (typeof s.normalize === 'function') {
            try { s = s.normalize('NFD').replace(/[\u0300-\u036f]/g, ''); } catch (e) {}
        }
    }
    return s;
};
Intl.Collator.prototype.compare = function (a, b) {
    var ka = this._key(a), kb = this._key(b);
    if (this.numeric) {
        var ra = ka.match(/(\d+|\D+)/g) || [], rb = kb.match(/(\d+|\D+)/g) || [];
        for (var i = 0; i < Math.min(ra.length, rb.length); i++) {
            var na = /^\d+$/.test(ra[i]), nb = /^\d+$/.test(rb[i]);
            if (na && nb) {
                var da = Number(ra[i]), db = Number(rb[i]);
                if (da !== db) return da < db ? -1 : 1;
            } else if (ra[i] !== rb[i]) {
                return ra[i] < rb[i] ? -1 : 1;
            }
        }
        if (ra.length !== rb.length) return ra.length < rb.length ? -1 : 1;
        return 0;
    }
    if (ka === kb) return 0;
    return ka < kb ? -1 : 1;
};
Intl.Collator.prototype.resolvedOptions = function () {
    return { locale: this._locale, usage: this.usage, sensitivity: this.sensitivity, numeric: this.numeric };
};

Intl.NumberFormat.prototype.format = function (value) {
    var n = Number(value);
    var prefix = '', suffix = '', minFrac = this.minimumFractionDigits, maxFrac = this.maximumFractionDigits;
    if (this.style === 'percent') {
        n = n * 100;
        suffix = '%';
    } else if (this.style === 'currency') {
        var symbols = { USD: '$', EUR: '€', GBP: '£', JPY: '¥', CNY: '¥', INR: '₹', KRW: '₩', RUB: '₽' };
        var sym = symbols[this.currency];
        prefix = sym ? sym : (this.currency ? this.currency + ' ' : '');
    }
    var text = __format_number__(n, minFrac, maxFrac, this.useGrouping);
    if (this.minimumIntegerDigits > 1) {
        var neg = text.charAt(0) === '-';
        var body = neg ? text.slice(1) : text;
        var dot = body.indexOf('.');
        var ip = dot < 0 ? body : body.slice(0, dot);
        var rest = dot < 0 ? '' : body.slice(dot);
        while (ip.length < this.minimumIntegerDigits) ip = '0' + ip;
        text = (neg ? '-' : '') + ip + rest;
    }
    return prefix + text + suffix;
};
Intl.NumberFormat.prototype.resolvedOptions = function () {
    return {
        locale: this._locale,
        style: this.style,
        currency: this.currency,
        minimumIntegerDigits: this.minimumIntegerDigits,
        minimumFractionDigits: this.minimumFractionDigits,
        maximumFractionDigits: this.maximumFractionDigits,
        useGrouping: this.useGrouping
    };
};

Intl.DateTimeFormat.prototype.format = function (date) {
    var d;
    if (date === undefined) d = new Date();
    else if (date instanceof Date) d = date;
    else d = new Date(date);
    if (isNaN(d.getTime())) return 'Invalid Date';
    var o = this.options || {};
    var hasDate = !!(o.year || o.month || o.day || o.weekday);
    var hasTime = !!(o.hour || o.minute || o.second || o.timeStyle);
    var out = [];
    if (o.weekday) {
        var wd = o.weekday === 'long' ? __DAYS_LONG__ : __DAYS_SHORT__;
        out.push(wd[d.getDay()]);
    }
    if (o.month) {
        var m = d.getMonth();
        if (o.month === 'long') out.push(__MONTHS_LONG__[m]);
        else if (o.month === 'short') out.push(__MONTHS_SHORT__[m]);
        else if (o.month === 'narrow') out.push(__MONTHS_LONG__[m].charAt(0));
        else if (o.month === '2-digit') out.push(__pad2__(m + 1));
        else out.push(String(m + 1));
    }
    if (o.day) out.push(o.day === '2-digit' ? __pad2__(d.getDate()) : String(d.getDate()));
    if (o.year) out.push(o.year === '2-digit' ? __pad2__(d.getFullYear() % 100) : String(d.getFullYear()));
    if (!hasDate && !hasTime) {
        out.push(String(d.getMonth() + 1) + '/' + String(d.getDate()) + '/' + String(d.getFullYear()));
    }
    if (hasTime) {
        var h = d.getHours(), min = d.getMinutes(), sec = d.getSeconds();
        var ampm = '';
        if (o.hour12) {
            ampm = h >= 12 ? ' PM' : ' AM';
            h = h % 12 || 12;
        }
        var hh = (o.hour === '2-digit' || o.hour12) ? __pad2__(h) : String(h);
        var time = hh + ':' + __pad2__(min);
        if (o.second) time += ':' + __pad2__(sec);
        if (o.hour12) time += ampm;
        out.push(time);
    }
    return out.join(' ');
};
Intl.DateTimeFormat.prototype.resolvedOptions = function () {
    return { locale: this._locale, timeZone: 'UTC' };
};

Intl.PluralRules.prototype.select = function (value) {
    var n = Number(value);
    if (this.type === 'ordinal') {
        var mod10 = n % 10, mod100 = n % 100;
        if (mod10 === 1 && mod100 !== 11) return 'one';
        if (mod10 === 2 && mod100 !== 12) return 'two';
        if (mod10 === 3 && mod100 !== 13) return 'few';
        return 'other';
    }
    return n === 1 ? 'one' : 'other';
};
Intl.PluralRules.prototype.resolvedOptions = function () {
    return { locale: this._locale, type: this.type, minimumIntegerDigits: 1, minimumFractionDigits: 0, maximumFractionDigits: 3 };
};

// URLSearchParams: application/x-www-form-urlencoded collection.
function __usp_decode__(s) {
    s = String(s).replace(/\+/g, ' ');
    try { return decodeURIComponent(s); } catch (e) { return s; }
}
function __usp_encode__(s) {
    return encodeURIComponent(String(s))
        .replace(/[!'()~]/g, function (c) {
            return '%' + c.charCodeAt(0).toString(16).toUpperCase();
        })
        .replace(/%20/g, '+');
}
function URLSearchParams(init) {
    if (!(this instanceof URLSearchParams)) return new URLSearchParams(init);
    this._entries = [];
    if (init === undefined || init === null) return;
    if (init instanceof URLSearchParams) {
        for (var i = 0; i < init._entries.length; i++) {
            this._entries.push([init._entries[i][0], init._entries[i][1]]);
        }
        return;
    }
    if (typeof init === 'string') {
        var text = init;
        if (text.charAt(0) === '?') text = text.slice(1);
        if (!text) return;
        var parts = text.split('&');
        for (var j = 0; j < parts.length; j++) {
            if (!parts[j]) continue;
            var eq = parts[j].indexOf('=');
            var key = eq < 0 ? parts[j] : parts[j].slice(0, eq);
            var val = eq < 0 ? '' : parts[j].slice(eq + 1);
            this._entries.push([__usp_decode__(key), __usp_decode__(val)]);
        }
        return;
    }
    if (typeof init === 'object') {
        var iterator = (typeof Symbol !== 'undefined' && Symbol.iterator && init[Symbol.iterator]);
        if (typeof iterator === 'function') {
            var it = iterator.call(init);
            var step;
            while (!(step = it.next()).done) {
                var pair = step.value;
                if (!pair || pair.length !== 2) {
                    throw new TypeError('URLSearchParams: sequence element is not a pair');
                }
                this.append(pair[0], pair[1]);
            }
            return;
        }
        for (var prop in init) {
            if (Object.prototype.hasOwnProperty.call(init, prop)) {
                this.append(prop, init[prop]);
            }
        }
    }
}
URLSearchParams.prototype.append = function (name, value) {
    this._entries.push([String(name), String(value)]);
};
URLSearchParams.prototype.delete = function (name, value) {
    name = String(name);
    var hasValue = arguments.length > 1;
    var wanted = hasValue ? String(value) : null;
    this._entries = this._entries.filter(function (entry) {
        return !(entry[0] === name && (!hasValue || entry[1] === wanted));
    });
};
URLSearchParams.prototype.get = function (name) {
    name = String(name);
    for (var i = 0; i < this._entries.length; i++) {
        if (this._entries[i][0] === name) return this._entries[i][1];
    }
    return null;
};
URLSearchParams.prototype.getAll = function (name) {
    name = String(name);
    var out = [];
    for (var i = 0; i < this._entries.length; i++) {
        if (this._entries[i][0] === name) out.push(this._entries[i][1]);
    }
    return out;
};
URLSearchParams.prototype.has = function (name, value) {
    name = String(name);
    var hasValue = arguments.length > 1;
    var wanted = hasValue ? String(value) : null;
    for (var i = 0; i < this._entries.length; i++) {
        if (this._entries[i][0] === name && (!hasValue || this._entries[i][1] === wanted)) return true;
    }
    return false;
};
URLSearchParams.prototype.set = function (name, value) {
    name = String(name);
    value = String(value);
    var kept = [];
    var replaced = false;
    for (var i = 0; i < this._entries.length; i++) {
        if (this._entries[i][0] !== name) {
            kept.push(this._entries[i]);
        } else if (!replaced) {
            kept.push([name, value]);
            replaced = true;
        }
    }
    if (!replaced) kept.push([name, value]);
    this._entries = kept;
};
URLSearchParams.prototype.sort = function () {
    var indexed = this._entries.map(function (entry, index) { return { entry: entry, index: index }; });
    indexed.sort(function (a, b) {
        if (a.entry[0] < b.entry[0]) return -1;
        if (a.entry[0] > b.entry[0]) return 1;
        return a.index - b.index;
    });
    this._entries = indexed.map(function (item) { return item.entry; });
};
URLSearchParams.prototype.forEach = function (callback, thisArg) {
    for (var i = 0; i < this._entries.length; i++) {
        callback.call(thisArg, this._entries[i][1], this._entries[i][0], this);
    }
};
URLSearchParams.prototype.entries = function () {
    var pairs = [];
    for (var i = 0; i < this._entries.length; i++) {
        pairs.push([this._entries[i][0], this._entries[i][1]]);
    }
    return pairs[Symbol.iterator]();
};
URLSearchParams.prototype.keys = function () {
    var keys = [];
    for (var i = 0; i < this._entries.length; i++) keys.push(this._entries[i][0]);
    return keys[Symbol.iterator]();
};
URLSearchParams.prototype.values = function () {
    var values = [];
    for (var i = 0; i < this._entries.length; i++) values.push(this._entries[i][1]);
    return values[Symbol.iterator]();
};
if (typeof Symbol !== 'undefined' && Symbol.iterator) {
    URLSearchParams.prototype[Symbol.iterator] = URLSearchParams.prototype.entries;
}
Object.defineProperty(URLSearchParams.prototype, 'size', {
    get: function () { return this._entries.length; }
});
URLSearchParams.prototype.toString = function () {
    var out = [];
    for (var i = 0; i < this._entries.length; i++) {
        out.push(__usp_encode__(this._entries[i][0]) + '=' + __usp_encode__(this._entries[i][1]));
    }
    return out.join('&');
};

// URL is backed by Rust's `url` crate via __url_parse__ (JSON bridge).
function URL(input, base) {
    if (!(this instanceof URL)) return new URL(input, base);
    this._set(String(input), base === undefined || base === null ? null : String(base));
}
URL.prototype._set = function (input, base) {
    var raw = __url_parse__(input, base);
    var obj = JSON.parse(raw);
    if (obj.error) throw new TypeError(obj.error);
    this._href = obj.href;
    this._pathname = obj.pathname;
    this._search = obj.search;
    this._hostname = obj.hostname;
    this._origin = obj.origin;
    this._protocol = obj.protocol;
    this._host = obj.host;
    this._port = obj.port;
    this._hash = obj.hash;
};
Object.defineProperties(URL.prototype, {
    href:     { get: function () { return this._href; }, set: function (v) { this._set(String(v), null); } },
    pathname: { get: function () { return this._pathname; } },
    search:   { get: function () { return this._search; } },
    hostname: { get: function () { return this._hostname; } },
    origin:   { get: function () { return this._origin; } },
    protocol: { get: function () { return this._protocol; } },
    host:     { get: function () { return this._host; } },
    port:     { get: function () { return this._port; } },
    hash:     { get: function () { return this._hash; } },
    searchParams: { get: function () { return new URLSearchParams(this._search); } }
});
URL.prototype.toString = function () { return this._href; };
URL.prototype.toJSON = function () { return this._href; };

// ── ReadableStream + reader ──────────────────────────────────────────────────
// One stream class and one reader for both JS-created streams and fetch
// response bodies. Fetch bodies attach a native Rust stream id; constructed
// streams use a JS queue driven by the underlying source's start/pull.
function __stream_state__() {
    return {
        queue: [],
        pending: [],
        closed: false,
        errored: null,
        pulling: false,
        source: null,
        controller: null,
        nativeId: null
    };
}

function ReadableStream(underlyingSource, _strategy) {
    if (!(this instanceof ReadableStream)) return new ReadableStream(underlyingSource, _strategy);
    underlyingSource = underlyingSource || {};
    this._state = __stream_state__();
    this._state.source = underlyingSource;
    var self = this;
    var controller = {
        get desiredSize() {
            return self._state.pending.length ? 0 : (self._state.closed ? 0 : 1);
        },
        enqueue: function (chunk) {
            var st = self._state;
            if (st.closed) throw new TypeError('ReadableStream is closed');
            if (st.errored) throw st.errored;
            if (st.pending.length) {
                st.pending.shift().resolve({ done: false, value: chunk });
            } else {
                st.queue.push(chunk);
            }
        },
        close: function () {
            var st = self._state;
            if (st.closed || st.errored) return;
            st.closed = true;
            while (st.pending.length) {
                st.pending.shift().resolve({ done: true, value: undefined });
            }
        },
        error: function (e) {
            var st = self._state;
            if (st.closed || st.errored) return;
            st.errored = e instanceof Error ? e : new Error(String(e));
            while (st.pending.length) {
                st.pending.shift().reject(st.errored);
            }
        }
    };
    this._state.controller = controller;
    if (typeof underlyingSource.start === 'function') {
        try {
            var started = underlyingSource.start(controller);
            if (started && typeof started.then === 'function') {
                started.then(undefined, function (e) { controller.error(e); });
            }
        } catch (e) {
            controller.error(e);
        }
    }
}

ReadableStream.prototype.getReader = function () { return __make_reader__(this); };
ReadableStream.prototype.pipeTo = function (dest, _options) {
    var reader = this.getReader();
    var writer = dest && typeof dest.getWriter === 'function' ? dest.getWriter() : dest;
    function pump() {
        return reader.read().then(function (res) {
            if (res.done) {
                return writer && typeof writer.close === 'function' ? writer.close() : undefined;
            }
            return Promise.resolve(writer.write(res.value)).then(pump);
        });
    }
    return pump();
};
ReadableStream.prototype.pipeThrough = function (transform, options) {
    this.pipeTo(transform.writable, options).catch(function () {});
    return transform.readable;
};
ReadableStream.prototype.cancel = function (reason) {
    var st = this._state;
    st.closed = true;
    if (st.source && typeof st.source.cancel === 'function') {
        try { st.source.cancel(reason); } catch (e) {}
    }
    return Promise.resolve();
};

function __readable_stream_from_native__(nativeId) {
    var stream = new ReadableStream({});
    stream._state.nativeId = nativeId;
    return stream;
}

function __maybe_pull__(stream) {
    var st = stream._state;
    if (st.nativeId !== null || st.closed || st.errored || st.pulling) return;
    if (!st.source || typeof st.source.pull !== 'function') return;
    st.pulling = true;
    try {
        var result = st.source.pull(st.controller);
        if (result && typeof result.then === 'function') {
            result.then(
                function () { st.pulling = false; __maybe_pull__(stream); },
                function (e) { st.pulling = false; st.controller.error(e); }
            );
        } else {
            st.pulling = false;
        }
    } catch (e) {
        st.pulling = false;
        st.controller.error(e);
    }
}

function __make_reader__(stream) {
    var st = stream._state;
    return {
        read: function () {
            return new Promise(function (resolve, reject) {
                if (st.nativeId !== null) {
                    if (typeof __native_stream_read__ !== 'function') {
                        reject(new Error('no native stream source available'));
                        return;
                    }
                    __native_stream_read__(
                        st.nativeId,
                        function (done, value) { resolve({ done: done, value: value }); },
                        function (errMsg) { reject(new Error(errMsg)); }
                    );
                    return;
                }
                if (st.errored) { reject(st.errored); return; }
                if (st.queue.length) {
                    resolve({ done: false, value: st.queue.shift() });
                    return;
                }
                if (st.closed) {
                    resolve({ done: true, value: undefined });
                    return;
                }
                st.pending.push({ resolve: resolve, reject: reject });
                __maybe_pull__(stream);
            });
        },
        cancel: function (reason) { return stream.cancel(reason); },
        releaseLock: function () {},
        get closed() { return Promise.resolve(); }
    };
}

function WritableStream(underlyingSink, _strategy) {
    if (!(this instanceof WritableStream)) return new WritableStream(underlyingSink, _strategy);
    this._sink = underlyingSink || {};
    this._writer = null;
    this._closed = false;
    this._errored = null;
    var self = this;
    this._ready = Promise.resolve();
    if (typeof this._sink.start === 'function') {
        try {
            this._ready = Promise.resolve(this._sink.start({
                error: function (e) { self._errored = e; }
            }));
        } catch (e) {
            this._errored = e;
            this._ready = Promise.reject(e);
        }
        this._ready.catch(function () {});
    }
}
WritableStream.prototype.getWriter = function () {
    if (!this._writer) this._writer = __make_writer__(this);
    return this._writer;
};
WritableStream.prototype.abort = function (reason) {
    this._closed = true;
    if (typeof this._sink.abort === 'function') {
        try { return Promise.resolve(this._sink.abort(reason)); } catch (e) { return Promise.reject(e); }
    }
    return Promise.resolve();
};

function __make_writer__(stream) {
    var chain = stream._ready;
    function enqueue(fn) {
        var result = chain.then(fn);
        chain = result.catch(function () {});
        return result;
    }
    return {
        write: function (chunk) {
            return enqueue(function () {
                if (stream._errored) throw stream._errored;
                if (stream._closed) throw new TypeError('WritableStream is closed');
                if (typeof stream._sink.write === 'function') return stream._sink.write(chunk);
                return undefined;
            });
        },
        close: function () {
            return enqueue(function () {
                if (stream._closed) return;
                stream._closed = true;
                if (typeof stream._sink.close === 'function') return stream._sink.close();
                return undefined;
            });
        },
        abort: function (reason) {
            return enqueue(function () { return stream.abort(reason); });
        },
        releaseLock: function () {},
        get closed() { return Promise.resolve(); },
        get ready() { return chain; },
        get desiredSize() { return 1; }
    };
}

function TransformStream(transformer, writableStrategy, readableStrategy) {
    if (!(this instanceof TransformStream)) {
        return new TransformStream(transformer, writableStrategy, readableStrategy);
    }
    transformer = transformer || {};
    var readableController = null;
    var readable = new ReadableStream({
        start: function (controller) {
            readableController = controller;
            if (typeof transformer.start === 'function') {
                try { return transformer.start(controller); }
                catch (e) { controller.error(e); }
            }
        }
    }, readableStrategy);
    this.readable = readable;
    this.writable = new WritableStream({
        write: function (chunk) {
            return new Promise(function (resolve, reject) {
                try {
                    if (!readableController) {
                        reject(new Error('TransformStream is not started'));
                        return;
                    }
                    if (typeof transformer.transform === 'function') {
                        var result = transformer.transform(chunk, readableController);
                        if (result && typeof result.then === 'function') result.then(resolve, reject);
                        else resolve();
                    } else {
                        readableController.enqueue(chunk);
                        resolve();
                    }
                } catch (e) {
                    reject(e);
                }
            });
        },
        close: function () {
            return new Promise(function (resolve, reject) {
                try {
                    if (typeof transformer.flush === 'function') {
                        var result = transformer.flush(readableController);
                        if (result && typeof result.then === 'function') {
                            result.then(function () { readableController.close(); resolve(); }, reject);
                        } else {
                            readableController.close();
                            resolve();
                        }
                    } else {
                        readableController.close();
                        resolve();
                    }
                } catch (e) {
                    reject(e);
                }
            });
        },
        abort: function (reason) {
            if (readableController) readableController.error(reason);
        }
    }, writableStrategy);
}

function __encode_utf8__(input) {
    var s = String(input);
    var bytes = [];
    for (var i = 0; i < s.length; i++) {
        var code = s.charCodeAt(i);
        if (code < 0x80) {
            bytes.push(code);
        } else if (code < 0x800) {
            bytes.push(0xC0 | (code >> 6), 0x80 | (code & 0x3F));
        } else if (code >= 0xD800 && code <= 0xDBFF && i + 1 < s.length) {
            var next = s.charCodeAt(i + 1);
            if (next >= 0xDC00 && next <= 0xDFFF) {
                var cp = 0x10000 + ((code - 0xD800) << 10) + (next - 0xDC00);
                bytes.push(
                    0xF0 | (cp >> 18),
                    0x80 | ((cp >> 12) & 0x3F),
                    0x80 | ((cp >> 6) & 0x3F),
                    0x80 | (cp & 0x3F)
                );
                i++;
            } else {
                bytes.push(0xEF, 0xBF, 0xBD);
            }
        } else {
            bytes.push(0xE0 | (code >> 12), 0x80 | ((code >> 6) & 0x3F), 0x80 | (code & 0x3F));
        }
    }
    return new Uint8Array(bytes);
}

function __to_byte_view__(input) {
    if (input === undefined || input === null) return new Uint8Array(0);
    if (typeof input === 'string') return null;
    if (typeof ArrayBuffer !== 'undefined') {
        if (input instanceof ArrayBuffer) return new Uint8Array(input);
        if (typeof ArrayBuffer.isView === 'function' && ArrayBuffer.isView(input)) {
            return new Uint8Array(input.buffer, input.byteOffset, input.byteLength);
        }
    }
    if (typeof input.length === 'number') return input;
    return new Uint8Array(0);
}

function __decode_utf8__(bytes, ignoreBOM) {
    var n = bytes.length;
    var i = 0;
    var out = '';
    if (!ignoreBOM && n >= 3 &&
        (bytes[0] & 0xFF) === 0xEF && (bytes[1] & 0xFF) === 0xBB && (bytes[2] & 0xFF) === 0xBF) {
        i = 3;
    }
    while (i < n) {
        var b0 = bytes[i] & 0xFF;
        if (b0 < 0x80) {
            out += String.fromCharCode(b0);
            i += 1;
            continue;
        }
        var needed = 0;
        var cp = 0;
        var min = 0;
        if (b0 >= 0xC2 && b0 <= 0xDF) {
            needed = 1; cp = b0 & 0x1F; min = 0x80;
        } else if (b0 >= 0xE0 && b0 <= 0xEF) {
            needed = 2; cp = b0 & 0x0F; min = 0x800;
        } else if (b0 >= 0xF0 && b0 <= 0xF4) {
            needed = 3; cp = b0 & 0x07; min = 0x10000;
        } else {
            out += '\uFFFD';
            i += 1;
            continue;
        }
        if (i + needed >= n) {
            out += '\uFFFD';
            i += 1;
            continue;
        }
        var ok = true;
        for (var k = 1; k <= needed; k++) {
            var b = bytes[i + k] & 0xFF;
            if ((b & 0xC0) !== 0x80) { ok = false; break; }
            cp = (cp << 6) | (b & 0x3F);
        }
        if (!ok || cp < min || cp > 0x10FFFF || (cp >= 0xD800 && cp <= 0xDFFF)) {
            out += '\uFFFD';
            i += 1;
            continue;
        }
        i += needed + 1;
        if (cp >= 0x10000) {
            cp -= 0x10000;
            out += String.fromCharCode(0xD800 + (cp >> 10), 0xDC00 + (cp & 0x3FF));
        } else {
            out += String.fromCharCode(cp);
        }
    }
    return out;
}

// Minimal TextDecoder: UTF-8 only. Accepts ArrayBuffer, typed arrays, DataView,
// array-like byte buffers, and plain strings (fetch streams currently yield
// strings). Other encoding labels throw rather than mis-decoding.
function TextDecoder(encoding, options) {
    if (!(this instanceof TextDecoder)) return new TextDecoder(encoding, options);
    var label = (encoding === undefined || encoding === null) ? 'utf-8' : String(encoding).toLowerCase();
    if (label === 'utf-8' || label === 'utf8' || label === 'unicode-1-1-utf-8') {
        this.encoding = 'utf-8';
    } else {
        throw new RangeError('unsupported encoding: ' + label);
    }
    options = options || {};
    this.fatal = !!options.fatal;
    this.ignoreBOM = !!options.ignoreBOM;
}
TextDecoder.prototype.decode = function (input, _options) {
    var bytes = __to_byte_view__(input);
    if (bytes === null) return String(input);
    return __decode_utf8__(bytes, this.ignoreBOM);
};

// Minimal TextEncoder: UTF-8 bytes as a Uint8Array.
function TextEncoder() {
    if (!(this instanceof TextEncoder)) return new TextEncoder();
    this.encoding = 'utf-8';
}
TextEncoder.prototype.encode = function (input) {
    return __encode_utf8__(input === undefined || input === null ? '' : input);
};
TextEncoder.prototype.encodeInto = function (input, dest) {
    var bytes = __encode_utf8__(input === undefined || input === null ? '' : input);
    var n = Math.min(bytes.length, dest.length);
    for (var i = 0; i < n; i++) dest[i] = bytes[i];
    return { read: n, written: n };
};

// Minimal Blob: byte storage + type, .size, .text(), .arrayBuffer().
function Blob(parts, options) {
    if (!(this instanceof Blob)) return new Blob(parts, options);
    var chunks = [];
    var total = 0;
    parts = parts === undefined || parts === null ? [] : parts;
    for (var i = 0; i < parts.length; i++) {
        var p = parts[i];
        var chunk;
        if (p instanceof Blob) {
            chunk = p._bytes;
        } else if (typeof p === 'string') {
            chunk = __encode_utf8__(p);
        } else if (p instanceof ArrayBuffer) {
            chunk = new Uint8Array(p);
        } else if (p && p.buffer instanceof ArrayBuffer) {
            chunk = new Uint8Array(p.buffer, p.byteOffset || 0, p.byteLength === undefined ? p.length : p.byteLength);
        } else {
            chunk = __encode_utf8__(String(p));
        }
        chunks.push(chunk);
        total += chunk.length;
    }
    var bytes = new Uint8Array(total);
    var offset = 0;
    for (var j = 0; j < chunks.length; j++) {
        bytes.set(chunks[j], offset);
        offset += chunks[j].length;
    }
    this._bytes = bytes;
    this._type = options && options.type ? String(options.type).toLowerCase() : '';
}
Object.defineProperties(Blob.prototype, {
    size: { get: function () { return this._bytes.length; } },
    type: { get: function () { return this._type; } }
});
Blob.prototype.text = function () {
    var bytes = this._bytes;
    return Promise.resolve(new TextDecoder('utf-8').decode(bytes));
};
Blob.prototype.arrayBuffer = function () {
    var copy = new Uint8Array(this._bytes.length);
    copy.set(this._bytes);
    return Promise.resolve(copy.buffer);
};

// Minimal File: Blob plus name and lastModified.
function File(parts, name, options) {
    if (!(this instanceof File)) return new File(parts, name, options);
    Blob.call(this, parts, options);
    this._name = String(name);
    this._lastModified = options && options.lastModified !== undefined
        ? Number(options.lastModified)
        : Date.now();
}
File.prototype = Object.create(Blob.prototype);
File.prototype.constructor = File;
Object.defineProperties(File.prototype, {
    name: { get: function () { return this._name; } },
    lastModified: { get: function () { return this._lastModified; } }
});

// Minimal TextEncoderStream: one readable + one writable, UTF-8 encodes writes.
function TextEncoderStream() {
    if (!(this instanceof TextEncoderStream)) return new TextEncoderStream();
    var readable = new ReadableStream({});
    var controller = readable._state.controller;
    this.readable = readable;
    this.writable = {
        locked: false,
        getWriter: function () {
            return {
                write: function (chunk) {
                    controller.enqueue(__encode_utf8__(chunk));
                    return Promise.resolve();
                },
                close: function () { controller.close(); return Promise.resolve(); },
                abort: function (e) { controller.error(e); return Promise.resolve(); },
                releaseLock: function () {},
                get closed() { return Promise.resolve(); }
            };
        }
    };
}
"##;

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
            if src.is_some() {
                out.push(ScriptTag {
                    script_type,
                    src,
                    inline_body: None,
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
    for (i, script) in scripts.iter().enumerate() {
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
                            if matches!(
                                promise.state(),
                                rquickjs::promise::PromiseState::Pending
                            ) {
                                // Top-level await / async module: do not block here.
                                // The event loop will resolve it, and the JS watcher
                                // records/logs a later rejection.
                                if let Err(e) = ctx.globals().set("__noc_module_promise__", promise) {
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
                !state.fetches.is_empty()
                    || !state.reads.is_empty()
                    || !state.workers.is_empty(),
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
    let rust_dom = rust_dom_enabled();
    let rust_doc: Option<Rc<RefCell<crate::dom::Document>>> = if rust_dom {
        let document = crate::dom::parse_html(html)
            .map_err(|error| anyhow::anyhow!("Rust DOM parse failed: {error}"))?;
        Some(Rc::new(RefCell::new(document)))
    } else {
        None
    };
    let rust_initial_revision = rust_doc
        .as_ref()
        .map(|document| document.borrow().revision())
        .unwrap_or(0);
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
    let static_text = visible_parts.join(" ");
    phase!("collect static text/scripts");

    // Register every server-parsed node (elements, text, comments) with real
    // parent/child links in the same registry createElement/querySelector use.
    let mut node_records: Vec<NodeRecord> = Vec::new();
    collect_node_records(&dom.document, &mut node_records);
    let node_records_js = node_records_to_js(&node_records);
    let mut css_text = String::new();
    collect_styles(&dom.document, &mut css_text);
    if load_external {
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
                    css_text.push('\n');
                    css_text.push_str(&css);
                    css_text.push('\n');
                }
                Err(e) => {
                    eprintln!("[noc-spike] stylesheet fetch failed: {}: {e:#}", full)
                }
            }
        }
    }
    let element_count = node_records
        .iter()
        .filter(|n| n.kind == NodeKind::Element)
        .count();
    eprintln!(
        "[noc-spike] registered {} parsed node(s) ({} elements)",
        node_records.len(),
        element_count
    );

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
        .redirect(reqwest::redirect::Policy::limited(max_redirects()))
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
                                        stream_handle.spawn(async move {
                                            let mut stream = resp.bytes_stream();
                                            while let Some(read_id) = cmd_rx.recv().await {
                                                let result = match stream.next().await {
                                                    Some(Ok(bytes)) => Ok(Some(
                                                        String::from_utf8_lossy(&bytes)
                                                            .into_owned(),
                                                    )),
                                                    Some(Err(e)) => Err(e.to_string()),
                                                    None => Ok(None),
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
    this._textPromise = null;
    this.body = null;
    if (body !== undefined && body !== null) {
        if (typeof body === 'string') {
            this._bodyText = body;
        } else if (typeof Blob !== 'undefined' && body instanceof Blob) {
            this._bodyBytes = body._bytes;
        } else if (typeof ArrayBuffer !== 'undefined' && body instanceof ArrayBuffer) {
            this._bodyBytes = new Uint8Array(body);
        } else if (typeof ArrayBuffer !== 'undefined' && ArrayBuffer.isView && ArrayBuffer.isView(body)) {
            this._bodyBytes = new Uint8Array(body.buffer, body.byteOffset, body.byteLength);
        } else {
            this._bodyText = String(body);
        }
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
    function pump() {
        return reader.read().then(function (res) {
            if (res.done) {
                self.bodyUsed = true;
                self._bodyText = chunks.join('');
                return self._bodyText;
            }
            chunks.push(res.value);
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

// ── Cache API (per-origin, persisted through localStorage) ──────────────────
var __caches__ = {};
function __cache_url__(input) {
    if (input && typeof input === 'object') {
        if (input.url) return __resolve_document_url__(String(input.url));
        if (input.href) return String(input.href);
    }
    return __resolve_document_url__(String(input));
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
    var url = __cache_url__(request);
    return Promise.resolve(response).then(function (res) {
        if (!res) throw new TypeError('Cache.put: no response');
        var bodyPromise = res.clone ? res.clone().text() : res.text();
        return Promise.resolve(bodyPromise).then(function (body) {
            var headers = {};
            if (res.headers && res.headers._map) headers = res.headers._map;
            self._entries[url] = {
                status: res.status === undefined ? 200 : Number(res.status),
                statusText: res.statusText || '',
                headers: headers,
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
Cache.prototype.match = function (request) {
    var url = __cache_url__(request);
    var entry = this._entries[url];
    if (!entry) return Promise.resolve(undefined);
    return Promise.resolve(new Response(entry.body, {
        status: entry.status,
        statusText: entry.statusText,
        headers: new Headers(entry.headers)
    }));
};
Cache.prototype.matchAll = function (request) {
    if (request === undefined) {
        var self = this;
        return Promise.all(Object.keys(this._entries).map(function (url) {
            return self.match(url);
        }));
    }
    return this.match(request).then(function (response) {
        return response === undefined ? [] : [response];
    });
};
Cache.prototype.delete = function (request) {
    var url = __cache_url__(request);
    var existed = Object.prototype.hasOwnProperty.call(this._entries, url);
    delete this._entries[url];
    this._save();
    return Promise.resolve(existed);
};
Cache.prototype.keys = function () {
    return Promise.all(Object.keys(this._entries).map(function (url) {
        return { url: url, method: 'GET', headers: new Headers() };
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
            records: {}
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
    var self = this;
    setTimeout(function () {
        if (typeof self.oncomplete === 'function') self.oncomplete(__idb_event__('complete', self));
    }, 5);
}
IDBTransaction.prototype.objectStore = function (name) {
    return new IDBObjectStore(this.db, String(name));
};
IDBTransaction.prototype.abort = function () {
    if (typeof this.onabort === 'function') this.onabort(__idb_event__('abort', this));
};

function IDBObjectStore(db, name) {
    this.db = db;
    this.name = String(name);
    var meta = db._stores[this.name] || { keyPath: null, autoIncrement: false, records: {} };
    this.keyPath = meta.keyPath;
    this.autoIncrement = !!meta.autoIncrement;
    this.indexNames = [];
}
IDBObjectStore.prototype._meta = function () {
    if (!this.db._stores[this.name]) {
        this.db._stores[this.name] = { keyPath: this.keyPath, autoIncrement: this.autoIncrement, records: {} };
    }
    return this.db._stores[this.name];
};
IDBObjectStore.prototype._request = function (fn) {
    var request = new IDBRequest();
    try {
        setTimeout(function () {
            try { request._succeed(fn()); }
            catch (e) { request._fail(e); }
        }, 0);
    } catch (e) { request._fail(e); }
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
IDBObjectStore.prototype.getAll = function () {
    var self = this;
    return this._request(function () {
        var meta = self._meta();
        return Object.keys(meta.records).map(function (key) {
            return __idb_clone__(meta.records[key]);
        });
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
IDBObjectStore.prototype.count = function () {
    var self = this;
    return this._request(function () {
        return Object.keys(self._meta().records).length;
    });
};

var indexedDB = {
    open: function (name, version) {
        name = String(name);
        var request = new IDBOpenDBRequest();
        setTimeout(function () {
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
            let bootstrap = if let Some(document) = &rust_doc {
                crate::dom::install_dom_bindings_with_css(&ctx, document.clone(), &css_text)
                    .map_err(|error| {
                        anyhow::anyhow!("Rust DOM binding install failed: {error}")
                    })?;
                format!(
                    "{}\n{}\n{}\n{}",
                    include_str!("dom/rust_runtime_shim.js"),
                    include_str!("dom/rust_runtime_compat.js"),
                    fetch_shim,
                    extra_js.unwrap_or("")
                )
            } else {
                format!(
                    "{}\n{}\n{}",
                    dom_mock_js(&node_records_js, &static_text, &css_text),
                    fetch_shim,
                    extra_js.unwrap_or("")
                )
            };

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
            let (result, rendered) = if let Some(document) = &rust_doc {
                let document = document.borrow();
                let root = document.root();
                let body = document
                    .query_selector(root, "body")
                    .ok()
                    .flatten()
                    .unwrap_or(root);
                // Match the mock's innerText contract: an untouched page keeps
                // the originally collected static visible text (which includes
                // the document title); once scripts mutate the DOM, read the
                // visible body text excluding scripts/styles/templates.
                let result = if document.revision() == rust_initial_revision {
                    static_text.clone()
                } else {
                    rust_visible_inner_text(&document, body)
                };
                let stylesheet = crate::dom::parse_stylesheet(&css_text);
                let tree = crate::dom::layout_document(&document, &stylesheet, (1200, 800));
                let rendered = tree.to_text_lines().join("\n");
                (result, rendered)
            } else {
                let result: String = ctx.eval("__read_inner_text__()")?;
                let rendered: String = ctx
                    .eval("__render_visible_text__()")
                    .unwrap_or_else(|_| result.clone());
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
        assert!(!store.document_cookie(&http).contains("gone="), "{}", store.document_cookie(&http));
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
        assert_eq!(store.get("https://a.test", "k").map(String::as_str), Some("a"));
        assert_eq!(store.get("https://b.test", "k").map(String::as_str), Some("b"));

        let mut keys = store.keys("https://a.test");
        keys.sort();
        assert_eq!(keys, vec!["k".to_string()]);

        store.clear("https://a.test");
        assert!(store.get("https://a.test", "k").is_none());
        assert_eq!(store.get("https://b.test", "k").map(String::as_str), Some("b"));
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
            restored.get("https://example.com", "theme").map(String::as_str),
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
        headers.insert("cache-control", HeaderValue::from_static("public, max-age=60"));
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
                        request.to_ascii_lowercase().contains("if-none-match: \"v1\""),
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
    use super::{run_pipeline_inner_ext, set_rust_dom_force};

    #[test]
    fn rust_dom_pipeline_runs_inline_script_and_layout() {
        set_rust_dom_force(true);
        let html = r#"<html><body><div id="app"></div><script>
            document.getElementById('app').textContent = 'hello-rust-dom';
        </script></body></html>"#;
        let (text, rendered, _) =
            run_pipeline_inner_ext(html, None, false, None, None, None)
                .expect("rust DOM pipeline");
        set_rust_dom_force(false);
        assert!(text.contains("hello-rust-dom"), "text was {text:?}");
        assert!(rendered.contains("hello-rust-dom"), "rendered was {rendered:?}");
    }
}

