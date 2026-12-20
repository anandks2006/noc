//! Minimal interactive terminal browser: load one URL through the live
//! `interactive::Page` session, show numbered interactive elements, scroll,
//! focus, type, click, toggle, and submit forms.

use std::io::{self, BufReader, BufWriter, Write};
use std::process::{Child, Command as ProcessCommand, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::io::AsRawHandle;
#[cfg(windows)]
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_FAILED};
#[cfg(windows)]
use windows_sys::Win32::Security::Isolation::{
    CreateAppContainerProfile, DeriveAppContainerSidFromAppContainerName,
};
#[cfg(windows)]
use windows_sys::Win32::Security::{
    CreateWellKnownSid, FreeSid, WinCapabilityInternetClientSid,
    WinCapabilityPrivateNetworkClientServerSid, SECURITY_CAPABILITIES, SID_AND_ATTRIBUTES,
};
#[cfg(windows)]
use windows_sys::Win32::System::Console::{
    GetStdHandle, SetConsoleCtrlHandler, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
};
#[cfg(windows)]
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectBasicUIRestrictions,
    JobObjectExtendedLimitInformation, SetInformationJobObject, JOBOBJECT_BASIC_UI_RESTRICTIONS,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
    JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION, JOB_OBJECT_LIMIT_JOB_MEMORY,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_PROCESS_MEMORY,
    JOB_OBJECT_UILIMIT_DESKTOP, JOB_OBJECT_UILIMIT_DISPLAYSETTINGS, JOB_OBJECT_UILIMIT_EXITWINDOWS,
    JOB_OBJECT_UILIMIT_GLOBALATOMS, JOB_OBJECT_UILIMIT_HANDLES, JOB_OBJECT_UILIMIT_READCLIPBOARD,
    JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS, JOB_OBJECT_UILIMIT_WRITECLIPBOARD,
};
#[cfg(windows)]
use windows_sys::Win32::System::Threading::{
    CreateProcessW, DeleteProcThreadAttributeList, GetExitCodeProcess,
    InitializeProcThreadAttributeList, UpdateProcThreadAttribute, WaitForSingleObject,
    EXTENDED_STARTUPINFO_PRESENT, PROCESS_INFORMATION, PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
    STARTF_USESTDHANDLES, STARTUPINFOEXW, STARTUPINFOW,
};

use anyhow::{Context, Result};
use crossterm::cursor::{Hide, Show};
use crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyEventKind,
    KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use noc_spike::dom::{ReaderArticle, VisualProjection};
use noc_spike::interactive::{
    read_frame, write_frame, Command, ElementInfo, Snapshot, UiEvent, ViewMode,
    IPC_PROTOCOL_VERSION,
};
use ratatui::backend::{Backend, CrosstermBackend};
use ratatui::layout::{Alignment, Constraint, Direction, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, Borders, Clear, List, ListItem, Paragraph};
use ratatui::{Frame, Terminal};
use unicode_width::UnicodeWidthChar;

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

const LOADING_DOTS: [&str; 4] = ["   ", ".  ", ".. ", "..."];
const KEY_LEGEND: &str = "Tab/Shift+Tab/n/p focus   0-9 jump (Enter)   Enter/Space activate   e edit   s submit   / find   y yank   [/] in-page history\nj/k/Up/Down scroll   PgUp/PgDn page   Home/End   b back   Esc cancel   q quit   t text  v visual  r reader";
const POLL_INTERVAL: Duration = Duration::from_millis(16);

/// Set by the OS console/signal handler so Ctrl+C exits through the normal TUI
/// teardown path instead of terminating mid-frame.
static INTERRUPTED: AtomicBool = AtomicBool::new(false);

fn install_interrupt_handler() {
    #[cfg(windows)]
    unsafe {
        SetConsoleCtrlHandler(Some(console_ctrl_handler), 1);
    }
    #[cfg(unix)]
    unsafe {
        libc::signal(libc::SIGINT, unix_sigint_handler as libc::sighandler_t);
    }
}

/// Windows AppContainer launcher helper (`noc --appcontainer-launch ...`).
/// The parent spawns this helper with the normal page-worker pipes; this
/// helper creates a per-user AppContainer profile/SID and launches the real
/// worker inside it with inherited standard handles and network capabilities.
#[cfg(windows)]
fn launch_in_appcontainer(args: &[String]) -> Result<i32> {
    use std::ffi::c_void;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    let exe = std::env::current_exe().context("locate noc executable")?;
    let exe_wide = wide(&exe.to_string_lossy());
    let mut command_line = String::new();
    command_line.push('"');
    command_line.push_str(&exe.to_string_lossy());
    command_line.push('"');
    for arg in args {
        command_line.push(' ');
        command_line.push('"');
        command_line.push_str(&arg.replace('"', "\\\""));
        command_line.push('"');
    }
    let mut command_line_wide = wide(&command_line);

    let container_name = wide("NOC.PageWorker");
    let display_name = wide("NOC Page Worker");
    let description = wide("NOC isolated page renderer");
    let mut sid: windows_sys::Win32::Security::PSID = std::ptr::null_mut();
    let create = unsafe {
        CreateAppContainerProfile(
            container_name.as_ptr(),
            display_name.as_ptr(),
            description.as_ptr(),
            std::ptr::null(),
            0,
            &mut sid,
        )
    };
    if create < 0 || sid.is_null() {
        let derive =
            unsafe { DeriveAppContainerSidFromAppContainerName(container_name.as_ptr(), &mut sid) };
        if derive < 0 || sid.is_null() {
            anyhow::bail!(
                "CreateAppContainerProfile/Derive failed: 0x{:08x}",
                create as u32
            );
        }
    }

    let mut cap_buffers: Vec<[u64; 16]> = vec![[0u64; 16]; 2];
    let mut cap_size: Vec<u32> = vec![(16 * 8) as u32; 2];
    let mut capability_sids: Vec<windows_sys::Win32::Security::PSID> = Vec::new();
    for (index, well_known) in [
        WinCapabilityInternetClientSid,
        WinCapabilityPrivateNetworkClientServerSid,
    ]
    .iter()
    .enumerate()
    {
        let ok = unsafe {
            CreateWellKnownSid(
                *well_known,
                std::ptr::null_mut(),
                cap_buffers[index].as_mut_ptr() as *mut c_void,
                &mut cap_size[index],
            )
        };
        if ok != 0 {
            capability_sids.push(cap_buffers[index].as_mut_ptr() as *mut c_void);
        }
    }
    let mut capabilities: Vec<SID_AND_ATTRIBUTES> = capability_sids
        .iter()
        .map(|sid_ptr| SID_AND_ATTRIBUTES {
            Sid: *sid_ptr,
            Attributes: 4, // SE_GROUP_ENABLED
        })
        .collect();

    let security_capabilities = SECURITY_CAPABILITIES {
        AppContainerSid: sid,
        Capabilities: if capabilities.is_empty() {
            std::ptr::null_mut()
        } else {
            capabilities.as_mut_ptr()
        },
        CapabilityCount: capabilities.len() as u32,
        Reserved: 0,
    };

    let mut attr_size = 0usize;
    unsafe {
        InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &mut attr_size);
    }
    let mut attr_buffer = vec![0u8; attr_size.max(1)];
    let attr_list = attr_buffer.as_mut_ptr()
        as windows_sys::Win32::System::Threading::LPPROC_THREAD_ATTRIBUTE_LIST;
    if unsafe { InitializeProcThreadAttributeList(attr_list, 1, 0, &mut attr_size) } == 0 {
        unsafe { FreeSid(sid) };
        return Err(io::Error::last_os_error()).context("InitializeProcThreadAttributeList");
    }
    let updated = unsafe {
        UpdateProcThreadAttribute(
            attr_list,
            0,
            PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES as usize,
            &security_capabilities as *const _ as *const c_void,
            std::mem::size_of::<SECURITY_CAPABILITIES>(),
            std::ptr::null_mut(),
            std::ptr::null(),
        )
    };
    if updated == 0 {
        let error = io::Error::last_os_error();
        unsafe {
            DeleteProcThreadAttributeList(attr_list);
            FreeSid(sid);
        }
        return Err(error).context("UpdateProcThreadAttribute(SECURITY_CAPABILITIES)");
    }

    let mut startup: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
    startup.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.StartupInfo.hStdInput = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
    startup.StartupInfo.hStdOutput = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };
    startup.StartupInfo.hStdError = unsafe { GetStdHandle(STD_ERROR_HANDLE) };
    startup.lpAttributeList = attr_list;

    let mut process_info: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    let created = unsafe {
        CreateProcessW(
            exe_wide.as_ptr(),
            command_line_wide.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1,
            EXTENDED_STARTUPINFO_PRESENT,
            std::ptr::null(),
            std::ptr::null(),
            &startup.StartupInfo as *const STARTUPINFOW,
            &mut process_info,
        )
    };
    unsafe {
        DeleteProcThreadAttributeList(attr_list);
    }
    if created == 0 {
        let error = io::Error::last_os_error();
        unsafe { FreeSid(sid) };
        return Err(error).with_context(|| {
            format!(
                "CreateProcessW appcontainer exe={} args={args:?}",
                exe.display()
            )
        });
    }
    let wait = unsafe { WaitForSingleObject(process_info.hProcess, u32::MAX) };
    if wait == WAIT_FAILED {
        let error = io::Error::last_os_error();
        unsafe {
            CloseHandle(process_info.hThread);
            CloseHandle(process_info.hProcess);
            FreeSid(sid);
        }
        return Err(error.into());
    }
    let mut exit_code = 0u32;
    unsafe {
        GetExitCodeProcess(process_info.hProcess, &mut exit_code);
        CloseHandle(process_info.hThread);
        CloseHandle(process_info.hProcess);
        FreeSid(sid);
    }
    Ok(exit_code as i32)
}

#[cfg(windows)]
extern "system" fn console_ctrl_handler(ctrl_type: u32) -> i32 {
    // CTRL_C_EVENT = 0, CTRL_BREAK_EVENT = 1
    if ctrl_type == 0 || ctrl_type == 1 {
        INTERRUPTED.store(true, Ordering::SeqCst);
        1
    } else {
        0
    }
}

#[cfg(unix)]
extern "C" fn unix_sigint_handler(_signal: libc::c_int) {
    INTERRUPTED.store(true, Ordering::SeqCst);
}

#[derive(Debug, PartialEq, Eq)]
enum LoadState {
    Loading,
    Done,
    Error(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Nav,
    Input,
}

/// One wrapped terminal row derived from a document line.
#[derive(Clone, Debug)]
struct VisualRow {
    doc_line: usize,
    /// Byte range in the source document line.
    start: usize,
    end: usize,
    text: String,
    /// (start column, end column, element index) for interactive text on this
    /// row, including wrapped continuation rows.
    owners: Vec<(usize, usize, usize)>,
}

/// Snapshot kept in the back stack so Back paints instantly while the page is
/// re-fetched/re-executed in the background.
#[derive(Clone)]
struct HistoryEntry {
    url: String,
    /// Immutable line snapshot, shared with the Back stack in O(1).
    lines: Arc<[String]>,
    elements: Vec<ElementInfo>,
    focus: usize,
    scroll: usize,
}

/// Keep Back cheap and memory-bounded. Pages larger than this are not cached
/// (Back still works; it just shows the loading screen again).
const HISTORY_MAX_ENTRIES: usize = 6;
const HISTORY_MAX_BYTES_PER_ENTRY: usize = 4 * 1024 * 1024;
const HISTORY_MAX_BYTES_TOTAL: usize = 12 * 1024 * 1024;

#[derive(Clone, Debug)]
struct FilePicker {
    root: std::path::PathBuf,
    current: std::path::PathBuf,
    entries: Vec<std::path::PathBuf>,
    selected: usize,
    target: usize,
}

struct App {
    url: String,
    state: LoadState,
    /// Active display lines for the current projection (Text or Reader).
    lines: Arc<[String]>,
    /// Latest Text-mode snapshot lines, preserved while Visual/Reader are shown.
    text_lines: Arc<[String]>,
    /// Unwrapped text used to apply incremental patches.
    raw_text: String,
    /// Last applied patch revision (0 after a full snapshot).
    revision: u64,
    /// Active interactive elements for the Text projection.
    elements: Vec<ElementInfo>,
    /// Latest Text-mode elements, preserved across projections.
    text_elements: Vec<ElementInfo>,
    view_mode: ViewMode,
    eink: bool,
    visual_projection: Option<VisualProjection>,
    reader_article: Option<ReaderArticle>,
    projection_pending: bool,
    focus: usize,
    mode: Mode,
    input_buffer: String,
    file_picker: Option<FilePicker>,
    jump: String,
    jump_started: Option<Instant>,
    back_stack: Vec<HistoryEntry>,
    pending_focus: Option<usize>,
    search_mode: bool,
    search_query: String,
    /// (line index, byte start, byte end)
    search_matches: Vec<(usize, usize, usize)>,
    search_index: usize,
    load_started: Option<Instant>,
    summary: Option<String>,
    /// Scroll is in wrapped visual rows, not document lines.
    scroll: usize,
    viewport_height: usize,
    viewport_width: usize,
    visual: Vec<VisualRow>,
    layout_width: usize,
    layout_dirty: bool,
    quit: bool,
    cmd_tx: Option<Sender<Command>>,
    evt_rx: Option<Receiver<UiEvent>>,
    worker: Option<WorkerSession>,
    last_click: Option<(Instant, usize)>,
    needs_clear: bool,
    needs_draw: bool,
    demo_phase: u8,
    demo_quit_at: Option<Instant>,
    smoke_started: bool,
    smoke_quit_at: Option<Instant>,
    tick: usize,
}

fn parse_css_color(raw: &str) -> Option<Color> {
    let value = raw.trim().to_ascii_lowercase();
    if value.is_empty() || value == "inherit" || value == "initial" || value == "currentcolor" {
        return None;
    }
    let named = match value.as_str() {
        "black" => Some(Color::Black),
        "red" => Some(Color::Red),
        "green" => Some(Color::Green),
        "yellow" => Some(Color::Yellow),
        "blue" => Some(Color::Blue),
        "magenta" | "fuchsia" => Some(Color::Magenta),
        "cyan" | "aqua" => Some(Color::Cyan),
        "gray" | "grey" | "silver" => Some(Color::Gray),
        "darkgray" | "darkgrey" => Some(Color::DarkGray),
        "white" => Some(Color::White),
        _ => None,
    };
    if let Some(color) = named {
        return Some(color);
    }
    if let Some(hex) = value.strip_prefix('#') {
        let digits: Vec<u8> = hex.bytes().collect();
        let parse_pair = |pair: &[u8]| -> Option<u8> {
            if pair.len() != 2 {
                return None;
            }
            let text = std::str::from_utf8(pair).ok()?;
            u8::from_str_radix(text, 16).ok()
        };
        match digits.len() {
            3 | 4 => {
                let channel = |index: usize| -> Option<u8> {
                    let text = std::str::from_utf8(&digits[index..index + 1]).ok()?;
                    let value = u8::from_str_radix(text, 16).ok()?;
                    Some(value * 17)
                };
                return Some(Color::Rgb(channel(0)?, channel(1)?, channel(2)?));
            }
            6 | 8 => {
                return Some(Color::Rgb(
                    parse_pair(&digits[0..2])?,
                    parse_pair(&digits[2..4])?,
                    parse_pair(&digits[4..6])?,
                ));
            }
            _ => return None,
        }
    }
    if let Some(inner) = value
        .strip_prefix("rgb(")
        .or_else(|| value.strip_prefix("rgba("))
        .and_then(|rest| rest.strip_suffix(')'))
    {
        let parts: Vec<&str> = inner
            .split(|ch: char| ch == ',' || ch == '/' || ch.is_whitespace())
            .filter(|part| !part.is_empty())
            .collect();
        if parts.len() >= 3 {
            let channel = |part: &str| -> Option<u8> {
                if let Some(percent) = part.strip_suffix('%') {
                    let value = percent.parse::<f64>().ok()?;
                    Some((value.clamp(0.0, 100.0) * 2.55).round() as u8)
                } else {
                    let value = part.parse::<f64>().ok()?;
                    Some(value.clamp(0.0, 255.0).round() as u8)
                }
            };
            return Some(Color::Rgb(
                channel(parts[0])?,
                channel(parts[1])?,
                channel(parts[2])?,
            ));
        }
    }
    None
}

impl App {
    fn new_with_view(url: String, view_mode: ViewMode, eink: bool) -> Self {
        let (state, cmd_tx, evt_rx, worker) = match WorkerSession::spawn(&url) {
            Ok((worker, cmd_tx, evt_rx)) => {
                (LoadState::Loading, Some(cmd_tx), Some(evt_rx), Some(worker))
            }
            Err(e) => (
                LoadState::Error(format!("could not start page worker: {e}")),
                None,
                None,
                None,
            ),
        };

        Self {
            url,
            state,
            lines: Vec::new().into(),
            text_lines: Vec::new().into(),
            raw_text: String::new(),
            revision: 0,
            elements: Vec::new(),
            text_elements: Vec::new(),
            view_mode,
            eink,
            visual_projection: None,
            reader_article: None,
            projection_pending: false,
            focus: 0,
            mode: Mode::Nav,
            input_buffer: String::new(),
            file_picker: None,
            jump: String::new(),
            jump_started: None,
            back_stack: Vec::new(),
            pending_focus: None,
            search_mode: false,
            search_query: String::new(),
            search_matches: Vec::new(),
            search_index: 0,
            load_started: Some(Instant::now()),
            summary: None,
            scroll: 0,
            viewport_height: 20,
            viewport_width: 80,
            visual: Vec::new(),
            layout_width: 0,
            layout_dirty: true,
            quit: false,
            cmd_tx,
            evt_rx,
            worker,
            last_click: None,
            needs_clear: false,
            needs_draw: false,
            demo_phase: 0,
            demo_quit_at: None,
            smoke_started: false,
            smoke_quit_at: None,
            tick: 0,
        }
    }

