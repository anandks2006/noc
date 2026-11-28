/// NOC spike pipeline — reusable library entry point.
///
/// Pipeline:
///   1. Parse HTML (html5ever + markup5ever_rcdom)
///   2. Collect inline <script> bodies and visible text nodes
///   3. Set up QuickJS context with DOM mock + Rust-backed timer registry
///   4. Run all synchronous inline scripts
///   5. Run the single-threaded blocking event loop:
///      - Drain QuickJS microtasks (`ctx.drain_jobs()`)
///      - Find pending timer with earliest due time (`(Instant, id)`)
///      - Sleep (`std::thread::sleep`) until due
///      - Fire callback and drain any newly scheduled microtasks
///      - Repeat until no pending timers or microtasks remain
///   6. Return final `document.body.innerText`
///
/// DOM mock surface:
///   - `document.body.{innerText, textContent, innerHTML, appendChild, style}`
///   - `document.createElement(tag)`    — returns a mock element node
///   - `document.createTextNode(text)`
///   - `document.querySelector(sel)`    — supports `#id` and `tag` selectors only
///   - `document.querySelectorAll(sel)` — returns `[querySelector(sel)]`
///   - `document.getElementById(id)`    — always returns body (single-body spike)
///   - `document.head.appendChild()`    — no-op stub
///   - `setTimeout(fn, ms)`             — real wall-clock due time (`Instant::now() + ms`)
///   - `clearTimeout(id)`               — cancels pending timer before it fires
///   - `window`                         — alias for `document`
///   - `console.{log,error,warn}`       — bridges to `eprintln`
///
/// NOT IMPLEMENTED (explicitly out of scope for this spike):
///   - Async I/O / `fetch()` / `XMLHttpRequest`
///   - `setInterval` / `clearInterval` / `requestAnimationFrame`
///   - Complex CSS selectors (attribute, pseudo, combinators)
///   - Multiple DOM elements / real tree mutation
///   - ES modules

use std::cell::RefCell;
use std::collections::HashMap;
use std::default::Default;
use std::rc::Rc;
use std::time::{Duration, Instant};

use futures_util::StreamExt;

use html5ever::driver::parse_document;
use html5ever::tendril::TendrilSink;
// markup5ever_rcdom v0.40: Handle = Rc<Node>; fields accessed directly (no .borrow() on Handle)
use markup5ever_rcdom::{Handle, NodeData, RcDom};

use rquickjs::function::Opt;
use rquickjs::{Context, Function, Persistent, Runtime};

// ─── Event Loop ──────────────────────────────────────────────────────────────

struct PendingTimer {
    id: usize,
    due: Instant,
    callback: Persistent<Function<'static>>,
}

struct PendingFetch {
    on_resolve: Persistent<Function<'static>>,
    on_reject: Persistent<Function<'static>>,
}

struct PendingRead {
    stream_id: usize,
    on_resolve: Persistent<Function<'static>>,
    on_reject: Persistent<Function<'static>>,
}

enum LoopMsg {
    FetchHeaders {
        id: usize,
        result: Result<(u16, usize, tokio::sync::mpsc::UnboundedSender<usize>), String>,
    },
    StreamChunk {
        read_id: usize,
        stream_id: usize,
        result: Result<Option<String>, String>,
    },
}

struct EventLoopState {
    next_id: usize,
    timers: Vec<PendingTimer>,
    fetches: HashMap<usize, PendingFetch>,
    streams: HashMap<usize, tokio::sync::mpsc::UnboundedSender<usize>>,
    reads: HashMap<usize, PendingRead>,
}

impl EventLoopState {
    fn new() -> Self {
        Self {
            next_id: 1,
            timers: Vec::new(),
            fetches: HashMap::new(),
            streams: HashMap::new(),
            reads: HashMap::new(),
        }
    }
}

// ─── HTML helpers ────────────────────────────────────────────────────────────

