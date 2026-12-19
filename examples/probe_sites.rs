//! Probe real sites (control React app, chatgpt.com, claude.ai):
//!   1. Inspect HTTP layer (status, headers, bot-detection challenge check)
//!   2. Extract <script> tags (src + inline + type attr) with html5ever
//!   3. Fetch external bundles and run in rquickjs (module mode or classic script mode)
//!   4. Catch every JS exception, deduplicate & count missing APIs, write missing_apis.md

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::default::Default;
use std::rc::Rc;
use std::time::Instant;

use html5ever::driver::parse_document;
use html5ever::tendril::TendrilSink;
use markup5ever_rcdom::{Handle, NodeData, RcDom};
use rquickjs::context::EvalOptions;
use rquickjs::{CatchResultExt, Context, Function, Module, Runtime};

#[derive(Debug)]
struct ScriptTag {
    script_type: Option<String>,
    src: Option<String>,
    inline_body: Option<String>,
}

fn collect_all_scripts(handle: &Handle, out: &mut Vec<ScriptTag>) {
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
                    noc_spike::extract_text_flat(child, &mut body);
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
                collect_all_scripts(child, out);
            }
        }
    }
}

fn is_non_js_script_type(script_type: Option<&str>) -> bool {
    match script_type.map(|s| s.trim().to_ascii_lowercase()) {
        None => false,
        Some(t) if t.is_empty() => false,
        Some(t)
            if matches!(
                t.as_str(),
                "text/javascript"
                    | "application/javascript"
                    | "application/ecmascript"
                    | "text/ecmascript"
                    | "module"
            ) =>
        {
            false
        }
        Some(_) => true,
    }
}

/// Heuristic for ES module detection:
///   1. Explicit `<script type="module">` attribute, OR
///   2. Presence of top-level `import ...` / `export ...` syntax.
fn should_eval_as_module(script_type: Option<&str>, code: &str) -> bool {
    if let Some(t) = script_type {
        if t.trim().eq_ignore_ascii_case("module") {
            return true;
        }
    }
    let trimmed = code.trim_start();
    if trimmed.starts_with("import ")
        || trimmed.starts_with("import{")
        || trimmed.starts_with("export ")
        || trimmed.starts_with("export{")
    {
        return true;
    }
    for line in code.lines().take(20) {
        let l = line.trim_start();
        if l.starts_with("import ") || l.starts_with("export ") {
            return true;
        }
    }
    false
}

fn resolve_url(base: &str, rel: &str) -> String {
    if rel.starts_with("http://") || rel.starts_with("https://") {
        rel.to_string()
    } else if rel.starts_with("//") {
        format!("https:{}", rel)
    } else if rel.starts_with('/') {
        if let Some(scheme_end) = base.find("://") {
            let rest = &base[scheme_end + 3..];
            let host = rest.split('/').next().unwrap_or(rest);
            format!("{}{}", &base[..scheme_end + 3 + host.len()], rel)
        } else {
            rel.to_string()
        }
    } else {
        let dir = match base.rfind('/') {
            Some(idx) => &base[..=idx],
            None => base,
        };
        format!("{}{}", dir, rel)
    }
}

fn detect_bot_challenge(
    status: u16,
    headers: &reqwest::header::HeaderMap,
    body: &str,
) -> Option<&'static str> {
    if let Some(cf) = headers.get("cf-mitigated") {
        if cf.to_str().unwrap_or("").contains("challenge") {
            return Some("Cloudflare cf-mitigated: challenge header");
        }
    }
    let lower = body.to_lowercase();
    if lower.contains("just a moment...")
        && (lower.contains("cloudflare") || lower.contains("_cf_chl_opt"))
    {
        return Some("Cloudflare JS/Turnstile challenge page ('Just a moment...')");
    }
    if lower.contains("enable javascript and cookies to continue") {
        return Some(
            "Cloudflare / bot-protection interstitial ('Enable JavaScript and cookies to continue')",
        );
    }
    if lower.contains("attention required! | cloudflare") {
        return Some("Cloudflare block page ('Attention Required!')");
    }
    if status == 403 || status == 429 || status == 503 {
        return Some("HTTP error status typical of bot-protection block");
    }
    None
}

