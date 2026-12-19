//! Real-site text-mode baseline checks.
//!
//! These are opt-in (`cargo test --test baseline_test -- --ignored --nocapture`)
//! because they hit live third-party sites and can be affected by login walls or
//! bot protection. They drive the same interactive session loop as the TUI.

use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use noc_spike::interactive::{Command, UiEvent};

fn baseline_probe(url: &str, timeout: Duration) -> String {
    let (cmd_tx, cmd_rx) = mpsc::channel();
    let (evt_tx, evt_rx) = mpsc::channel();
    let url = url.to_string();
    let _handle = thread::Builder::new()
        .name("baseline-session".to_string())
        .stack_size(noc_spike::PIPELINE_THREAD_STACK_SIZE)
        .spawn(move || noc_spike::interactive::run_session(url, cmd_rx, evt_tx))
        .expect("spawn baseline session");

    let deadline = Instant::now() + timeout;
    let started = Instant::now();
    let mut latest = String::new();
    let mut input_seen = false;
    let mut page_error: Option<String> = None;
    let mut events = 0usize;
    while Instant::now() < deadline {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let wait = remaining.min(Duration::from_millis(500));
        match evt_rx.recv_timeout(wait) {
            Ok(UiEvent::Preview { snapshot, .. }) | Ok(UiEvent::Loaded { snapshot, .. }) => {
                events += 1;
                if snapshot.text.len() >= latest.len() || latest.is_empty() {
                    latest = snapshot.text.clone();
                }
                input_seen = snapshot.elements.iter().any(|e| {
                    e.tag == "input" || e.tag == "textarea" || e.input_type == "contenteditable"
                });
                eprintln!(
                    "[baseline] t={:.1}s event={} text_len={} elements={} inputs={}",
                    started.elapsed().as_secs_f64(),
                    events,
                    snapshot.text.len(),
                    snapshot.elements.len(),
                    input_seen
                );
                if !snapshot.text.trim().is_empty() && input_seen {
                    break;
                }
            }
            Ok(UiEvent::Updated {
                snapshot, summary, ..
            }) => {
                events += 1;
                latest = snapshot.text.clone();
                input_seen = snapshot.elements.iter().any(|e| {
                    e.tag == "input" || e.tag == "textarea" || e.input_type == "contenteditable"
                });
                eprintln!(
                    "[baseline] t={:.1}s event={} updated text_len={} elements={} inputs={} summary={:?}",
                    started.elapsed().as_secs_f64(),
                    events,
                    snapshot.text.len(),
                    snapshot.elements.len(),
                    input_seen,
                    summary
                );
            }
            Ok(UiEvent::Patched { text, summary, .. }) => {
                events += 1;
                latest = text.apply(&latest);
                eprintln!(
                    "[baseline] t={:.1}s event={} patched text_len={} summary={:?}",
                    started.elapsed().as_secs_f64(),
                    events,
                    latest.len(),
                    summary
                );
            }
            Ok(UiEvent::Navigating(next)) => {
                eprintln!("[baseline] navigating {}", next);
            }
            Ok(UiEvent::Error(error)) => {
                page_error = Some(error);
                break;
            }
            Ok(UiEvent::Ready { .. }) | Ok(UiEvent::Reader { .. }) | Ok(UiEvent::Visual { .. }) => {
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    let _ = cmd_tx.send(Command::Quit);
    if let Some(error) = page_error {
        return format!("ERROR: {error}");
    }
    format!(
        "BASELINE text_len={} input={}:\n{}",
        latest.len(),
        input_seen,
        latest
    )
}

fn baseline_timeout() -> Duration {
    std::env::var("NOC_BASELINE_TIMEOUT_MS")
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .map(Duration::from_millis)
        .unwrap_or(Duration::from_secs(45))
}

#[test]
#[ignore]
fn baseline_chatgpt() {
    let result = baseline_probe("https://chatgpt.com/", baseline_timeout());
    eprintln!(
        "--- CHATGPT ---\n{}",
        result.chars().take(4000).collect::<String>()
    );
    assert!(
        !result.starts_with("ERROR:"),
        "chatgpt baseline returned an engine error:\n{}",
        result.chars().take(1000).collect::<String>()
    );
    assert!(
        result.contains("input=true"),
        "chatgpt baseline did not render an input in the interactive snapshot"
    );
    assert!(
        result.len() > 120,
        "chatgpt baseline rendered almost no text"
    );
}

#[test]
#[ignore]
fn baseline_claude() {
    let result = baseline_probe("https://claude.ai/", baseline_timeout());
    eprintln!(
        "--- CLAUDE ---\n{}",
        result.chars().take(4000).collect::<String>()
    );
    assert!(
        !result.starts_with("ERROR:"),
        "claude baseline returned an engine error:\n{}",
        result.chars().take(1000).collect::<String>()
    );
    assert!(
        result.contains("input=true"),
        "claude baseline did not render an input in the interactive snapshot"
    );
    assert!(
        result.len() > 120,
        "claude baseline rendered almost no text"
    );
}