    #[cfg(test)]
    fn for_test(url: &str, lines: Vec<String>) -> Self {
        Self {
            url: url.to_string(),
            state: LoadState::Done,
            lines: lines.clone().into(),
            text_lines: lines.into(),
            raw_text: String::new(),
            revision: 0,
            elements: Vec::new(),
            text_elements: Vec::new(),
            view_mode: ViewMode::Text,
            eink: false,
            visual_projection: None,
            reader_article: None,
            projection_pending: false,
            focus: 0,
            mode: Mode::Nav,
            input_buffer: String::new(),
            file_picker: None,
            jump: String::new(),
            jump_started: None,
            back_stack: Vec::new(),
            pending_focus: None,
            search_mode: false,
            search_query: String::new(),
            search_matches: Vec::new(),
            search_index: 0,
            load_started: Some(Instant::now()),
            summary: None,
            scroll: 0,
            viewport_height: 20,
            viewport_width: 80,
            visual: Vec::new(),
            layout_width: 0,
            layout_dirty: true,
            quit: false,
            cmd_tx: None,
            evt_rx: None,
            worker: None,
            last_click: None,
            needs_clear: false,
            needs_draw: false,
            demo_phase: 0,
            demo_quit_at: None,
            smoke_started: false,
            smoke_quit_at: None,
            tick: 0,
        }
    }

    #[cfg(test)]
    fn for_test_with_elements(url: &str, lines: Vec<String>, elements: Vec<ElementInfo>) -> Self {
        let mut app = Self::for_test(url, lines);
        app.elements = elements.clone();
        app.text_elements = elements;
        app
    }

    #[cfg(test)]
    fn loading_for_test(url: &str) -> Self {
        let mut app = Self::for_test(url, Vec::new());
        app.state = LoadState::Loading;
        app
    }

    #[cfg(test)]
    fn error_for_test(url: &str, message: &str) -> Self {
        let mut app = Self::for_test(url, Vec::new());
        app.state = LoadState::Error(message.to_string());
        app
    }

    fn send(&self, command: Command) {
        if let Some(tx) = &self.cmd_tx {
            let _ = tx.send(command);
        }
    }

    /// Replace a dead page worker with a fresh one for the current URL.
    fn reload(&mut self) {
        match WorkerSession::spawn(&self.url) {
            Ok((worker, cmd_tx, evt_rx)) => {
                self.worker = Some(worker);
                self.cmd_tx = Some(cmd_tx);
                self.evt_rx = Some(evt_rx);
                self.state = LoadState::Loading;
                self.load_started = Some(Instant::now());
                self.summary = None;
                self.pending_focus = None;
                self.lines = Vec::new().into();
                self.text_lines = Vec::new().into();
                self.elements.clear();
                self.text_elements.clear();
                self.visual_projection = None;
                self.reader_article = None;
                self.projection_pending = false;
                self.visual.clear();
                self.scroll = 0;
                self.layout_dirty = true;
                self.focus = 0;
                self.mode = Mode::Nav;
            }
            Err(e) => {
                self.state = LoadState::Error(format!("could not restart page worker: {e}"));
            }
        }
        self.needs_clear = true;
        self.needs_draw = true;
    }

    fn set_snapshot(&mut self, snapshot: Snapshot) {
        self.raw_text = snapshot.text.clone();
        self.text_lines = Self::lines_from_text(&snapshot.text).into();
        self.text_elements = snapshot.elements;
        if self.view_mode == ViewMode::Text {
            self.lines = self.text_lines.clone();
            self.elements = self.text_elements.clone();
            self.layout_dirty = true;
            if self.focus >= self.elements.len() {
                self.focus = self.elements.len().saturating_sub(1);
            }
            self.ensure_focus_visible();
            self.refresh_search();
        }
    }

    fn set_preview(&mut self, snapshot: Snapshot) {
        if snapshot.text.is_empty() {
            return;
        }
        self.raw_text = snapshot.text.clone();
        self.text_lines = Self::lines_from_text(&snapshot.text).into();
        if self.view_mode == ViewMode::Text {
            self.lines = self.text_lines.clone();
            self.layout_dirty = true;
            self.refresh_search();
        }
    }

    fn request_view_mode(&mut self) {
        if self.view_mode == ViewMode::Text {
            return;
        }
        self.projection_pending = true;
        self.send(Command::SetView {
            mode: self.view_mode,
            width: self.viewport_width.max(1) as u32,
            height: self.viewport_height.max(1) as u32,
        });
        self.needs_draw = true;
    }

    fn switch_view(&mut self, mode: ViewMode) {
        if self.view_mode == mode {
            return;
        }
        self.view_mode = mode;
        self.mode = Mode::Nav;
        self.scroll = 0;
        self.search_query.clear();
        self.search_matches.clear();
        self.search_index = 0;
        self.pending_focus = None;
        match mode {
            ViewMode::Text => {
                self.lines = self.text_lines.clone();
                self.elements = self.text_elements.clone();
                if self.focus >= self.elements.len() {
                    self.focus = self.elements.len().saturating_sub(1);
                }
                self.layout_dirty = true;
                self.refresh_search();
                self.needs_clear = true;
            }
            ViewMode::Reader => {
                self.elements.clear();
                self.focus = 0;
                self.lines = self
                    .reader_article
                    .as_ref()
                    .map(Self::reader_lines)
                    .unwrap_or_else(|| vec!["(extracting article...)".to_string()])
                    .into();
                self.layout_dirty = true;
                self.refresh_search();
                self.request_view_mode();
                self.needs_clear = true;
            }
            ViewMode::Visual => {
                self.elements.clear();
                self.focus = 0;
                self.request_view_mode();
                self.needs_clear = true;
            }
        }
        self.summary = Some(format!(
            "{} mode",
            match mode {
                ViewMode::Text => "text",
                ViewMode::Visual => "visual",
                ViewMode::Reader => "reader",
            }
        ));
        self.needs_draw = true;
    }

    fn reader_lines(article: &ReaderArticle) -> Vec<String> {
        let mut text = String::new();
        if !article.title.trim().is_empty() {
            text.push_str("# ");
            text.push_str(article.title.trim());
            text.push_str("\n\n");
        }
        if let Some(byline) = article.byline.as_ref().filter(|by| !by.trim().is_empty()) {
            text.push_str("by ");
            text.push_str(byline.trim());
            text.push_str("\n\n");
        }
        text.push_str(article.text.trim());
        Self::lines_from_text(&text)
    }

    fn lines_from_text(text: &str) -> Vec<String> {
        let mut lines: Vec<String> = if text.is_empty() {
            vec!["(no visible text)".to_string()]
        } else {
            text.lines().map(|line| line.to_string()).collect()
        };
        if lines.is_empty() {
            lines.push(String::new());
        }
        lines
    }

    fn refresh_search(&mut self) {
        self.search_matches.clear();
        self.search_index = 0;
        if self.search_query.is_empty() {
            return;
        }
        let needle = ascii_lower(&self.search_query);
        for (line_idx, line) in self.lines.iter().enumerate() {
            let hay = ascii_lower(line);
            let mut from = 0;
            while from < hay.len() {
                let Some(pos) = hay[from..].find(&needle) else {
                    break;
                };
                let start = from + pos;
                let end = start + needle.len();
                self.search_matches.push((line_idx, start, end));
                from = end.max(start + 1);
            }
        }
        self.needs_draw = true;
    }

    fn search_jump(&mut self) {
        if self.search_matches.is_empty() {
            self.summary = Some("no matches".to_string());
            self.needs_draw = true;
            return;
        }
        self.ensure_layout();
        let i = self.search_index % self.search_matches.len();
        let (line, match_start, _) = self.search_matches[i];
        let row = self
            .visual
            .iter()
            .position(|r| {
                r.doc_line == line
                    && r.start <= match_start
                    && (match_start < r.end || r.start == r.end)
            })
            .or_else(|| self.visual.iter().position(|r| r.doc_line == line))
            .unwrap_or(0);
        let half = self.viewport_height / 2;
        self.scroll = row.saturating_sub(half).min(self.max_scroll());
        self.search_index = (i + 1) % self.search_matches.len();
        self.summary = Some(format!("match {}/{}", i + 1, self.search_matches.len()));
        self.needs_draw = true;
    }

    fn visible_text(&mut self) -> String {
        if self.view_mode == ViewMode::Visual {
            let Some(projection) = &self.visual_projection else {
                return String::new();
            };
            let start = self.scroll.min(projection.rows as usize);
            let end = (start + self.viewport_height.max(1)).min(projection.rows as usize);
            return (start..end)
                .map(|row| projection.row_text(row).trim_end().to_string())
                .collect::<Vec<_>>()
                .join("\n");
        }
        self.ensure_layout();
        let start = self.scroll.min(self.visual.len());
        let end = (start + self.viewport_height.max(1)).min(self.visual.len());
        self.visual[start..end]
            .iter()
            .map(|row| row.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn yank_visible(&mut self) {
        let text = self.visible_text();
        if text.trim().is_empty() {
            self.summary = Some("nothing to copy".to_string());
            return;
        }
        if text.len() > 64 * 1024 {
            self.summary = Some("visible text too large for OSC 52".to_string());
            return;
        }
        match copy_osc52(&text) {
            Ok(()) => {
                self.summary = Some(format!("copied {} chars", text.chars().count()));
            }
            Err(e) => self.summary = Some(format!("copy failed: {e}")),
        }
        self.needs_draw = true;
    }

    /// Display column of a byte offset, accounting for wide/zero-width chars.
    #[cfg(test)]
    fn display_col(line: &str, byte_idx: usize) -> usize {
        line.get(..byte_idx)
            .map(unicode_width::UnicodeWidthStr::width)
            .unwrap_or(0)
    }

    /// Map a terminal cell to the interactive element rendered there, if any.
    /// Wrapped continuation rows keep the owner ranges of the element whose
    /// label they continue.
    fn element_at(&mut self, row: u16, col: u16) -> Option<usize> {
        if row as usize >= self.viewport_height {
            return None;
        }
        self.ensure_layout();
        let idx = self.scroll + row as usize;
        let visual_row = self.visual.get(idx)?;
        let click = col as usize;
        visual_row
            .owners
            .iter()
            .find(|(start, end, _)| click >= *start && click < *end)
            .map(|(_, _, owner)| *owner)
    }

    fn handle_mouse(&mut self, mouse: MouseEvent) {
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                if self.state == LoadState::Done && self.view_mode == ViewMode::Text {
                    if let Some(index) = self.element_at(mouse.row, mouse.column) {
                        // Same path as keyboard activation: focus, then activate.
                        self.focus_index(index);
                        let double = self.last_click.take().is_some_and(|(at, last)| {
                            last == index && at.elapsed() < Duration::from_millis(450)
                        });
                        if double {
                            self.send(Command::DoubleClick(index));
                        } else {
                            self.last_click = Some((Instant::now(), index));
                            self.activate();
                        }
                    }
                } else if self.state == LoadState::Done && self.view_mode == ViewMode::Visual {
                    if let Some(index) =
                        self.visual_element_at(mouse.row as usize, mouse.column as usize)
                    {
                        self.activate_visual_index(index);
                    }
                }
            }
            MouseEventKind::ScrollUp => self.scroll_by(-3),
            MouseEventKind::ScrollDown => self.scroll_by(3),
            _ => {}
        }
        self.needs_draw = true;
    }

