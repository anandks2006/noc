//! Dedicated Web Workers.
//!
//! A worker runs a classic script in its own QuickJS runtime on a dedicated
//! thread. Messages use a JSON structured-clone subset; `SharedWorker`, module
//! workers, and nested workers are not implemented.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use rquickjs::{Context, Ctx, Error as QjsError, Function, Persistent, Result as QjsResult};

use crate::{
    http_get_text_cached, js_string_literal, new_js_runtime, qjs_error_string, LoopMsg,
    PIPELINE_THREAD_STACK_SIZE,
};

pub(crate) const WORKER_BOOTSTRAP: &str = r##"
var self = globalThis;
var __worker_listeners__ = {};
var __sw_client_url__ = '';
var clients = {
    claim: function () { return Promise.resolve(); },
    get: function (id) {
        if (!__sw_client_url__) return Promise.resolve(undefined);
        return clients.matchAll().then(function (list) {
            for (var i = 0; i < list.length; i++) if (list[i].id === id) return list[i];
            return undefined;
        });
    },
    matchAll: function () {
        if (!__sw_client_url__) return Promise.resolve([]);
        return Promise.resolve([{
            id: 'noc-window',
            url: __sw_client_url__,
            type: 'window',
            frameType: 'top-level',
            focused: true,
            visibilityState: 'visible',
            focus: function () { return Promise.resolve(this); },
            postMessage: function (message) { postMessage({ __noc_sw_client_message__: message }); }
        }]);
    },
    openWindow: function (url) { return Promise.resolve(null); }
};
var registration = { scope: '/', installing: null, waiting: null, active: null };
function skipWaiting() { return Promise.resolve(); }