/// Extract a normalized missing API identifier from a QuickJS error message.
fn extract_missing_api(msg: &str, code: &str) -> String {
    if msg.contains("Error loading module") {
        let detail = msg
            .split("Error loading module")
            .nth(1)
            .unwrap_or(msg)
            .trim()
            .trim_start_matches(':')
            .trim()
            .split(" [at ")
            .next()
            .unwrap_or(msg);
        return format!("module load failure: {}", detail);
    }
    if let Some(idx) = msg.find("could not load module") {
        let detail = msg[idx..].split(" [at ").next().unwrap_or(&msg[idx..]);
        return format!("module load failure: {}", detail.trim_end_matches('\''));
    }
    if let Some(rest) = msg.strip_prefix("ReferenceError: ") {
        let ident = rest
            .split(" is not defined")
            .next()
            .unwrap_or(rest)
            .split(" [at ")
            .next()
            .unwrap_or(rest)
            .trim()
            .trim_matches('\'');
        return format!("global `{}` (ReferenceError: not defined)", ident);
    }
    if let Some(idx) = msg.find("cannot read property '") {
        let after = &msg[idx + "cannot read property '".len()..];
        if let Some(end) = after.find('\'') {
            let prop = &after[..end];
            return format!("property `.{}` on undefined/null (TypeError)", prop);
        }
    }
    if let Some(idx) = msg.find("cannot set property '") {
        let after = &msg[idx + "cannot set property '".len()..];
        if let Some(end) = after.find('\'') {
            let prop = &after[..end];
            return format!("setter `.{}` on undefined/null (TypeError)", prop);
        }
    }
    if msg.contains("not a function") {
        if let Some(stack_idx) = msg.find(" [at ") {
            let stack_part = &msg[stack_idx + 2..msg.len().saturating_sub(1)];
            if let Some(callee) = noc_spike::extract_callee_from_source(code, stack_part) {
                return format!("not a function: `{}` (TypeError)", callee);
            }
        }
        return "not a function: could not resolve callee (TypeError)".to_string();
    }
    msg.lines().next().unwrap_or(msg).to_string()
}

fn format_caught(caught: rquickjs::CaughtError<'_>) -> String {
    match caught {
        rquickjs::CaughtError::Exception(ex) => {
            let msg: Option<String> = ex.message();
            let ty: Option<String> = ex.get("name").ok();
            let stack: Option<String> = ex.get("stack").ok();
            let base = format!(
                "{}: {}",
                ty.unwrap_or_else(|| "Error".to_string()),
                msg.unwrap_or_else(|| format!("{:?}", ex))
            );
            if let Some(st) = stack {
                if std::env::var("NOC_PROBE_FULL_STACK").is_ok() {
                    let joined = st
                        .lines()
                        .map(str::trim)
                        .filter(|l| !l.is_empty())
                        .collect::<Vec<_>>()
                        .join(" | ");
                    return format!("{} [{}]", base, joined);
                }
                if let Some(first_line) = st.lines().next() {
                    if !first_line.is_empty() {
                        return format!("{} [{}]", base, first_line.trim());
                    }
                }
            }
            base
        }
        other => format!("{:?}", other),
    }
}