    /// Find the interactive control marker `[n]` on the clicked visual row.
    fn visual_element_at(&self, screen_row: usize, column: usize) -> Option<usize> {
        let projection = self.visual_projection.as_ref()?;
        let row = self.scroll + screen_row;
        if row >= projection.rows as usize {
            return None;
        }
        let text = projection.row_text(row);
        let chars: Vec<char> = text.chars().collect();
        let mut col = 0usize;
        let mut index = 0usize;
        let mut best: Option<(usize, usize)> = None;
        while index < chars.len() {
            let ch = chars[index];
            if ch == '[' {
                let mut end = index + 1;
                let mut digits = String::new();
                while end < chars.len() && chars[end].is_ascii_digit() {
                    digits.push(chars[end]);
                    end += 1;
                }
                if !digits.is_empty() && end < chars.len() && chars[end] == ']' {
                    if let Ok(parsed) = digits.parse::<usize>() {
                        best = Some((col, parsed));
                    }
                    for ch in &chars[index..=end] {
                        col += UnicodeWidthChar::width(*ch).unwrap_or(1).max(1);
                    }
                    index = end + 1;
                    continue;
                }
            }
            col += UnicodeWidthChar::width(ch).unwrap_or(1).max(1);
            index += 1;
        }
        best.filter(|(start, _)| column >= *start)
            .map(|(_, index)| index)
    }

    fn activate_visual_index(&mut self, index: usize) {
        let Some(el) = self
            .text_elements
            .iter()
            .find(|element| element.index == index)
            .cloned()
        else {
            return;
        };
        match (el.tag.as_str(), el.input_type.as_str()) {
            ("input", "checkbox") | ("input", "radio") => {
                self.send(Command::Toggle(index));
                self.summary = Some(format!("toggle {}", el.label));
            }
            ("input", _) if Self::is_text_control(&el) || el.input_type == "contenteditable" => {
                self.switch_view(ViewMode::Text);
                if let Some(position) = self
                    .elements
                    .iter()
                    .position(|element| element.index == index)
                {
                    self.focus_index(position);
                    self.activate();
                }
            }
            ("textarea", _) | (_, "contenteditable") => {
                self.switch_view(ViewMode::Text);
                if let Some(position) = self
                    .elements
                    .iter()
                    .position(|element| element.index == index)
                {
                    self.focus_index(position);
                    self.activate();
                }
            }
            ("select", _) => {
                self.send(Command::Select(index, 1));
                self.summary = Some(format!("select {}", el.label));
            }
            _ => {
                self.send(Command::Click(index));
                self.summary = Some(format!("click {}", el.label));
            }
        }
        self.needs_draw = true;
    }

    fn on_resize(&mut self, width: u16, height: u16) {
        let changed = self.viewport_width != (width as usize).max(1)
            || self.viewport_height != (height as usize).saturating_sub(3).max(1);
        self.viewport_width = (width as usize).max(1);
        self.viewport_height = (height as usize).saturating_sub(3).max(1);
        self.layout_dirty = true;
        self.ensure_layout();
        self.scroll = self.scroll.min(self.max_scroll());
        if self.focused().is_some() {
            self.ensure_focus_visible();
        }
        if changed && self.view_mode == ViewMode::Visual && self.state == LoadState::Done {
            self.request_view_mode();
        }
        self.needs_clear = true;
        self.needs_draw = true;
    }

    fn poll_events(&mut self) {
        let mut events = Vec::new();
        let mut disconnected = false;
        if let Some(rx) = &self.evt_rx {
            loop {
                match rx.try_recv() {
                    Ok(event) => events.push(event),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        }
        if !events.is_empty() {
            self.needs_draw = true;
        }
        for event in events {
            match event {
                UiEvent::Ready { .. } => {}
                UiEvent::Preview { url, snapshot } => {
                    // Paint the static shell while slow modules settle. Keep
                    // `state = Loading` so commands cannot hit stale elements.
                    if self.state != LoadState::Done {
                        self.url = url;
                        self.set_preview(snapshot);
                    }
                }
                UiEvent::Loaded { url, snapshot } => {
                    self.url = url;
                    self.set_snapshot(snapshot);
                    self.state = LoadState::Done;
                    self.mode = Mode::Nav;
                    self.focus = self
                        .pending_focus
                        .take()
                        .unwrap_or(0)
                        .min(self.text_elements.len().saturating_sub(1));
                    self.summary = None;
                    self.load_started = None;
                    self.revision = 0;
                    self.needs_clear = true;
                    if self.view_mode == ViewMode::Text {
                        if !self.elements.is_empty() {
                            self.send(Command::Focus(self.focus + 1));
                        }
                    } else {
                        self.request_view_mode();
                    }
                }
                UiEvent::Updated {
                    snapshot, summary, ..
                } => {
                    self.set_snapshot(snapshot);
                    self.revision = 0;
                    self.summary = summary;
                    self.state = LoadState::Done;
                }
                UiEvent::Patched {
                    revision,
                    text,
                    elements,
                    summary,
                    ..
                } if revision == self.revision + 1 => {
                    self.raw_text = text.apply(&self.raw_text);
                    self.text_lines = Self::lines_from_text(&self.raw_text).into();
                    if let Some(elements) = elements {
                        self.text_elements = elements;
                    }
                    if self.view_mode == ViewMode::Text {
                        self.lines = self.text_lines.clone();
                        self.elements = self.text_elements.clone();
                        if self.focus >= self.elements.len() {
                            self.focus = self.elements.len().saturating_sub(1);
                        }
                        self.layout_dirty = true;
                        self.ensure_focus_visible();
                        self.refresh_search();
                    }
                    self.revision = revision;
                    self.summary = summary;
                    self.state = LoadState::Done;
                }
                UiEvent::Patched { .. } => {
                    // Ordered IPC should make this unreachable; ignore a stale
                    // patch rather than corrupting the current document.
                }
                UiEvent::Reader { article } => {
                    let lines = Self::reader_lines(&article);
                    self.reader_article = Some(article);
                    self.projection_pending = false;
                    if self.view_mode == ViewMode::Reader {
                        self.lines = lines.into();
                        self.layout_dirty = true;
                        self.refresh_search();
                        self.scroll = self.scroll.min(self.max_scroll());
                    }
                }
                UiEvent::Visual { projection } => {
                    self.visual_projection = Some(projection);
                    self.projection_pending = false;
                    if self.view_mode == ViewMode::Visual {
                        self.scroll = self.scroll.min(self.max_scroll());
                    }
                }
                UiEvent::Navigating(url) => {
                    if url != self.url {
                        self.push_history();
                    }
                    self.url = url;
                    self.state = LoadState::Loading;
                    self.load_started = Some(Instant::now());
                    self.pending_focus = None;
                    self.lines = Vec::new().into();
                    self.text_lines = Vec::new().into();
                    self.raw_text.clear();
                    self.revision = 0;
                    self.layout_dirty = true;
                    self.elements.clear();
                    self.text_elements.clear();
                    self.visual_projection = None;
                    self.reader_article = None;
                    self.projection_pending = false;
                    self.focus = 0;
                    self.mode = Mode::Nav;
                    self.needs_clear = true;
                }
                UiEvent::Error(message) => {
                    self.state = LoadState::Error(message);
                    self.pending_focus = None;
                    self.needs_clear = true;
                }
            }
        }
        // Only invent a generic error when nothing explicit arrived; an
        // Err event followed by disconnect must keep its real message.
        if disconnected && matches!(self.state, LoadState::Loading) {
            let detail = self
                .worker
                .as_mut()
                .and_then(WorkerSession::exit_description);
            self.state = LoadState::Error(match detail {
                Some(detail) => {
                    format!("page worker stopped unexpectedly ({detail}); press r to reload")
                }
                None => "page worker stopped unexpectedly; press r to reload".to_string(),
            });
            self.needs_clear = true;
            self.needs_draw = true;
        }
    }

    fn focused(&self) -> Option<&ElementInfo> {
        self.elements.get(self.focus)
    }

    fn current_line(&self) -> usize {
        self.focused().map(|e| e.line).unwrap_or(0)
    }

    fn ensure_focus_visible(&mut self) {
        self.ensure_layout();
        let Some((line, index)) = self.focused().map(|el| (el.line, el.index)) else {
            return;
        };
        let marker = format!("[{index}]");
        let marker_pos = self.lines.get(line).and_then(|text| text.find(&marker));
        let Some(row) = self
            .visual
            .iter()
            .position(|r| {
                r.doc_line == line && marker_pos.is_none_or(|pos| r.start <= pos && pos < r.end)
            })
            .or_else(|| self.visual.iter().position(|r| r.doc_line == line))
        else {
            return;
        };
        if row < self.scroll {
            self.scroll = row;
        } else if row >= self.scroll + self.viewport_height.max(1) {
            self.scroll = row + 1 - self.viewport_height.max(1);
        }
        self.scroll = self.scroll.min(
            self.visual
                .len()
                .saturating_sub(self.viewport_height.max(1)),
        );
    }

    fn focus_index(&mut self, index: usize) {
        if self.elements.is_empty() {
            return;
        }
        self.focus = index.min(self.elements.len() - 1);
        self.mode = Mode::Nav;
        self.send(Command::Focus(self.focus + 1));
        self.ensure_focus_visible();
    }

    fn focus_next(&mut self) {
        if self.elements.is_empty() {
            return;
        }
        self.focus_index((self.focus + 1) % self.elements.len());
    }

    fn focus_prev(&mut self) {
        if self.elements.is_empty() {
            return;
        }
        self.focus_index((self.focus + self.elements.len() - 1) % self.elements.len());
    }

    fn commit_jump(&mut self) {
        if self.jump.is_empty() {
            return;
        }
        let n = self.jump.parse::<usize>().unwrap_or(0);
        self.jump.clear();
        self.jump_started = None;
        if n >= 1 {
            self.focus_index(n - 1);
        }
    }

    fn history_entry_bytes(entry: &HistoryEntry) -> usize {
        entry.lines.iter().map(|line| line.len() + 1).sum::<usize>()
    }

    /// Cache the current page for instant Back rendering. Oversized pages are
    /// skipped rather than risking unbounded memory growth.
    fn push_history(&mut self) {
        if self.lines.is_empty() {
            return;
        }
        let entry = HistoryEntry {
            url: self.url.clone(),
            lines: Arc::clone(&self.lines),
            elements: self.elements.clone(),
            focus: self.focus,
            scroll: self.scroll,
        };
        let bytes = Self::history_entry_bytes(&entry);
        if bytes > HISTORY_MAX_BYTES_PER_ENTRY {
            return;
        }
        self.back_stack.push(entry);
        while self.back_stack.len() > HISTORY_MAX_ENTRIES
            || (self.back_stack.len() > 1
                && self
                    .back_stack
                    .iter()
                    .map(Self::history_entry_bytes)
                    .sum::<usize>()
                    > HISTORY_MAX_BYTES_TOTAL)
        {
            self.back_stack.remove(0);
        }
    }

    fn go_back(&mut self) {
        let Some(prev) = self.back_stack.pop() else {
            self.summary = Some("no back history".to_string());
            self.needs_draw = true;
            return;
        };
        // Paint the cached page immediately, then refresh it in the background.
        self.url = prev.url.clone();
        self.lines = prev.lines;
        self.elements = prev.elements;
        self.layout_dirty = true;
        self.focus = prev.focus;
        self.scroll = prev.scroll;
        self.pending_focus = Some(prev.focus);
        self.state = LoadState::Loading;
        self.load_started = Some(Instant::now());
        self.mode = Mode::Nav;
        self.summary = None;
        self.needs_clear = true;
        self.needs_draw = true;
        self.send(Command::Navigate(prev.url));
    }

    fn tick_jump(&mut self) {
        if let Some(start) = self.jump_started {
            if start.elapsed() >= Duration::from_millis(700) {
                self.commit_jump();
                self.needs_draw = true;
            }
        }
    }

    /// E-ink profile uses a narrow monochrome-friendly column width.
    const EINK_WIDTH: usize = 72;

    fn effective_text_width(&self) -> usize {
        if self.eink && self.view_mode == ViewMode::Reader {
            self.viewport_width.clamp(1, Self::EINK_WIDTH)
        } else {
            self.viewport_width.max(1)
        }
    }

    fn ensure_layout(&mut self) {
        let width = self.effective_text_width();
        if !self.layout_dirty && self.layout_width == width {
            return;
        }
        self.visual = Self::build_visual(&self.lines, &self.elements, width);
        self.layout_width = width;
        self.layout_dirty = false;
    }

    fn build_visual(lines: &[String], elements: &[ElementInfo], width: usize) -> Vec<VisualRow> {
        let width = width.max(1);
        let mut rows = Vec::new();
        for (line_idx, line) in lines.iter().enumerate() {
            let mut markers: Vec<(usize, usize, usize)> = elements
                .iter()
                .filter_map(|el| {
                    if el.line != line_idx {
                        return None;
                    }
                    let marker = format!("[{}]", el.index);
                    let pos = line.find(&marker)?;
                    Some((pos, pos + marker.len(), el.index.saturating_sub(1)))
                })
                .collect();
            markers.sort_by_key(|m| (m.0, m.2));

            let mut tokens: Vec<(usize, usize, Option<usize>)> = Vec::new();
            let mut pos = 0usize;
            let mut owner: Option<usize> = None;
            for (m_start, m_end, m_owner) in markers {
                if m_start < pos {
                    continue;
                }
                if m_start > pos {
                    tokens.push((pos, m_start, owner));
                }
                let mut end = m_end;
                if line[end..].starts_with(' ') {
                    end += 1;
                }
                tokens.push((m_start, end, Some(m_owner)));
                pos = end;
                owner = Some(m_owner);
            }
            if pos < line.len() {
                tokens.push((pos, line.len(), owner));
            }
            if tokens.is_empty() {
                tokens.push((0, 0, None));
            }

            let mut row_text = String::new();
            let mut row_start = 0usize;
            let mut row_end = 0usize;
            let mut owners: Vec<(usize, usize, usize)> = Vec::new();
            let mut col = 0usize;
            let mut pushed_for_line = false;

            for (token_start, token_end, token_owner) in tokens {
                for (off, ch) in line[token_start..token_end].char_indices() {
                    let byte = token_start + off;
                    let char_width = UnicodeWidthChar::width(ch).unwrap_or(0);
                    if col > 0 && col + char_width > width {
                        Self::push_visual_row(
                            &mut rows,
                            line_idx,
                            std::mem::take(&mut row_text),
                            row_start,
                            byte,
                            std::mem::take(&mut owners),
                        );
                        pushed_for_line = true;
                        col = 0;
                    }
                    if row_text.is_empty() {
                        row_start = byte;
                    }
                    let start_col = col;
                    row_text.push(ch);
                    col += char_width;
                    row_end = byte + ch.len_utf8();
                    if let Some(element) = token_owner {
                        if let Some(last) = owners.last_mut() {
                            if last.2 == element && last.1 == start_col {
                                last.1 = col;
                            } else {
                                owners.push((start_col, col, element));
                            }
                        } else {
                            owners.push((start_col, col, element));
                        }
                    }
                }
            }
            if !row_text.is_empty() || !pushed_for_line {
                Self::push_visual_row(&mut rows, line_idx, row_text, row_start, row_end, owners);
            }
        }
        rows
    }

    fn push_visual_row(
        rows: &mut Vec<VisualRow>,
        doc_line: usize,
        text: String,
        start: usize,
        end: usize,
        owners: Vec<(usize, usize, usize)>,
    ) {
        rows.push(VisualRow {
            doc_line,
            start,
            end,
            text,
            owners,
        });
    }

    fn max_scroll(&mut self) -> usize {
        if self.view_mode == ViewMode::Visual {
            let rows = self
                .visual_projection
                .as_ref()
                .map(|projection| projection.rows as usize)
                .unwrap_or(0);
            return rows.saturating_sub(self.viewport_height.max(1));
        }
        self.ensure_layout();
        self.visual
            .len()
            .saturating_sub(self.viewport_height.max(1))
    }

    fn scroll_by(&mut self, delta: isize) {
        let max = self.max_scroll() as isize;
        self.scroll = (self.scroll as isize + delta).clamp(0, max) as usize;
    }

    fn page_size(&self) -> usize {
        self.viewport_height.saturating_sub(1).max(1)
    }

    fn is_text_control(el: &ElementInfo) -> bool {
        el.input_type == "contenteditable"
            || el.tag == "textarea"
            || (el.tag == "input"
                && matches!(
                    el.input_type.as_str(),
                    "" | "text" | "search" | "email" | "password" | "url" | "tel" | "number"
                ))
    }

    fn enter_input_mode(&mut self) {
        if let Some(el) = self.focused() {
            if Self::is_text_control(el) {
                self.input_buffer = el.value.clone();
                self.mode = Mode::Input;
            }
        }
    }

    fn open_file_picker(&mut self, target: usize) {
        let root = std::env::var("NOC_UPLOAD_DIR")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
        let root = std::fs::canonicalize(&root).unwrap_or(root);
        let current = root.clone();
        let entries = Self::file_picker_entries(&current);
        self.file_picker = Some(FilePicker {
            root,
            current,
            entries,
            selected: 0,
            target,
        });
        self.needs_draw = true;
    }

    fn file_picker_entries(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
        let mut entries: Vec<std::path::PathBuf> = std::fs::read_dir(dir)
            .ok()
            .into_iter()
            .flatten()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| !name.starts_with('.'))
            })
            .collect();
        entries.sort_by(|a, b| {
            let a_dir = a.is_dir();
            let b_dir = b.is_dir();
            b_dir.cmp(&a_dir).then(a.cmp(b))
        });
        entries
    }

