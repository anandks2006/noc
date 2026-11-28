//! Probe real sites (control React app, chatgpt.com, claude.ai):
//!   1. Inspect HTTP layer (status, headers, bot-detection challenge check)
//!   2. Extract <script> tags (src + inline) with html5ever
//!   3. Fetch external bundles and run in rquickjs with existing NOC mocks
//!   4. Catch every JS exception, deduplicate & count missing APIs, write missing_apis.md

use std::collections::HashMap;
use std::default::Default;

use html5ever::driver::parse_document;
use html5ever::tendril::TendrilSink;
use markup5ever_rcdom::{Handle, NodeData, RcDom};
use rquickjs::{CatchResultExt, Context, Function, Runtime};

#[derive(Debug)]
enum ScriptItem {
    External(String),
    Inline(String),
}

fn collect_all_scripts(handle: &Handle, out: &mut Vec<ScriptItem>) {
    match &handle.data {
        NodeData::Element { name, attrs, .. } if &*name.local == "script" => {
            let src = attrs
                .borrow()
                .iter()
                .find(|a| &*a.name.local == "src")
                .map(|a| a.value.to_string());
            if let Some(src_url) = src {
                out.push(ScriptItem::External(src_url));
            } else {
                let mut body = String::new();
                for child in handle.children.borrow().iter() {
                    noc_spike::extract_text_flat(child, &mut body);
                }
                if !body.trim().is_empty() {
                    out.push(ScriptItem::Inline(body));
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

fn resolve_url(base: &str, rel: &str) -> String {
    if rel.starts_with("http://") || rel.starts_with("https://") {
        rel.to_string()
    } else if rel.starts_with("//") {
        format!("https:{}", rel)
    } else if rel.starts_with('/') {
        // extract scheme://host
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

fn detect_bot_challenge(status: u16, headers: &reqwest::header::HeaderMap, body: &str) -> Option<&'static str> {
    if let Some(cf) = headers.get("cf-mitigated") {
        if cf.to_str().unwrap_or("").contains("challenge") {
            return Some("Cloudflare cf-mitigated: challenge header");
        }
    }
    let lower = body.to_lowercase();
    if lower.contains("just a moment...") && (lower.contains("cloudflare") || lower.contains("_cf_chl_opt")) {
        return Some("Cloudflare JS/Turnstile challenge page ('Just a moment...')");
    }
    if lower.contains("enable javascript and cookies to continue") {
        return Some("Cloudflare / bot-protection interstitial ('Enable JavaScript and cookies to continue')");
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
fn extract_missing_api(msg: &str) -> String {
    // e.g. "ReferenceError: 'foo' is not defined" or "ReferenceError: foo is not defined"
    if let Some(rest) = msg.strip_prefix("ReferenceError: ") {
        let ident = rest
            .split(" is not defined")
            .next()
            .unwrap_or(rest)
            .trim()
            .trim_matches('\'');
        return format!("global `{}` (ReferenceError: not defined)", ident);
    }
    // e.g. "TypeError: cannot read property 'foo' of undefined"
    if let Some(idx) = msg.find("cannot read property '") {
        let after = &msg[idx + "cannot read property '".len()..];
        if let Some(end) = after.find('\'') {
            let prop = &after[..end];
            return format!("property `.{}` on undefined/null (TypeError)", prop);
        }
    }
    // e.g. "TypeError: cannot set property 'foo' of undefined"
    if let Some(idx) = msg.find("cannot set property '") {
        let after = &msg[idx + "cannot set property '".len()..];
        if let Some(end) = after.find('\'') {
            let prop = &after[..end];
            return format!("setter `.{}` on undefined/null (TypeError)", prop);
        }
    }
    // e.g. "TypeError: not a function"
    if msg.contains("not a function") {
        return format!("missing function/method ({})", msg.trim());
    }
    msg.lines().next().unwrap_or(msg).to_string()
}

fn load_existing_mocks(ctx: &rquickjs::Ctx<'_>) -> rquickjs::Result<()> {
    let globals = ctx.globals();
    globals.set("__console_log__", Function::new(ctx.clone(), |_msg: String| {})?)?;
    globals.set("setTimeout", Function::new(ctx.clone(), |_cb: rquickjs::Value, _ms: rquickjs::Value| 1usize)?)?;
    globals.set("clearTimeout", Function::new(ctx.clone(), |_id: rquickjs::Value| {})?)?;
    globals.set("__native_fetch__", Function::new(ctx.clone(), |_u: String, _r: rquickjs::Value, _j: rquickjs::Value| {})?)?;

    let bootstrap = r#"
var __inner_text__ = "";
var __body__ = {
    _id: 'body', _tag: 'body', _text: '', _children: [],
    get innerText() { return this._text; }, set innerText(v) { this._text = String(v); __inner_text__ = String(v); },
    get textContent() { return this._text; }, set textContent(v) { this._text = String(v); __inner_text__ = String(v); },
    get innerHTML() { return this._text; }, set innerHTML(v) { this._text = String(v); __inner_text__ = String(v); },
    appendChild: function(node) { this._children.push(node); return node; },
    getAttribute: function() { return null; }, setAttribute: function() {}, style: {}
};
var __created_elements__ = [];
var document = {
    get body() { return __body__; },
    head: { appendChild: function(n) { return n; } },
    getElementById: function() { return __body__; },
    querySelector: function() { return __body__; },
    querySelectorAll: function() { return [__body__]; },
    createElement: function(tag) {
        var el = {
            _tag: String(tag).toLowerCase(), _text: '', _children: [],
            get innerText() { return this._text; }, set innerText(v) { this._text = String(v); },
            get textContent() { return this._text; }, set textContent(v) { this._text = String(v); },
            get innerHTML() { return this._text; }, set innerHTML(v) { this._text = String(v); },
            getAttribute: function() { return null; }, setAttribute: function() {}, style: {},
            appendChild: function(c) { this._children.push(c); return c; }
        };
        __created_elements__.push(el);
        return el;
    },
    createTextNode: function(t) { return { _text: String(t), _tag: '#text' }; }
};
var window = document;
var location = { href: '', protocol: 'https:', hostname: '' };
var navigator = { userAgent: 'NOC/0.1' };
var console = { log: function(){}, error: function(){}, warn: function(){} };
function fetch(url) { return new Promise(function(resolve, reject) {}); }
"#;
    ctx.eval::<(), _>(bootstrap)?;
    Ok(())
}

fn probe_site(client: &reqwest::blocking::Client, label: &str, url: &str) -> String {
    let mut report = String::new();
    report.push_str(&format!("## {}\n\n- **URL**: `{}`\n", label, url));

    let resp = match client.get(url).send() {
        Ok(r) => r,
        Err(e) => {
            report.push_str(&format!("- **HTTP Error**: `{}`\n- **Status**: Failed at network/TLS layer, did not reach JS execution.\n\n", e));
            return report;
        }
    };

    let status = resp.status().as_u16();
    let final_url = resp.url().to_string();
    let headers = resp.headers().clone();
    let body = resp.text().unwrap_or_default();

    report.push_str(&format!("- **Final URL**: `{}`\n", final_url));
    report.push_str(&format!("- **HTTP Status**: `{}`\n", status));
    report.push_str(&format!("- **HTML Size**: `{} bytes`\n", body.len()));

    if let Some(reason) = detect_bot_challenge(status, &headers, &body) {
        report.push_str(&format!("- **Bot Protection**: **YES** — {}\n", reason));
        report.push_str("- **JS Execution**: **blocked at HTTP layer, did not reach JS execution**\n\n");
        return report;
    }

    report.push_str("- **Bot Protection**: None detected\n");

    let dom: RcDom = parse_document(RcDom::default(), Default::default())
        .from_utf8()
        .read_from(&mut body.as_bytes())
        .expect("html5ever parse");

    let mut scripts = Vec::new();
    collect_all_scripts(&dom.document, &mut scripts);
    report.push_str(&format!("- **Scripts Found**: `{}`\n\n", scripts.len()));

    let rt = Runtime::new().expect("qjs rt");
    let ctx = Context::full(&rt).expect("qjs ctx");

    let mut counts: HashMap<String, usize> = HashMap::new();
    let mut script_logs = Vec::new();

    ctx.with(|ctx| {
        load_existing_mocks(&ctx).expect("load mocks");

        for (idx, item) in scripts.iter().enumerate() {
            let (desc, code) = match item {
                ScriptItem::Inline(s) => (format!("inline #{}", idx + 1), s.clone()),
                ScriptItem::External(src) => {
                    let full_url = resolve_url(&final_url, src);
                    match client.get(&full_url).send() {
                        Ok(r) => {
                            let s_status = r.status().as_u16();
                            let s_body = r.text().unwrap_or_default();
                            if s_status >= 400 {
                                script_logs.push(format!("- `{}` → HTTP {}", full_url, s_status));
                                continue;
                            }
                            (format!("{} ({} bytes)", full_url, s_body.len()), s_body)
                        }
                        Err(e) => {
                            script_logs.push(format!("- `{}` → fetch error: {}", full_url, e));
                            continue;
                        }
                    }
                }
            };

            let res = ctx.eval::<rquickjs::Value, _>(code).catch(&ctx);
            match res {
                Ok(_) => {
                    script_logs.push(format!("- `{}` → executed without uncaught error", desc));
                }
                Err(caught) => {
                    let err_str = match caught {
                        rquickjs::CaughtError::Exception(ex) => {
                            let msg: Option<String> = ex.message();
                            let ty: Option<String> = ex.get("name").ok();
                            format!(
                                "{}: {}",
                                ty.unwrap_or_else(|| "Error".to_string()),
                                msg.unwrap_or_else(|| format!("{:?}", ex))
                            )
                        }
                        other => format!("{:?}", other),
                    };
                    let key = extract_missing_api(&err_str);
                    *counts.entry(key).or_insert(0) += 1;
                    script_logs.push(format!("- `{}` → threw `{}`", desc, err_str.lines().next().unwrap_or(&err_str)));
                }
            }
        }
    });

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

    report
}

fn main() {
    let client = reqwest::blocking::Client::builder()
        .use_rustls_tls()
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36")
        .build()
        .expect("reqwest client");

    let mut md = String::from("# Missing APIs & HTTP Probe Report\n\n");
    md.push_str("Executed each fetched site's `<script>` tags and external bundles in `rquickjs` with the current NOC mocks loaded.\n\n");

    let targets = [
        ("Control Site (TodoMVC React)", "https://todomvc.com/examples/react/dist/"),
        ("Target 1: chatgpt.com", "https://chatgpt.com/"),
        ("Target 2: claude.ai", "https://claude.ai/"),
    ];

    for (label, url) in targets {
        eprintln!("[probe] fetching {} ({})", label, url);
        md.push_str(&probe_site(&client, label, url));
    }

    std::fs::write("missing_apis.md", &md).expect("write missing_apis.md");
    eprintln!("[probe] wrote missing_apis.md ({} bytes)", md.len());
}