function __worker_add__(type, fn, options) {
    if (typeof fn !== 'function' && !(fn && typeof fn.handleEvent === 'function')) return;
    type = String(type);
    if (!__worker_listeners__[type]) __worker_listeners__[type] = [];
    var list = __worker_listeners__[type];
    for (var i = 0; i < list.length; i++) if (list[i].fn === fn) return;
    list.push({ fn: fn, once: !!(options && options.once) });
}
function __worker_remove__(type, fn) {
    var list = __worker_listeners__[String(type)];
    if (!list) return;
    for (var i = list.length - 1; i >= 0; i--) if (list[i].fn === fn) list.splice(i, 1);
}
function addEventListener(type, fn, options) { __worker_add__(type, fn, options); }
function removeEventListener(type, fn) { __worker_remove__(type, fn); }
function postMessage(value) {
    var json;
    try { json = JSON.stringify(value); }
    catch (e) { throw new Error('DataCloneError: ' + e); }
    if (json === undefined) throw new Error('DataCloneError: value is not cloneable');
    __native_worker_send__(json);
}
function close() { __native_worker_close__(); }
function importScripts() {
    for (var i = 0; i < arguments.length; i++) {
        var code = __native_worker_load__(String(arguments[i]));
        (0, eval)(code);
    }
}
function __worker_dispatch_type__(type, extra) {
    var event = {
        type: type, target: self, currentTarget: self,
        _waits: [],
        waitUntil: function (promise) { event._waits.push(Promise.resolve(promise)); },
        respondWith: function (response) { event._responded = Promise.resolve(response); }
    };
    if (extra) for (var key in extra) event[key] = extra[key];
    var list = (__worker_listeners__[type] || []).slice();
    for (var i = 0; i < list.length; i++) {
        var entry = list[i];
        if (entry.once) __worker_remove__(type, entry.fn);
        try {
            if (typeof entry.fn === 'function') entry.fn.call(self, event);
            else entry.fn.handleEvent(event);
        } catch (e) { __native_worker_log__('[worker listener error] ' + e + '\n' + (e && e.stack ? e.stack : '')); }
    }
    if (typeof self['on' + type] === 'function') {
        try { self['on' + type].call(self, event); }
        catch (e) { __native_worker_log__('[worker on' + type + ' error] ' + e + '\n' + (e && e.stack ? e.stack : '')); }
    }
    return event;
}
function __dispatch_worker_message__(json) {
    var data;
    try { data = JSON.parse(json); } catch (e) { data = json; }
    if (data && typeof data === 'object' && data.__noc_sw_event__) {
        var swType = String(data.__noc_sw_event__);
        if (data.scope) registration.scope = String(data.scope);
        if (data.clientUrl) __sw_client_url__ = String(data.clientUrl);
        if (swType === 'fetch') {
            var request = {
                url: String(data.url || ''), method: String(data.method || 'GET'),
                headers: data.headers || {}, body: null, mode: 'same-origin', credentials: 'same-origin',
                text: function () { return Promise.resolve(String(data.body || '')); },
                json: function () { return Promise.resolve(JSON.parse(String(data.body || 'null'))); }
            };
            var fetchEvent = __worker_dispatch_type__('fetch', { request: request });
            var id = data.id;
            if (!fetchEvent._responded) {
                postMessage({ __noc_sw_reply__: id, passthrough: true });
                return;
            }
            Promise.resolve(fetchEvent._responded).then(function (resp) {
                if (!resp) {
                    postMessage({ __noc_sw_reply__: id, passthrough: true });
                    return;
                }
                var status = resp.status === undefined ? 200 : Number(resp.status);
                var ok = resp.ok === undefined ? (status >= 200 && status < 300) : !!resp.ok;
                var headers = {};
                try {
                    if (resp.headers && typeof resp.headers.forEach === 'function') {
                        resp.headers.forEach(function (value, key) { headers[key] = value; });
                    } else if (resp.headers && typeof resp.headers === 'object') {
                        for (var hk in resp.headers) if (typeof resp.headers[hk] === 'string') headers[hk] = resp.headers[hk];
                    }
                } catch (e) {}
                return Promise.resolve(resp.text ? resp.text() : String(resp)).then(function (body) {
                    postMessage({ __noc_sw_reply__: id, status: status, ok: ok, body: String(body), headers: headers });
                });
            }).catch(function (e) {
                postMessage({ __noc_sw_reply__: id, passthrough: true, error: String(e) });
            });
            return;
        }
        var lifecycleExtra = {};
        if (swType === 'sync') lifecycleExtra.tag = String(data.tag || '');
        var lifecycle = __worker_dispatch_type__(swType, lifecycleExtra);
        Promise.all(lifecycle._waits).then(function () {
            postMessage({ __noc_sw_done__: swType, id: data.lifecycleId || 0 });
        }).catch(function (e) {
            __native_worker_log__('[sw waitUntil error] ' + e);
            postMessage({ __noc_sw_done__: swType, id: data.lifecycleId || 0, error: String(e) });
        });
        return;
    }
    var event = { type: 'message', data: data, target: self, currentTarget: self };
    var list = (__worker_listeners__['message'] || []).slice();
    for (var i = 0; i < list.length; i++) {
        var entry = list[i];
        if (entry.once) __worker_remove__('message', entry.fn);
        try {
            if (typeof entry.fn === 'function') entry.fn.call(self, event);
            else entry.fn.handleEvent(event);
        } catch (e) { __native_worker_log__('[worker listener error] ' + e + '\n' + (e && e.stack ? e.stack : '')); }
    }
    if (typeof self.onmessage === 'function') {
        try { self.onmessage.call(self, event); }
        catch (e) { __native_worker_log__('[worker onmessage error] ' + e + '\n' + (e && e.stack ? e.stack : '')); }
    }
}
function Response(body, init, ok) {
    init = init || {};
    this._body = body === undefined ? '' : String(body);
    if (typeof init === 'object') {
        this.status = init.status === undefined ? 200 : Number(init.status);
        this.ok = init.ok === undefined ? (this.status >= 200 && this.status < 300) : !!init.ok;
        this.headers = init.headers || {};
    } else {
        this.status = init === undefined ? 200 : Number(init);
        this.ok = ok === undefined ? (this.status >= 200 && this.status < 300) : !!ok;
        this.headers = {};
    }
    this.statusText = '';
    if (typeof this.headers.get !== 'function') {
        var rawHeaders = this.headers;
        this.headers = {
            _map: rawHeaders,
            get: function (name) { return this._map[String(name).toLowerCase()] || this._map[name] || null; },
            has: function (name) { return this.get(name) !== null; },
            forEach: function (fn) { for (var k in this._map) fn(this._map[k], k); }
        };
    }
}
Response.prototype.text = function () { return Promise.resolve(this._body); };
Response.prototype.json = function () { return Promise.resolve(JSON.parse(this._body)); };
Response.prototype.arrayBuffer = function () {
    var out = new Uint8Array(this._body.length);
    for (var i = 0; i < this._body.length; i++) out[i] = this._body.charCodeAt(i) & 0xff;
    return Promise.resolve(out.buffer);
};
Response.prototype.clone = function () {
    return new Response(this._body, { status: this.status, ok: this.ok });
};
var __worker_cache_storage__ = {};
try {
    if (typeof __native_worker_cache_load__ === 'function') {
        var __cached_json = __native_worker_cache_load__();
        if (__cached_json) __worker_cache_storage__ = JSON.parse(__cached_json) || {};
    }
} catch (e) { __worker_cache_storage__ = {}; }
function __worker_persist_caches__() {
    try {
        if (typeof __native_worker_cache_save__ === 'function') {
            __native_worker_cache_save__(JSON.stringify(__worker_cache_storage__));
        }
    } catch (e) {}
}
function __worker_request_parts__(request) {
    var url = typeof request === 'string'
        ? request
        : (request && request.url !== undefined ? String(request.url) : String(request));
    var method = request && request.method ? String(request.method).toUpperCase() : 'GET';
    var headers = {};
    if (request && request.headers) {
        if (typeof request.headers.forEach === 'function') {
            request.headers.forEach(function (value, name) { headers[String(name).toLowerCase()] = String(value); });
        } else {
            for (var name in request.headers) headers[String(name).toLowerCase()] = String(request.headers[name]);
        }
    }
    return { url: url, method: method, headers: headers, key: method + ' ' + url };
}
function __worker_vary_matches__(entry, headers) {
    var vary = entry.vary || [];
    for (var i = 0; i < vary.length; i++) {
        var name = String(vary[i]).trim().toLowerCase();
        if (!name) continue;
        if ((headers[name] || '') !== ((entry.varyHeaders || {})[name] || '')) return false;
    }
    return true;
}
function __worker_open_cache__(name) {
    name = String(name);
    if (!__worker_cache_storage__[name]) __worker_cache_storage__[name] = {};
    var store = __worker_cache_storage__[name];
    var cache = {
        match: function (request) {
            var parts = __worker_request_parts__(request);
            var entry = store[parts.key];
            if (!entry) return Promise.resolve(undefined);
            if (!__worker_vary_matches__(entry, parts.headers)) return Promise.resolve(undefined);
            return Promise.resolve(new Response(entry.body, { status: entry.status, ok: entry.ok }));
        },
        matchAll: function (request) {
            return this.match(request).then(function (hit) { return hit ? [hit] : []; });
        },
        put: function (request, response) {
            var parts = __worker_request_parts__(request);
            if (parts.method !== 'GET') {
                return Promise.reject(new TypeError('Cache.put: only GET requests can be cached'));
            }
            return Promise.resolve(response && response.text ? response.text() : String(response)).then(function (body) {
                var vary = [];
                var varyHeader = response && response.headers && response.headers.get
                    ? response.headers.get('vary') : '';
                if (varyHeader) {
                    vary = String(varyHeader).split(',').map(function (name) {
                        return name.trim().toLowerCase();
                    }).filter(function (name) { return name.length > 0; });
                }
                store[parts.key] = {
                    url: parts.url,
                    method: parts.method,
                    vary: vary,
                    varyHeaders: parts.headers,
                    body: String(body),
                    status: response && response.status !== undefined ? Number(response.status) : 200,
                    ok: response && response.ok !== undefined ? !!response.ok : true
                };
                __worker_persist_caches__();
                return undefined;
            });
        },
        add: function (request) {
            var self = this;
            return fetch(request).then(function (response) { return self.put(request, response); });
        },
        addAll: function (requests) {
            var self = this;
            return Promise.all(Array.prototype.map.call(requests, function (request) { return self.add(request); }));
        },
        delete: function (request) {
            delete store[__worker_request_parts__(request).key];
            __worker_persist_caches__();
            return Promise.resolve(true);
        },
        keys: function () {
            return Promise.resolve(Object.keys(store).map(function (key) {
                var entry = store[key];
                return { url: entry.url || key, method: entry.method || 'GET' };
            }));
        }
    };
    return cache;
}
var caches = {
    open: function (name) {
        var cache = __worker_open_cache__(name);
        return Promise.resolve(cache);
    },
    has: function (name) { return Promise.resolve(Object.prototype.hasOwnProperty.call(__worker_cache_storage__, String(name))); },
    delete: function (name) {
        delete __worker_cache_storage__[String(name)];
        __worker_persist_caches__();
        return Promise.resolve(true);
    },
    keys: function () { return Promise.resolve(Object.keys(__worker_cache_storage__).map(function (name) { return { name: name }; })); },
    match: function (request) {
        var names = Object.keys(__worker_cache_storage__);
        var index = 0;
        function next() {
            if (index >= names.length) return Promise.resolve(undefined);
            var cache = __worker_open_cache__(names[index++]);
            return cache.match(request).then(function (hit) { return hit || next(); });
        }
        return next();
    }
};
function fetch(input, init) {
    init = init || {};
    var url = String(input);
    var method = init.method === undefined ? 'GET' : String(init.method);
    var body = init.body === undefined || init.body === null ? '' : String(init.body);
    var raw = __native_worker_fetch__(url, method, body);
    var parsed;
    try { parsed = JSON.parse(raw); } catch (e) { return Promise.reject(new Error(raw)); }
    if (parsed.error) return Promise.reject(new Error(parsed.error));
    return Promise.resolve(new Response(parsed.body, parsed.status, parsed.ok));
}
function setTimeout(callback, delay) {
    return __native_worker_set_timeout__(callback, delay === undefined || delay === null ? 0 : delay);
}
function setInterval(callback, delay) {
    return __native_worker_set_interval__(callback, delay === undefined || delay === null ? 0 : delay);
}
function clearTimeout(id) { __native_worker_clear_timer__(id); }
function clearInterval(id) { __native_worker_clear_timer__(id); }
var console = {
    log: function () { __native_worker_log__(Array.prototype.join.call(arguments, ' ')); },
    info: function () { __native_worker_log__(Array.prototype.join.call(arguments, ' ')); },
    warn: function () { __native_worker_log__('[warn] ' + Array.prototype.join.call(arguments, ' ')); },
    error: function () { __native_worker_log__('[error] ' + Array.prototype.join.call(arguments, ' ')); }
};
"##;