    fn handle_file_picker_key(&mut self, key: KeyEvent) -> bool {
        let Some(picker) = self.file_picker.as_mut() else {
            return false;
        };
        match key.code {
            KeyCode::Esc => {
                self.file_picker = None;
                self.summary = Some("file selection cancelled".to_string());
            }
            KeyCode::Up | KeyCode::Char('k') | KeyCode::Char('K') => {
                picker.selected = picker.selected.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Char('J') => {
                if picker.selected + 1 < picker.entries.len() {
                    picker.selected += 1;
                }
            }
            KeyCode::Backspace => {
                let root = picker.root.clone();
                if let Some(parent) = picker.current.parent() {
                    if parent.starts_with(&root) {
                        picker.current = parent.to_path_buf();
                        picker.entries = Self::file_picker_entries(&picker.current);
                        picker.selected = 0;
                    }
                }
            }
            KeyCode::Enter | KeyCode::Char(' ') => {
                if let Some(path) = picker.entries.get(picker.selected).cloned() {
                    if path.is_dir() {
                        picker.current = path;
                        picker.entries = Self::file_picker_entries(&picker.current);
                        picker.selected = 0;
                    } else {
                        let target = picker.target;
                        let display = path.display().to_string();
                        self.send(Command::SetValue(target, display.clone(), false));
                        self.file_picker = None;
                        self.summary = Some(format!("file {display}"));
                    }
                }
            }
            _ => {}
        }
        self.needs_draw = true;
        true
    }

    fn activate(&mut self) {
        let Some(el) = self.focused().cloned() else {
            return;
        };
        if el.disabled {
            self.summary = Some("disabled".to_string());
            return;
        }
        match (el.tag.as_str(), el.input_type.as_str()) {
            ("input", "checkbox") | ("input", "radio") => self.send(Command::Toggle(el.index)),
            ("input", "file") => self.open_file_picker(el.index),
            ("input", _) if Self::is_text_control(&el) => self.enter_input_mode(),
            ("textarea", _) => self.enter_input_mode(),
            (_, "contenteditable") => self.enter_input_mode(),
            ("select", _) => self.send(Command::Select(el.index, 1)),
            _ => self.send(Command::Click(el.index)),
        }
    }

    /// Scroll keys are safe even while a page is still loading (they act on the
    /// preview text). Returns true when the key was consumed.
    fn scroll_key(&mut self, code: &KeyCode) -> bool {
        match code {
            KeyCode::Up | KeyCode::Char('k') | KeyCode::Char('K') => {
                self.scroll_by(-1);
                true
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Char('J') => {
                self.scroll_by(1);
                true
            }
            KeyCode::PageUp => {
                let page = self.page_size() as isize;
                self.scroll_by(-page);
                true
            }
            KeyCode::PageDown => {
                let page = self.page_size() as isize;
                self.scroll_by(page);
                true
            }
            KeyCode::Home => {
                self.scroll = 0;
                true
            }
            KeyCode::End => {
                self.scroll = self.max_scroll();
                true
            }
            _ => false,
        }
    }

    fn handle_key(&mut self, key: KeyEvent) {
        if !matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) {
            return;
        }
        if self.file_picker.is_some() {
            self.handle_file_picker_key(key);
            return;
        }
        self.needs_draw = true;
        if key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C'))
        {
            self.send(Command::Quit);
            self.quit = true;
            return;
        }

        if self.search_mode {
            match key.code {
                KeyCode::Esc => {
                    self.search_mode = false;
                    self.search_query.clear();
                    self.refresh_search();
                }
                KeyCode::Enter => self.search_jump(),
                KeyCode::Backspace => {
                    self.search_query.pop();
                    self.refresh_search();
                }
                KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.search_query.push(c);
                    self.refresh_search();
                }
                _ => {}
            }
            return;
        }

        if self.mode == Mode::Input {
            match key.code {
                KeyCode::Esc => {
                    self.mode = Mode::Nav;
                }
                KeyCode::Enter => {
                    let index = self.focus + 1;
                    self.send(Command::SetValue(index, self.input_buffer.clone(), true));
                    self.mode = Mode::Nav;
                }
                KeyCode::Tab => {
                    self.mode = Mode::Nav;
                    self.focus_next();
                }
                KeyCode::Backspace => {
                    self.input_buffer.pop();
                    let index = self.focus + 1;
                    self.send(Command::SetValue(index, self.input_buffer.clone(), false));
                }
                KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.input_buffer.push(c);
                    let index = self.focus + 1;
                    self.send(Command::SetValue(index, self.input_buffer.clone(), false));
                }
                _ => {}
            }
            return;
        }

        // Elements are not usable until the page settles: a preview or a cached
        // Back snapshot must not send commands against stale indices.
        if self.state != LoadState::Done {
            match key.code {
                KeyCode::Char('r') | KeyCode::Char('R')
                    if matches!(self.state, LoadState::Error(_)) =>
                {
                    self.reload();
                }
                KeyCode::Char('q') | KeyCode::Char('Q') => {
                    self.send(Command::Quit);
                    self.quit = true;
                }
                _ => {
                    self.scroll_key(&key.code);
                }
            }
            return;
        }

        if self.scroll_key(&key.code) {
            return;
        }

        if let KeyCode::Char(mode_key) = key.code {
            let target = match mode_key.to_ascii_lowercase() {
                't' => Some(ViewMode::Text),
                'v' => Some(ViewMode::Visual),
                'r' => Some(ViewMode::Reader),
                _ => None,
            };
            if let Some(target) = target {
                self.switch_view(target);
                return;
            }
        }

        if self.view_mode != ViewMode::Text {
            match key.code {
                KeyCode::Char('q') | KeyCode::Char('Q') => {
                    self.send(Command::Quit);
                    self.quit = true;
                }
                KeyCode::Char('b') | KeyCode::Char('B') => self.go_back(),
                KeyCode::Char('y') | KeyCode::Char('Y') => self.yank_visible(),
                KeyCode::Char('[') => {
                    self.send(Command::History(-1));
                }
                KeyCode::Char(']') => {
                    self.send(Command::History(1));
                }
                KeyCode::Char('/') if self.view_mode == ViewMode::Reader => {
                    self.search_mode = true;
                    self.search_query.clear();
                    self.refresh_search();
                }
                KeyCode::Char('n')
                    if self.view_mode == ViewMode::Reader && !self.search_query.is_empty() =>
                {
                    self.search_jump();
                }
                KeyCode::Char('N')
                    if self.view_mode == ViewMode::Reader && !self.search_query.is_empty() =>
                {
                    self.search_jump();
                }
                KeyCode::Char('e') | KeyCode::Char('E') if self.view_mode == ViewMode::Reader => {
                    self.eink = !self.eink;
                    self.layout_dirty = true;
                    self.layout_width = 0;
                    self.summary = Some(if self.eink {
                        "e-ink profile on".to_string()
                    } else {
                        "e-ink profile off".to_string()
                    });
                    self.refresh_search();
                    self.scroll = self.scroll.min(self.max_scroll());
                    self.needs_clear = true;
                }
                _ => {}
            }
            return;
        }