fn load_existing_mocks(
    ctx: &rquickjs::Ctx<'_>,
    document: Rc<RefCell<noc_spike::dom::Document>>,
    css_text: &str,
) -> rquickjs::Result<()> {
    let globals = ctx.globals();
    noc_spike::install_crypto_bridges(ctx, Rc::new(RefCell::new(noc_spike::CryptoState::new())))?;
    let js_log = std::env::var("NOC_PROBE_JS_LOG").is_ok();
    globals.set(
        "__console_log__",
        Function::new(ctx.clone(), move |msg: String| {
            if js_log {
                eprintln!("[js log] {}", msg);
            }
        })?,
    )?;
    globals.set(
        "setTimeout",
        Function::new(ctx.clone(), |_cb: rquickjs::Value, _ms: rquickjs::Value| {
            1usize
        })?,
    )?;
    globals.set(
        "clearTimeout",
        Function::new(ctx.clone(), |_id: rquickjs::Value| {})?,
    )?;
    globals.set(
        "__native_fetch__",
        Function::new(
            ctx.clone(),
            |_u: String, _r: rquickjs::Value, _j: rquickjs::Value| {},
        )?,
    )?;
    globals.set(
        "__url_parse__",
        Function::new(
            ctx.clone(),
            |input: String, base: Option<String>| -> String {
                noc_spike::url_parse_json(&input, base.as_deref())
            },
        )?,
    )?;
    {
        let perf_start = std::time::Instant::now();
        globals.set(
            "__perf_now__",
            Function::new(ctx.clone(), move || -> f64 {
                perf_start.elapsed().as_secs_f64() * 1000.0
            })?,
        )?;
    }

    noc_spike::dom::install_dom_bindings_with_css(ctx, document, css_text)?;
    let bootstrap = format!(
        "{}\n{}\n{}\n{}",
        include_str!("../src/dom/rust_runtime_shim.js"),
        include_str!("../src/dom/rust_runtime_compat.js"),
        r#"
var __body__ = document.body;
function __render_visible_text__() { return __inner_text_from_node__(document.body); }
"#,
        r#"
var __timer_queue__ = [];
var __timer_next_id__ = 1;
// Simulated clock: timers are ordered by `due` (virtual ms), not by array
// position. Callbacks never sleep; the drain advances this clock directly.
var __timer_now__ = 0;
var __timer_stats__ = {
    scheduled: 0,
    fired: 0,
    messageChannels: 0,
    messagePosts: 0,
    byKind: {},
    byDelay: {},
    callers: {},
    durations: {},
    slow: [],
    trace: [],
    running: null,
    lastError: null
};
function __caller_key__(stack) {
    var lines = String(stack || '').split('\n');
    var out = [];
    for (var i = 0; i < lines.length && out.length < 3; i++) {
        var line = lines[i].trim();
        if (!line) continue;
        if (line.indexOf('Error') === 0) continue;
        if (line.indexOf('at setTimeout') !== -1) continue;
        if (line.indexOf('at __record_schedule__') !== -1) continue;
        out.push(line);
    }
    return out.join(' | ') || '(unknown)';
}
function __record_schedule__(kind, ms, caller) {
    var st = __timer_stats__;
    st.scheduled++;
    st.byKind[kind] = (st.byKind[kind] || 0) + 1;
    var d = String(ms === undefined ? 0 : ms);
    st.byDelay[d] = (st.byDelay[d] || 0) + 1;
    st.callers[caller] = (st.callers[caller] || 0) + 1;
}
function __normalize_delay__(ms) {
    var d = Number(ms);
    if (!isFinite(d) || d < 0) d = 0;
    return d;
}
setTimeout = function (fn, ms) {
    var stack = '';
    try { throw new Error(); } catch (e) { stack = e && e.stack ? e.stack : ''; }
    var caller = __caller_key__(stack);
    var delay = __normalize_delay__(ms);
    var id = __timer_next_id__++;
    __record_schedule__('timeout', delay, caller);
    __timer_queue__.push({
        id: id, fn: fn, kind: 'timeout', ms: delay,
        due: __timer_now__ + delay, caller: caller
    });
    return id;
};
clearTimeout = function (id) {
    for (var i = __timer_queue__.length - 1; i >= 0; i--) {
        if (__timer_queue__[i].id === id) __timer_queue__.splice(i, 1);
    }
};
function MessageChannel() {
    __timer_stats__.messageChannels++;
    var self = this;
    this.port1 = { onmessage: null };
    this.port2 = {
        postMessage: function () {
            __timer_stats__.messagePosts++;
            var stack = '';
            try { throw new Error(); } catch (e) { stack = e && e.stack ? e.stack : ''; }
            var caller = __caller_key__(stack);
            __record_schedule__('message', 0, caller);
            __timer_queue__.push({
                id: __timer_next_id__++,
                kind: 'message',
                ms: 0,
                due: __timer_now__,
                caller: caller,
                fn: function () {
                    if (typeof self.port1.onmessage === 'function') self.port1.onmessage({ data: null });
                }
            });
        }
    };
}
function __next_timer_index__() {
    var best = -1;
    for (var i = 0; i < __timer_queue__.length; i++) {
        var e = __timer_queue__[i];
        if (best < 0) { best = i; continue; }
        var b = __timer_queue__[best];
        if (e.due < b.due || (e.due === b.due && e.id < b.id)) best = i;
    }
    return best;
}
function __timer_next_due__() {
    var idx = __next_timer_index__();
    return idx < 0 ? -1 : __timer_queue__[idx].due;
}
function __timer_virtual_now__() { return __timer_now__; }
function __run_timer_once__() {
    var idx = __next_timer_index__();
    if (idx < 0) return false;
    var entry = __timer_queue__.splice(idx, 1)[0];
    if (entry.due > __timer_now__) __timer_now__ = entry.due;
    var st = __timer_stats__;
    st.running = {
        id: entry.id, kind: entry.kind, ms: entry.ms, due: entry.due,
        caller: entry.caller, virtualNow: __timer_now__, started: Date.now()
    };
    var t0 = Date.now();
    var err = null;
    try { if (typeof entry.fn === 'function') entry.fn(); }
    catch (e) {
        err = String(e) + '\n' + (e && e.stack ? e.stack : '');
        st.lastError = err;
        __console_log__('[timer error] ' + err);
    }
    var dt = Date.now() - t0;
    st.running = null;
    st.fired++;
    if (st.trace.length < 40) {
        st.trace.push({
            seq: st.fired,
            id: entry.id,
            kind: entry.kind,
            delayMs: entry.ms,
            dueMs: entry.due,
            durationMs: dt,
            error: err ? String(err).split('\n')[0] : null,
            caller: entry.caller
        });
    }
    var bucket = st.durations[entry.caller];
    if (!bucket) {
        bucket = st.durations[entry.caller] = { count: 0, total: 0, max: 0 };
    }
    bucket.count++;
    bucket.total += dt;
    if (dt > bucket.max) bucket.max = dt;
    if (dt >= 100 && st.slow.length < 20) {
        st.slow.push({
            kind: entry.kind,
            ms: entry.ms,
            caller: entry.caller,
            durationMs: dt,
            error: err ? String(err).split('\n')[0] : null
        });
    }
    return true;
}
function __timer_current_json__() {
    return JSON.stringify(__timer_stats__.running);
}
function __timer_queue_length__() { return __timer_queue__.length; }
function __scheduler_stats_json__() {
    var st = __timer_stats__;
    var callers = [];
    for (var k in st.callers) {
        if (Object.prototype.hasOwnProperty.call(st.callers, k)) {
            callers.push({ caller: k, count: st.callers[k] });
        }
    }
    callers.sort(function (a, b) { return b.count - a.count; });
    var durations = [];
    for (var dk in st.durations) {
        if (Object.prototype.hasOwnProperty.call(st.durations, dk)) {
            var dv = st.durations[dk];
            durations.push({
                caller: dk,
                count: dv.count,
                totalMs: dv.total,
                maxMs: dv.max
            });
        }
    }
    durations.sort(function (a, b) { return b.totalMs - a.totalMs; });
    var farFuture = 0;
    var dueSoon = 0;
    for (var qi = 0; qi < __timer_queue__.length; qi++) {
        var qdelta = __timer_queue__[qi].due - __timer_now__;
        if (qdelta > 1000) farFuture++; else dueSoon++;
    }
    var delays = [];
    for (var dk2 in st.byDelay) {
        if (Object.prototype.hasOwnProperty.call(st.byDelay, dk2)) {
            delays.push({ ms: Number(dk2) || 0, count: st.byDelay[dk2] });
        }
    }
    delays.sort(function (a, b) { return b.count - a.count; });
    var topDelays = delays.slice(0, 15);
    var delayDistinct = delays.length;
    var delayMin = delays.length ? delays[delays.length - 1].ms : 0;
    var delayMax = delays.length ? delays[0].ms : 0;
    for (var di = 0; di < delays.length; di++) {
        if (delays[di].ms < delayMin) delayMin = delays[di].ms;
        if (delays[di].ms > delayMax) delayMax = delays[di].ms;
    }
    return JSON.stringify({
        scheduled: st.scheduled,
        fired: st.fired,
        virtualNowMs: __timer_now__,
        queued: __timer_queue__.length,
        queuedNextDueMs: __timer_next_due__(),
        queuedFarFuture: farFuture,
        queuedDueSoon: dueSoon,
        delayDistinct: delayDistinct,
        delayMin: delayMin,
        delayMax: delayMax,
        topDelays: topDelays,
        messageChannels: st.messageChannels,
        messagePosts: st.messagePosts,
        byKind: st.byKind,
        topCallers: callers.slice(0, 10),
        topDurations: durations.slice(0, 10),
        slowCallbacks: st.slow,
        fireTrace: st.trace,
        lastError: st.lastError ? String(st.lastError).split('\n').slice(0, 4) : null
    });
}
function __dom_diag_json__() {
    var info = {
        created: __created_elements__.length,
        bodyChildren: __body__ ? __body__._children.length : 0,
        mounts: {}
    };
    var ids = ['root', '__next', 'app', 'main'];
    for (var i = 0; i < ids.length; i++) {
        var el = document.getElementById(ids[i]);
        info.mounts[ids[i]] = el ? { tag: el._tag, children: el._children.length } : null;
    }
    var root = document.getElementById('root');
    if (root) {
        info.rootChildren = [];
        for (var ri = 0; ri < root._children.length && ri < 30; ri++) {
            var rc = root._children[ri];
            if (!rc) continue;
            var ra = rc._attrs || {};
            var cs = rc.nodeType === 1 ? __computed_style__(rc) : { display: '', visibility: '' };
            info.rootChildren.push({
                childIndex: ri,
                nodeType: rc.nodeType,
                tag: rc._tag,
                attrs: ra,
                id: ra.id || '',
                cls: String(ra['class'] || ''),
                hidden: ra.hidden !== undefined,
                display: cs.display,
                visibility: cs.visibility,
                children: rc._children ? rc._children.length : 0,
                childTags: (rc._children || []).slice(0, 12).map(function (c) { return c._tag; }),
                textLen: (rc.textContent || '').length,
                text: String(rc.textContent || '').slice(0, 1200)
            });
        }
    }
    return JSON.stringify(info);
}
function fetch(url) { return new Promise(function(resolve, reject) {}); }
"#
    );
    ctx.eval::<(), _>(bootstrap)?;
    Ok(())
}