enum WorkerCommand {
    Post(String),
    Terminate,
}

struct WorkerHandle {
    tx: Sender<WorkerCommand>,
}

fn registry() -> &'static Mutex<HashMap<usize, WorkerHandle>> {
    static WORKERS: OnceLock<Mutex<HashMap<usize, WorkerHandle>>> = OnceLock::new();
    WORKERS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(crate) fn next_worker_id() -> usize {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

pub(crate) fn spawn_worker(
    id: usize,
    url: String,
    loop_tx: tokio::sync::mpsc::UnboundedSender<LoopMsg>,
) -> bool {
    let (tx, rx) = std::sync::mpsc::channel::<WorkerCommand>();
    if let Ok(mut workers) = registry().lock() {
        workers.insert(id, WorkerHandle { tx });
    } else {
        return false;
    }
    std::thread::Builder::new()
        .name(format!("noc-worker-{id}"))
        .stack_size(PIPELINE_THREAD_STACK_SIZE)
        .spawn(move || run_worker(id, url, rx, loop_tx))
        .is_ok()
}

pub(crate) fn post_worker(id: usize, json: String) -> bool {
    let Ok(workers) = registry().lock() else {
        return false;
    };
    workers
        .get(&id)
        .map(|worker| worker.tx.send(WorkerCommand::Post(json)).is_ok())
        .unwrap_or(false)
}

pub(crate) fn terminate_worker(id: usize) -> bool {
    let Ok(mut workers) = registry().lock() else {
        return false;
    };
    workers
        .remove(&id)
        .map(|worker| worker.tx.send(WorkerCommand::Terminate).is_ok())
        .unwrap_or(false)
}

fn worker_cache_file() -> Option<std::path::PathBuf> {
    let dir = std::env::var_os("NOC_PROFILE_DIR")?;
    if dir.is_empty() {
        return None;
    }
    Some(std::path::PathBuf::from(dir).join("service-worker-caches.json"))
}

fn worker_cache_load() -> String {
    worker_cache_file()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .unwrap_or_default()
}

fn worker_cache_save(json: &str) {
    let Some(path) = worker_cache_file() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, json).is_ok() {
        let _ = std::fs::rename(tmp, path);
    }
}

