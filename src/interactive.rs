//! Live interactive page session for the `noc` TUI.
//!
//! This runs on the same tokio-backed engine as `run_pipeline_inner`: real
//! timers, fetch/streaming bridges, module loader, and event loop. The only
//! interactive-specific part is the JS snapshot/command layer and the driver
//! loop that keeps the page context alive between keypresses.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context as _, Result};
use rquickjs::{CaughtError, Ctx};
use serde::{Deserialize, Serialize};

use crate::InteractiveDriver;

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct ElementInfo {
    pub index: usize,
    pub tag: String,
    #[serde(rename = "type")]
    pub input_type: String,
    pub name: String,
    pub id: String,
    pub label: String,
    pub value: String,
    pub checked: bool,
    #[serde(rename = "selectedIndex")]
    pub selected_index: i32,
    pub options: Vec<OptionInfo>,
    pub disabled: bool,
    pub line: usize,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct OptionInfo {
    pub value: String,
    pub label: String,
    pub selected: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Snapshot {
    pub text: String,
    pub elements: Vec<ElementInfo>,
}

/// Line-based text replacement. The receiver keeps the first `prefix` lines,
/// replaces the middle with `replacement`, and keeps its last `suffix` lines.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct TextPatch {
    pub prefix: usize,
    pub suffix: usize,
    pub replacement: Vec<String>,
}

impl TextPatch {
    pub fn between(old: &str, new: &str) -> Self {
        // Split on '\n' rather than `str::lines()` so trailing empty lines are
        // preserved and `apply` can rebuild the exact original text.
        let old_lines: Vec<&str> = old.split('\n').collect();
        let new_lines: Vec<&str> = new.split('\n').collect();
        let mut prefix = 0usize;
        while prefix < old_lines.len()
            && prefix < new_lines.len()
            && old_lines[prefix] == new_lines[prefix]
        {
            prefix += 1;
        }
        let mut suffix = 0usize;
        while suffix < old_lines.len().saturating_sub(prefix)
            && suffix < new_lines.len().saturating_sub(prefix)
            && old_lines[old_lines.len() - 1 - suffix] == new_lines[new_lines.len() - 1 - suffix]
        {
            suffix += 1;
        }
        let end = new_lines.len() - suffix;
        Self {
            prefix,
            suffix,
            replacement: new_lines[prefix..end]
                .iter()
                .map(|line| line.to_string())
                .collect(),
        }
    }

    pub fn apply(&self, old: &str) -> String {
        let mut lines: Vec<String> = old.split('\n').map(str::to_string).collect();
        let suffix = self.suffix.min(lines.len().saturating_sub(self.prefix));
        let tail: Vec<String> = lines.split_off(lines.len() - suffix);
        lines.truncate(self.prefix.min(lines.len()));
        lines.extend(self.replacement.iter().cloned());
        lines.extend(tail);
        lines.join("\n")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ViewMode {
    #[default]
    Text,
    Visual,
    Reader,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Command {
    Focus(usize),
    Click(usize),
    DoubleClick(usize),
    Toggle(usize),
    Select(usize, i32),
    SetValue(usize, String, bool),
    Submit(usize),
    /// In-page history navigation (negative = back, positive = forward).
    History(i32),
    Navigate(String),
    /// Switch the requested projection and optionally update the viewport used
    /// by Visual mode. The live page session and DOM stay unchanged.
    SetView {
        mode: ViewMode,
        width: u32,
        height: u32,
    },
    Quit,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum UiEvent {
    /// Sent once by the worker before any page event. Lets the parent reject
    /// protocol mismatches and confirm the child reached the engine.
    Ready {
        protocol: u32,
    },
    /// Static content is available before slow timers/modules settle.
    Preview {
        url: String,
        snapshot: Snapshot,
    },
    Loaded {
        url: String,
        snapshot: Snapshot,
    },
    Updated {
        url: String,
        snapshot: Snapshot,
        summary: Option<String>,
    },
    /// Incremental update after `Loaded`: text is a line patch, and elements
    /// are included only when their list changed.
    Patched {
        url: String,
        revision: u64,
        text: TextPatch,
        elements: Option<Vec<ElementInfo>>,
        summary: Option<String>,
    },
    /// Reader-mode article projection extracted from the shared Rust DOM/CSS.
    Reader {
        article: crate::dom::ReaderArticle,
    },
    /// Visual-mode cell-grid projection of the shared Rust layout tree.
    Visual {
        projection: crate::dom::VisualProjection,
    },
    Navigating(String),
    Error(String),
}

/// IPC protocol version. Bump whenever `Command` or `UiEvent` changes shape.
pub const IPC_PROTOCOL_VERSION: u32 = 3;
/// Hard cap for one IPC frame. Prevents a compromised/buggy worker from
/// forcing unbounded parent allocations.
pub const IPC_MAX_FRAME_BYTES: usize = 64 * 1024 * 1024;

pub fn write_frame<W: std::io::Write>(out: &mut W, payload: &[u8]) -> std::io::Result<()> {
    if payload.len() > IPC_MAX_FRAME_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "IPC frame exceeds limit",
        ));
    }
    out.write_all(&(payload.len() as u32).to_be_bytes())?;
    out.write_all(payload)?;
    out.flush()
}

/// Read one length-prefixed frame. `Ok(None)` is a clean EOF at a frame
/// boundary; partial frames and oversized frames are errors.
pub fn read_frame<R: std::io::Read>(input: &mut R) -> std::io::Result<Option<Vec<u8>>> {
    let mut header = [0u8; 4];
    match input.read_exact(&mut header) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let length = u32::from_be_bytes(header) as usize;
    if length > IPC_MAX_FRAME_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("IPC frame too large: {length} bytes"),
        ));
    }
    let mut payload = vec![0u8; length];
    input.read_exact(&mut payload)?;
    Ok(Some(payload))
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct FormField {
    pub name: String,
    pub value: String,
    #[serde(default)]
    pub filename: Option<String>,
    #[serde(default)]
    pub content_type: Option<String>,
    /// Base64 payload for file uploads (multipart only).
    #[serde(default)]
    pub data: Option<String>,
}

/// A native form submission extracted from the page's DOM.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct FormRequest {
    pub method: String,
    pub action: String,
    #[serde(default)]
    pub enctype: String,
    #[serde(default)]
    pub fields: Vec<FormField>,
}

#[derive(Deserialize)]
struct CommandResult {
    #[serde(default)]
    summary: Option<String>,
    #[serde(default)]
    request: Option<FormRequest>,
}