const TIMER_DRAIN_MAX_CALLBACKS: usize = 5000;
const TIMER_DRAIN_MAX_MS: u128 = 2000;
const TIMER_DRAIN_MAX_VIRTUAL_MS: f64 = 60_000.0;

/// Bounded, unconditional timer drain with a simulated clock. The next timer is
/// chosen by its virtual due time (`now + declared delay`), not array order, and
/// the clock is advanced directly to that due time with no real sleeping.
///
/// Bounds, all unconditional: 5000 callbacks, 2 s of real time (anti-hang
/// backstop), and 60 s of virtual time. The virtual horizon covers frame
/// callbacks, 5–6 s retry loops, and 30 s timeouts, while excluding 30-minute
/// heartbeat timers so they do not keep the probe running.
fn drain_timers(ctx: &rquickjs::Ctx<'_>, deadline: &Cell<Option<Instant>>) -> String {
    let phase_log = std::env::var("NOC_PROBE_PHASE_LOG").is_ok();
    let start = Instant::now();
    let v_start: f64 = ctx.eval("__timer_virtual_now__()").unwrap_or(0.0);
    let horizon = v_start + TIMER_DRAIN_MAX_VIRTUAL_MS;
    let mut fired = 0usize;
    loop {
        let queued: usize = ctx.eval("__timer_queue_length__()").unwrap_or(0);
        if queued == 0 {
            if phase_log {
                eprintln!("[drain] queue empty, drain_jobs start (fired {})", fired);
            }
            deadline.set(Some(
                start + std::time::Duration::from_millis(TIMER_DRAIN_MAX_MS as u64),
            ));
            let _ = ctx.drain_jobs();
            deadline.set(None);
            if phase_log {
                eprintln!("[drain] drain_jobs end (fired {})", fired);
            }
            if start.elapsed().as_millis() >= TIMER_DRAIN_MAX_MS {
                return format!(
                    "drain did not settle, hit the real-time bound (microtask drain interrupted after {} ms)",
                    start.elapsed().as_millis()
                );
            }
            let queued_after: usize = ctx.eval("__timer_queue_length__()").unwrap_or(0);
            if queued_after == 0 {
                let v_now: f64 = ctx.eval("__timer_virtual_now__()").unwrap_or(v_start);
                return format!(
                    "settled ({} callbacks, {} ms virtual, {} ms real)",
                    fired,
                    v_now - v_start,
                    start.elapsed().as_millis()
                );
            }
            continue;
        }

        let next_due: f64 = ctx.eval("__timer_next_due__()").unwrap_or(f64::INFINITY);
        let v_now: f64 = ctx.eval("__timer_virtual_now__()").unwrap_or(v_start);
        if next_due > horizon {
            return format!(
                "drain reached the virtual-time horizon (next timer due at {:.0} ms virtual, horizon {:.0} ms; fired {} callbacks, {} ms real)",
                next_due,
                horizon,
                fired,
                start.elapsed().as_millis()
            );
        }
        if fired >= TIMER_DRAIN_MAX_CALLBACKS || start.elapsed().as_millis() >= TIMER_DRAIN_MAX_MS {
            return format!(
                "drain did not settle, hit the safety bound (fired {}, queued {}, virtual {:.0} ms, real {} ms)",
                fired,
                queued,
                v_now,
                start.elapsed().as_millis()
            );
        }
        if phase_log && (fired < 20 || fired.is_multiple_of(100)) {
            eprintln!(
                "[drain] fired={} queued={} virtual={:.0}ms real={}ms",
                fired,
                queued,
                v_now,
                start.elapsed().as_millis()
            );
        }
        if phase_log {
            eprintln!("[drain] run_timer_once start (fired {})", fired);
        }
        deadline.set(Some(
            start + std::time::Duration::from_millis(TIMER_DRAIN_MAX_MS as u64),
        ));
        let eval_res = ctx.eval::<rquickjs::Value, _>("__run_timer_once__()");
        deadline.set(None);
        if phase_log {
            eprintln!("[drain] run_timer_once end (fired {})", fired);
        }
        if eval_res.is_err() && start.elapsed().as_millis() >= TIMER_DRAIN_MAX_MS {
            let current = ctx
                .eval::<String, _>("__timer_current_json__()")
                .unwrap_or_default();
            if phase_log {
                eprintln!("[drain] interrupted callback: {}", current);
            }
            return format!(
                "drain did not settle, hit the real-time bound (callback interrupted after {} ms; callback={})",
                start.elapsed().as_millis(),
                current
            );
        }
        fired += 1;
        if phase_log {
            eprintln!("[drain] drain_jobs start (fired {})", fired);
        }
        deadline.set(Some(
            start + std::time::Duration::from_millis(TIMER_DRAIN_MAX_MS as u64),
        ));
        let _ = ctx.drain_jobs();
        deadline.set(None);
        if phase_log {
            eprintln!("[drain] drain_jobs end (fired {})", fired);
        }
        if start.elapsed().as_millis() >= TIMER_DRAIN_MAX_MS {
            return format!(
                "drain did not settle, hit the real-time bound (microtask drain interrupted after {} ms)",
                start.elapsed().as_millis()
            );
        }
    }
}