struct WorkerTimer {
    id: usize,
    due: Instant,
    callback: Persistent<Function<'static>>,
    interval: Option<Duration>,
}

fn run_worker(
    id: usize,
    url: String,
    rx: Receiver<WorkerCommand>,
    loop_tx: tokio::sync::mpsc::UnboundedSender<LoopMsg>,
) {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let rt = new_js_runtime()?;
        let ctx = Context::full(&rt)?;
        ctx.with(|ctx| worker_context(id, &url, &ctx, &rx, &loop_tx))
    }));
    match result {
        Ok(Ok(())) => {}
        Ok(Err(e)) => {
            let _ = loop_tx.send(LoopMsg::WorkerError {
                id,
                message: format!("{e:#}"),
            });
        }
        Err(_) => {
            let _ = loop_tx.send(LoopMsg::WorkerError {
                id,
                message: "worker thread panicked".to_string(),
            });
        }
    }
    let _ = loop_tx.send(LoopMsg::WorkerClosed { id });
}

fn worker_context(
    id: usize,
    url: &str,
    ctx: &Ctx<'_>,
    rx: &Receiver<WorkerCommand>,
    loop_tx: &tokio::sync::mpsc::UnboundedSender<LoopMsg>,
) -> anyhow::Result<()> {
    let client = crate::shared_blocking_client().clone();
    let timers: Rc<RefCell<Vec<WorkerTimer>>> = Rc::new(RefCell::new(Vec::new()));
    let next_timer: Rc<Cell<usize>> = Rc::new(Cell::new(1));
    let cancelled: Rc<RefCell<HashSet<usize>>> = Rc::new(RefCell::new(HashSet::new()));
    let closed = Rc::new(Cell::new(false));
    let globals = ctx.globals();

    {
        let tx = loop_tx.clone();
        globals.set(
            "__native_worker_send__",
            Function::new(ctx.clone(), move |json: String| {
                if std::env::var_os("NOC_TRACE_WORKERS").is_some() {
                    eprintln!("[noc-worker-{id}] send {}", json);
                }
                let _ = tx.send(LoopMsg::WorkerMessage { id, json });
            })?,
        )?;
    }
    {
        let client = client.clone();
        let base_url = url.to_string();
        globals.set(
            "__native_worker_load__",
            Function::new(ctx.clone(), move |target: String| -> QjsResult<String> {
                let target = resolve_worker_url(&base_url, &target);
                http_get_text_cached(&client, &target)
                    .map_err(|e| QjsError::new_loading_message(&target, e.to_string()))
            })?,
        )?;
    }
    {
        let client = client.clone();
        let base_url = url.to_string();
        globals.set(
            "__native_worker_fetch__",
            Function::new(
                ctx.clone(),
                move |target: String, method: String, body: String| -> String {
                    let method = reqwest::Method::from_bytes(method.as_bytes())
                        .unwrap_or(reqwest::Method::GET);
                    let target = resolve_worker_url(&base_url, &target);
                    if let Some(reason) = crate::security::request_blocked_reason(&target) {
                        return serde_json::json!({
                            "ok": false,
                            "status": 0,
                            "error": reason
                        })
                        .to_string();
                    }
                    let mut request = client.request(method, &target);
                    if !body.is_empty() {
                        request = request.body(body);
                    }
                    match request.send() {
                        Ok(response) => {
                            let status = response.status().as_u16();
                            let ok = response.status().is_success();
                            let text = response.text().unwrap_or_default();
                            serde_json::json!({
                                "ok": ok,
                                "status": status,
                                "body": text
                            })
                            .to_string()
                        }
                        Err(e) => serde_json::json!({
                            "ok": false,
                            "status": 0,
                            "error": e.to_string()
                        })
                        .to_string(),
                    }
                },
            )?,
        )?;
    }
    {
        let timers = Rc::clone(&timers);
        let next = Rc::clone(&next_timer);
        globals.set(
            "__native_worker_set_timeout__",
            Function::new(
                ctx.clone(),
                move |callback: Function<'_>, delay: rquickjs::Value<'_>| -> usize {
                    let ms = delay.as_number().unwrap_or(0.0).clamp(0.0, 60_000.0) as u64;
                    let cb_ctx = callback.ctx().clone();
                    let persistent = Persistent::save(&cb_ctx, callback);
                    let timer_id = next.get();
                    next.set(timer_id + 1);
                    timers.borrow_mut().push(WorkerTimer {
                        id: timer_id,
                        due: Instant::now() + Duration::from_millis(ms),
                        callback: persistent,
                        interval: None,
                    });
                    timer_id
                },
            )?,
        )?;
    }
    {
        let timers = Rc::clone(&timers);
        let next = Rc::clone(&next_timer);
        globals.set(
            "__native_worker_set_interval__",
            Function::new(
                ctx.clone(),
                move |callback: Function<'_>, delay: rquickjs::Value<'_>| -> usize {
                    let ms = delay.as_number().unwrap_or(0.0).clamp(0.0, 60_000.0) as u64;
                    let interval = Duration::from_millis(ms.max(1));
                    let cb_ctx = callback.ctx().clone();
                    let persistent = Persistent::save(&cb_ctx, callback);
                    let timer_id = next.get();
                    next.set(timer_id + 1);
                    timers.borrow_mut().push(WorkerTimer {
                        id: timer_id,
                        due: Instant::now() + interval,
                        callback: persistent,
                        interval: Some(interval),
                    });
                    timer_id
                },
            )?,
        )?;
    }
    {
        let timers = Rc::clone(&timers);
        let cancelled = Rc::clone(&cancelled);
        globals.set(
            "__native_worker_clear_timer__",
            Function::new(ctx.clone(), move |timer_id: rquickjs::Value<'_>| {
                if let Some(timer_id) = timer_id.as_number().map(|n| n.max(0.0) as usize) {
                    timers.borrow_mut().retain(|timer| timer.id != timer_id);
                    cancelled.borrow_mut().insert(timer_id);
                }
            })?,
        )?;
    }
    {
        let closed = Rc::clone(&closed);
        globals.set(
            "__native_worker_close__",
            Function::new(ctx.clone(), move || closed.set(true))?,
        )?;
    }
    globals.set(
        "__native_worker_cache_load__",
        Function::new(ctx.clone(), move || -> String { worker_cache_load() })?,
    )?;
    globals.set(
        "__native_worker_cache_save__",
        Function::new(ctx.clone(), move |json: String| {
            worker_cache_save(&json);
        })?,
    )?;
    globals.set(
        "__native_worker_log__",
        Function::new(ctx.clone(), move |message: String| {
            eprintln!("[noc-worker-{id}] {message}");
        })?,
    )?;

    ctx.eval::<(), _>(WORKER_BOOTSTRAP)?;

    let source = if let Some(path) = url.strip_prefix("file://") {
        std::fs::read_to_string(path)?
    } else {
        http_get_text_cached(&client, url)?
    };
    if let Err(error) = ctx.eval::<(), _>(source) {
        let _ = loop_tx.send(LoopMsg::WorkerError {
            id,
            message: qjs_error_string(ctx, error),
        });
        worker_cleanup(ctx, &timers);
        return Ok(());
    }

    'worker_loop: loop {
        if closed.get() {
            break;
        }
        if let Err(e) = ctx.drain_jobs() {
            let _ = loop_tx.send(LoopMsg::WorkerError {
                id,
                message: format!("{e}"),
            });
            break;
        }

        let mut disconnected = false;
        loop {
            match rx.try_recv() {
                Ok(WorkerCommand::Post(json)) => {
                    dispatch_message(ctx, id, loop_tx, &json);
                }
                Ok(WorkerCommand::Terminate) => break 'worker_loop,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    disconnected = true;
                    break;
                }
            }
        }
        if disconnected {
            break;
        }

        let next_due = {
            let timers = timers.borrow();
            timers
                .iter()
                .enumerate()
                .min_by_key(|(_, timer)| (timer.due, timer.id))
                .map(|(index, timer)| (index, timer.due))
        };
        if let Some((index, due)) = next_due {
            if due <= Instant::now() {
                let timer = timers.borrow_mut().remove(index);
                if let Ok(callback) = timer.callback.clone().restore(ctx) {
                    if std::env::var_os("NOC_TRACE_WORKERS").is_some() {
                        eprintln!("[noc-worker-{id}] fire timer #{}", timer.id);
                    }
                    if let Err(e) = callback.call::<_, rquickjs::Value>(()) {
                        let _ = loop_tx.send(LoopMsg::WorkerError {
                            id,
                            message: qjs_error_string(ctx, e),
                        });
                    }
                }
                if let Some(interval) = timer.interval {
                    let was_cancelled = cancelled.borrow_mut().remove(&timer.id);
                    if !was_cancelled {
                        timers.borrow_mut().push(WorkerTimer {
                            id: timer.id,
                            due: Instant::now() + interval,
                            callback: timer.callback,
                            interval: Some(interval),
                        });
                    }
                }
                continue;
            }
            let wait = due.saturating_duration_since(Instant::now());
            match rx.recv_timeout(wait) {
                Ok(WorkerCommand::Post(json)) => {
                    dispatch_message(ctx, id, loop_tx, &json);
                }
                Ok(WorkerCommand::Terminate) => break 'worker_loop,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        } else {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(WorkerCommand::Post(json)) => {
                    dispatch_message(ctx, id, loop_tx, &json);
                }
                Ok(WorkerCommand::Terminate) => break 'worker_loop,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
    }

    worker_cleanup(ctx, &timers);
    Ok(())
}