/// Encode submitted fields according to the form's `enctype`.
fn encode_form_body(request: &FormRequest) -> (String, Vec<u8>) {
    let enctype = request.enctype.to_ascii_lowercase();
    if enctype.starts_with("multipart/form-data") {
        let boundary = format!(
            "----nocform{:x}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        );
        let mut body = Vec::new();
        for field in &request.fields {
            body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
            let name = field.name.replace('"', "%22").replace(['\r', '\n'], " ");
            if let Some(filename) = &field.filename {
                let filename = filename.replace('"', "%22").replace(['\r', '\n'], " ");
                body.extend_from_slice(
                    format!(
                        "Content-Disposition: form-data; name=\"{name}\"; filename=\"{filename}\"\r\n"
                    )
                    .as_bytes(),
                );
                let content_type = field
                    .content_type
                    .as_deref()
                    .filter(|value| !value.is_empty())
                    .unwrap_or("application/octet-stream");
                body.extend_from_slice(format!("Content-Type: {content_type}\r\n\r\n").as_bytes());
                if let Some(bytes) = field.data.as_deref().and_then(base64_decode) {
                    body.extend_from_slice(&bytes);
                }
            } else {
                body.extend_from_slice(
                    format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n").as_bytes(),
                );
                body.extend_from_slice(field.value.as_bytes());
            }
            body.extend_from_slice(b"\r\n");
        }
        body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
        (format!("multipart/form-data; boundary={boundary}"), body)
    } else if enctype.starts_with("text/plain") {
        let mut body = String::new();
        for field in &request.fields {
            if field.filename.is_some() {
                continue;
            }
            body.push_str(&field.name);
            body.push('=');
            body.push_str(&field.value);
            body.push_str("\r\n");
        }
        ("text/plain".to_string(), body.into_bytes())
    } else {
        let mut serializer = url::form_urlencoded::Serializer::new(String::new());
        for field in &request.fields {
            if field.filename.is_some() {
                continue;
            }
            serializer.append_pair(&field.name, &field.value);
        }
        (
            "application/x-www-form-urlencoded".to_string(),
            serializer.finish().into_bytes(),
        )
    }
}

fn base64_decode(value: &str) -> Option<Vec<u8>> {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let clean: Vec<u8> = value
        .bytes()
        .filter(|byte| !byte.is_ascii_whitespace() && *byte != b'=')
        .collect();
    if clean.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(clean.len() * 3 / 4);
    for chunk in clean.chunks(4) {
        let mut value = 0u32;
        for (index, byte) in chunk.iter().enumerate() {
            let digit = ALPHABET.iter().position(|candidate| candidate == byte)? as u32;
            value |= digit << (18 - index * 6);
        }
        out.push((value >> 16) as u8);
        if chunk.len() > 2 {
            out.push((value >> 8) as u8);
        }
        if chunk.len() > 3 {
            out.push(value as u8);
        }
    }
    Some(out)
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = &value[i + 1..i + 3];
            if let Ok(byte) = u8::from_str_radix(hex, 16) {
                out.push(byte);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub(crate) fn sanitize_download_filename(name: &str) -> String {
    let base = name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(name)
        .trim()
        .trim_matches('"')
        .trim_matches('.');
    let mut out = String::new();
    for ch in base.chars() {
        if ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '|' | '?' | '*') {
            out.push('_');
        } else {
            out.push(ch);
        }
    }
    let out = out.trim().trim_matches('.').to_string();
    if out.is_empty() || out == "." || out == ".." {
        "download.bin".to_string()
    } else if out.chars().count() > 180 {
        out.chars().take(180).collect()
    } else {
        out
    }
}

pub(crate) fn content_disposition_download_name(disposition: &str) -> Option<String> {
    let trimmed = disposition.trim();
    if !trimmed.to_ascii_lowercase().starts_with("attachment") {
        return None;
    }
    let mut plain = None;
    let mut extended = None;
    for part in trimmed.split(';').skip(1) {
        let Some((key, value)) = part.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim().trim_matches('"');
        if key == "filename*" {
            let decoded = match value.split_once("''") {
                Some((_, encoded)) => percent_decode(encoded),
                None => percent_decode(value),
            };
            extended = Some(decoded);
        } else if key == "filename" {
            plain = Some(value.to_string());
        }
    }
    let name = extended
        .filter(|name| !name.trim().is_empty())
        .or(plain)
        .unwrap_or_else(|| "download.bin".to_string());
    Some(sanitize_download_filename(&name))
}

pub(crate) fn downloads_directory() -> std::path::PathBuf {
    if let Ok(dir) = std::env::var("NOC_DOWNLOADS_DIR") {
        if !dir.trim().is_empty() {
            return std::path::PathBuf::from(dir);
        }
    }
    if let Ok(profile) = std::env::var("NOC_PROFILE_DIR") {
        if !profile.trim().is_empty() {
            return std::path::PathBuf::from(profile).join("downloads");
        }
    }
    std::env::temp_dir().join("noc-downloads")
}

pub(crate) fn save_download_to_dir(
    dir: &std::path::Path,
    filename: &str,
    bytes: &[u8],
) -> Result<std::path::PathBuf> {
    std::fs::create_dir_all(dir)?;
    let safe = sanitize_download_filename(filename);
    let mut path = dir.join(&safe);
    if path.exists() {
        let stem = std::path::Path::new(&safe)
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("download");
        let extension = std::path::Path::new(&safe)
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| format!(".{ext}"))
            .unwrap_or_default();
        for index in 1..10_000 {
            path = dir.join(format!("{stem} ({index}){extension}"));
            if !path.exists() {
                break;
            }
        }
    }
    std::fs::write(&path, bytes)?;
    Ok(path)
}

fn escape_download_html(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Fetch a document with GET, or replay a native form POST. Returns the final
/// URL (after redirects) and the body. HTTP error bodies are returned, as a
/// browser would render them; only transport failures abort the session.
fn render_downloads_index(dir: &std::path::Path) -> String {
    let mut entries: Vec<String> = std::fs::read_dir(dir)
        .ok()
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| {
            let metadata = entry.metadata().ok()?;
            if !metadata.is_file() {
                return None;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            Some(format!(
                "<li>{} ({} bytes)</li>",
                escape_download_html(&name),
                metadata.len()
            ))
        })
        .collect();
    entries.sort();
    let listing = if entries.is_empty() {
        "<li>No downloads yet.</li>".to_string()
    } else {
        entries.join("")
    };
    format!(
        "<!doctype html><html><head><title>Downloads</title></head><body>\
         <h1>Downloads</h1><ul>{listing}</ul></body></html>"
    )
}

fn fetch_document(url: &str, post: Option<&FormRequest>) -> Result<(String, String)> {
    if post.is_none() && url.starts_with("noc-downloads:") {
        return Ok((
            url.to_string(),
            render_downloads_index(&downloads_directory()),
        ));
    }
    if post.is_none() {
        if let Some(path) = url.strip_prefix("file://") {
            return Ok((url.to_string(), std::fs::read_to_string(path)?));
        }
    }
    if let Some(reason) = crate::security::request_blocked_reason(url) {
        anyhow::bail!("{reason}: {url}");
    }
    let client = crate::shared_blocking_client();
    let request = match post {
        Some(post) => {
            let (content_type, body) = encode_form_body(post);
            client
                .post(url)
                .header(reqwest::header::CONTENT_TYPE, content_type)
                .body(body)
        }
        None => client.get(url),
    };
    // Top-level document requests are navigations, not API calls. Sites
    // frequently negotiate a server-rendered shell/form only when the browser
    // navigation headers are present (for example, Claude's login page serves
    // its real form document only for `Accept: text/html` + `Sec-Fetch-Mode:
    // navigate`).
    let request = request
        .header(
            reqwest::header::ACCEPT,
            "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,*/*;q=0.8",
        )
        .header(reqwest::header::ACCEPT_LANGUAGE, "en-US,en;q=0.9")
        .header("Sec-Fetch-Dest", "document")
        .header("Sec-Fetch-Mode", "navigate")
        .header("Sec-Fetch-Site", "none")
        .header("Sec-Fetch-User", "?1")
        .header("Upgrade-Insecure-Requests", "1");
    let resp = request.send()?;
    let status = resp.status();
    let final_url = resp.url().to_string();
    let headers = resp.headers().clone();
    let raw = resp.bytes()?.to_vec();
    let decoded = crate::decode_http_content_encoding(&headers, raw)?;
    if status.is_success() {
        if let Some(filename) = headers
            .get(reqwest::header::CONTENT_DISPOSITION)
            .and_then(|value| value.to_str().ok())
            .and_then(content_disposition_download_name)
        {
            let dir = downloads_directory();
            let path = save_download_to_dir(&dir, &filename, &decoded)?;
            let display_path = path.display().to_string();
            let html = format!(
                "<!doctype html><html><head><title>Downloaded {}</title></head><body>\
                 <h1>Download complete</h1><p>Downloaded {} ({} bytes) to {}</p></body></html>",
                escape_download_html(&filename),
                escape_download_html(&filename),
                decoded.len(),
                escape_download_html(&display_path),
            );
            return Ok((final_url, html));
        }
    }
    let body = String::from_utf8_lossy(&decoded).into_owned();
    if !status.is_success() {
        eprintln!(
            "[noc-session] HTTP {} for {} (rendering error body)",
            status.as_u16(),
            final_url
        );
    }
    Ok((final_url, body))
}

#[derive(Deserialize)]
struct ControlScan {
    #[serde(default)]
    elements: Vec<ElementInfo>,
}

fn snapshot_with_page(
    ctx: &Ctx<'_>,
    document: Option<&Rc<RefCell<crate::dom::Document>>>,
    stylesheet: Option<&crate::dom::Stylesheet>,
) -> Result<Snapshot> {
    // Evaluate the JS control scan before borrowing the Rust document: the
    // scan registers controls via a native binding that mutates the document.
    let guard = crate::ScriptBudgetGuard::arm_snapshot();
    let result = ctx.eval::<String, _>("__interactive_render__()");
    let tripped = crate::budget_tripped();
    drop(guard);
    if tripped {
        return Err(crate::page_unresponsive_error("snapshot"));
    }
    let raw = result.map_err(|e| anyhow!("snapshot: {}", CaughtError::from_error(ctx, e)))?;
    let mut scan: ControlScan =
        serde_json::from_str(&raw).context("parse interactive control scan")?;
    let (Some(document), Some(stylesheet)) = (document, stylesheet) else {
        return Err(anyhow!("page document not bound for snapshot"));
    };
    let document = document.borrow();
    let projection = crate::dom::project_text(&document, stylesheet, (1200, 800));
    for element in &mut scan.elements {
        if let Some(&line) = projection.control_lines.get(&element.index) {
            element.line = line;
        }
    }
    Ok(Snapshot {
        text: projection.text,
        elements: scan.elements,
    })
}

fn run_command(ctx: &Ctx<'_>, command: Command) -> Result<(Option<String>, Option<FormRequest>)> {
    let upload_command = matches!(&command, Command::SetValue(..) | Command::Click(..));
    let code = match command {
        Command::Focus(i) => format!("__interactive_focus__({i})"),
        Command::Click(i) => format!("__interactive_click__({i})"),
        Command::DoubleClick(i) => format!("__interactive_double_click__({i})"),
        Command::Toggle(i) => format!("__interactive_toggle__({i})"),
        Command::Select(i, delta) => format!("__interactive_select__({i}, {delta})"),
        Command::SetValue(i, value, submit) => format!(
            "__interactive_set_value__({i}, {}, {})",
            crate::js_string_literal(&value),
            submit
        ),
        Command::Submit(i) => format!("__interactive_submit__({i})"),
        Command::History(delta) => format!("__interactive_history__({delta})"),
        Command::Navigate(_) => return Ok((None, None)),
        Command::SetView { .. } => return Ok((None, None)),
        Command::Quit => return Ok((None, None)),
    };
    if upload_command {
        crate::dom::js_bindings::set_upload_command_active(true);
    }
    let guard = crate::ScriptBudgetGuard::arm();
    let result = ctx.eval::<String, _>(code);
    if upload_command {
        crate::dom::js_bindings::set_upload_command_active(false);
    }
    let tripped = crate::budget_tripped();
    drop(guard);
    if tripped {
        return Err(crate::page_unresponsive_error("command"));
    }
    let raw = result.map_err(|e| anyhow!("command: {}", CaughtError::from_error(ctx, e)))?;
    let drain_guard = crate::ScriptBudgetGuard::arm();
    let _ = ctx.drain_jobs();
    let tripped = crate::budget_tripped();
    drop(drain_guard);
    if tripped {
        return Err(crate::page_unresponsive_error("command microtask"));
    }
    Ok(serde_json::from_str::<CommandResult>(&raw)
        .map(|r| (r.summary, r.request))
        .unwrap_or((None, None)))
}

fn resolve_form_action(base: &str, action: &str) -> String {
    let action = action.trim();
    if action.is_empty() {
        return base.to_string();
    }
    match url::Url::parse(base)
        .ok()
        .and_then(|base| base.join(action).ok())
    {
        Some(mut url) => {
            // Form submissions never carry a fragment to the server.
            url.set_fragment(None);
            url.to_string()
        }
        None => action.to_string(),
    }
}

enum PageControl {
    Command(Command),
    Resume,
    Quit,
}

enum OrchestratorMsg {
    Command(Command),
    Navigate {
        page_id: u64,
        url: String,
        pending_post: Option<FormRequest>,
    },
    PageUrl {
        page_id: u64,
        requested: String,
        final_url: String,
    },
    PageClosed {
        page_id: u64,
    },
}

struct SessionDriver<'a> {
    page_id: u64,
    url: String,
    rx: &'a Receiver<PageControl>,
    tx: &'a SyncSender<UiEvent>,
    orch_tx: &'a Sender<OrchestratorMsg>,
    /// Last `__dom_version__` reflected in a snapshot we sent.
    last_version: u64,
    /// Throttles background redraws so animation loops cannot saturate the UI.
    last_push: Instant,
    last_snapshot: Option<Snapshot>,
    revision: u64,
    page_document: Option<Rc<RefCell<crate::dom::Document>>>,
    page_stylesheet: Option<crate::dom::Stylesheet>,
    view_mode: ViewMode,
    viewport: (u32, u32),
}

/// Background updates are coalesced to at most one snapshot per this window.
const BACKGROUND_PUSH_INTERVAL: Duration = Duration::from_millis(80);

fn dom_version(ctx: &Ctx<'_>) -> u64 {
    ctx.eval::<f64, _>("__dom_version__")
        .map(|v| v.max(0.0) as u64)
        .unwrap_or(0)
}

impl SessionDriver<'_> {
    fn suspend_after_navigation(
        &mut self,
        url: String,
        pending_post: Option<FormRequest>,
        notify: bool,
    ) {
        if notify {
            let _ = self.tx.send(UiEvent::Navigating(url.clone()));
        }
        let _ = self.orch_tx.send(OrchestratorMsg::Navigate {
            page_id: self.page_id,
            url,
            pending_post,
        });
    }

    fn take_snapshot(&self, ctx: &Ctx<'_>) -> Result<Snapshot> {
        snapshot_with_page(
            ctx,
            self.page_document.as_ref(),
            self.page_stylesheet.as_ref(),
        )
    }

    /// Send the smallest update the UI can apply. The first update after
    /// `Loaded` (or a forced full refresh) sends a full snapshot; later updates
    /// send a line patch and include elements only when they changed.
    fn publish(&mut self, ctx: &Ctx<'_>, summary: Option<String>, force_full: bool) -> Result<()> {
        let snapshot = self.take_snapshot(ctx)?;
        if !force_full {
            if let Some(previous) = &self.last_snapshot {
                let text_changed = previous.text != snapshot.text;
                let elements_changed = previous.elements != snapshot.elements;
                if !text_changed && !elements_changed && summary.is_none() {
                    return Ok(());
                }
                self.revision += 1;
                let text = TextPatch::between(&previous.text, &snapshot.text);
                let elements = elements_changed.then(|| snapshot.elements.clone());
                let event = UiEvent::Patched {
                    url: self.url.clone(),
                    revision: self.revision,
                    text,
                    elements,
                    summary,
                };
                self.last_snapshot = Some(snapshot);
                let _ = self.tx.send(event);
                self.publish_projection();
                return Ok(());
            }
        }
        self.revision = 0;
        self.last_snapshot = Some(snapshot.clone());
        let _ = self.tx.send(UiEvent::Updated {
            url: self.url.clone(),
            snapshot,
            summary,
        });
        self.publish_projection();
        Ok(())
    }

    fn publish_projection(&mut self) {
        if self.view_mode == ViewMode::Text {
            return;
        }
        let Some(document) = self.page_document.clone() else {
            return;
        };
        let Some(stylesheet) = self.page_stylesheet.clone() else {
            return;
        };
        let event = {
            let document = document.borrow();
            match self.view_mode {
                ViewMode::Text => return,
                ViewMode::Reader => UiEvent::Reader {
                    article: crate::dom::extract_reader(&document, &stylesheet),
                },
                ViewMode::Visual => UiEvent::Visual {
                    projection: crate::dom::project_visual(&document, &stylesheet, self.viewport),
                },
            }
        };
        let _ = self.tx.send(event);
    }
}