        match key.code {
            KeyCode::Char('q') | KeyCode::Char('Q') => {
                self.send(Command::Quit);
                self.quit = true;
            }
            KeyCode::Esc => {
                self.jump.clear();
                self.jump_started = None;
            }
            KeyCode::Tab => {
                if key.modifiers.contains(KeyModifiers::SHIFT) {
                    self.focus_prev();
                } else {
                    self.focus_next();
                }
            }
            KeyCode::BackTab => self.focus_prev(),
            KeyCode::Char('b') | KeyCode::Char('B') => self.go_back(),
            KeyCode::Char('[') => {
                self.send(Command::History(-1));
            }
            KeyCode::Char(']') => {
                self.send(Command::History(1));
            }
            KeyCode::Left if key.modifiers.contains(KeyModifiers::ALT) => {
                self.send(Command::History(-1));
            }
            KeyCode::Right if key.modifiers.contains(KeyModifiers::ALT) => {
                self.send(Command::History(1));
            }
            KeyCode::Char('n') | KeyCode::Char('N') => self.focus_next(),
            KeyCode::Char('p') | KeyCode::Char('P') => self.focus_prev(),
            KeyCode::Char(c) if c.is_ascii_digit() => {
                self.jump.push(c);
                self.jump_started = Some(Instant::now());
            }
            KeyCode::Backspace => {
                self.jump.pop();
                self.jump_started = if self.jump.is_empty() {
                    None
                } else {
                    Some(Instant::now())
                };
            }
            KeyCode::Enter | KeyCode::Char(' ') => {
                if !self.jump.is_empty() {
                    self.commit_jump();
                } else {
                    self.activate();
                }
            }
            KeyCode::Char('e') | KeyCode::Char('E') => {
                if let Some(el) = self.focused() {
                    self.send(Command::DoubleClick(el.index));
                }
            }
            KeyCode::Char('s') | KeyCode::Char('S') => {
                if let Some(el) = self.focused() {
                    self.send(Command::Submit(el.index));
                }
            }
            KeyCode::Char('/') => {
                self.search_mode = true;
                self.search_query.clear();
                self.refresh_search();
            }
            KeyCode::Char('y') | KeyCode::Char('Y') => self.yank_visible(),
            KeyCode::Char('d') | KeyCode::Char('D') => {
                self.url = "noc-downloads:".to_string();
                self.send(Command::Navigate(self.url.clone()));
                self.summary = Some("downloads".to_string());
            }
            _ => {}
        }
    }

    fn status_text(&self) -> String {
        if self.file_picker.is_some() {
            return " FILE PICKER  |  Up/Down select  |  Enter open/choose  |  Backspace up  |  Esc cancel".to_string();
        }
        if self.search_mode {
            return format!(
                " /{}_  |  {} match{}  |  Enter next  |  Esc cancel",
                self.search_query,
                self.search_matches.len(),
                if self.search_matches.len() == 1 {
                    ""
                } else {
                    "es"
                }
            );
        }
        match &self.state {
            LoadState::Loading => {
                let secs = self
                    .load_started
                    .map(|start| start.elapsed().as_secs_f64())
                    .unwrap_or(0.0);
                format!(
                    " Loading {}{}  {:.1}s  |  q quit",
                    self.url,
                    LOADING_DOTS[(self.tick / 10) % LOADING_DOTS.len()],
                    secs
                )
            }
            LoadState::Error(message) => {
                format!(" Error  {}  |  {}  |  q quit", self.url, message)
            }
            LoadState::Done => {
                if self.mode == Mode::Nav && !self.jump.is_empty() {
                    return format!(
                        " JUMP to #{}  |  Enter go  |  Esc cancel  |  q quit",
                        self.jump
                    );
                }
                let mode = match (self.view_mode, self.mode) {
                    (ViewMode::Text, Mode::Nav) => "NAV".to_string(),
                    (ViewMode::Text, Mode::Input) => "INPUT".to_string(),
                    (ViewMode::Reader, _) if self.eink => "READER EINK".to_string(),
                    (ViewMode::Reader, _) => "READER".to_string(),
                    (ViewMode::Visual, _) => "VISUAL".to_string(),
                };
                let focus = match self.view_mode {
                    ViewMode::Text => match self.focused() {
                        Some(el) => format!(
                            "#{}/{} {} {}",
                            self.focus + 1,
                            self.elements.len(),
                            el.tag,
                            el.label
                        ),
                        None => "no interactive elements".to_string(),
                    },
                    ViewMode::Reader => self
                        .reader_article
                        .as_ref()
                        .map(|article| format!("article: {}", article.title))
                        .unwrap_or_else(|| "extracting article".to_string()),
                    ViewMode::Visual => self
                        .visual_projection
                        .as_ref()
                        .map(|projection| {
                            format!(
                                "layout {}x{} (content {} rows)",
                                projection.width, projection.rows, projection.content_rows
                            )
                        })
                        .unwrap_or_else(|| "building visual layout".to_string()),
                };
                let summary = self
                    .summary
                    .as_ref()
                    .map(|s| format!("  [{}]", s))
                    .unwrap_or_default();
                if self.mode == Mode::Input && self.view_mode == ViewMode::Text {
                    format!(
                        " INPUT {} = {}_  |  Enter submit  |  Esc nav{}",
                        self.focused().map(|e| e.label.as_str()).unwrap_or(""),
                        self.input_buffer,
                        summary
                    )
                } else if self.view_mode == ViewMode::Visual {
                    format!(
                        " Done  {}  |  {} visual rows  |  {}  |  {}{}  |  q quit",
                        self.url,
                        self.visual_projection
                            .as_ref()
                            .map(|projection| projection.rows)
                            .unwrap_or(0),
                        focus,
                        mode,
                        summary
                    )
                } else {
                    format!(
                        " Done  {}  |  {} lines  |  focus {}  |  {}{}  |  q quit",
                        self.url,
                        self.lines.len(),
                        focus,
                        mode,
                        summary
                    )
                }
            }
        }
    }

    fn smoke_step(&mut self) {
        if self.state != LoadState::Done {
            return;
        }
        if let Some(at) = self.smoke_quit_at {
            if Instant::now() >= at {
                self.send(Command::Quit);
                self.quit = true;
            }
            return;
        }
        if self.smoke_started {
            return;
        }
        self.smoke_started = true;
        eprintln!(
            "[smoke] url={} lines={} elements={}",
            self.url,
            self.lines.len(),
            self.elements.len()
        );
        for el in self.elements.iter().take(30) {
            eprintln!(
                "[smoke] [{}] <{} type={} name={} id={} label={:?} value={:?} checked={} line={}>",
                el.index,
                el.tag,
                el.input_type,
                el.name,
                el.id,
                el.label,
                el.value,
                el.checked,
                el.line
            );
        }
        if let Some(el) = self
            .elements
            .iter()
            .find(|e| Self::is_text_control(e))
            .cloned()
        {
            self.focus_index(el.index.saturating_sub(1));
            self.handle_key(KeyEvent::from(KeyCode::Enter));
            for c in "hello".chars() {
                self.handle_key(KeyEvent::from(KeyCode::Char(c)));
            }
            eprintln!("[smoke] typed into #{} {}", el.index, el.label);
        } else {
            eprintln!("[smoke] no text input found");
        }
        self.smoke_quit_at = Some(Instant::now() + Duration::from_millis(800));
    }

    fn styled_row<'a>(
        row: &'a VisualRow,
        matches: &[(usize, usize, usize)],
        focused: bool,
    ) -> Line<'a> {
        let mut ranges: Vec<(usize, usize)> = matches
            .iter()
            .filter(|(line, _, _)| *line == row.doc_line)
            .filter_map(|(_, start, end)| {
                let start = (*start).max(row.start);
                let end = (*end).min(row.end);
                if start < end {
                    Some((start - row.start, end - row.start))
                } else {
                    None
                }
            })
            .collect();
        ranges.sort();
        let mut spans: Vec<Span<'a>> = Vec::new();
        let mut pos = 0;
        for (start, end) in ranges {
            if start < pos || end > row.text.len() || start >= end {
                continue;
            }
            if start > pos {
                spans.push(Span::raw(&row.text[pos..start]));
            }
            spans.push(Span::styled(
                &row.text[start..end],
                Style::default().bg(Color::Yellow).fg(Color::Black),
            ));
            pos = end;
        }
        if pos < row.text.len() {
            spans.push(Span::raw(&row.text[pos..]));
        }
        if spans.is_empty() {
            spans.push(Span::raw(""));
        }
        let styled = Line::from(spans);
        if focused {
            styled.style(Style::default().bg(Color::DarkGray))
        } else {
            styled
        }
    }

    fn visual_row_line(projection: &VisualProjection, row: usize) -> Line<'static> {
        let cells = projection.row(row);
        let mut spans: Vec<Span<'static>> = Vec::new();
        let mut buffer = String::new();
        let mut current_key: Option<(u16, u16, u8)> = None;
        let style_for = |fg_idx: u16, bg_idx: u16, modifiers: u8| -> Style {
            let mut style = Style::default();
            if fg_idx != 0 {
                if let Some(color) = projection
                    .fg_palette
                    .get(fg_idx as usize)
                    .and_then(|value| parse_css_color(value))
                {
                    style = style.fg(color);
                }
            }
            if bg_idx != 0 {
                if let Some(color) = projection
                    .bg_palette
                    .get(bg_idx as usize)
                    .and_then(|value| parse_css_color(value))
                {
                    style = style.bg(color);
                }
            }
            if modifiers & 1 != 0 {
                style = style.add_modifier(Modifier::BOLD);
            }
            if modifiers & 2 != 0 {
                style = style.add_modifier(Modifier::UNDERLINED);
            }
            if modifiers & 4 != 0 {
                style = style.add_modifier(Modifier::ITALIC);
            }
            if modifiers & 8 != 0 {
                style = style.add_modifier(Modifier::DIM);
            }
            style
        };
        let mut index = 0;
        while index < cells.len() {
            let cell = cells[index];
            let step = if cell.width == 0 {
                1
            } else {
                cell.width.max(1) as usize
            };
            if cell.width == 0 {
                index += step;
                continue;
            }
            let key = (cell.fg, cell.bg, cell.modifiers);
            if current_key.is_some_and(|current| current != key) {
                let style = style_for(
                    current_key.unwrap().0,
                    current_key.unwrap().1,
                    current_key.unwrap().2,
                );
                spans.push(Span::styled(std::mem::take(&mut buffer), style));
            }
            current_key = Some(key);
            buffer.push(cell.ch);
            index += step;
        }
        if !buffer.is_empty() || spans.is_empty() {
            let key = current_key.unwrap_or((0, 0, 0));
            spans.push(Span::styled(buffer, style_for(key.0, key.1, key.2)));
        }
        Line::from(spans)
    }

    fn draw(&mut self, frame: &mut Frame) {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(0), Constraint::Length(3)])
            .split(frame.area());

        if chunks[0].width as usize != self.viewport_width {
            self.viewport_width = (chunks[0].width as usize).max(1);
            self.layout_dirty = true;
        }
        self.viewport_height = chunks[0].height as usize;
        if self.view_mode == ViewMode::Visual {
            let visual_max_scroll = self.max_scroll();
            if self.state != LoadState::Done {
                let message = match &self.state {
                    LoadState::Loading => format!("Loading {} ...", self.url),
                    LoadState::Error(message) => format!("Error: {message}"),
                    LoadState::Done => unreachable!(),
                };
                frame.render_widget(
                    Paragraph::new(message).alignment(Alignment::Center),
                    chunks[0],
                );
            } else if !self.projection_pending
                && self
                    .visual_projection
                    .as_ref()
                    .is_none_or(|projection| projection.width as usize != self.viewport_width)
            {
                self.request_view_mode();
            }
            if self.state != LoadState::Done {
                // The status line still renders loading/error feedback below.
            } else if self.projection_pending || self.visual_projection.is_none() {
                frame.render_widget(
                    Paragraph::new("Building visual layout...").alignment(Alignment::Center),
                    chunks[0],
                );
            } else if let Some(projection) = &self.visual_projection {
                self.scroll = self.scroll.min(visual_max_scroll);
                let start = self.scroll.min(projection.rows as usize);
                let end = (start + self.viewport_height.max(1)).min(projection.rows as usize);
                let lines = (start..end)
                    .map(|row| Self::visual_row_line(projection, row))
                    .collect::<Vec<_>>();
                if lines.is_empty() {
                    frame.render_widget(
                        Paragraph::new("(empty visual layout)").alignment(Alignment::Center),
                        chunks[0],
                    );
                } else {
                    frame.render_widget(Paragraph::new(Text::from(lines)), chunks[0]);
                }
            }
        } else {
            self.ensure_layout();
            self.scroll = self.scroll.min(self.max_scroll());
            if self.lines.is_empty() {
                let message = match &self.state {
                    LoadState::Loading => format!("Loading {} ...", self.url),
                    LoadState::Done => "(no visible text)".to_string(),
                    LoadState::Error(message) => format!("Error: {message}"),
                };
                frame.render_widget(
                    Paragraph::new(message).alignment(Alignment::Center),
                    chunks[0],
                );
            } else {
                // Only materialise the visible window. Building a `Line` for
                // every line in the document made redraws O(document) and
                // visibly slow on large pages.
                let focus_line = self.current_line();
                let start = self.scroll.min(self.visual.len());
                let end = (start + self.viewport_height.max(1)).min(self.visual.len());
                let lines = self.visual[start..end]
                    .iter()
                    .map(|row| {
                        Self::styled_row(
                            row,
                            &self.search_matches,
                            self.view_mode == ViewMode::Text && row.doc_line == focus_line,
                        )
                    })
                    .collect::<Vec<_>>();
                frame.render_widget(Paragraph::new(Text::from(lines)), chunks[0]);
            }
        }

        let mut bottom =
            vec![Line::from(self.status_text())
                .style(Style::default().add_modifier(Modifier::REVERSED))];
        for line in KEY_LEGEND.lines() {
            bottom.push(Line::from(line).style(Style::default().fg(Color::DarkGray)));
        }
        frame.render_widget(Paragraph::new(Text::from(bottom)), chunks[1]);

        if let Some(picker) = &self.file_picker {
            frame.render_widget(Clear, frame.area());
            let area = ratatui::layout::Rect {
                x: frame.area().x + 2,
                y: frame.area().y + 1,
                width: frame.area().width.saturating_sub(4).max(20),
                height: frame.area().height.saturating_sub(3).max(5),
            };
            let items: Vec<ListItem> = if picker.entries.is_empty() {
                vec![ListItem::new("<empty directory>")]
            } else {
                picker
                    .entries
                    .iter()
                    .enumerate()
                    .map(|(index, path)| {
                        let suffix = if path.is_dir() { "/" } else { "" };
                        let label = format!(
                            "{}{}{}",
                            if index == picker.selected { "> " } else { "  " },
                            path.file_name()
                                .and_then(|name| name.to_str())
                                .unwrap_or("?"),
                            suffix
                        );
                        let style = if index == picker.selected {
                            Style::default().add_modifier(Modifier::REVERSED)
                        } else {
                            Style::default()
                        };
                        ListItem::new(label).style(style)
                    })
                    .collect()
            };
            let list = List::new(items).block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(format!(" FILE: {}", picker.current.display())),
            );
            frame.render_widget(list, area);
        }

        self.needs_draw = false;
        self.tick = self.tick.wrapping_add(1);
    }

    fn demo_step(&mut self) {
        if self.state != LoadState::Done {
            return;
        }
        match self.demo_phase {
            0 => {
                if let Some(el) = self
                    .elements
                    .iter()
                    .find(|e| Self::is_text_control(e))
                    .cloned()
                {
                    self.focus_index(el.index.saturating_sub(1));
                    self.handle_key(KeyEvent::from(KeyCode::Enter));
                    for c in "Test todo".chars() {
                        self.handle_key(KeyEvent::from(KeyCode::Char(c)));
                    }
                    self.handle_key(KeyEvent::from(KeyCode::Enter));
                    self.demo_phase = 1;
                }
            }
            1 => {
                if let Some(el) = self
                    .elements
                    .iter()
                    .find(|e| {
                        e.input_type == "checkbox" && e.label.to_lowercase().contains("test todo")
                    })
                    .cloned()
                {
                    self.focus_index(el.index.saturating_sub(1));
                    self.handle_key(KeyEvent::from(KeyCode::Char(' ')));
                    self.demo_phase = 2;
                }
            }
            2 => {
                // Correct descendant-rule CSS hides TodoMVC's hover-only
                // per-item delete button. Use the visible "Clear completed"
                // action for the same delete step, with the old label as a
                // fallback for pages that keep it visible.
                if let Some(el) = self
                    .elements
                    .iter()
                    .find(|e| {
                        e.tag == "button"
                            && (e.label.to_lowercase().contains("clear completed")
                                || e.label.to_lowercase().contains("delete"))
                    })
                    .cloned()
                {
                    self.focus_index(el.index.saturating_sub(1));
                    self.handle_key(KeyEvent::from(KeyCode::Enter));
                    self.demo_phase = 3;
                    self.demo_quit_at = Some(Instant::now() + Duration::from_millis(700));
                }
            }
            3 if self.demo_quit_at.is_some_and(|at| Instant::now() >= at) => {
                self.send(Command::Quit);
                self.quit = true;
            }
            _ => {}
        }
    }
}