/// Collect inline <script> bodies in document order (skips `src=` external scripts).
pub fn collect_scripts(handle: &Handle, scripts: &mut Vec<String>) {
    match &handle.data {
        NodeData::Element { name, attrs, .. } if &*name.local == "script" => {
            let has_src = attrs
                .borrow()
                .iter()
                .any(|a| &*a.name.local == "src");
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

// ─── Utility ─────────────────────────────────────────────────────────────────

/// Escape a Rust string for direct embedding inside a JS double-quoted string literal.
pub fn js_string_literal(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"'  => out.push_str(r#"\""#),
            '\\' => out.push_str(r#"\\"#),
            '\n' => out.push_str(r#"\n"#),
            '\r' => out.push_str(r#"\r"#),
            '\t' => out.push_str(r#"\t"#),
            c    => out.push(c),
        }
    }
    out.push('"');
    out
}

// ─── Core pipeline ───────────────────────────────────────────────────────────

/// Run the full NOC pipeline on an HTML string.
/// Returns the final `document.body.innerText` after all synchronous scripts,
/// microtasks, and wall-clock `setTimeout` callbacks have completed.
pub fn run_pipeline(html: &str) -> anyhow::Result<String> {
    // ── 1. Parse HTML ─────────────────────────────────────────────────────────
    eprintln!("[noc-spike] parsing HTML ({} bytes)", html.len());
    let dom: RcDom = parse_document(RcDom::default(), Default::default())
        .from_utf8()
        .read_from(&mut html.as_bytes())?;

    // ── 2. Collect scripts + static visible text ──────────────────────────────
    let mut scripts: Vec<String> = Vec::new();
    collect_scripts(&dom.document, &mut scripts);
    eprintln!("[noc-spike] found {} inline script(s)", scripts.len());

    let mut visible_parts: Vec<String> = Vec::new();
    collect_visible_text(&dom.document, &mut visible_parts);
    let static_text = visible_parts.join(" ");

    // ── 3. Set up QuickJS context + single-threaded Tokio event loop ────────
    let tokio_rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let tokio_handle = tokio_rt.handle().clone();
    let http_client = reqwest::Client::builder()
        .use_rustls_tls()
        .build()?;
    let (loop_tx, mut loop_rx) = tokio::sync::mpsc::unbounded_channel::<LoopMsg>();

    let rt = Runtime::new()?;
    let ctx = Context::full(&rt)?;
    let event_loop = Rc::new(RefCell::new(EventLoopState::new()));

    let final_text: String = ctx.with(|ctx| -> rquickjs::Result<String> {
        let globals = ctx.globals();

        // Bridge: console.log → eprintln
        globals.set(
            "__console_log__",
            Function::new(ctx.clone(), |msg: String| {
                eprintln!("[js console] {}", msg);
            })?,
        )?;

        // Bridge: setTimeout(fn, ms) → records (callback, Instant::now() + ms)
        {
            let el_state = Rc::clone(&event_loop);
            globals.set(
                "setTimeout",
                Function::new(
                    ctx.clone(),
                    move |callback: Function<'_>, delay_ms: Opt<f64>| {
                        let ms = delay_ms.0.unwrap_or(0.0).max(0.0) as u64;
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
                        });
                        id
                    },
                )?,
            )?;
        }

        // Bridge: clearTimeout(id) → removes pending timer before it fires
        {
            let el_state = Rc::clone(&event_loop);
            globals.set(
                "clearTimeout",
                Function::new(ctx.clone(), move |id: Opt<usize>| {
                    if let Some(target_id) = id.0 {
                        el_state.borrow_mut().timers.retain(|t| t.id != target_id);
                    }
                })?,
            )?;
        }

        // Bridge: __native_fetch__(url, on_resolve, on_reject)
        // Spawns an async reqwest GET on the single-threaded Tokio runtime.
        // Resolves as soon as HTTP headers arrive, handing JS a stream_id backed
        // by reqwest::Response::bytes_stream().
        {
            let el_state = Rc::clone(&event_loop);
            let client = http_client.clone();
            let handle = tokio_handle.clone();
            let tx = loop_tx.clone();
            globals.set(
                "__native_fetch__",
                Function::new(
                    ctx.clone(),
                    move |url: String, on_resolve: Function<'_>, on_reject: Function<'_>| {
                        let resolve_ctx = on_resolve.ctx().clone();
                        let reject_ctx = on_reject.ctx().clone();
                        let p_resolve = Persistent::save(&resolve_ctx, on_resolve);
                        let p_reject = Persistent::save(&reject_ctx, on_reject);

                        let mut state = el_state.borrow_mut();
                        let id = state.next_id;
                        state.next_id += 1;
                        let stream_id = state.next_id;
                        state.next_id += 1;
                        state.fetches.insert(
                            id,
                            PendingFetch {
                                on_resolve: p_resolve,
                                on_reject: p_reject,
                            },
                        );

                        let client = client.clone();
                        let tx = tx.clone();
                        let stream_handle = handle.clone();
                        handle.spawn(async move {
                            match client.get(&url).send().await {
                                Ok(resp) => {
                                    let status = resp.status().as_u16();
                                    let (cmd_tx, mut cmd_rx) =
                                        tokio::sync::mpsc::unbounded_channel::<usize>();
                                    let chunk_tx = tx.clone();
                                    stream_handle.spawn(async move {
                                        let mut stream = resp.bytes_stream();
                                        while let Some(read_id) = cmd_rx.recv().await {
                                            let result = match stream.next().await {
                                                Some(Ok(bytes)) => Ok(Some(
                                                    String::from_utf8_lossy(&bytes).into_owned(),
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
                                        result: Ok((status, stream_id, cmd_tx)),
                                    });
                                }
                                Err(e) => {
                                    let _ = tx.send(LoopMsg::FetchHeaders {
                                        id,
                                        result: Err(e.to_string()),
                                    });
                                }
                            }
                        });
                    },
                )?,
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
                    move |stream_id: usize, on_resolve: Function<'_>, on_reject: Function<'_>| {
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
                            let _ = func.call::<_, rquickjs::Value>((true, rquickjs::Undefined));
                        }
                    },
                )?,
            )?;
        }

        // ── 4. Bootstrap: DOM mock ────────────────────────────────────────────
        let bootstrap = format!(
            r#"
var __inner_text__ = {initial};

// ── Body node ────────────────────────────────────────────────────────────────
var __body__ = {{
    _id: 'body',
    _tag: 'body',
    _text: __inner_text__,
    _children: [],

    get innerText()    {{ return this._text; }},
    set innerText(v)   {{ this._text = String(v); __inner_text__ = String(v); }},
    get textContent()  {{ return this._text; }},
    set textContent(v) {{ this._text = String(v); __inner_text__ = String(v); }},
    get innerHTML()    {{ return this._text; }},
    set innerHTML(v)   {{ this._text = String(v); __inner_text__ = String(v); }},

    appendChild: function(node) {{
        this._children.push(node);
        var childText = (node && node._text !== undefined) ? node._text : '';
        this._text += childText;
        __inner_text__ = this._text;
        return node;
    }},

    getAttribute: function(name) {{ return null; }},
    setAttribute: function(name, val) {{}},
    style: {{}}
}};

// ── document ─────────────────────────────────────────────────────────────────
var document = {{
    get body() {{ return __body__; }},
    head: {{ appendChild: function(n) {{ return n; }} }},

    getElementById: function(id) {{
        return __body__;
    }},

    querySelector: function(sel) {{
        sel = sel.trim();
        if (sel.charAt(0) === '#') {{
            return __body__;
        }}
        var tag = sel.toLowerCase();
        if (tag === 'body' || tag === 'html') {{ return __body__; }}
        for (var i = 0; i < __created_elements__.length; i++) {{
            if (__created_elements__[i]._tag === tag) {{
                return __created_elements__[i];
            }}
        }}
        return __body__;
    }},

    querySelectorAll: function(sel) {{
        var el = document.querySelector(sel);
        return el ? [el] : [];
    }},

    createElement: function(tag) {{
        var el = {{
            _tag: tag.toLowerCase(),
            _text: '',
            _children: [],
            get innerText()    {{ return this._text; }},
            set innerText(v)   {{ this._text = String(v); }},
            get textContent()  {{ return this._text; }},
            set textContent(v) {{ this._text = String(v); }},
            get innerHTML()    {{ return this._text; }},
            set innerHTML(v)   {{ this._text = String(v); }},
            getAttribute: function(name) {{ return null; }},
            setAttribute: function(name, val) {{}},
            style: {{}},
            appendChild: function(child) {{
                this._children.push(child);
                var childText = (child && child._text !== undefined) ? child._text : '';
                this._text += childText;
                return child;
            }}
        }};
        __created_elements__.push(el);
        return el;
    }},

    createTextNode: function(text) {{
        return {{ _text: String(text), _tag: '#text' }};
    }}
}};

var __created_elements__ = [];
var __event_listeners__ = {{}};

var self = globalThis;
var window = document;
var location = {{ href: '', protocol: 'file:', hostname: '' }};
var navigator = {{ userAgent: 'NOC/0.1' }};

function requestAnimationFrame(cb) {{
    return setTimeout(cb, 16);
}}
function cancelAnimationFrame(id) {{
    clearTimeout(id);
}}

// Stub: stores/removes listeners without dispatching real browser events yet.
function addEventListener(type, fn) {{
    if (!__event_listeners__[type]) {{ __event_listeners__[type] = []; }}
    __event_listeners__[type].push(fn);
}}
function removeEventListener(type, fn) {{
    var list = __event_listeners__[type];
    if (list) {{
        __event_listeners__[type] = list.filter(function(f) {{ return f !== fn; }});
    }}
}}
document.addEventListener = addEventListener;
document.removeEventListener = removeEventListener;

var console = {{
    log:   function() {{ __console_log__(Array.prototype.slice.call(arguments).join(' ')); }},
    error: function() {{ __console_log__('[error] ' + Array.prototype.slice.call(arguments).join(' ')); }},
    warn:  function() {{ __console_log__('[warn] '  + Array.prototype.slice.call(arguments).join(' ')); }}
}};

function fetch(url) {{
    return new Promise(function(resolve, reject) {{
        __native_fetch__(
            String(url),
            function(status, streamId) {{
                var body = {{
                    getReader: function() {{
                        return {{
                            read: function() {{
                                return new Promise(function(resRead, rejRead) {{
                                    __native_stream_read__(
                                        streamId,
                                        function(done, value) {{
                                            resRead({{ done: done, value: value }});
                                        }},
                                        function(errMsg) {{
                                            rejRead(new Error(errMsg));
                                        }}
                                    );
                                }});
                            }}
                        }};
                    }}
                }};
                resolve({{
                    ok: status >= 200 && status < 300,
                    status: status,
                    body: body,
                    text: function() {{
                        var reader = body.getReader();
                        var chunks = [];
                        function pump() {{
                            return reader.read().then(function(res) {{
                                if (res.done) {{
                                    return chunks.join("");
                                }}
                                chunks.push(res.value);
                                return pump();
                            }});
                        }}
                        return pump();
                    }}
                }});
            }},
            function(errMsg) {{
                reject(new Error(errMsg));
            }}
        );
    }});
}}
"#,
            initial = js_string_literal(&static_text)
        );

        ctx.eval::<(), _>(bootstrap)?;

        // ── 5. Run inline scripts (synchronous) ───────────────────────────────
        for (i, script) in scripts.iter().enumerate() {
            eprintln!("[noc-spike] executing script #{}", i + 1);
            match ctx.eval::<rquickjs::Value, _>(script.clone()) {
                Ok(_) => {}
                Err(e) => eprintln!("[noc-spike] script #{} error: {}", i + 1, e),
            }
        }

        // ── 6. Single-threaded Tokio event loop (current_thread) ──────────────
        // Drain any microtasks scheduled by synchronous scripts first.
        if let Err(e) = ctx.drain_jobs() {
            eprintln!("[noc-spike] microtask error: {}", e);
        }

        loop {
            // Check whether we have any pending timers, in-flight fetches, or active stream reads.
            let next_timer_info = {
                let state = event_loop.borrow();
                if state.timers.is_empty() && state.fetches.is_empty() && state.reads.is_empty() {
                    break;
                }
                state
                    .timers
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, t)| (t.due, t.id))
                    .map(|(i, t)| (i, t.due))
            };

            enum LoopEvent {
                Timer(usize),
                Msg(LoopMsg),
            }

            let event = tokio_rt.block_on(async {
                match next_timer_info {
                    Some((idx, due)) => {
                        let deadline = tokio::time::Instant::from_std(due);
                        tokio::select! {
                            biased;
                            Some(msg) = loop_rx.recv() => LoopEvent::Msg(msg),
                            _ = tokio::time::sleep_until(deadline) => LoopEvent::Timer(idx),
                        }
                    }
                    None => {
                        let msg = loop_rx
                            .recv()
                            .await
                            .expect("loop_tx kept alive until loop exit");
                        LoopEvent::Msg(msg)
                    }
                }
            });

            match event {
                LoopEvent::Timer(idx) => {
                    let timer = event_loop.borrow_mut().timers.remove(idx);
                    match timer.callback.restore(&ctx) {
                        Ok(func) => {
                            if let Err(e) = func.call::<_, rquickjs::Value>(()) {
                                eprintln!("[noc-spike] timer #{} error: {}", timer.id, e);
                            }
                        }
                        Err(e) => eprintln!("[noc-spike] timer #{} restore error: {}", timer.id, e),
                    }
                }
                LoopEvent::Msg(LoopMsg::FetchHeaders { id, result }) => {
                    let pending = event_loop.borrow_mut().fetches.remove(&id);
                    if let Some(pending) = pending {
                        match result {
                            Ok((status, stream_id, cmd_tx)) => {
                                event_loop.borrow_mut().streams.insert(stream_id, cmd_tx);
                                if let Ok(func) = pending.on_resolve.restore(&ctx) {
                                    if let Err(e) =
                                        func.call::<_, rquickjs::Value>((status, stream_id))
                                    {
                                        eprintln!("[noc-spike] fetch #{} resolve error: {}", id, e);
                                    }
                                }
                            }
                            Err(err) => {
                                eprintln!("[noc-spike] fetch #{} failed: {}", id, err);
                                if let Ok(func) = pending.on_reject.restore(&ctx) {
                                    if let Err(e) = func.call::<_, rquickjs::Value>((err,)) {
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
                                if let Ok(func) = pending.on_resolve.restore(&ctx) {
                                    if let Err(e) = func.call::<_, rquickjs::Value>((false, chunk))
                                    {
                                        eprintln!(
                                            "[noc-spike] stream #{} read error: {}",
                                            stream_id, e
                                        );
                                    }
                                }
                            }
                            Ok(None) => {
                                event_loop.borrow_mut().streams.remove(&stream_id);
                                if let Ok(func) = pending.on_resolve.restore(&ctx) {
                                    if let Err(e) = func
                                        .call::<_, rquickjs::Value>((true, rquickjs::Undefined))
                                    {
                                        eprintln!(
                                            "[noc-spike] stream #{} eof error: {}",
                                            stream_id, e
                                        );
                                    }
                                }
                            }
                            Err(err) => {
                                event_loop.borrow_mut().streams.remove(&stream_id);
                                if let Ok(func) = pending.on_reject.restore(&ctx) {
                                    if let Err(e) = func.call::<_, rquickjs::Value>((err,)) {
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
            }

            // Drain any microtasks (Promises) scheduled by the timer, fetch, or stream callback.
            if let Err(e) = ctx.drain_jobs() {
                eprintln!("[noc-spike] microtask error: {}", e);
            }
        }

        // ── 7. Read back final innerText ──────────────────────────────────────
        let result: String = ctx.eval("__inner_text__")?;
        Ok(result)
    })?;

    Ok(final_text)
}

/// Convenience wrapper: load HTML from a file:// or HTTP URL, then run the pipeline.
pub fn run_pipeline_from_url(url: &str) -> anyhow::Result<String> {
    eprintln!("[noc-spike] fetching {}", url);
    let html = if url.starts_with("file://") {
        let path = url.trim_start_matches("file://");
        std::fs::read_to_string(path)?
    } else {
        let client = reqwest::blocking::Client::builder()
            .use_rustls_tls()
            .build()?;
        client.get(url).send()?.text()?
    };
    run_pipeline(&html)
}