impl InteractiveDriver for SessionDriver<'_> {
    fn bind_page(&mut self, document: Rc<RefCell<crate::dom::Document>>, css_text: String) {
        self.page_document = Some(document);
        self.page_stylesheet = Some(crate::dom::parse_stylesheet(&css_text));
    }

    fn on_preview(&mut self, ctx: &Ctx<'_>) -> Result<()> {
        let snap = self.take_snapshot(ctx)?;
        let _ = self.tx.send(UiEvent::Preview {
            url: self.url.clone(),
            snapshot: snap,
        });
        Ok(())
    }

    fn on_ready(
        &mut self,
        ctx: &Ctx<'_>,
        navigation: &Rc<RefCell<Option<String>>>,
        pump: &mut dyn FnMut() -> Result<()>,
    ) -> Result<()> {
        let mut suspended = false;
        if let Some(next) = navigation.borrow_mut().take() {
            self.suspend_after_navigation(next, None, true);
            suspended = true;
        }
        if !suspended {
            let version = dom_version(ctx);
            let snap = self.take_snapshot(ctx)?;
            self.revision = 0;
            self.last_snapshot = Some(snap.clone());
            if self
                .tx
                .send(UiEvent::Loaded {
                    url: self.url.clone(),
                    snapshot: snap,
                })
                .is_err()
            {
                return Ok(());
            }
            self.last_version = version;
            self.last_push = Instant::now();
        }
        loop {
            if suspended {
                match self.rx.recv() {
                    Ok(PageControl::Resume) => {
                        suspended = false;
                        let version = dom_version(ctx);
                        let snap = self.take_snapshot(ctx)?;
                        self.revision = 0;
                        self.last_snapshot = Some(snap.clone());
                        if self
                            .tx
                            .send(UiEvent::Loaded {
                                url: self.url.clone(),
                                snapshot: snap,
                            })
                            .is_err()
                        {
                            return Ok(());
                        }
                        self.last_version = version;
                        self.last_push = Instant::now();
                    }
                    Ok(PageControl::Quit) | Ok(PageControl::Command(Command::Quit)) | Err(_) => {
                        return Ok(());
                    }
                    Ok(PageControl::Command(_)) => {}
                }
                continue;
            }
            match self.rx.recv_timeout(Duration::from_millis(10)) {
                Ok(PageControl::Quit) => return Ok(()),
                Ok(PageControl::Resume) => continue,
                Ok(PageControl::Command(Command::Quit)) => return Ok(()),
                Ok(PageControl::Command(Command::SetView {
                    mode,
                    width,
                    height,
                })) => {
                    self.view_mode = mode;
                    self.viewport = (width.max(1), height.max(1));
                    self.publish_projection();
                }
                Ok(PageControl::Command(Command::Navigate(url))) => {
                    self.suspend_after_navigation(url, None, false);
                    suspended = true;
                }
                Ok(PageControl::Command(command)) => {
                    let is_focus = matches!(&command, Command::Focus(_));
                    let (summary, request) = run_command(ctx, command)?;
                    if is_focus {
                        continue;
                    }
                    if let Some(request) = request {
                        if !request.method.eq_ignore_ascii_case("GET") {
                            let action = resolve_form_action(&self.url, &request.action);
                            self.suspend_after_navigation(
                                action.clone(),
                                Some(FormRequest { action, ..request }),
                                true,
                            );
                            suspended = true;
                            continue;
                        }
                    }
                    pump()?;
                    if let Some(next) = navigation.borrow_mut().take() {
                        self.suspend_after_navigation(next, None, true);
                        suspended = true;
                        continue;
                    }
                    let version = dom_version(ctx);
                    self.publish(ctx, summary, false)?;
                    self.last_version = version;
                    self.last_push = Instant::now();
                    if std::env::var_os("NOC_TRACE_EVENTS").is_some() {
                        eprintln!("[driver] command snapshot version={version}");
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    pump()?;
                    if let Some(next) = navigation.borrow_mut().take() {
                        self.suspend_after_navigation(next, None, true);
                        suspended = true;
                        continue;
                    }
                    // Background mutations (timers, fetch callbacks, streamed
                    // updates) redraw without a keypress.
                    let version = dom_version(ctx);
                    if version != self.last_version
                        && self.last_push.elapsed() >= BACKGROUND_PUSH_INTERVAL
                    {
                        self.last_version = version;
                        self.last_push = Instant::now();
                        if std::env::var_os("NOC_TRACE_EVENTS").is_some() {
                            eprintln!("[driver] background snapshot version={version}");
                        }
                        self.publish(ctx, None, false)?;
                    }
                }
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            }
        }
    }
}
/// Drive a live page session on the current thread. The caller should run this
/// on a large-stack thread.
///
/// This compatibility wrapper accepts an unbounded sender (used by tests and
/// embedders). The worker process uses [`run_session_bounded`] so a slow parent
/// applies backpressure instead of growing an unbounded event queue.
pub fn run_session(start_url: String, rx: Receiver<Command>, tx: Sender<UiEvent>) {
    let (bounded_tx, bounded_rx) = std::sync::mpsc::sync_channel(16);
    let forward = std::thread::Builder::new()
        .name("noc-event-forward".to_string())
        .spawn(move || {
            for event in bounded_rx {
                if tx.send(event).is_err() {
                    break;
                }
            }
        });
    run_session_bounded(start_url, rx, bounded_tx);
    if let Ok(forward) = forward {
        let _ = forward.join();
    }
}

/// Drive a live page session with a bounded event channel.
struct LivePage {
    tx: Sender<PageControl>,
    urls: Vec<String>,
    handle: Option<std::thread::JoinHandle<()>>,
}

fn spawn_live_page(
    page_id: u64,
    url: String,
    pending_post: Option<FormRequest>,
    orch_tx: Sender<OrchestratorMsg>,
    evt_tx: SyncSender<UiEvent>,
) -> LivePage {
    let (ctrl_tx, ctrl_rx) = mpsc::channel::<PageControl>();
    let orch = orch_tx.clone();
    let evt = evt_tx.clone();
    let thread_url = url.clone();
    let handle = std::thread::Builder::new()
        .name(format!("noc-live-page-{page_id}"))
        .stack_size(crate::PIPELINE_THREAD_STACK_SIZE)
        .spawn(move || {
            let (final_url, html) = match fetch_document(&thread_url, pending_post.as_ref()) {
                Ok(page) => page,
                Err(e) => {
                    let _ = evt.send(UiEvent::Error(crate::describe_pipeline_error(&e)));
                    let _ = orch.send(OrchestratorMsg::PageClosed { page_id });
                    return;
                }
            };
            let _ = orch.send(OrchestratorMsg::PageUrl {
                page_id,
                requested: thread_url.clone(),
                final_url: final_url.clone(),
            });
            let mut driver = SessionDriver {
                page_id,
                url: final_url.clone(),
                rx: &ctrl_rx,
                tx: &evt,
                orch_tx: &orch,
                last_version: 0,
                last_push: Instant::now(),
                last_snapshot: None,
                revision: 0,
                page_document: None,
                page_stylesheet: None,
                view_mode: ViewMode::Text,
                viewport: (80, 24),
            };
            let outcome =
                crate::run_interactive_page(&html, &final_url, &mut driver, INTERACTIVE_JS);
            if let Err(e) = outcome {
                let _ = evt.send(UiEvent::Error(crate::describe_pipeline_error(&e)));
            }
            let _ = orch.send(OrchestratorMsg::PageClosed { page_id });
        })
        .expect("spawn live page thread");
    LivePage {
        tx: ctrl_tx,
        urls: vec![url],
        handle: Some(handle),
    }
}

fn shutdown_live_pages(pages: &mut HashMap<u64, LivePage>) {
    for page in pages.values_mut() {
        let _ = page.tx.send(PageControl::Quit);
    }
    for page in pages.values_mut() {
        if let Some(handle) = page.handle.take() {
            let _ = handle.join();
        }
    }
    pages.clear();
}