/// Default per-worker address-space cap. Override with `NOC_WORKER_MEMORY_MB`
/// (`0` disables the cap). This is a containment limit, not the JS heap budget:
/// the QuickJS heap budget lives inside the worker.
const DEFAULT_WORKER_MEMORY_MB: u64 = 3072;
const WORKER_MEMORY_ENV: &str = "NOC_WORKER_MEMORY_MB";

fn worker_memory_limit_mb() -> u64 {
    std::env::var(WORKER_MEMORY_ENV)
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_WORKER_MEMORY_MB)
}

fn page_url_allowed(url: &str) -> bool {
    noc_spike::security::navigation_allowed(url, true)
}

/// Start the worker with a minimal environment. Page code must not inherit
/// user API keys, tokens, or unrelated secrets from the TUI's environment.
fn apply_worker_environment(command: &mut ProcessCommand) {
    command.env_clear();
    const KEEP: &[&str] = &[
        "SYSTEMROOT",
        "WINDIR",
        "TEMP",
        "TMP",
        "TMPDIR",
        "HOME",
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "NO_PROXY",
        "http_proxy",
        "https_proxy",
        "all_proxy",
        "no_proxy",
    ];
    for key in KEEP {
        if let Ok(value) = std::env::var(key) {
            command.env(key, value);
        }
    }
    for (key, value) in std::env::vars() {
        if key.starts_with("NOC_") {
            command.env(key, value);
        }
    }
}

/// The TUI's handle to the isolated page process.
///
/// All untrusted HTML/CSS/JavaScript runs in a child `noc --page-worker`
/// process. The parent only exchanges line-delimited JSON `Command`/`UiEvent`
/// values with it, so an engine crash, a QuickJS assertion, or native memory
/// exhaustion cannot take down the terminal UI.
struct WorkerSession {
    child: Child,
    /// Kept so `Drop` can ask the worker to shut down even after the UI's
    /// sender has been dropped.
    quit_tx: Sender<Command>,
    #[cfg(windows)]
    _job: Option<JobHandle>,
}

impl WorkerSession {
    fn spawn(url: &str) -> Result<(Self, Sender<Command>, Receiver<UiEvent>)> {
        if !page_url_allowed(url) {
            anyhow::bail!("page URL blocked by NOC_ALLOWED_ORIGINS/private-network policy");
        }
        let exe = std::env::current_exe().context("locate the noc executable")?;
        let mut command = ProcessCommand::new(&exe);
        apply_worker_environment(&mut command);
        if std::env::var("NOC_APPCONTAINER").is_ok_and(|value| value == "1") {
            command.arg("--appcontainer-launch");
        }
        let mut child = command
            .arg("--page-worker")
            .arg(url)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .with_context(|| format!("spawn page worker {}", exe.display()))?;

        // Windows: put the child (and any descendants) in a job object. The
        // job enforces the memory cap and dies with the parent even if the UI
        // is killed from Task Manager.
        #[cfg(windows)]
        let job = match JobHandle::assign(&child) {
            Ok(job) => Some(job),
            Err(e) => {
                eprintln!("[noc] page-worker confinement unavailable: {e}");
                None
            }
        };

        let worker_stdin = child.stdin.take().context("page worker stdin")?;
        let worker_stdout = child.stdout.take().context("page worker stdout")?;

        let (cmd_tx, cmd_rx) = mpsc::channel::<Command>();
        // Bounded event channel: a fast page cannot force the parent to buffer
        // unbounded snapshots. The reader thread blocks on the pipe instead.
        let (evt_tx, evt_rx) = mpsc::sync_channel::<UiEvent>(8);

        thread::Builder::new()
            .name("noc-worker-in".to_string())
            .spawn(move || {
                let mut out = BufWriter::new(worker_stdin);
                for command in cmd_rx {
                    let encoded = match serde_json::to_vec(&command) {
                        Ok(encoded) => encoded,
                        Err(e) => {
                            eprintln!("[noc] encode command: {e}");
                            break;
                        }
                    };
                    if write_frame(&mut out, &encoded).is_err() {
                        break;
                    }
                }
            })
            .context("spawn worker stdin bridge")?;

        thread::Builder::new()
            .name("noc-worker-out".to_string())
            .spawn(move || {
                let mut reader = BufReader::new(worker_stdout);
                let mut handshaken = false;
                loop {
                    let payload = match read_frame(&mut reader) {
                        Ok(Some(payload)) => payload,
                        Ok(None) => break,
                        Err(e) => {
                            let _ = evt_tx.send(UiEvent::Error(format!(
                                "page-worker IPC framing error: {e}"
                            )));
                            break;
                        }
                    };
                    let event = match serde_json::from_slice::<UiEvent>(&payload) {
                        Ok(event) => event,
                        Err(e) => {
                            let _ = evt_tx.send(UiEvent::Error(format!(
                                "page-worker sent invalid event: {e}"
                            )));
                            break;
                        }
                    };
                    if let UiEvent::Ready { protocol } = event {
                        if protocol != IPC_PROTOCOL_VERSION {
                            let _ = evt_tx.send(UiEvent::Error(format!(
                                "page-worker protocol {protocol} != expected {IPC_PROTOCOL_VERSION}"
                            )));
                            break;
                        }
                        handshaken = true;
                        continue;
                    }
                    if !handshaken {
                        let _ = evt_tx.send(UiEvent::Error(
                            "page-worker sent an event before its handshake".to_string(),
                        ));
                        break;
                    }
                    if evt_tx.send(event).is_err() {
                        break;
                    }
                }
                if !handshaken {
                    let _ = evt_tx.send(UiEvent::Error(
                        "page-worker closed before completing its handshake".to_string(),
                    ));
                }
            })
            .context("spawn worker stdout bridge")?;

        Ok((
            Self {
                child,
                quit_tx: cmd_tx.clone(),
                #[cfg(windows)]
                _job: job,
            },
            cmd_tx,
            evt_rx,
        ))
    }

    /// Human-readable exit status once the worker has actually exited.
    fn exit_description(&mut self) -> Option<String> {
        match self.child.try_wait() {
            Ok(Some(status)) => Some(match status.code() {
                Some(code) => format!("exit code {code}"),
                None => "terminated by signal".to_string(),
            }),
            _ => None,
        }
    }
}

impl Drop for WorkerSession {
    fn drop(&mut self) {
        // Ask the worker to stop, then give it a moment to flush and exit.
        let _ = self.quit_tx.send(Command::Quit);
        let deadline = Instant::now() + Duration::from_millis(500);
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(10));
                }
                _ => break,
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(windows)]
struct JobHandle(HANDLE);

#[cfg(windows)]
// SAFETY: a Windows job handle is process-wide; dropping it from another
// thread is allowed as long as it is not used concurrently. `WorkerSession`
// keeps the only reference and is confined to the UI thread.
unsafe impl Send for JobHandle {}

#[cfg(windows)]
impl JobHandle {
    fn assign(child: &Child) -> io::Result<Self> {
        use std::ffi::c_void;

        let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if job.is_null() {
            return Err(io::Error::last_os_error());
        }
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
            | JOB_OBJECT_LIMIT_ACTIVE_PROCESS
            | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
        // The worker itself is one active process; descendants are forbidden.
        // In AppContainer helper mode the helper spawns the actual worker, so
        // allow exactly helper + worker.
        info.BasicLimitInformation.ActiveProcessLimit =
            if std::env::var("NOC_APPCONTAINER").is_ok_and(|value| value == "1") {
                2
            } else {
                1
            };
        let memory_mb = worker_memory_limit_mb();
        if memory_mb > 0 {
            info.BasicLimitInformation.LimitFlags |=
                JOB_OBJECT_LIMIT_PROCESS_MEMORY | JOB_OBJECT_LIMIT_JOB_MEMORY;
            info.ProcessMemoryLimit = (memory_mb as usize).saturating_mul(1024 * 1024);
            info.JobMemoryLimit = info.ProcessMemoryLimit;
        }
        let configured = unsafe {
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if configured == 0 {
            let e = io::Error::last_os_error();
            unsafe { CloseHandle(job) };
            return Err(e);
        }
        // UI restrictions are a separate job information class.
        let mut ui: JOBOBJECT_BASIC_UI_RESTRICTIONS = unsafe { std::mem::zeroed() };
        ui.UIRestrictionsClass = JOB_OBJECT_UILIMIT_HANDLES
            | JOB_OBJECT_UILIMIT_READCLIPBOARD
            | JOB_OBJECT_UILIMIT_WRITECLIPBOARD
            | JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS
            | JOB_OBJECT_UILIMIT_DISPLAYSETTINGS
            | JOB_OBJECT_UILIMIT_GLOBALATOMS
            | JOB_OBJECT_UILIMIT_DESKTOP
            | JOB_OBJECT_UILIMIT_EXITWINDOWS;
        unsafe {
            SetInformationJobObject(
                job,
                JobObjectBasicUIRestrictions,
                &ui as *const _ as *const c_void,
                std::mem::size_of::<JOBOBJECT_BASIC_UI_RESTRICTIONS>() as u32,
            );
        }
        let assigned = unsafe { AssignProcessToJobObject(job, child.as_raw_handle() as HANDLE) };
        if assigned == 0 {
            let e = io::Error::last_os_error();
            unsafe { CloseHandle(job) };
            return Err(e);
        }
        Ok(Self(job))
    }
}

#[cfg(windows)]
impl Drop for JobHandle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

struct TerminalGuard;

impl TerminalGuard {
    fn enter() -> Result<Self> {
        enable_raw_mode()?;
        let mut stdout = io::stdout();
        if let Err(e) = execute!(stdout, EnterAlternateScreen, EnableMouseCapture, Hide) {
            restore_terminal();
            return Err(e.into());
        }
        Ok(Self)
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        restore_terminal();
    }
}

fn restore_terminal() {
    let _ = disable_raw_mode();
    let mut stdout = io::stdout();
    let _ = execute!(stdout, DisableMouseCapture, LeaveAlternateScreen, Show);
}

fn ascii_lower(text: &str) -> String {
    text.chars().map(|c| c.to_ascii_lowercase()).collect()
}

fn base64_encode(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0];
        let b1 = *chunk.get(1).unwrap_or(&0);
        let b2 = *chunk.get(2).unwrap_or(&0);
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(b2 & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn osc52_sequence(text: &str) -> Vec<u8> {
    let encoded = base64_encode(text.as_bytes());
    let mut seq = Vec::with_capacity(encoded.len() + 8);
    seq.extend_from_slice(b"\x1b]52;c;");
    seq.extend_from_slice(encoded.as_bytes());
    seq.push(0x07);
    seq
}

/// Copy via the terminal-native OSC 52 clipboard sequence (no crate).
fn copy_osc52(text: &str) -> io::Result<()> {
    let mut stdout = io::stdout();
    stdout.write_all(&osc52_sequence(text))?;
    stdout.flush()
}

fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal();
        previous(info);
    }));
}

fn event_loop<B: Backend>(
    terminal: &mut Terminal<B>,
    app: &mut App,
    demo: bool,
    smoke: bool,
) -> Result<()> {
    // Automation aid for headless/CI smoke runs. Not part of the UI.
    let auto_quit = std::env::var("NOC_AUTO_QUIT_MS")
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .map(Duration::from_millis);
    let started = Instant::now();
    loop {
        if INTERRUPTED.swap(false, Ordering::SeqCst) {
            app.send(Command::Quit);
            app.quit = true;
        }
        if let Some(limit) = auto_quit {
            if started.elapsed() >= limit {
                app.send(Command::Quit);
                app.quit = true;
            }
        }
        app.poll_events();
        if demo {
            app.demo_step();
        }
        if smoke {
            app.smoke_step();
        }
        app.tick_jump();
        if matches!(app.state, LoadState::Loading) {
            app.needs_draw = true;
        }
        if app.needs_clear {
            terminal
                .clear()
                .map_err(|e| anyhow::anyhow!("terminal clear failed: {e}"))?;
            app.needs_clear = false;
            app.needs_draw = true;
        }
        if app.needs_draw {
            terminal
                .draw(|frame| app.draw(frame))
                .map_err(|e| anyhow::anyhow!("terminal draw failed: {e}"))?;
            app.needs_draw = false;
        }
        if app.quit {
            return Ok(());
        }
        if event::poll(POLL_INTERVAL)? {
            loop {
                match event::read()? {
                    Event::Key(key) => app.handle_key(key),
                    Event::Mouse(mouse) => app.handle_mouse(mouse),
                    Event::Resize(width, height) => app.on_resize(width, height),
                    _ => {}
                }
                if !event::poll(Duration::ZERO)? {
                    break;
                }
            }
        }
    }
}

fn run_tui(url: String, demo: bool, smoke: bool, view_mode: ViewMode, eink: bool) -> Result<()> {
    install_interrupt_handler();
    install_panic_hook();
    let _guard = TerminalGuard::enter()?;
    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::new(backend)?;
    terminal.clear()?;
    let mut app = App::new_with_view(url, view_mode, eink);
    let result = event_loop(&mut terminal, &mut app, demo, smoke);
    drop(terminal);
    restore_terminal();
    result
}

#[cfg(debug_assertions)]
fn maybe_panic_test() {
    if std::env::args().any(|arg| arg == "--panic-test") {
        install_panic_hook();
        let _guard = TerminalGuard::enter().expect("enter terminal");
        panic!("intentional panic for terminal restoration smoke test");
    }
}

fn ensure_default_profile() {
    if std::env::var_os("NOC_PROFILE_DIR").is_some() || std::env::var_os("NOC_NO_PROFILE").is_some()
    {
        return;
    }
    let base = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from)
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(std::path::PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .map(|home| std::path::PathBuf::from(home).join(".local").join("share"))
            })
    };
    let dir = base
        .unwrap_or_else(std::env::temp_dir)
        .join("noc")
        .join("profile");
    if std::fs::create_dir_all(&dir).is_ok() {
        std::env::set_var("NOC_PROFILE_DIR", dir);
    }
}