fn module_budget_from_env() -> noc_spike::ModuleBudget {
    let default = noc_spike::ModuleBudget::default();
    noc_spike::ModuleBudget {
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

fn phase(msg: &str) {
    if std::env::var("NOC_PROBE_PHASE_LOG").is_ok() {
        eprintln!("[phase] {}", msg);
    }
}

fn probe_site(client: &reqwest::blocking::Client, label: &str, url: &str) -> (String, String) {
    let mut report = String::new();
    report.push_str(&format!("## {}\n\n- **URL**: `{}`\n", label, url));

    let resp = match client.get(url).send() {
        Ok(r) => r,
        Err(e) => {
            report.push_str(&format!(
                "- **HTTP Error**: `{}`\n- **Status**: Failed at network/TLS layer, did not reach JS execution.\n\n",
                e
            ));
            return (report, String::new());
        }
    };

    let status = resp.status().as_u16();
    let final_url = resp.url().to_string();
    let headers = resp.headers().clone();
    let body = resp.text().unwrap_or_default();
    phase("body fetched");

    report.push_str(&format!("- **Final URL**: `{}`\n", final_url));
    report.push_str(&format!("- **HTTP Status**: `{}`\n", status));
    report.push_str(&format!("- **HTML Size**: `{} bytes`\n", body.len()));

    if let Some(reason) = detect_bot_challenge(status, &headers, &body) {
        report.push_str(&format!("- **Bot Protection**: **YES** — {}\n", reason));
        report.push_str(
            "- **JS Execution**: **blocked at HTTP layer, did not reach JS execution**\n\n",
        );
        return (report, String::new());
    }

    report.push_str("- **Bot Protection**: None detected\n");

    let dom: RcDom = parse_document(RcDom::default(), Default::default())
        .from_utf8()
        .read_from(&mut body.as_bytes())
        .expect("html5ever parse");
    phase("dom parsed");

    let mut scripts = Vec::new();
    collect_all_scripts(&dom.document, &mut scripts);
    report.push_str(&format!("- **Scripts Found**: `{}`\n", scripts.len()));

    let rust_document = noc_spike::dom::parse_html(&body).expect("rust dom parse");
    let rust_node_count = rust_document.node_count();
    let rust_element_count = {
        fn count_elements(
            document: &noc_spike::dom::Document,
            id: noc_spike::dom::NodeId,
        ) -> usize {
            let mut count = matches!(
                document.node(id).map(|node| node.kind()),
                Ok(noc_spike::dom::node::NodeKind::Element(_))
            ) as usize;
            if let Ok(children) = document.children(id) {
                for child in children {
                    count += count_elements(document, *child);
                }
            }
            count
        }
        count_elements(&rust_document, rust_document.root())
    };
    let rust_doc = Rc::new(RefCell::new(rust_document));
    let mut css_text = String::new();
    noc_spike::collect_styles(&dom.document, &mut css_text);
    report.push_str(&format!(
        "- **DOM Elements Registered**: `{}`\n- **DOM Nodes Registered**: `{}`\n\n",
        rust_element_count, rust_node_count
    ));

    let rt = Runtime::new().expect("qjs rt");
    // QuickJS's 256 KiB default cannot cover chatgpt.com's deep rspack module
    // initialization chain, and on Windows the native stack can overflow before
    // QuickJS's check fires. The probe runs on a 64 MiB OS stack and raises the
    // runtime limit to 4 MiB so a genuinely unbounded recursion still fails as a
    // catchable RangeError while legitimate deep module graphs can complete.
    let qjs_stack_limit = std::env::var("NOC_PROBE_QJS_STACK_BYTES")
        .ok()
        .and_then(|raw| raw.parse::<usize>().ok())
        .unwrap_or(4 * 1024 * 1024);
    rt.set_max_stack_size(qjs_stack_limit);
    let timer_deadline: Rc<Cell<Option<Instant>>> = Rc::new(Cell::new(None));
    {
        let deadline = Rc::clone(&timer_deadline);
        rt.set_interrupt_handler(Some(Box::new(move || match deadline.get() {
            Some(d) => Instant::now() >= d,
            None => false,
        })));
    }
    // Recursive module loader: resolves specifiers against each importing
    // module's URL, fetches once per resolved URL, and declares recursively.
    let module_budget = module_budget_from_env();
    let module_state =
        noc_spike::install_module_loader(&rt, &final_url, client.clone(), module_budget.clone());
    let ctx = Context::full(&rt).expect("qjs ctx");

    let mut counts: HashMap<String, usize> = HashMap::new();
    let mut script_logs = Vec::new();
    let mut rendered = String::new();
    let mut drain_notes = Vec::new();
    let mut scheduler_stats = String::new();
    let mut dom_diag = String::new();

    ctx.with(|ctx| {
        load_existing_mocks(&ctx, rust_doc.clone(), &css_text).expect("load mocks");
        let _ = ctx.eval::<(), _>(format!(
            "__set_location_base__({})",
            noc_spike::js_string_literal(&final_url)
        ));

        for (idx, item) in scripts.iter().enumerate() {
            phase(&format!("script #{} start", idx + 1));
            if is_non_js_script_type(item.script_type.as_deref()) {
                script_logs.push(format!(
                    "- `inline #{}` → skipped non-JS `<script type=\"{}\">`",
                    idx + 1,
                    item.script_type.as_deref().unwrap_or("")
                ));
                continue;
            }

            let (desc, module_name, code) = if let Some(src) = &item.src {
                let full_url = resolve_url(&final_url, src);
                match client.get(&full_url).send() {
                    Ok(r) => {
                        let s_status = r.status().as_u16();
                        let s_body = r.text().unwrap_or_default();
                        if s_status >= 400 {
                            script_logs.push(format!("- `{}` → HTTP {}", full_url, s_status));
                            continue;
                        }
                        (
                            format!("{} ({} bytes)", full_url, s_body.len()),
                            full_url,
                            s_body,
                        )
                    }
                    Err(e) => {
                        script_logs.push(format!("- `{}` → fetch error: {}", full_url, e));
                        continue;
                    }
                }
            } else {
                let name = format!("{}#inline-{}", final_url, idx + 1);
                (
                    format!("inline #{}", idx + 1),
                    name,
                    item.inline_body.clone().unwrap_or_default(),
                )
            };

            let as_module = should_eval_as_module(item.script_type.as_deref(), &code);
            let mode_label = if as_module { "module" } else { "script" };

            if std::env::var("NOC_PROBE_DUMP_INLINE").is_ok() {
                let _ = std::fs::write(format!("probe_script_{}.js", idx + 1), &code);
                let origin = item.src.as_deref().unwrap_or("(inline)");
                let _ = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open("probe_scripts.txt")
                    .and_then(|mut f| {
                        use std::io::Write;
                        writeln!(
                            f,
                            "{} {} {}",
                            idx + 1,
                            item.script_type.as_deref().unwrap_or(""),
                            origin
                        )
                    });
            }

            let enter_src = if item.src.is_some() {
                noc_spike::js_string_literal(&module_name)
            } else {
                "null".to_string()
            };
            let enter_body = if item.src.is_some() {
                "null".to_string()
            } else {
                noc_spike::js_string_literal(&code)
            };
            let _ = ctx.eval::<rquickjs::Value, _>(format!(
                "__enter_script__({}, {})",
                enter_src, enter_body
            ));

            let exec_res: Result<(), String> = if as_module {
                match Module::declare(ctx.clone(), module_name.clone(), code.clone()).catch(&ctx) {
                    Ok(module) => {
                        if let Err(e) = noc_spike::set_module_meta_url(&module, &module_name) {
                            Err(format!("set import.meta.url: {e}"))
                        } else {
                            match module.eval().catch(&ctx) {
                                Ok((_module, promise)) => {
                                    let _ = ctx.drain_jobs();
                                    match promise.finish::<rquickjs::Value>().catch(&ctx) {
                                        Ok(_) => Ok(()),
                                        Err(caught) => Err(format_caught(caught)),
                                    }
                                }
                                Err(caught) => Err(format_caught(caught)),
                            }
                        }
                    }
                    Err(caught) => Err(format_caught(caught)),
                }
            } else {
                // Classic scripts share the same global context, in document
                // order, exactly like a real page load. Evaluate them in sloppy
                // mode because rquickjs defaults to strict; browsers allow
                // implicit globals such as `$RB = []` in classic scripts.
                let mut classic_opts = EvalOptions::default();
                classic_opts.strict = false;
                match ctx
                    .eval_with_options::<rquickjs::Value, _>(code.clone(), classic_opts)
                    .catch(&ctx)
                {
                    Ok(_) => {
                        let _ = ctx.drain_jobs();
                        Ok(())
                    }
                    Err(caught) => Err(format_caught(caught)),
                }
            };

            let _ = ctx.eval::<(), _>("__clear_current_script__()");

            match exec_res {
                Ok(_) => {
                    script_logs.push(format!(
                        "- `[{}] {}` → executed without uncaught error",
                        mode_label, desc
                    ));
                }
                Err(err_str) => {
                    let key = extract_missing_api(&err_str, &code);
                    *counts.entry(key).or_insert(0) += 1;
                    script_logs.push(format!(
                        "- `[{}] {}` → threw `{}`",
                        mode_label,
                        desc,
                        err_str.lines().next().unwrap_or(&err_str)
                    ));
                }
            }
            phase(&format!("script #{} end", idx + 1));
        }

        phase("initial drain start");
        drain_notes.push(format!(
            "initial: {}",
            drain_timers(&ctx, timer_deadline.as_ref())
        ));
        phase("initial drain end");

        // All classic/module scripts have run; fire the page lifecycle once.
        phase("domcontentloaded start");
        let _ = ctx.eval::<(), _>("__fire_dom_content_loaded__()");
        let _ = ctx.drain_jobs();
        phase("domcontentloaded end");
        phase("load start");
        let _ = ctx.eval::<(), _>("__fire_load__()");
        let _ = ctx.drain_jobs();
        phase("load end");
        phase("after-load drain start");
        drain_notes.push(format!(
            "after load: {}",
            drain_timers(&ctx, timer_deadline.as_ref())
        ));
        phase("after-load drain end");
        phase("stats start");
        scheduler_stats = ctx
            .eval::<String, _>("__scheduler_stats_json__()")
            .unwrap_or_default();
        dom_diag = ctx
            .eval::<String, _>("__dom_diag_json__()")
            .unwrap_or_default();
        phase("stats end");
        phase("render start");
        rendered = ctx
            .eval::<String, _>("__render_visible_text__()")
            .unwrap_or_default();
        phase("render end");
    });

    {
        let state = module_state.borrow();
        report.push_str("### Module Resolution\n\n");
        report.push_str(&format!(
            "- **Budget**: `{} modules / {} bytes / depth {}`\n",
            module_budget.max_modules, module_budget.max_total_bytes, module_budget.max_depth
        ));
        if state.loaded.is_empty() {
            report.push_str("_No ES modules fetched._\n\n");
        } else {
            report.push_str(&format!(
                "- **Modules fetched**: `{}`\n- **Total module bytes**: `{}`\n- **Max import depth**: `{}`\n",
                state.loaded.len(),
                state.total_bytes,
                state.max_depth
            ));
            if let Some(reason) = &state.stopped_reason {
                report.push_str(&format!("- **Stopped**: `{}`\n", reason));
            }
            report.push('\n');
            let mut modules = state.loaded.clone();
            modules.sort_by(|a, b| a.depth.cmp(&b.depth).then_with(|| a.url.cmp(&b.url)));
            report.push_str("| Depth | Module | Bytes |\n|---|---|---|\n");
            for module in modules {
                report.push_str(&format!(
                    "| {} | `{}` | {} |\n",
                    module.depth, module.url, module.bytes
                ));
            }
            report.push('\n');
        }
    }

    report.push_str("### Timer Drain\n\n");
    for note in &drain_notes {
        report.push_str(&format!("- `{}`\n", note));
    }
    report.push('\n');

    report.push_str("### Scheduler Stats\n\n```json\n");
    report.push_str(&scheduler_stats);
    report.push_str("\n```\n\n");

    report.push_str("### DOM Root Info\n\n```json\n");
    report.push_str(&dom_diag);
    report.push_str("\n```\n\n");

    report.push_str("### Script Execution Log\n\n");
    for line in script_logs {
        report.push_str(&line);
        report.push('\n');
    }
    report.push('\n');

    let mut sorted: Vec<(String, usize)> = counts.into_iter().collect();
    sorted.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    report.push_str("### Missing APIs (deduplicated, sorted by reference count)\n\n");
    if sorted.is_empty() {
        report.push_str("_None recorded._\n\n");
    } else {
        report.push_str("| Count | Missing API / Error |\n|---|---|\n");
        for (api, count) in sorted {
            report.push_str(&format!("| {} | {} |\n", count, api.replace('|', "\\|")));
        }
        report.push('\n');
    }

    (report, rendered)
}

fn main() {
    // Run the probe on a large OS stack. QuickJS executes deep synchronous
    // module-initialisation chains (rspack's `__webpack_require__`) that can
    // exceed the default Windows main-thread stack; a 64 MiB stack lets the
    // runtime's own stack limit produce a catchable RangeError instead of a
    // process-level stack overflow.
    let handle = std::thread::Builder::new()
        .name("probe-main".to_string())
        .stack_size(64 * 1024 * 1024)
        .spawn(run_probe)
        .expect("spawn probe thread");
    if let Err(panic) = handle.join() {
        std::panic::resume_unwind(panic);
    }
}

fn run_probe() {
    let client = reqwest::blocking::Client::builder()
        .use_rustls_tls()
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36")
        .build()
        .expect("reqwest client");

    let mut md = String::from("# Missing APIs & HTTP Probe Report\n\n");
    if let Ok(label) = std::env::var("NOC_PROBE_LABEL") {
        md.push_str(&format!("**Probe run:** `{}`\n\n", label));
    }
    md.push_str("Executed each fetched site's `<script>` tags and external bundles in `rquickjs` (using ES module evaluation when `type=\"module\"` or top-level `import`/`export` is detected, classic script evaluation otherwise) with the current NOC mocks loaded. All classic scripts on a page share one JS context and run in document order; classic scripts are evaluated in sloppy mode so browser-style implicit globals work. The DOM registry is hydrated from the server-parsed HTML, including element, text, and comment nodes with real parent/child links. ES module specifiers are resolved against the importing module's URL, fetched recursively, and cached by resolved URL; a hard budget stops unbounded dependency graphs. A module-level `SyntaxError` can indicate a QuickJS parser limitation on the fetched source rather than a missing browser API.\n\n");

    let chatgpt_only = std::env::var("NOC_PROBE_CHATGPT_ONLY").is_ok();
    let targets: Vec<(String, String)> = if let Ok(url) = std::env::var("NOC_PROBE_URL") {
        let label = format!("Ad-hoc: {}", url);
        vec![(label, url)]
    } else if chatgpt_only {
        vec![(
            "Target 1: chatgpt.com".to_string(),
            "https://chatgpt.com/".to_string(),
        )]
    } else {
        vec![
            (
                "Control Site (TodoMVC React)".to_string(),
                "https://todomvc.com/examples/react/dist/".to_string(),
            ),
            (
                "Target 1: chatgpt.com".to_string(),
                "https://chatgpt.com/".to_string(),
            ),
            (
                "Target 2: claude.ai".to_string(),
                "https://claude.ai/".to_string(),
            ),
            (
                "Target 3: Vue 3 - hoppscotch.io".to_string(),
                "https://hoppscotch.io/".to_string(),
            ),
            (
                "Target 4: SvelteKit - hn.svelte.dev".to_string(),
                "https://hn.svelte.dev/".to_string(),
            ),
            (
                "Target 5: Web Components - vaadin.com".to_string(),
                "https://www.vaadin.com/".to_string(),
            ),
            (
                "Target 6: WebSocket - tradingview.com".to_string(),
                "https://www.tradingview.com/chart/".to_string(),
            ),
            (
                "Target 7: Large non-React SPA - youtube.com".to_string(),
                "https://www.youtube.com/".to_string(),
            ),
        ]
    };

    let render = std::env::var("NOC_PROBE_RENDER").is_ok();
    let target_filter = std::env::var("NOC_PROBE_TARGET").ok();

    for (label, url) in targets {
        if let Some(filter) = &target_filter {
            if !label.contains(filter) && !url.contains(filter) {
                continue;
            }
        }
        eprintln!("[probe] fetching {} ({})", label, url);
        let (site_report, site_rendered) = probe_site(&client, &label, &url);
        md.push_str(&site_report);
        if render {
            println!("{}", site_rendered);
        }
    }

    let output =
        std::env::var("NOC_PROBE_OUTPUT").unwrap_or_else(|_| "missing_apis.md".to_string());
    std::fs::write(&output, &md).expect("write probe report");
    eprintln!("[probe] wrote {} ({} bytes)", output, md.len());
}