/// Drive a live session with a per-page live context cache. Navigating away
/// suspends the current page thread (keeping its QuickJS runtime, Rust DOM,
/// timers and JS state alive); navigating back resumes that exact context
/// instead of refetching/re-executing the page.
pub fn run_session_bounded(start_url: String, rx: Receiver<Command>, tx: SyncSender<UiEvent>) {
    let (orch_tx, orch_rx) = mpsc::channel::<OrchestratorMsg>();
    let router_tx = orch_tx.clone();
    let _router = std::thread::Builder::new()
        .name("noc-cmd-router".to_string())
        .spawn(move || {
            for command in rx {
                if router_tx.send(OrchestratorMsg::Command(command)).is_err() {
                    break;
                }
            }
        })
        .ok();

    let mut pages: HashMap<u64, LivePage> = HashMap::new();
    let mut url_to_page: HashMap<String, u64> = HashMap::new();
    let mut next_page_id = 1u64;
    let first_id = next_page_id;
    next_page_id += 1;
    pages.insert(
        first_id,
        spawn_live_page(first_id, start_url, None, orch_tx.clone(), tx.clone()),
    );
    let mut active_page: Option<u64> = Some(first_id);

    while let Ok(message) = orch_rx.recv() {
        match message {
            OrchestratorMsg::Command(Command::Quit) => {
                shutdown_live_pages(&mut pages);
                return;
            }
            OrchestratorMsg::Command(command) => {
                if let Some(page_id) = active_page {
                    if let Some(page) = pages.get(&page_id) {
                        if page.tx.send(PageControl::Command(command)).is_err() {
                            active_page = None;
                        }
                    }
                }
            }
            OrchestratorMsg::Navigate {
                page_id,
                url,
                pending_post,
            } => {
                if active_page != Some(page_id) {
                    continue;
                }
                if pending_post.is_none() {
                    if let Some(&cached_id) = url_to_page.get(&url) {
                        if cached_id != page_id {
                            if let Some(cached) = pages.get(&cached_id) {
                                if cached.tx.send(PageControl::Resume).is_ok() {
                                    active_page = Some(cached_id);
                                    continue;
                                }
                            }
                        }
                    }
                }
                let new_id = next_page_id;
                next_page_id += 1;
                let page = spawn_live_page(new_id, url, pending_post, orch_tx.clone(), tx.clone());
                pages.insert(new_id, page);
                active_page = Some(new_id);
            }
            OrchestratorMsg::PageUrl {
                page_id,
                requested,
                final_url,
            } => {
                if let Some(page) = pages.get_mut(&page_id) {
                    if !page.urls.contains(&requested) {
                        page.urls.push(requested.clone());
                    }
                    if !page.urls.contains(&final_url) {
                        page.urls.push(final_url.clone());
                    }
                }
                url_to_page.insert(requested, page_id);
                url_to_page.insert(final_url, page_id);
            }
            OrchestratorMsg::PageClosed { page_id } => {
                if let Some(page) = pages.remove(&page_id) {
                    for url in page.urls {
                        if url_to_page.get(&url) == Some(&page_id) {
                            url_to_page.remove(&url);
                        }
                    }
                    if let Some(handle) = page.handle {
                        let _ = handle.join();
                    }
                }
                if active_page == Some(page_id) {
                    shutdown_live_pages(&mut pages);
                    return;
                }
            }
        }
    }
}
/// Entry point for `noc --page-worker <url>`.
///
/// The child process runs the whole page engine. It reads line-delimited JSON
/// [`Command`] values on stdin and writes line-delimited JSON [`UiEvent`]
/// values on stdout; all diagnostic logging stays on stderr so it can never
/// corrupt the protocol. When stdin closes (parent died), it asks the session
/// to quit so an orphaned worker cannot linger on Unix.
pub fn run_page_worker(start_url: String) {
    apply_worker_limits();

    // Bounded: a slow parent applies backpressure instead of letting snapshots
    // pile up in the worker.
    let (cmd_tx, cmd_rx) = std::sync::mpsc::sync_channel::<Command>(64);
    let (evt_tx, evt_rx) = std::sync::mpsc::sync_channel::<UiEvent>(8);

    // stdout is reserved for length-prefixed protocol frames.
    let writer = std::thread::Builder::new()
        .name("noc-worker-out".to_string())
        .spawn(move || {
            let stdout = std::io::stdout();
            let mut out = std::io::BufWriter::new(stdout.lock());
            for event in evt_rx {
                let encoded = match serde_json::to_vec(&event) {
                    Ok(bytes) => bytes,
                    Err(e) => {
                        eprintln!("[noc-worker] encode event: {e}");
                        continue;
                    }
                };
                // Never let one pathological snapshot allocate unbounded parent
                // memory; replace oversized events with a compact error.
                let encoded = if encoded.len() > crate::interactive::IPC_MAX_FRAME_BYTES {
                    serde_json::to_vec(&UiEvent::Error(format!(
                        "page snapshot exceeded IPC limit ({} bytes)",
                        encoded.len()
                    )))
                    .unwrap_or_default()
                } else {
                    encoded
                };
                if write_frame(&mut out, &encoded).is_err() {
                    break;
                }
            }
        });

    let _reader = std::thread::Builder::new()
        .name("noc-worker-in".to_string())
        .spawn(move || {
            let stdin = std::io::stdin();
            let mut stdin = stdin.lock();
            loop {
                match read_frame(&mut stdin) {
                    Ok(Some(payload)) => match serde_json::from_slice::<Command>(&payload) {
                        Ok(Command::Quit) => {
                            let _ = cmd_tx.send(Command::Quit);
                            break;
                        }
                        Ok(command) => {
                            if cmd_tx.send(command).is_err() {
                                break;
                            }
                        }
                        Err(e) => eprintln!("[noc-worker] bad command: {e}"),
                    },
                    Ok(None) => break,
                    Err(e) => {
                        eprintln!("[noc-worker] stdin frame: {e}");
                        break;
                    }
                }
            }
            // EOF means the parent is gone or stopping: do not outlive it.
            let _ = cmd_tx.send(Command::Quit);
        });

    let _ = evt_tx.send(UiEvent::Ready {
        protocol: IPC_PROTOCOL_VERSION,
    });
    run_session_bounded(start_url, cmd_rx, evt_tx);
    eprintln!("[noc-worker] session finished");
    if let Ok(writer) = writer {
        let _ = writer.join();
    }
    eprintln!("[noc-worker] output flushed");
}

/// Worker-side resource limits, applied before the engine starts.
///
/// These are containment, not the JS heap budget. `NOC_WORKER_MEMORY_MB`
/// bounds address space on Unix (`0` disables); on Windows the parent sets the
/// same cap through a job object. `NOC_WORKER_CPU_SECONDS` optionally caps
/// cumulative CPU time on Unix.
fn apply_worker_limits() {
    #[cfg(unix)]
    unsafe {
        let memory_mb = std::env::var("NOC_WORKER_MEMORY_MB")
            .ok()
            .and_then(|value| value.trim().parse::<u64>().ok())
            .unwrap_or(3072);
        if memory_mb > 0 {
            let bytes = memory_mb.saturating_mul(1024 * 1024) as libc::rlim_t;
            let limit = libc::rlimit {
                rlim_cur: bytes,
                rlim_max: bytes,
            };
            if libc::setrlimit(libc::RLIMIT_AS, &limit) != 0 {
                eprintln!("[noc-worker] could not set RLIMIT_AS");
            }
        }
        if let Some(seconds) = std::env::var("NOC_WORKER_CPU_SECONDS")
            .ok()
            .and_then(|value| value.trim().parse::<u64>().ok())
            .filter(|seconds| *seconds > 0)
        {
            let limit = libc::rlimit {
                rlim_cur: seconds as libc::rlim_t,
                rlim_max: (seconds + 1) as libc::rlim_t,
            };
            if libc::setrlimit(libc::RLIMIT_CPU, &limit) != 0 {
                eprintln!("[noc-worker] could not set RLIMIT_CPU");
            }
        }
        // No core dumps (they can contain page data) and no same-user ptrace.
        let no_core = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        let _ = libc::setrlimit(libc::RLIMIT_CORE, &no_core);
        let _ = libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0);
    }
    #[cfg(target_os = "linux")]
    {
        install_landlock_write_restriction();
        install_seccomp_filter();
    }
}

/// Linux: restrict filesystem writes to the profile/temp directories with
/// Landlock (ABI v1+). Reads stay available so TLS/system libraries and
/// file:// assets keep working; kernels without Landlock continue with the
/// process/seccomp boundary. Set NOC_LANDLOCK=0 to disable explicitly.
#[cfg(target_os = "linux")]
fn install_landlock_write_restriction() {
    if std::env::var("NOC_LANDLOCK").is_ok_and(|value| value == "0") {
        return;
    }
    const SYS_LANDLOCK_CREATE_RULESET: libc::c_long = 444;
    const SYS_LANDLOCK_ADD_RULE: libc::c_long = 445;
    const SYS_LANDLOCK_RESTRICT_SELF: libc::c_long = 446;
    const LANDLOCK_CREATE_RULESET_VERSION: u32 = 1;
    const LANDLOCK_RULE_PATH_BENEATH: u32 = 1;
    const WRITE_FILE: u64 = 1 << 1;
    const REMOVE_DIR: u64 = 1 << 4;
    const REMOVE_FILE: u64 = 1 << 5;
    const MAKE_CHAR: u64 = 1 << 6;
    const MAKE_DIR: u64 = 1 << 7;
    const MAKE_REG: u64 = 1 << 8;
    const MAKE_SOCK: u64 = 1 << 9;
    const MAKE_FIFO: u64 = 1 << 10;
    const MAKE_BLOCK: u64 = 1 << 11;
    const MAKE_SYM: u64 = 1 << 12;
    const REFER: u64 = 1 << 13;
    const TRUNCATE: u64 = 1 << 14;

    #[repr(C)]
    struct RulesetAttr {
        handled_access_fs: u64,
    }
    #[repr(C)]
    struct PathBeneathAttr {
        allowed_access: u64,
        parent_fd: i32,
    }

    let abi = unsafe {
        libc::syscall(
            SYS_LANDLOCK_CREATE_RULESET,
            std::ptr::null::<RulesetAttr>(),
            0usize,
            LANDLOCK_CREATE_RULESET_VERSION,
        )
    };
    if abi < 1 {
        return;
    }
    let mut handled = WRITE_FILE
        | REMOVE_DIR
        | REMOVE_FILE
        | MAKE_CHAR
        | MAKE_DIR
        | MAKE_REG
        | MAKE_SOCK
        | MAKE_FIFO
        | MAKE_BLOCK
        | MAKE_SYM;
    if abi >= 2 {
        handled |= REFER;
    }
    if abi >= 3 {
        handled |= TRUNCATE;
    }
    let attr = RulesetAttr {
        handled_access_fs: handled,
    };
    let ruleset_fd = unsafe {
        libc::syscall(
            SYS_LANDLOCK_CREATE_RULESET,
            &attr as *const RulesetAttr,
            std::mem::size_of::<RulesetAttr>(),
            0u32,
        )
    };
    if ruleset_fd < 0 {
        return;
    }
    let ruleset_fd = ruleset_fd as i32;
    let mut allowed_paths = Vec::new();
    if let Some(profile) = std::env::var_os("NOC_PROFILE_DIR") {
        allowed_paths.push(std::path::PathBuf::from(profile));
    }
    allowed_paths.push(std::env::temp_dir());
    for path in allowed_paths {
        let Ok(cpath) = std::ffi::CString::new(path.to_string_lossy().as_bytes()) else {
            continue;
        };
        let fd = unsafe { libc::open(cpath.as_ptr(), libc::O_PATH | libc::O_CLOEXEC) };
        if fd < 0 {
            continue;
        }
        let rule = PathBeneathAttr {
            allowed_access: handled,
            parent_fd: fd,
        };
        unsafe {
            libc::syscall(
                SYS_LANDLOCK_ADD_RULE,
                ruleset_fd,
                LANDLOCK_RULE_PATH_BENEATH,
                &rule as *const PathBeneathAttr,
                0u32,
            );
            libc::close(fd);
        }
    }
    unsafe {
        libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0);
        libc::syscall(SYS_LANDLOCK_RESTRICT_SELF, ruleset_fd, 0u32);
        libc::close(ruleset_fd);
    }
}