fn main() -> Result<()> {
    ensure_default_profile();
    #[cfg(debug_assertions)]
    maybe_panic_test();
    let mut args = std::env::args().skip(1);
    let first = args.next();
    // Isolated page worker: no TUI, no alternate screen. The parent speaks a
    // line-delimited JSON protocol over stdin/stdout.
    if first.as_deref() == Some("--appcontainer-launch") {
        let rest: Vec<String> = args.collect();
        #[cfg(windows)]
        {
            let code = launch_in_appcontainer(&rest)?;
            std::process::exit(code);
        }
        #[cfg(not(windows))]
        {
            eprintln!("noc: --appcontainer-launch is Windows-only");
            std::process::exit(2);
        }
    }
    if first.as_deref() == Some("--page-worker") {
        let Some(url) = args.next() else {
            eprintln!("usage: noc --page-worker <url>");
            std::process::exit(2);
        };
        // The engine needs the same large stack the old in-process session
        // thread used; the process main thread is too small on Windows.
        thread::Builder::new()
            .name("noc-page-worker".to_string())
            .stack_size(noc_spike::PIPELINE_THREAD_STACK_SIZE)
            .spawn(move || noc_spike::interactive::run_page_worker(url))
            .context("spawn page-worker thread")?
            .join()
            .map_err(|_| anyhow::anyhow!("page-worker thread panicked"))?;
        return Ok(());
    }
    let demo = first.as_deref() == Some("--demo");
    let smoke = first.as_deref() == Some("--smoke");
    let mut initial_view = ViewMode::Text;
    let mut eink = false;
    let mut url = if demo || smoke { args.next() } else { first };
    if url.as_deref() == Some("--eink") {
        eink = true;
        url = args.next();
    }
    if let Some(mode) = url.as_deref() {
        match mode {
            "text" => {
                initial_view = ViewMode::Text;
                url = args.next();
            }
            "visual" => {
                initial_view = ViewMode::Visual;
                url = args.next();
            }
            "reader" => {
                initial_view = ViewMode::Reader;
                url = args.next();
            }
            "--eink" => {
                eink = true;
                url = args.next();
            }
            _ => {}
        }
    }
    if url.as_deref() == Some("--eink") {
        eink = true;
        url = args.next();
    }
    let Some(url) = url else {
        eprintln!("usage: noc [--demo|--smoke] [--eink] [text|visual|reader] <url>");
        std::process::exit(2);
    };
    if url == "-h" || url == "--help" {
        println!(
            "usage: noc [--demo|--smoke] [--eink] [text|visual|reader] <url>\n\nLoad one URL, interact with numbered controls, scroll with j/k or arrows, q to quit.\nSwitch projections in place with t (text), v (visual) and r (reader); all modes share the same live page worker.\n--eink enables the narrow plain-text e-ink profile in Reader mode (toggle with e).\n--demo drives TodoMVC add/complete/delete. --smoke loads a URL, prints its elements, attempts one text input, and quits."
        );
        return Ok(());
    }
    if let Some(extra) = args.next() {
        eprintln!("noc: unexpected argument: {extra}");
        std::process::exit(2);
    }
    if let Err(e) = run_tui(url, demo, smoke, initial_view, eink) {
        eprintln!("noc: {e:#}");
        std::process::exit(1);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;
    use ratatui::layout::Position;

    fn draw_to_string(app: &mut App, width: u16, height: u16) -> String {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        terminal
            .draw(|frame| app.draw(frame))
            .expect("draw test frame");
        let buffer = terminal.backend().buffer();
        let mut out = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                out.push_str(
                    buffer
                        .cell(Position::new(x, y))
                        .map(|cell| cell.symbol())
                        .unwrap_or(" "),
                );
            }
            out.push('\n');
        }
        out
    }

    fn element(index: usize, tag: &str, kind: &str, label: &str, line: usize) -> ElementInfo {
        ElementInfo {
            index,
            tag: tag.to_string(),
            input_type: kind.to_string(),
            name: String::new(),
            id: String::new(),
            label: label.to_string(),
            value: String::new(),
            checked: false,
            selected_index: -1,
            options: Vec::new(),
            disabled: false,
            line,
        }
    }

    #[test]
    fn file_picker_opens_and_sends_selected_path() {
        let dir = std::env::temp_dir().join(format!(
            "noc-picker-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("create picker dir");
        std::fs::write(dir.join("a.txt"), b"a").expect("a");
        std::fs::write(dir.join("b.txt"), b"b").expect("b");
        std::env::set_var("NOC_UPLOAD_DIR", &dir);
        let mut app = App::for_test("u", vec!["[1] file".to_string()]);
        app.elements.push(ElementInfo {
            index: 1,
            tag: "input".to_string(),
            input_type: "file".to_string(),
            name: "doc".to_string(),
            id: String::new(),
            label: "file".to_string(),
            value: String::new(),
            checked: false,
            selected_index: -1,
            options: Vec::new(),
            disabled: false,
            line: 0,
        });
        let (tx, rx) = mpsc::channel();
        app.cmd_tx = Some(tx);
        app.handle_key(KeyEvent::from(KeyCode::Enter));
        assert!(app.file_picker.is_some(), "file picker should open");
        app.handle_key(KeyEvent::from(KeyCode::Down));
        app.handle_key(KeyEvent::from(KeyCode::Enter));
        assert!(app.file_picker.is_none(), "file picker should close");
        assert!(
            matches!(rx.try_recv(), Ok(Command::SetValue(1, path, false)) if path.ends_with("b.txt")),
            "expected selected file path"
        );
        std::env::remove_var("NOC_UPLOAD_DIR");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn renders_content_and_status_in_full_screen() {
        let mut app = App::for_test(
            "u",
            vec![
                "todos".to_string(),
                String::new(),
                "Double-click to edit a todo".to_string(),
                "Created by the TodoMVC Team".to_string(),
                "Part of TodoMVC".to_string(),
            ],
        );
        let frame = draw_to_string(&mut app, 100, 10);
        assert!(frame.contains("todos"));
        assert!(frame.contains("Double-click to edit a todo"));
        assert!(frame.contains("Done"));
        assert!(frame.contains("u"));
        assert!(frame.contains("5 lines"));
        assert!(frame.contains("Tab/Shift+Tab/n/p focus"));
        assert!(frame.contains("q quit"));
        assert_eq!(app.viewport_height, 7);
    }

    #[test]
    fn line_and_page_keys_scroll_and_clamp() {
        let lines = (0..30).map(|n| format!("line {n:02}")).collect();
        let mut app = App::for_test("u", lines);
        let _ = draw_to_string(&mut app, 100, 10);
        assert_eq!(app.viewport_height, 7);
        assert_eq!(app.max_scroll(), 23);

        app.handle_key(KeyEvent::from(KeyCode::Down));
        assert_eq!(app.scroll, 1);
        let frame = draw_to_string(&mut app, 100, 10);
        assert!(frame.contains("line 01"));
        assert!(!frame.contains("line 00"));

        app.handle_key(KeyEvent::from(KeyCode::PageDown));
        assert_eq!(app.scroll, 7);
        app.handle_key(KeyEvent::from(KeyCode::PageUp));
        assert_eq!(app.scroll, 1);
        app.handle_key(KeyEvent::from(KeyCode::End));
        assert_eq!(app.scroll, 23);
        app.handle_key(KeyEvent::from(KeyCode::PageDown));
        assert_eq!(app.scroll, 23);
    }

    #[test]
    fn focus_and_input_keys_use_the_real_command_path() {
        let (tx, rx) = mpsc::channel();
        let mut app = App::for_test_with_elements(
            "u",
            vec!["[1] name".to_string(), "[2] done".to_string()],
            vec![
                element(1, "input", "text", "Name", 0),
                element(2, "input", "checkbox", "Done", 1),
            ],
        );
        app.cmd_tx = Some(tx);
        app.focus_next();
        assert_eq!(app.focus, 1);
        assert!(matches!(rx.try_recv(), Ok(Command::Focus(2))));
        app.handle_key(KeyEvent::from(KeyCode::Char(' ')));
        assert!(matches!(rx.try_recv(), Ok(Command::Toggle(2))));
        app.focus_prev();
        assert_eq!(app.focus, 0);
        let _ = rx.try_recv();
        app.handle_key(KeyEvent::from(KeyCode::Enter));
        assert_eq!(app.mode, Mode::Input);
        app.handle_key(KeyEvent::from(KeyCode::Char('a')));
        assert!(matches!(
            rx.try_recv(),
            Ok(Command::SetValue(1, value, false)) if value == "a"
        ));
        app.handle_key(KeyEvent::from(KeyCode::Enter));
        assert_eq!(app.mode, Mode::Nav);
        assert!(matches!(
            rx.try_recv(),
            Ok(Command::SetValue(1, value, true)) if value == "a"
        ));
    }

    #[test]
    fn demo_and_quit_keys_are_handled() {
        let (tx, rx) = mpsc::channel();
        let mut app = App::for_test_with_elements(
            "u",
            vec!["[1] link".to_string()],
            vec![element(1, "a", "", "link", 0)],
        );
        app.cmd_tx = Some(tx);
        app.handle_key(KeyEvent::from(KeyCode::Enter));
        assert!(matches!(rx.try_recv(), Ok(Command::Click(1))));
        app.handle_key(KeyEvent::from(KeyCode::Char('q')));
        assert!(app.quit);
        assert!(matches!(rx.try_recv(), Ok(Command::Quit)));
    }

    #[test]
    fn number_jump_and_esc_do_not_quit() {
        let elements = (1..=12)
            .map(|i| element(i, "a", "", &format!("link {i}"), 0))
            .collect();
        let mut app = App::for_test_with_elements("u", vec!["[1] link".to_string()], elements);
        app.handle_key(KeyEvent::from(KeyCode::Char('1')));
        app.handle_key(KeyEvent::from(KeyCode::Char('2')));
        assert_eq!(app.jump, "12");
        app.handle_key(KeyEvent::from(KeyCode::Enter));
        assert_eq!(app.focus, 11);
        assert!(app.jump.is_empty());

        app.handle_key(KeyEvent::from(KeyCode::Esc));
        assert!(!app.quit, "Esc must not quit in navigation mode");

        app.handle_key(KeyEvent::from(KeyCode::Char('3')));
        assert_eq!(app.jump, "3");
        app.handle_key(KeyEvent::from(KeyCode::Esc));
        assert!(app.jump.is_empty());

        app.jump = "5".to_string();
        app.jump_started = Some(Instant::now() - Duration::from_secs(1));
        app.tick_jump();
        assert_eq!(app.focus, 4);
        assert!(app.jump.is_empty());
    }

    #[test]
    fn back_navigation_restores_cached_page_instantly() {
        let (tx, rx) = mpsc::channel();
        let mut app = App::for_test_with_elements(
            "old",
            vec!["old page".to_string(), "[1] link".to_string()],
            vec![element(1, "a", "", "link", 0)],
        );
        app.focus = 0;
        app.scroll = 1;
        app.push_history();

        app.url = "new".to_string();
        app.lines = vec!["new page".to_string()].into();
        app.elements.clear();
        app.cmd_tx = Some(tx);

        app.go_back();
        assert_eq!(app.url, "old");
        assert_eq!(app.lines.as_ref(), ["old page", "[1] link"]);
        assert_eq!(app.elements.len(), 1);
        assert_eq!(app.focus, 0);
        assert_eq!(app.scroll, 1);
        assert_eq!(app.pending_focus, Some(0));
        assert!(matches!(app.state, LoadState::Loading));
        assert!(matches!(rx.try_recv(), Ok(Command::Navigate(url)) if url == "old"));
        assert!(app.back_stack.is_empty());
    }

    #[test]
    fn back_history_shares_line_buffer_without_copying() {
        let mut app = App::for_test("old", vec!["line".to_string()]);
        app.push_history();
        assert!(
            Arc::ptr_eq(&app.back_stack[0].lines, &app.lines),
            "history must share the line buffer, not clone it"
        );
    }

    #[test]
    fn back_history_skips_oversized_pages() {
        let mut app = App::for_test("big", vec!["x".repeat(HISTORY_MAX_BYTES_PER_ENTRY + 1)]);
        app.push_history();
        assert!(app.back_stack.is_empty());
    }

    #[test]
    fn preview_paints_while_loading_but_blocks_activation() {
        let (evt_tx, evt_rx) = mpsc::channel();
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let mut app = App::loading_for_test("https://example.test/");
        app.evt_rx = Some(evt_rx);
        app.cmd_tx = Some(cmd_tx);
        app.elements = vec![element(9, "a", "", "cached", 0)];
        evt_tx
            .send(UiEvent::Preview {
                url: "https://example.test/".to_string(),
                snapshot: Snapshot {
                    text: "early shell".to_string(),
                    elements: vec![element(1, "button", "", "Go", 0)],
                },
            })
            .unwrap();
        app.poll_events();
        assert_eq!(app.lines.as_ref(), ["early shell"]);
        assert!(matches!(app.state, LoadState::Loading));
        // Preview elements must not replace/activate anything before settle.
        assert_eq!(app.elements.len(), 1);
        assert_eq!(app.elements[0].index, 9);
        app.handle_key(KeyEvent::from(KeyCode::Enter));
        app.handle_key(KeyEvent::from(KeyCode::Char('1')));
        assert!(app.jump.is_empty());
        assert!(cmd_rx.try_recv().is_err());
    }

    #[test]
    fn visual_click_maps_marker_to_text_control() {
        let (tx, rx) = mpsc::channel();
        let mut app = App::for_test_with_elements(
            "u",
            vec!["[1] Go".to_string()],
            vec![element(1, "button", "", "Go", 0)],
        );
        app.cmd_tx = Some(tx);
        app.view_mode = ViewMode::Visual;
        app.visual_projection = Some(VisualProjection {
            width: 40,
            rows: 1,
            content_rows: 1,
            fg_palette: vec![String::new()],
            bg_palette: vec![String::new()],
            cells: "[1] Go"
                .chars()
                .chain(std::iter::repeat_n(' ', 34))
                .map(|ch| noc_spike::dom::VisualCell {
                    ch,
                    fg: 0,
                    bg: 0,
                    modifiers: 0,
                    width: 1,
                })
                .collect(),
        });
        app.handle_mouse(mouse(MouseEventKind::Down(MouseButton::Left), 2, 0));
        assert!(
            matches!(rx.try_recv(), Ok(Command::Click(1))),
            "visual marker click should activate the shared control"
        );
    }

    #[test]
    fn reader_eink_profile_narrows_wrap_and_toggles() {
        let line = "word ".repeat(40).trim_end().to_string();
        let mut app = App::for_test("u", vec![line]);
        app.view_mode = ViewMode::Reader;
        app.eink = true;
        app.layout_dirty = true;
        let _ = draw_to_string(&mut app, 100, 12);
        assert!(
            app.status_text().contains("READER EINK"),
            "{}",
            app.status_text()
        );
        assert!(
            app.visual
                .iter()
                .all(|row| row.text.chars().count() <= App::EINK_WIDTH),
            "e-ink rows should wrap to 72 columns"
        );
        app.handle_key(KeyEvent::from(KeyCode::Char('e')));
        assert!(!app.eink);
        assert!(app.status_text().contains("READER"));
        assert!(!app.status_text().contains("EINK"));
    }

    #[test]
    fn view_switching_requests_projections_and_restores_text_state() {
        let (evt_tx, evt_rx) = mpsc::channel();
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let mut app = App::for_test_with_elements(
            "https://example.test/",
            vec!["Text mode layout".to_string(), "[1] Go".to_string()],
            vec![element(1, "button", "", "Go", 1)],
        );
        app.evt_rx = Some(evt_rx);
        app.cmd_tx = Some(cmd_tx);
        let _ = draw_to_string(&mut app, 40, 10);

        app.handle_key(KeyEvent::from(KeyCode::Char('v')));
        assert_eq!(app.view_mode, ViewMode::Visual);
        assert!(app.elements.is_empty(), "visual mode has no text controls");
        assert!(
            matches!(
                cmd_rx.try_recv(),
                Ok(Command::SetView {
                    mode: ViewMode::Visual,
                    width: 40,
                    height: 7
                })
            ),
            "switching to visual must request the shared projection"
        );

        let cells: Vec<noc_spike::dom::VisualCell> = "VISUAL ROW"
            .chars()
            .chain(std::iter::repeat_n(' ', 30))
            .map(|ch| noc_spike::dom::VisualCell {
                ch,
                fg: 1,
                bg: 1,
                modifiers: 1,
                width: 1,
            })
            .collect();
        evt_tx
            .send(UiEvent::Visual {
                projection: VisualProjection {
                    width: 40,
                    rows: 1,
                    content_rows: 1,
                    fg_palette: vec![String::new(), "#aabbcc".to_string()],
                    bg_palette: vec![String::new(), "#112233".to_string()],
                    cells,
                },
            })
            .unwrap();
        app.poll_events();
        let frame = draw_to_string(&mut app, 40, 10);
        assert!(frame.contains("VISUAL ROW"), "{frame}");
        assert!(frame.contains("VISUAL"), "{frame}");

        app.handle_key(KeyEvent::from(KeyCode::Char('r')));
        assert_eq!(app.view_mode, ViewMode::Reader);
        assert!(matches!(
            cmd_rx.try_recv(),
            Ok(Command::SetView {
                mode: ViewMode::Reader,
                ..
            })
        ));
        evt_tx
            .send(UiEvent::Reader {
                article: ReaderArticle {
                    title: "Reader Title".to_string(),
                    byline: Some("Ada".to_string()),
                    text: "Clean article body.".to_string(),
                },
            })
            .unwrap();
        app.poll_events();
        let frame = draw_to_string(&mut app, 60, 10);
        assert!(frame.contains("Reader Title"), "{frame}");
        assert!(frame.contains("Clean article body."), "{frame}");
        assert!(
            app.status_text().contains("READER"),
            "{}",
            app.status_text()
        );

        app.handle_key(KeyEvent::from(KeyCode::Char('t')));
        assert_eq!(app.view_mode, ViewMode::Text);
        assert_eq!(app.lines.as_ref(), ["Text mode layout", "[1] Go"]);
        assert_eq!(app.elements.len(), 1);
        assert!(
            cmd_rx.try_recv().is_err(),
            "text uses the preserved snapshot"
        );
    }

    #[test]
    fn loading_and_error_states_render_feedback() {
        let mut loading = App::loading_for_test("https://example.test/");
        let frame = draw_to_string(&mut loading, 60, 8);
        assert!(frame.contains("Loading https://example.test/"));
        assert!(frame.contains("q quit"));

        let mut error = App::error_for_test("u", "connection refused");
        let frame = draw_to_string(&mut error, 60, 8);
        assert!(frame.contains("Error"));
        assert!(frame.contains("connection refused"));
    }

    #[test]
    fn page_size_has_a_minimum_of_one() {
        let mut app = App::for_test("u", vec!["x".to_string()]);
        app.viewport_height = 1;
        assert_eq!(app.page_size(), 1);
    }

    fn mouse(kind: MouseEventKind, column: u16, row: u16) -> MouseEvent {
        MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        }
    }

    #[test]
    fn mouse_click_uses_keyboard_activation_path() {
        let (tx, rx) = mpsc::channel();
        let mut app = App::for_test_with_elements(
            "u",
            vec!["[1] [click me]".to_string()],
            vec![element(1, "a", "", "click me", 0)],
        );
        app.cmd_tx = Some(tx);
        let _ = draw_to_string(&mut app, 40, 10);
        app.handle_mouse(mouse(MouseEventKind::Down(MouseButton::Left), 2, 0));
        assert_eq!(app.focus, 0);
        assert!(
            rx.try_iter().any(|c| matches!(c, Command::Click(1))),
            "mouse must dispatch the keyboard activation path"
        );
    }

    #[test]
    fn wrapped_second_row_click_activates_the_same_element() {
        let label = "a long link label that wraps across rows";
        let (tx, rx) = mpsc::channel();
        let mut app = App::for_test_with_elements(
            "u",
            vec![format!("[1] {label}")],
            vec![element(1, "a", "", label, 0)],
        );
        app.cmd_tx = Some(tx);
        let _ = draw_to_string(&mut app, 20, 10);
        assert!(
            app.visual.len() >= 2,
            "expected wrapped rows, got {:?}",
            app.visual
        );
        let second = &app.visual[1];
        assert!(
            !second.owners.is_empty(),
            "wrapped continuation must keep the element owner"
        );
        app.handle_mouse(mouse(MouseEventKind::Down(MouseButton::Left), 1, 1));
        assert!(
            rx.try_iter().any(|c| matches!(c, Command::Click(1))),
            "clicking the wrapped row must activate the element"
        );
    }

    #[test]
    fn focus_jumps_to_marker_on_later_wrapped_row() {
        let prefix = "prefix ".repeat(20);
        let line = format!("{prefix}[1] target");
        let marker_pos = line.find("[1]").expect("marker");
        let mut app =
            App::for_test_with_elements("u", vec![line], vec![element(1, "a", "", "target", 0)]);
        let _ = draw_to_string(&mut app, 20, 10);
        let marker_row = app
            .visual
            .iter()
            .position(|row| row.doc_line == 0 && row.start <= marker_pos && marker_pos < row.end)
            .expect("marker row");
        assert!(marker_row > 0, "test needs the marker on a later row");
        app.focus_index(0);
        let end = (app.scroll + 7).min(app.visual.len());
        assert!(
            app.scroll <= marker_row && marker_row < end,
            "marker row {marker_row} not visible in scroll {}..{end}",
            app.scroll
        );
    }

    #[test]
    fn wrapped_plain_paragraph_click_does_nothing() {
        let mut app = App::for_test(
            "u",
            vec!["a very long paragraph that wraps across several rows with no marker".to_string()],
        );
        let _ = draw_to_string(&mut app, 20, 10);
        assert!(app.visual.len() >= 2);
        app.handle_mouse(mouse(MouseEventKind::Down(MouseButton::Left), 2, 1));
        assert!(app.summary.is_none());
    }

    #[test]
    fn focus_scrolls_to_wrapped_row() {
        let mut lines: Vec<String> = (0..10)
            .map(|i| format!("line {i} is long enough to wrap at this width"))
            .collect();
        lines.push("[1] target line is long enough to wrap".to_string());
        let mut app = App::for_test_with_elements(
            "u",
            lines,
            vec![element(
                1,
                "a",
                "",
                "target line is long enough to wrap",
                10,
            )],
        );
        let _ = draw_to_string(&mut app, 20, 10);
        app.focus_index(0);
        let end = (app.scroll + 7).min(app.visual.len());
        assert!(
            app.visual[app.scroll..end]
                .iter()
                .any(|row| row.doc_line == 10),
            "focused document line must be visible after wrapping"
        );
    }

    #[test]
    fn resize_changes_wrapping_and_search_still_works() {
        let mut app = App::for_test(
            "u",
            vec!["prefix content with a needle near the end of a wrapped line".to_string()],
        );
        let _ = draw_to_string(&mut app, 60, 10);
        let wide_rows = app.visual.len();
        app.on_resize(20, 10);
        let _ = draw_to_string(&mut app, 20, 10);
        assert!(
            app.visual.len() > wide_rows,
            "narrower width must wrap into more visual rows"
        );

        app.handle_key(KeyEvent::from(KeyCode::Char('/')));
        for c in "needle".chars() {
            app.handle_key(KeyEvent::from(KeyCode::Char(c)));
        }
        assert_eq!(app.search_matches.len(), 1);
        let before = app.scroll;
        app.handle_key(KeyEvent::from(KeyCode::Enter));
        assert!(app.scroll <= before + app.visual.len());
        assert_eq!(app.summary.as_deref(), Some("match 1/1"));
        let _ = draw_to_string(&mut app, 20, 10);
    }

    #[test]
    fn mouse_click_on_plain_text_does_nothing() {
        let (tx, rx) = mpsc::channel();
        let mut app = App::for_test_with_elements(
            "u",
            vec!["prefix [1] link".to_string()],
            vec![element(1, "a", "", "link", 0)],
        );
        app.cmd_tx = Some(tx);
        let _ = draw_to_string(&mut app, 40, 10);
        app.handle_mouse(mouse(MouseEventKind::Down(MouseButton::Left), 0, 0));
        assert!(rx.try_recv().is_err());

        let mut plain = App::for_test_with_elements(
            "u",
            vec!["just text".to_string()],
            vec![element(1, "a", "", "link", 5)],
        );
        let _ = draw_to_string(&mut plain, 40, 10);
        plain.handle_mouse(mouse(MouseEventKind::Down(MouseButton::Left), 0, 0));
        assert!(plain.summary.is_none());
    }

    #[test]
    fn mouse_wheel_scrolls() {
        let lines = (0..30).map(|n| format!("line {n:02}")).collect();
        let mut app = App::for_test("u", lines);
        let _ = draw_to_string(&mut app, 40, 10);
        app.handle_mouse(mouse(MouseEventKind::ScrollDown, 0, 0));
        assert_eq!(app.scroll, 3);
        app.handle_mouse(mouse(MouseEventKind::ScrollUp, 0, 0));
        assert_eq!(app.scroll, 0);
    }

    #[test]
    fn wide_character_marker_columns_use_display_width() {
        assert_eq!(App::display_col("你好 [1] go", 7), 5);
        assert_eq!(App::display_col("🙂 [1]", 5), 3);

        let (tx, rx) = mpsc::channel();
        let mut app = App::for_test_with_elements(
            "u",
            vec!["你好 [1] go".to_string()],
            vec![element(1, "a", "", "go", 0)],
        );
        app.cmd_tx = Some(tx);
        let _ = draw_to_string(&mut app, 40, 10);
        app.handle_mouse(mouse(MouseEventKind::Down(MouseButton::Left), 3, 0));
        assert!(
            rx.try_recv().is_err(),
            "CJK text before the marker is not a hit"
        );
        app.handle_mouse(mouse(MouseEventKind::Down(MouseButton::Left), 6, 0));
        assert!(
            rx.try_iter().any(|c| matches!(c, Command::Click(1))),
            "wide-char prefix must not shift the hit target"
        );
    }

    #[test]
    fn search_finds_and_jumps_between_matches() {
        let mut app = App::for_test(
            "u",
            vec![
                "alpha needle".to_string(),
                "beta".to_string(),
                "needle two".to_string(),
            ],
        );
        let _ = draw_to_string(&mut app, 40, 10);
        app.handle_key(KeyEvent::from(KeyCode::Char('/')));
        for c in "needle".chars() {
            app.handle_key(KeyEvent::from(KeyCode::Char(c)));
        }
        assert!(app.search_mode);
        assert_eq!(app.search_matches.len(), 2);
        app.handle_key(KeyEvent::from(KeyCode::Enter));
        assert_eq!(app.summary.as_deref(), Some("match 1/2"));
        app.handle_key(KeyEvent::from(KeyCode::Enter));
        assert_eq!(app.summary.as_deref(), Some("match 2/2"));
        app.handle_key(KeyEvent::from(KeyCode::Esc));
        assert!(!app.search_mode);
        assert!(app.search_matches.is_empty());
    }

    #[test]
    fn yank_uses_only_visible_lines() {
        let mut app = App::for_test(
            "u",
            vec![
                "a".to_string(),
                "b".to_string(),
                "c".to_string(),
                "d".to_string(),
            ],
        );
        app.viewport_height = 2;
        app.scroll = 1;
        assert_eq!(app.visible_text(), "b\nc");
    }

    #[test]
    fn base64_encoder_matches_standard_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode("你好".as_bytes()), "5L2g5aW9");
        assert_eq!(osc52_sequence("hi"), b"\x1b]52;c;aGk=\x07");
    }

    #[test]
    fn resize_recomputes_viewport_and_clamps_scroll() {
        let lines = (0..30).map(|n| format!("line {n:02}")).collect();
        let mut app = App::for_test("u", lines);
        let _ = draw_to_string(&mut app, 80, 12);
        assert_eq!(app.viewport_height, 9);
        app.scroll = 29;
        app.on_resize(80, 6);
        assert_eq!(app.viewport_height, 3);
        assert_eq!(app.scroll, 27);
        assert!(app.needs_clear);
        let frame = draw_to_string(&mut app, 40, 6);
        assert!(frame.contains("line 27"));
    }
}