fn worker_cleanup(ctx: &Ctx<'_>, timers: &Rc<RefCell<Vec<WorkerTimer>>>) {
    timers.borrow_mut().clear();
    // Drop the native closures and any function references they hold before
    // the runtime is torn down; QuickJS asserts if a Persistent survives it.
    let _ = ctx.eval::<(), _>(
        "try { \
            delete globalThis.__native_worker_send__; \
            delete globalThis.__native_worker_load__; \
            delete globalThis.__native_worker_fetch__; \
            delete globalThis.__native_worker_set_timeout__; \
            delete globalThis.__native_worker_set_interval__; \
            delete globalThis.__native_worker_clear_timer__; \
            delete globalThis.__native_worker_close__; \
            delete globalThis.__native_worker_log__; \
            delete globalThis.__worker_listeners__; \
            globalThis.onmessage = null; \
            globalThis.self = undefined; \
        } catch (e) {}",
    );
}

fn dispatch_message(
    ctx: &Ctx<'_>,
    id: usize,
    loop_tx: &tokio::sync::mpsc::UnboundedSender<LoopMsg>,
    json: &str,
) {
    let code = format!("__dispatch_worker_message__({})", js_string_literal(json));
    if let Err(e) = ctx.eval::<(), _>(code) {
        let _ = loop_tx.send(LoopMsg::WorkerError {
            id,
            message: qjs_error_string(ctx, e),
        });
    }
}

fn resolve_worker_url(base: &str, target: &str) -> String {
    if target.starts_with("http://")
        || target.starts_with("https://")
        || target.starts_with("file://")
    {
        return target.to_string();
    }
    url::Url::parse(base)
        .and_then(|base| base.join(target))
        .map(|url| url.to_string())
        .unwrap_or_else(|_| target.to_string())
}