/// Linux: deny process creation, namespace/mount manipulation, tracing, and
/// other escape-oriented syscalls. Threads (`clone`) and network requests stay
/// available. Best-effort: kernels without seccomp continue with rlimits and
/// the Job/parent supervision boundary.
#[cfg(target_os = "linux")]
fn install_seccomp_filter() {
    if std::env::var("NOC_NO_SECCOMP").is_ok_and(|v| v == "1") {
        return;
    }

    #[repr(C)]
    struct SockFilter {
        code: u16,
        jt: u8,
        jf: u8,
        k: u32,
    }
    #[repr(C)]
    struct SockFprog {
        len: u16,
        filter: *const SockFilter,
    }

    const BPF_LD: u16 = 0x00;
    const BPF_W: u16 = 0x00;
    const BPF_ABS: u16 = 0x20;
    const BPF_JMP: u16 = 0x05;
    const BPF_JEQ: u16 = 0x10;
    const BPF_K: u16 = 0x00;
    const BPF_RET: u16 = 0x06;
    const SECCOMP_RET_KILL_PROCESS: u32 = 0x8000_0000;
    const SECCOMP_RET_ERRNO: u32 = 0x0005_0000;
    const SECCOMP_RET_ALLOW: u32 = 0x7fff_0000;
    const AUDIT_ARCH_X86_64: u32 = 0xC000_003E;
    const AUDIT_ARCH_AARCH64: u32 = 0xC000_00B7;
    const OFFSET_NR: u32 = 0;
    const OFFSET_ARCH: u32 = 4;

    let expected_arch = if cfg!(target_arch = "x86_64") {
        AUDIT_ARCH_X86_64
    } else if cfg!(target_arch = "aarch64") {
        AUDIT_ARCH_AARCH64
    } else {
        return;
    };

    let denied: &[libc::c_long] = &[
        libc::SYS_execve,
        libc::SYS_execveat,
        libc::SYS_ptrace,
        libc::SYS_mount,
        libc::SYS_unshare,
        libc::SYS_setns,
        libc::SYS_bpf,
        libc::SYS_keyctl,
        libc::SYS_add_key,
        libc::SYS_request_key,
        libc::SYS_init_module,
        libc::SYS_finit_module,
        libc::SYS_delete_module,
        libc::SYS_reboot,
        libc::SYS_swapon,
        libc::SYS_swapoff,
        libc::SYS_chroot,
        libc::SYS_pivot_root,
        libc::SYS_settimeofday,
        libc::SYS_clock_settime,
        libc::SYS_adjtimex,
        libc::SYS_syslog,
        libc::SYS_quotactl,
        libc::SYS_process_vm_readv,
        libc::SYS_process_vm_writev,
        libc::SYS_userfaultfd,
        libc::SYS_io_uring_setup,
        libc::SYS_open_by_handle_at,
        libc::SYS_name_to_handle_at,
    ];

    let mut program = Vec::with_capacity(denied.len() * 2 + 5);
    program.push(SockFilter {
        code: BPF_LD | BPF_W | BPF_ABS,
        jt: 0,
        jf: 0,
        k: OFFSET_ARCH,
    });
    program.push(SockFilter {
        code: BPF_JMP | BPF_JEQ | BPF_K,
        jt: 1,
        jf: 0,
        k: expected_arch,
    });
    program.push(SockFilter {
        code: BPF_RET | BPF_K,
        jt: 0,
        jf: 0,
        k: SECCOMP_RET_KILL_PROCESS,
    });
    program.push(SockFilter {
        code: BPF_LD | BPF_W | BPF_ABS,
        jt: 0,
        jf: 0,
        k: OFFSET_NR,
    });
    for syscall in denied {
        program.push(SockFilter {
            code: BPF_JMP | BPF_JEQ | BPF_K,
            jt: 0,
            jf: 1,
            k: *syscall as u32,
        });
        program.push(SockFilter {
            code: BPF_RET | BPF_K,
            jt: 0,
            jf: 0,
            k: SECCOMP_RET_ERRNO | (libc::EPERM as u32),
        });
    }
    program.push(SockFilter {
        code: BPF_RET | BPF_K,
        jt: 0,
        jf: 0,
        k: SECCOMP_RET_ALLOW,
    });

    let filter = SockFprog {
        len: program.len() as u16,
        filter: program.as_ptr(),
    };
    unsafe {
        if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
            eprintln!("[noc-worker] seccomp unavailable: no_new_privs failed");
            return;
        }
        let rc = libc::syscall(
            libc::SYS_seccomp,
            1usize, // SECCOMP_SET_MODE_FILTER
            0usize,
            &filter as *const SockFprog,
        );
        if rc != 0 {
            eprintln!("[noc-worker] seccomp unavailable: filter install failed");
        }
    }
}

const INTERACTIVE_JS: &str = r##"

var __interactive_elements__ = [];
var __interactive_index_by_key__ = {};
var __interactive_fallback_key__ = 1;

function __ix_node_key__(node) {
    if (node.__handle__ !== undefined) return 'h' + node.__handle__;
    if (node.__ix_key__ === undefined) {
        node.__ix_key__ = 'k' + (__interactive_fallback_key__++);
    }
    return node.__ix_key__;
}

function __ix_visible_text__(el) {
    if (typeof __inner_text_from_node__ === 'function') {
        return __inner_text_from_node__(el);
    }
    return el.textContent || '';
}
function __ix_label__(el) {
    var aria = el.getAttribute('aria-label') || el.getAttribute('title');
    if (aria) return aria;
    if (el._tag === 'input') {
        var t = el.type;
        if (t === 'checkbox' || t === 'radio') {
            var p = el._parent;
            while (p && p._tag !== 'label') p = p._parent;
            if (p) return __ix_visible_text__(p).trim();
            if (el.id) {
                var l = document.querySelector('label[for="' + el.id + '"]');
                if (l) return __ix_visible_text__(l).trim();
            }
            if (el._parent && el._parent.querySelector) {
                var sib = el._parent.querySelector('label');
                if (sib) return __ix_visible_text__(sib).trim();
            }
            if (el._parent) return __ix_visible_text__(el._parent).trim();
        }
        return el.getAttribute('placeholder') || el.getAttribute('aria-label') || el.name || t;
    }
    var text = __ix_visible_text__(el).trim();
    if (!text && el.querySelectorAll) {
        // A link/button whose only content is an image keeps its alt text.
        var imgs = el.querySelectorAll('img');
        var parts = [];
        for (var ii = 0; ii < imgs.length; ii++) {
            var alt = (imgs[ii].getAttribute('alt') || '').trim();
            parts.push(alt ? '[image: ' + alt + ']' : '[image]');
        }
        text = parts.join(' ');
    }
    return text || el.getAttribute('aria-label') || el.getAttribute('placeholder') || '';
}

function __ix_kind__(el) {
    var tag = el._tag;
    if (el.disabled) return null;
    if (el.isContentEditable) return 'contenteditable';
    if (tag === 'a' && el.getAttribute('href')) return 'link';
    if (tag === 'label' && __ix_visible_text__(el).trim()) return 'label';
    if (tag === 'button') return 'button';
    if (tag === 'textarea') return 'textarea';
    if (tag === 'select') return 'select';
    if (tag === 'input') {
        var t = el.type;
        if (t === 'hidden') return null;
        return 'input';
    }
    return null;
}

function __ix_add__(el, kind, label) {
    // Commands are asynchronous relative to snapshots, and pages can mutate
    // the DOM in the background (streaming replies, injected bars). The Rust
    // document owns the stable 1-based control index so both JS commands and
    // Rust projections agree without re-formatting text in JS.
    var key = __ix_node_key__(el);
    var idx = 0;
    if (el.__handle__ !== undefined && typeof __rust_ix_register__ === 'function') {
        idx = Number(__rust_ix_register__(el.__handle__, String(kind), String(label))) | 0;
    }
    if (!idx) {
        idx = __interactive_index_by_key__[key];
        if (!idx) {
            idx = __interactive_elements__.length + 1;
            __interactive_index_by_key__[key] = idx;
            __interactive_elements__.push(el);
        } else {
            __interactive_elements__[idx - 1] = el;
        }
    } else {
        __interactive_index_by_key__[key] = idx;
        __interactive_elements__[idx - 1] = el;
    }
    return { idx: idx, kind: kind, label: label };
}

function __interactive_render__() {
    // Register controls and return element metadata only. Line text and
    // control markers are produced by the Rust shared DOM/CSS/LayoutTree
    // projection (src/dom/text.rs); this scan keeps the JS command registry
    // and element metadata in sync with DOM order.
    var elements = [];
    function add_control(node, kind, label) {
        var added = __ix_add__(node, kind, label);
        var desc = {
            index: added.idx,
            tag: node._tag,
            type: kind === 'contenteditable' ? 'contenteditable' : (node.type || ''),
            name: node.name || '',
            id: node.id || '',
            label: label,
            value: kind === 'contenteditable'
                ? String(node.textContent || '')
                : (node._tag === 'input' || node._tag === 'textarea' || node._tag === 'select' ? String(node.value || '') : ''),
            checked: !!node.checked,
            selectedIndex: node.selectedIndex === undefined ? -1 : node.selectedIndex,
            options: [],
            disabled: !!node.disabled,
            line: 0
        };
        if (node._tag === 'select') {
            var opts = node.options;
            for (var oi = 0; oi < opts.length; oi++) {
                desc.options.push({ value: String(opts[oi].value), label: String(opts[oi].textContent).trim(), selected: !!opts[oi].selected });
            }
        }
        elements.push(desc);
        return added.idx;
    }
    function visit(node, inheritedVisibility) {
        if (!node || node.nodeType !== 1) return;
        var tag = node._tag;
        if (tag === 'script' || tag === 'style' || tag === 'noscript' ||
            tag === 'template' || tag === 'head' || tag === 'title' ||
            tag === 'meta' || tag === 'link') return;
        var style = __computed_style__(node);
        if (style.display === 'none') return;
        var visibility = style.visibility || inheritedVisibility || 'visible';
        if (visibility === 'hidden') return;
        var kind = __ix_kind__(node);
        if (kind) {
            add_control(node, kind, __ix_label__(node));
            return;
        }
        if (node._children) {
            for (var i = 0; i < node._children.length; i++) {
                visit(node._children[i], visibility);
            }
        }
    }
    var root = document.body || document.documentElement;
    if (root) visit(root, 'visible');
    return JSON.stringify({ elements: elements });
}
function __ix_el__(index) {
    var el = __interactive_elements__[index - 1];
    if (!el) return null;
    if (el.isConnected === false) return null;
    return el;
}
function __ix_result__(obj) {
    return JSON.stringify(obj || {});
}
function __ix_click__(el) {
    return el.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true, button: 0 }));
}
function __ix_change__(el) {
    el.dispatchEvent(new Event('input', { bubbles: true }));
    el.dispatchEvent(new Event('change', { bubbles: true }));
}
function __ix_form_controls__(form) {
    var out = [];
    var controls = form.elements || [];
    for (var i = 0; i < controls.length; i++) {
        var node = controls[i];
        if (!node || !node.name || node.disabled) continue;
        // Disabled fieldsets disable descendant controls (except their first legend).
        var p = node.parentNode;
        var disabled = false;
        while (p && p !== form) {
            if (p.nodeType === 1 && p._tag === 'fieldset'
                && (p.hasAttribute('disabled') || p.disabled)) {
                disabled = true;
                break;
            }
            p = p.parentNode;
        }
        if (!disabled) out.push(node);
    }
    return out;
}
function __ix_form_encode__(v) {
    return encodeURIComponent(String(v))
        .replace(/[!'()~]/g, function (c) { return '%' + c.charCodeAt(0).toString(16).toUpperCase(); })
        .replace(/%20/g, '+');
}
function __ix_submit_form__(form, activator) {
    if (!form) return { summary: 'no form' };
    var isSubmitter = false;
    if (activator && activator.form === form) {
        if (activator._tag === 'button') isSubmitter = (activator.type || 'submit') === 'submit';
        else if (activator._tag === 'input') {
            isSubmitter = activator.type === 'submit' || activator.type === 'image';
        }
    }
    if (!isSubmitter) activator = null;
    var noValidate = form.hasAttribute('novalidate')
        || (activator && activator.hasAttribute('formnovalidate'));
    if (!noValidate && form.checkValidity && !form.checkValidity()) {
        return { summary: 'form invalid' };
    }
    var ev = new Event('submit', { bubbles: true, cancelable: true });
    if (activator) ev.submitter = activator;
    form.dispatchEvent(ev);
    if (ev.defaultPrevented) return { summary: 'submit prevented' };
    var overrideMethod = activator && activator.getAttribute('formmethod');
    var overrideAction = activator && activator.getAttribute('formaction');
    var overrideEnctype = activator && activator.getAttribute('formenctype');
    var method = String(overrideMethod || form.getAttribute('method') || 'GET').toUpperCase();
    // HTML forms only support GET and POST; anything else behaves as GET.
    if (method !== 'POST') method = 'GET';
    var action = overrideAction || form.getAttribute('action') || location.href;
    var enctype = String(overrideEnctype || form.getAttribute('enctype')
        || 'application/x-www-form-urlencoded').toLowerCase();
    var controls = __ix_form_controls__(form);
    var pairs = [];
    var fields = [];
    function addField(name, value) {
        pairs.push(__ix_form_encode__(name) + '=' + __ix_form_encode__(value));
        fields.push({ name: name, value: value });
    }
    for (var i = 0; i < controls.length; i++) {
        var c = controls[i];
        var t = c.type || '';
        if ((t === 'checkbox' || t === 'radio') && !c.checked) continue;
        if ((t === 'submit' || t === 'image') && c !== activator) continue;
        if (t === 'button' || t === 'reset') continue;
        if (!c.name) continue;
        if (t === 'file') {
            var files = c.files || [];
            for (var fi = 0; fi < files.length; fi++) {
                var file = files[fi];
                var bytes = file && file._bytes ? file._bytes : new Uint8Array();
                var binary = '';
                for (var bi = 0; bi < bytes.length; bi++) {
                    binary += String.fromCharCode(bytes[bi]);
                }
                fields.push({
                    name: c.name,
                    value: '',
                    filename: file && file.name ? file.name : 'upload.bin',
                    content_type: file && file.type ? file.type : 'application/octet-stream',
                    data: btoa(binary)
                });
            }
            continue;
        }
        var v = c.value === undefined || c.value === null ? '' : String(c.value);
        if ((t === 'checkbox' || t === 'radio') && v === '') v = 'on';
        addField(c.name, v);
        if (t === 'image' && c === activator) {
            addField(c.name + '.x', '0');
            addField(c.name + '.y', '0');
        }
    }
    var body = pairs.join('&');
    var request = { method: method, action: action, enctype: enctype, fields: fields };
    if (method === 'GET') {
        var target = action;
        if (body) target += (target.indexOf('?') >= 0 ? '&' : '?') + body;
        location.href = target;
        return { summary: 'GET ' + target, request: request };
    }
    return { summary: 'POST ' + action + ' (' + body.length + ' bytes)', request: request };
}
function __interactive_focus__(index) {
    var el = __ix_el__(index);
    if (!el) return __ix_result__({ summary: 'element not found' });
    el.focus();
    return __ix_result__({ summary: 'focus ' + (el.name || el.id || el._tag || '') });
}
function __interactive_click__(index) {
    var el = __ix_el__(index);
    if (!el) return __ix_result__({ summary: 'element not found' });
    var ev = new MouseEvent('click', { bubbles: true, cancelable: true, button: 0 });
    el.dispatchEvent(ev);
    var out = {};
    if (el._tag === 'a' && !ev.defaultPrevented) {
        var href = el.getAttribute('href');
        var download = el.getAttribute('download');
        if (download !== null && href && typeof __rust_download_link__ === 'function') {
            var result;
            try {
                result = JSON.parse(__rust_download_link__(
                    new URL(href, document.baseURI).href,
                    download === '' ? 'download.bin' : download
                ));
            } catch (e) {
                result = { ok: false, error: String(e) };
            }
            out.summary = result.ok
                ? ('download ' + result.name + ' (' + result.bytes + ' bytes)')
                : ('download error: ' + (result.error || 'unknown'));
        } else if (href && href.charAt(0) === '#') {
            location.hash = href;
            out.summary = 'hash ' + href;
        } else if (href) {
            location.href = href;
            out.summary = 'navigate ' + href;
        }
    } else if (!ev.defaultPrevented && el.form
        && ((el._tag === 'button' && (el.type || 'submit') === 'submit')
            || (el._tag === 'input' && (el.type === 'submit' || el.type === 'image')))) {
        out = __ix_submit_form__(el.form, el);
    }
    if (!out.summary) out.summary = 'click ' + (el._tag || '?');
    return __ix_result__(out);
}
function __interactive_double_click__(index) {
    var el = __ix_el__(index);
    if (!el) return __ix_result__({ summary: 'element not found' });
    var ev = new MouseEvent('dblclick', {
        bubbles: true,
        cancelable: true,
        button: 0,
        detail: 2
    });
    el.dispatchEvent(ev);
    return __ix_result__({ summary: 'double-click ' + (el._tag || '?') });
}
function __interactive_toggle__(index) {
    var el = __ix_el__(index);
    if (!el) return __ix_result__({ summary: 'element not found' });
    if (el._tag !== 'input' || (el.type !== 'checkbox' && el.type !== 'radio')) {
        return __ix_result__({ summary: 'not toggleable' });
    }
    var next = !el.checked;
    if (el.type === 'radio' && next) {
        var form = el.form;
        var root = form || document;
        var all = root.querySelectorAll ? root.querySelectorAll('input[type="radio"]') : [];
        for (var i = 0; i < all.length; i++) {
            if (all[i] !== el && all[i].name === el.name) all[i].checked = false;
        }
    }
    el.checked = next;
    __ix_click__(el);
    __ix_change__(el);
    return __ix_result__({ summary: (next ? 'checked ' : 'unchecked ') + (el.name || el.id || el.label || '') });
}
function __interactive_select__(index, delta) {
    var el = __ix_el__(index);
    if (!el || el._tag !== 'select') return __ix_result__({ summary: 'not a select' });
    var opts = el.options;
    if (!opts.length) return __ix_result__({ summary: 'select has no options' });
    var idx = el.selectedIndex;
    if (idx < 0) idx = 0;
    idx = (idx + Number(delta) + opts.length) % opts.length;
    el.selectedIndex = idx;
    __ix_change__(el);
    return __ix_result__({ summary: 'selected ' + opts[idx].label });
}
function __interactive_set_value__(index, value, submit) {
    var el = __ix_el__(index);
    if (!el) return __ix_result__({ summary: 'element not found' });
    if (el._tag === 'input' && el.type === 'file') {
        if (typeof __rust_upload_file_data__ !== 'function') {
            return __ix_result__({ summary: 'file uploads unavailable' });
        }
        var parsed;
        try {
            parsed = JSON.parse(__rust_upload_file_data__(el.__handle__, String(value)));
        } catch (e) {
            parsed = { ok: false, error: String(e) };
        }
        if (!parsed.ok) {
            return __ix_result__({ summary: 'file error: ' + (parsed.error || 'unknown') });
        }
        var binary = atob(parsed.data || '');
        var bytes = new Uint8Array(binary.length);
        for (var bi = 0; bi < binary.length; bi++) bytes[bi] = binary.charCodeAt(bi);
        var file = new File([bytes], parsed.name || 'upload.bin', {
            type: parsed.type || 'application/octet-stream'
        });
        el.files = [file];
        el.value = file.name;
        el.dispatchEvent(new Event('input', { bubbles: true }));
        el.dispatchEvent(new Event('change', { bubbles: true }));
        return __ix_result__({
            summary: 'file ' + file.name + ' (' + bytes.length + ' bytes)'
        });
    }
    if (el.isContentEditable) {
        el.textContent = String(value);
        el.dispatchEvent(new Event('input', { bubbles: true }));
        return __ix_result__({ summary: 'value ' + String(value).length + ' chars' });
    }
    el.value = String(value);
    el.dispatchEvent(new Event('input', { bubbles: true }));
    var out = { summary: 'value ' + el.value.length + ' chars' };
    if (submit) {
        el.dispatchEvent(new Event('change', { bubbles: true }));
        var keyInit = { bubbles: true, cancelable: true, key: 'Enter', code: 'Enter', keyCode: 13, which: 13 };
        el.dispatchEvent(new KeyboardEvent('keydown', keyInit));
        el.dispatchEvent(new KeyboardEvent('keypress', keyInit));
        el.dispatchEvent(new KeyboardEvent('keyup', keyInit));
        var form = el.form;
        if (form) {
            var defaultSubmitter = null;
            var formControls = form.elements || [];
            for (var fi = 0; fi < formControls.length; fi++) {
                var fc = formControls[fi];
                if (fc.disabled) continue;
                if ((fc._tag === 'button' && (fc.type || 'submit') === 'submit')
                    || (fc._tag === 'input' && fc.type === 'submit')) {
                    defaultSubmitter = fc;
                    break;
                }
            }
            var submitted = __ix_submit_form__(form, defaultSubmitter);
            out.summary = submitted.summary;
            out.request = submitted.request;
        } else {
            out.summary = 'enter (no form)';
        }
    }
    return __ix_result__(out);
}
function __interactive_submit__(index) {
    var el = __ix_el__(index);
    if (!el) return __ix_result__({ summary: 'element not found' });
    var form = el._tag === 'form' ? el : el.form;
    if (!form) return __ix_result__({ summary: 'no form' });
    return __ix_result__(__ix_submit_form__(form, el._tag === 'form' ? null : el));
}
function __interactive_history__(delta) {
    var moved = __history_go__(delta);
    return __ix_result__({
        summary: moved
            ? 'history ' + (delta < 0 ? 'back' : 'forward')
            : 'no history entry'
    });
}
if (typeof crypto !== 'undefined' && !crypto.randomUUID) {
    crypto.randomUUID = function () {
        return 'xxxxxxxx-xxxx-4xxx-yxxx-xxxxxxxxxxxx'.replace(/[xy]/g, function (c) {
            var r = Math.random() * 16 | 0, v = c === 'x' ? r : (r & 0x3 | 0x8);
            return v.toString(16);
        });
    };
}
"##;
#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    struct TestDriver {
        url: String,
        commands: Vec<Command>,
        snapshots: Vec<Snapshot>,
        summaries: Vec<Option<String>>,
        navigation: Option<String>,
        pending_post: Option<FormRequest>,
        page_document: Option<Rc<RefCell<crate::dom::Document>>>,
        page_stylesheet: Option<crate::dom::Stylesheet>,
    }

    struct TestResult {
        snapshots: Vec<Snapshot>,
        summaries: Vec<Option<String>>,
        navigation: Option<String>,
        pending_post: Option<FormRequest>,
    }

    impl TestDriver {
        fn snap(&self, ctx: &Ctx<'_>) -> Result<Snapshot> {
            snapshot_with_page(
                ctx,
                self.page_document.as_ref(),
                self.page_stylesheet.as_ref(),
            )
        }
    }

    impl InteractiveDriver for TestDriver {
        fn bind_page(&mut self, document: Rc<RefCell<crate::dom::Document>>, css_text: String) {
            self.page_document = Some(document);
            self.page_stylesheet = Some(crate::dom::parse_stylesheet(&css_text));
        }

        fn on_ready(
            &mut self,
            ctx: &Ctx<'_>,
            navigation: &Rc<RefCell<Option<String>>>,
            pump: &mut dyn FnMut() -> Result<()>,
        ) -> Result<()> {
            self.snapshots.push(self.snap(ctx)?);
            let commands = std::mem::take(&mut self.commands);
            for command in commands {
                let (summary, request) = run_command(ctx, command)?;
                if let Some(request) = request {
                    if !request.method.eq_ignore_ascii_case("GET") {
                        let action = resolve_form_action(&self.url, &request.action);
                        *navigation.borrow_mut() = Some(action.clone());
                        self.pending_post = Some(FormRequest {
                            action: action.clone(),
                            ..request
                        });
                        self.navigation = Some(action);
                        self.summaries.push(summary);
                        break;
                    }
                }
                pump()?;
                self.snapshots.push(self.snap(ctx)?);
                self.summaries.push(summary);
                if let Some(next) = navigation.borrow().clone() {
                    self.navigation = Some(next);
                    break;
                }
            }
            Ok(())
        }
    }

    fn run_test_page(html: &'static str, commands: Vec<Command>) -> TestResult {
        let handle = thread::Builder::new()
            .name("interactive-test".to_string())
            .stack_size(crate::PIPELINE_THREAD_STACK_SIZE)
            .spawn(move || {
                let mut driver = TestDriver {
                    url: "https://example.test/".to_string(),
                    commands,
                    snapshots: Vec::new(),
                    summaries: Vec::new(),
                    navigation: None,
                    pending_post: None,
                    page_document: None,
                    page_stylesheet: None,
                };
                crate::run_interactive_page(
                    html,
                    "https://example.test/",
                    &mut driver,
                    INTERACTIVE_JS,
                )
                .expect("run page");
                TestResult {
                    snapshots: driver.snapshots,
                    summaries: driver.summaries,
                    navigation: driver.navigation,
                    pending_post: driver.pending_post,
                }
            })
            .expect("spawn");
        handle.join().expect("join")
    }

    fn find(snap: &Snapshot, tag: &str, name: &str) -> ElementInfo {
        snap.elements
            .iter()
            .find(|e| e.tag == tag && (name.is_empty() || e.name == name))
            .cloned()
            .unwrap_or_else(|| panic!("missing {tag} {name}"))
    }

    #[test]
    fn download_disposition_parsing_and_saving() {
        assert_eq!(
            content_disposition_download_name("inline; filename=\"a.txt\""),
            None
        );
        assert_eq!(
            content_disposition_download_name("attachment; filename=\"..\\\\evil/../report.pdf\""),
            Some("report.pdf".to_string())
        );
        assert_eq!(
            content_disposition_download_name(
                "attachment; filename=\"fallback.txt\"; filename*=UTF-8''na%C3%AFve.txt"
            ),
            Some("naïve.txt".to_string())
        );
        assert_eq!(
            content_disposition_download_name("attachment"),
            Some("download.bin".to_string())
        );
        let dir = std::env::temp_dir().join(format!(
            "noc-download-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let first = save_download_to_dir(&dir, "report.pdf", b"one").expect("save first");
        let second = save_download_to_dir(&dir, "report.pdf", b"two").expect("save second");
        assert_eq!(
            first.file_name().and_then(|n| n.to_str()),
            Some("report.pdf")
        );
        assert_eq!(
            second.file_name().and_then(|n| n.to_str()),
            Some("report (1).pdf")
        );
        assert_eq!(std::fs::read(&first).unwrap(), b"one");
        assert_eq!(std::fs::read(&second).unwrap(), b"two");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn form_get_submit_serializes_and_navigates() {
        let driver = run_test_page(
            r#"<html><body>
<form id="f" action="/search" method="get">
  <input name="q" value="hello world">
  <input type="checkbox" name="done" checked>
  <input type="checkbox" name="skip">
  <select name="choice"><option value="a">A</option><option value="b" selected>B</option></select>
  <textarea name="notes">hi</textarea>
  <button type="submit" name="go" value="1">Go</button>
</form>
</body></html>"#,
            {
                // Filled in below once the first snapshot exists.
                Vec::new()
            },
        );
        // The first run only gives us element indices; rerun with the command.
        let go = find(&driver.snapshots[0], "button", "go");
        let driver = run_test_page(
            r#"<html><body>
<form id="f" action="/search" method="get">
  <input name="q" value="hello world">
  <input type="checkbox" name="done" checked>
  <input type="checkbox" name="skip">
  <select name="choice"><option value="a">A</option><option value="b" selected>B</option></select>
  <textarea name="notes">hi</textarea>
  <button type="submit" name="go" value="1">Go</button>
</form>
</body></html>"#,
            vec![Command::Click(go.index)],
        );
        let nav = driver.navigation.expect("navigation");
        assert!(nav.starts_with("https://example.test/search?"), "{nav}");
        assert!(nav.contains("q=hello+world"), "{nav}");
        assert!(nav.contains("done=on"), "{nav}");
        assert!(!nav.contains("skip="), "{nav}");
        assert!(nav.contains("choice=b"), "{nav}");
        assert!(nav.contains("notes=hi"), "{nav}");
        assert!(nav.contains("go=1"), "{nav}");
    }

    #[test]
    fn form_submitter_overrides_image_coordinates_and_external_controls() {
        let html = r#"<html><body>
<form id="f" action="/default" method="get">
  <input name="q" value="x">
  <fieldset disabled><input name="blocked" value="no"></fieldset>
</form>
<input name="outside" value="yes" form="f">
<input type="image" name="pic" src="go.png" form="f"
       formaction="/alt" formmethod="post" formenctype="multipart/form-data">
</body></html>"#;
        let first = run_test_page(html, Vec::new());
        let image = find(&first.snapshots[0], "input", "pic");
        let driver = run_test_page(html, vec![Command::Click(image.index)]);
        assert_eq!(
            driver.navigation.as_deref(),
            Some("https://example.test/alt")
        );
        let post = driver.pending_post.expect("POST request");
        assert_eq!(post.method, "POST");
        assert_eq!(post.enctype, "multipart/form-data");
        let fields: Vec<(String, String)> = post
            .fields
            .into_iter()
            .map(|field| (field.name, field.value))
            .collect();
        assert!(
            fields.contains(&("q".to_string(), "x".to_string())),
            "{fields:?}"
        );
        assert!(
            fields.contains(&("outside".to_string(), "yes".to_string())),
            "{fields:?}"
        );
        assert!(
            fields.contains(&("pic.x".to_string(), "0".to_string())),
            "{fields:?}"
        );
        assert!(
            fields.contains(&("pic.y".to_string(), "0".to_string())),
            "{fields:?}"
        );
        assert!(
            !fields.iter().any(|(name, _)| name == "blocked"),
            "{fields:?}"
        );
    }

    #[test]
    fn download_attribute_and_downloads_index() {
        use std::io::{Read, Write};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind download server");
        let addr = listener.local_addr().expect("addr");
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut buf = Vec::new();
                let mut tmp = [0u8; 512];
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
                let response = concat!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\n",
                    "Content-Length: 16\r\nConnection: close\r\n\r\ndownload payload"
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });
        let dir = std::env::temp_dir().join(format!(
            "noc-download-attr-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::env::set_var("NOC_DOWNLOADS_DIR", &dir);
        let html = format!(
            "<html><body><a href=\"http://{addr}/file.txt\" download=\"saved.txt\">Get</a></body></html>"
        );
        let first = run_test_page(Box::leak(html.clone().into_boxed_str()), Vec::new());
        let link = find(&first.snapshots[0], "a", "");
        let driver = run_test_page(
            Box::leak(html.clone().into_boxed_str()),
            vec![Command::Click(link.index)],
        );
        let index = super::render_downloads_index(&dir);
        std::env::remove_var("NOC_DOWNLOADS_DIR");
        assert!(
            driver.summaries[0]
                .as_deref()
                .is_some_and(|summary| summary.contains("download saved.txt (16 bytes)")),
            "summaries: {:?}",
            driver.summaries
        );
        assert_eq!(
            std::fs::read(dir.join("saved.txt")).unwrap(),
            b"download payload"
        );
        assert!(index.contains("saved.txt"), "{index}");
        assert!(index.contains("16 bytes"), "{index}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn file_input_upload_and_multipart_form_fields() {
        let dir = std::env::temp_dir().join(format!(
            "noc-upload-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("create upload dir");
        let path = dir.join("ok.txt");
        std::fs::write(&path, b"hello upload").expect("write upload");
        std::env::set_var("NOC_UPLOAD_DIR", &dir);
        let html = r#"<html><body>
<form id="f" action="/upload" method="post" enctype="multipart/form-data">
  <input type="file" name="doc">
  <button type="submit">Send</button>
</form>
</body></html>"#;
        let first = run_test_page(html, Vec::new());
        let file = find(&first.snapshots[0], "input", "doc");
        let button = find(&first.snapshots[0], "button", "");
        let driver = run_test_page(
            html,
            vec![
                Command::SetValue(file.index, path.display().to_string(), false),
                Command::Click(button.index),
            ],
        );
        std::env::remove_var("NOC_UPLOAD_DIR");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            driver.summaries[0]
                .as_deref()
                .is_some_and(|summary| summary.contains("file ok.txt (12 bytes)")),
            "summaries: {:?}",
            driver.summaries
        );
        let post = driver.pending_post.expect("POST request");
        let upload = post
            .fields
            .iter()
            .find(|field| field.name == "doc")
            .expect("file field");
        assert_eq!(upload.filename.as_deref(), Some("ok.txt"));
        assert_eq!(upload.content_type.as_deref(), Some("text/plain"));
        assert_eq!(upload.data.as_deref(), Some("aGVsbG8gdXBsb2Fk"));
    }

    #[test]
    fn form_validation_blocks_invalid_values_and_formnovalidate_bypasses() {
        let html = r#"<html><body>
<form action="/send" method="get">
  <input name="email" type="email" required value="not-an-email">
  <button type="submit" name="go" value="1">Go</button>
</form>
</body></html>"#;
        let first = run_test_page(html, Vec::new());
        let button = find(&first.snapshots[0], "button", "go");
        let blocked = run_test_page(html, vec![Command::Click(button.index)]);
        assert!(blocked.navigation.is_none());
        assert_eq!(blocked.summaries[0].as_deref(), Some("form invalid"));

        let bypass = r#"<html><body>
<form action="/send" method="get">
  <input name="email" type="email" required value="not-an-email">
  <button type="submit" name="go" value="1" formnovalidate>Go</button>
</form>
</body></html>"#;
        let first = run_test_page(bypass, Vec::new());
        let button = find(&first.snapshots[0], "button", "go");
        let submitted = run_test_page(bypass, vec![Command::Click(button.index)]);
        assert!(submitted
            .navigation
            .unwrap_or_default()
            .contains("email=not-an-email"));
    }

    #[test]
    fn prevented_submit_does_not_navigate() {
        let driver = run_test_page(
            r#"<html><body>
<form id="f" action="/search" method="get"><input name="q" value="x"><button type="submit">Go</button></form>
<script>
  document.querySelector('form').addEventListener('submit', function (e) { e.preventDefault(); });
</script>
</body></html>"#,
            {
                // First pass to discover the button index, then rerun.
                Vec::new()
            },
        );
        let go = find(&driver.snapshots[0], "button", "");
        let driver = run_test_page(
            r#"<html><body>
<form id="f" action="/search" method="get"><input name="q" value="x"><button type="submit">Go</button></form>
<script>
  document.querySelector('form').addEventListener('submit', function (e) { e.preventDefault(); });
</script>
</body></html>"#,
            vec![Command::Click(go.index)],
        );
        assert!(driver.navigation.is_none());
        assert_eq!(driver.summaries[0].as_deref(), Some("submit prevented"));
    }

    #[test]
    fn input_toggle_and_link_commands_update_dom() {
        let html = r#"<html><body>
<a href="/next">Next</a>
<input name="q" value="">
<input type="checkbox" name="done">
</body></html>"#;
        let first = run_test_page(html, Vec::new());
        let q = find(&first.snapshots[0], "input", "q");
        let done = find(&first.snapshots[0], "input", "done");
        let link = find(&first.snapshots[0], "a", "");
        let driver = run_test_page(
            html,
            vec![
                Command::Focus(q.index),
                Command::SetValue(q.index, "abc".to_string(), false),
                Command::Toggle(done.index),
                Command::Click(link.index),
            ],
        );
        assert_eq!(
            driver.snapshots[2]
                .elements
                .iter()
                .find(|e| e.name == "q")
                .unwrap()
                .value,
            "abc"
        );
        assert!(
            driver.snapshots[3]
                .elements
                .iter()
                .find(|e| e.name == "done")
                .unwrap()
                .checked
        );
        assert_eq!(
            driver.navigation.as_deref(),
            Some("https://example.test/next")
        );
    }

    #[test]
    fn select_command_changes_selection() {
        let html = r#"<html><body>
<select name="choice"><option value="a" selected>A</option><option value="b">B</option></select>
</body></html>"#;
        let first = run_test_page(html, Vec::new());
        let sel = find(&first.snapshots[0], "select", "choice");
        let driver = run_test_page(html, vec![Command::Select(sel.index, 1)]);
        let el = driver.snapshots[1]
            .elements
            .iter()
            .find(|e| e.name == "choice")
            .unwrap();
        assert_eq!(el.selected_index, 1);
        assert_eq!(el.value, "b");
    }

    #[test]
    fn form_post_submission_captures_a_native_request() {
        let driver = run_test_page(
            r#"<html><body>
<form id="f" action="/save" method="post">
  <input name="title" value="Hello World">
  <input type="checkbox" name="done" checked>
  <input type="checkbox" name="skip">
  <button type="submit">Save</button>
</form>
</body></html>"#,
            Vec::new(),
        );
        let button = find(&driver.snapshots[0], "button", "");
        let driver = run_test_page(
            r#"<html><body>
<form id="f" action="/save" method="post">
  <input name="title" value="Hello World">
  <input type="checkbox" name="done" checked>
  <input type="checkbox" name="skip">
  <button type="submit">Save</button>
</form>
</body></html>"#,
            vec![Command::Click(button.index)],
        );
        assert_eq!(
            driver.navigation.as_deref(),
            Some("https://example.test/save")
        );
        let post = driver.pending_post.expect("POST request captured");
        assert_eq!(post.method, "POST");
        assert_eq!(post.action, "https://example.test/save");
        assert_eq!(post.enctype, "application/x-www-form-urlencoded");
        assert_eq!(
            post.fields,
            vec![
                FormField {
                    name: "title".to_string(),
                    value: "Hello World".to_string(),
                    filename: None,
                    content_type: None,
                    data: None,
                },
                FormField {
                    name: "done".to_string(),
                    value: "on".to_string(),
                    filename: None,
                    content_type: None,
                    data: None,
                },
            ]
        );
    }

    #[test]
    fn form_body_encoding_honors_enctype() {
        let fields = vec![
            FormField {
                name: "a b".to_string(),
                value: "1&2".to_string(),
                filename: None,
                content_type: None,
                data: None,
            },
            FormField {
                name: "flag".to_string(),
                value: "".to_string(),
                filename: None,
                content_type: None,
                data: None,
            },
            FormField {
                name: "doc".to_string(),
                value: String::new(),
                filename: Some("a.txt".to_string()),
                content_type: Some("text/plain".to_string()),
                data: Some("aGVsbG8=".to_string()),
            },
        ];
        let urlencoded = FormRequest {
            method: "POST".to_string(),
            action: "https://example.test/".to_string(),
            enctype: "application/x-www-form-urlencoded".to_string(),
            fields: fields.clone(),
        };
        let (ctype, body) = encode_form_body(&urlencoded);
        assert_eq!(ctype, "application/x-www-form-urlencoded");
        assert_eq!(String::from_utf8(body).unwrap(), "a+b=1%262&flag=");

        let multipart = FormRequest {
            enctype: "multipart/form-data".to_string(),
            ..urlencoded.clone()
        };
        let (ctype, body) = encode_form_body(&multipart);
        assert!(
            ctype.starts_with("multipart/form-data; boundary="),
            "{ctype}"
        );
        let text = String::from_utf8(body).unwrap();
        assert!(
            text.contains("Content-Disposition: form-data; name=\"a b\""),
            "{text}"
        );
        assert!(text.contains("1&2"), "{text}");
        assert!(
            text.contains("filename=\"a.txt\""),
            "multipart file header missing: {text}"
        );
        assert!(text.contains("hello"), "file bytes missing: {text}");

        let plain = FormRequest {
            enctype: "text/plain".to_string(),
            ..urlencoded
        };
        let (ctype, body) = encode_form_body(&plain);
        assert_eq!(ctype, "text/plain");
        assert_eq!(String::from_utf8(body).unwrap(), "a b=1&2\r\nflag=\r\n");
    }

    #[test]
    fn hash_links_and_in_page_history_do_not_navigate() {
        let html = r##"<html><body>
<a href="#/active">Active</a>
<div id="out"></div>
<script>
  var log = [];
  function render() { document.getElementById('out').innerText = log.join('|') + ' now:' + location.hash; }
  window.addEventListener('hashchange', function () { log.push('hash:' + location.hash); render(); });
  window.addEventListener('popstate', function () { log.push('pop:' + location.hash); render(); });
  render();
</script>
</body></html>"##;
        let first = run_test_page(html, Vec::new());
        let link = find(&first.snapshots[0], "a", "");
        let driver = run_test_page(html, vec![Command::Click(link.index), Command::History(-1)]);
        assert!(
            driver.navigation.is_none(),
            "hash navigation must not reload the page"
        );
        assert_eq!(driver.summaries[0].as_deref(), Some("hash #/active"));
        let after_click = &driver.snapshots[1].text;
        assert!(after_click.contains("hash:#/active"), "{after_click}");
        assert!(after_click.contains("now:#/active"), "{after_click}");
        let after_back = &driver.snapshots[2].text;
        assert!(after_back.contains("pop:"), "{after_back}");
        assert!(after_back.contains("now:"), "{after_back}");
        assert!(!after_back.contains("now:#/active"), "{after_back}");
    }

    #[test]
    fn app_keydown_handler_sees_enter_and_value() {
        let html = r#"<html><body>
<input id="t">
<div id="o"></div>
<script>
  document.getElementById('t').addEventListener('keydown', function (e) {
    document.getElementById('o').innerText = 'key=' + e.key + ' value=' + e.target.value;
  });
</script>
</body></html>"#;
        let first = run_test_page(html, Vec::new());
        let input = find(&first.snapshots[0], "input", "");
        let driver = run_test_page(
            html,
            vec![Command::SetValue(input.index, "hello".to_string(), true)],
        );
        assert!(
            driver.snapshots[1].text.contains("key=Enter"),
            "{}",
            driver.snapshots[1].text
        );
        assert!(
            driver.snapshots[1].text.contains("value=hello"),
            "{}",
            driver.snapshots[1].text
        );
    }

    #[test]
    fn keydown_handler_can_clear_input_and_append_control() {
        let html = r#"<html><body>
<input id="t">
<ul id="list"></ul>
<script>
  document.getElementById('t').addEventListener('keydown', function (e) {
    if (e.key !== 'Enter') return;
    var n = e.target.value.trim();
    if (!n.length) return;
    var li = document.createElement('li');
    var label = document.createElement('label');
    label.textContent = n;
    li.appendChild(label);
    document.getElementById('list').appendChild(li);
    e.target.value = '';
  });
</script>
</body></html>"#;
        let first = run_test_page(html, Vec::new());
        let input = find(&first.snapshots[0], "input", "");
        let driver = run_test_page(
            html,
            vec![Command::SetValue(input.index, "Buy milk".to_string(), true)],
        );
        let snap = &driver.snapshots[1];
        let input_after = find(snap, "input", "");
        assert_eq!(input_after.value, "", "{}", snap.text);
        assert!(
            snap.elements
                .iter()
                .any(|element| element.tag == "label" && element.label == "Buy milk"),
            "missing label in elements: {:#?}\ntext: {}",
            snap.elements,
            snap.text
        );
    }

    #[test]
    fn double_click_dispatches_dblclick_on_labels() {
        let html = r#"<html><body>
<label id="item">Buy milk</label>
<div id="out"></div>
<script>
  document.getElementById('item').addEventListener('dblclick', function () {
    document.getElementById('out').innerText = 'editing';
  });
</script>
</body></html>"#;
        let first = run_test_page(html, Vec::new());
        let label = find(&first.snapshots[0], "label", "");
        let driver = run_test_page(html, vec![Command::DoubleClick(label.index)]);
        assert!(
            driver.snapshots[1].text.contains("editing"),
            "{}",
            driver.snapshots[1].text
        );
    }

    #[test]
    fn contenteditable_is_editable_and_rendered() {
        let html = r#"<html><body>
<div id="editor" contenteditable="true">draft</div>
<div id="out"></div>
<script>
  document.getElementById('editor').addEventListener('input', function (e) {
    document.getElementById('out').innerText = 'input:' + e.target.textContent;
  });
</script>
</body></html>"#;
        let first = run_test_page(html, Vec::new());
        let editor = first.snapshots[0]
            .elements
            .iter()
            .find(|element| element.input_type == "contenteditable")
            .cloned()
            .expect("contenteditable element");
        assert_eq!(editor.value, "draft");
        let driver = run_test_page(
            html,
            vec![Command::SetValue(
                editor.index,
                "edited text".to_string(),
                false,
            )],
        );
        assert!(
            driver.snapshots[1].text.contains("input:edited text"),
            "{}",
            driver.snapshots[1].text
        );
    }

    #[test]
    fn rust_dom_interactive_snapshot_and_commands() {
        let html = r#"<html><body>
<button id="go">Go</button>
<select name="choice"><option value="a" selected>A</option><option value="b">B</option></select>
<div id="out"></div>
<script>
  document.getElementById('go').addEventListener('click', function () {
    document.getElementById('out').innerText = 'clicked:' + document.querySelector('select').value;
  });
</script>
</body></html>"#;
        let driver = run_test_page(html, vec![Command::Select(2, 1), Command::Click(1)]);
        assert!(
            driver.snapshots[0].text.contains("[1] Go"),
            "{:?}",
            driver.snapshots[0].text
        );
        assert_eq!(
            driver.snapshots[1]
                .elements
                .iter()
                .find(|e| e.name == "choice")
                .unwrap()
                .value,
            "b"
        );
        assert!(
            driver.snapshots[2].text.contains("clicked:b"),
            "{:?}",
            driver.snapshots[2].text
        );
    }

    #[test]
    fn text_patch_roundtrips_insert_replace_and_delete() {
        let cases = [
            ("a\nb\nc", "a\nB\nc"),
            ("a\nb\nc", "a\nb\nc\nd"),
            ("a\nb\nc", "a\nc"),
            ("", "one\ntwo"),
            ("one\ntwo", ""),
            ("same", "same"),
            ("a\n\n", "a\n\nb\n\n"),
            ("a\n\nb\n\n", "a\n\n"),
            ("a\n\n", "a\n"),
            ("\n", "\n\n"),
            ("x\n\n", "y\n\n"),
        ];
        for (old, new) in cases {
            let patch = TextPatch::between(old, new);
            assert_eq!(
                patch.apply(old),
                new,
                "old={old:?} new={new:?} patch={patch:?}"
            );
        }
    }
}
