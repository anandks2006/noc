//! Real-site acceptance tests for interactive applications.
//!
//! These require network access and are ignored by default. Run them with:
//! `cargo test --test real_site_test -- --ignored --nocapture`
//!
//! They drive the same `interactive::run_session` loop as the TUI, including
//! double-click editing, filters, in-page history, completion toggles, and
//! deletion.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use noc_spike::interactive::{Command, ElementInfo, Snapshot, UiEvent};

const REACT_TODO: &str = "https://todomvc.com/examples/react/dist/";
const SVELTE_TODO: &str = "https://todomvc.com/examples/svelte/dist/";
const EVENT_TIMEOUT: Duration = Duration::from_secs(60);

struct RealSession {
    cmd_tx: Sender<Command>,
    evt_rx: Receiver<UiEvent>,
    handle: Option<thread::JoinHandle<()>>,
    snapshot: Snapshot,
}

impl RealSession {
    fn start(url: &str) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (evt_tx, evt_rx) = mpsc::channel();
        let url = url.to_string();
        let handle = thread::Builder::new()
            .name("real-site-session".to_string())
            .stack_size(noc_spike::PIPELINE_THREAD_STACK_SIZE)
            .spawn(move || noc_spike::interactive::run_session(url, cmd_rx, evt_tx))
            .expect("spawn session thread");

        let mut session = Self {
            cmd_tx,
            evt_rx,
            handle: Some(handle),
            snapshot: Snapshot {
                text: String::new(),
                elements: Vec::new(),
            },
        };
        session.wait_for("initial app mount", |snapshot| {
            snapshot
                .elements
                .iter()
                .any(|element| element.tag == "input")
        });
        session
    }

    fn send(&self, command: Command) {
        self.cmd_tx.send(command).expect("session command");
    }

    /// Wait until a snapshot satisfies `predicate`, keeping the latest snapshot.
    fn wait_for(&mut self, what: &str, predicate: impl Fn(&Snapshot) -> bool) -> &Snapshot {
        let deadline = Instant::now() + EVENT_TIMEOUT;
        loop {
            match self.evt_rx.recv_timeout(Duration::from_millis(200)) {
                Ok(UiEvent::Loaded { snapshot, .. })
                | Ok(UiEvent::Updated { snapshot, .. })
                | Ok(UiEvent::Preview { snapshot, .. }) => {
                    self.snapshot = snapshot;
                    if predicate(&self.snapshot) {
                        return &self.snapshot;
                    }
                }
                Ok(UiEvent::Patched { text, elements, .. }) => {
                    self.snapshot.text = text.apply(&self.snapshot.text);
                    if let Some(elements) = elements {
                        self.snapshot.elements = elements;
                    }
                    if predicate(&self.snapshot) {
                        return &self.snapshot;
                    }
                }
                Ok(UiEvent::Reader { .. }) | Ok(UiEvent::Visual { .. }) => {}
                Ok(UiEvent::Navigating(_)) => {}
                Ok(UiEvent::Ready { .. }) => {}
                Ok(UiEvent::Error(message)) => panic!("{what}: session error: {message}"),
                Err(RecvTimeoutError::Timeout) if Instant::now() >= deadline => {
                    panic!("{what}: timed out; last snapshot:\n{}", self.snapshot.text);
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    panic!(
                        "{what}: session ended; last snapshot:\n{}",
                        self.snapshot.text
                    );
                }
            }
        }
    }

    fn by_label(&self, label: &str) -> ElementInfo {
        self.snapshot
            .elements
            .iter()
            .find(|element| element.label.eq_ignore_ascii_case(label))
            .or_else(|| {
                self.snapshot
                    .elements
                    .iter()
                    .find(|element| element.label.contains(label))
            })
            .cloned()
            .unwrap_or_else(|| {
                panic!(
                    "no element labelled {label:?}; elements: {:#?}\ntext:\n{}",
                    self.snapshot.elements, self.snapshot.text
                )
            })
    }

    fn by_tag(&self, tag: &str, label: &str) -> ElementInfo {
        self.snapshot
            .elements
            .iter()
            .find(|element| element.tag == tag && element.label.contains(label))
            .cloned()
            .unwrap_or_else(|| {
                panic!(
                    "no <{tag}> containing {label:?}; elements: {:#?}\ntext:\n{}",
                    self.snapshot.elements, self.snapshot.text
                )
            })
    }

    fn add_todo(&mut self, label: &str, text: &str) {
        let input = self.by_label(label);
        self.send(Command::SetValue(input.index, text.to_string(), true));
        self.wait_for("todo added", |snapshot| snapshot.text.contains(text));
    }

    fn close(mut self) {
        let _ = self.cmd_tx.send(Command::Quit);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for RealSession {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            let _ = self.cmd_tx.send(Command::Quit);
            let _ = handle.join();
        }
    }
}

fn exercise_todo_app(url: &str, new_label: &str) {
    let mut session = RealSession::start(url);
    session.add_todo(new_label, "Buy milk");

    // Edit through the double-click affordance used by both TodoMVC apps.
    let item_label = session.by_tag("label", "Buy milk");
    session.send(Command::DoubleClick(item_label.index));
    session.wait_for("edit input", |snapshot| {
        snapshot
            .elements
            .iter()
            .any(|element| element.tag == "input" && element.value == "Buy milk")
    });
    let edit = session
        .snapshot
        .elements
        .iter()
        .find(|element| element.tag == "input" && element.value == "Buy milk")
        .cloned()
        .expect("edit input");
    session.send(Command::SetValue(
        edit.index,
        "Buy milk edited".to_string(),
        true,
    ));
    session.wait_for("edited todo", |snapshot| {
        snapshot.text.contains("Buy milk edited")
    });

    // Complete the item.
    let toggle = session
        .snapshot
        .elements
        .iter()
        .find(|element| {
            element.input_type == "checkbox" && element.label.contains("Buy milk edited")
        })
        .cloned()
        .expect("todo toggle");
    session.send(Command::Toggle(toggle.index));
    session.wait_for("completed todo", |snapshot| {
        snapshot.text.contains("0 items left")
    });

    // Filter to Active: the completed todo disappears.
    let active = session.by_tag("a", "Active");
    session.send(Command::Click(active.index));
    session.wait_for("active filter", |snapshot| {
        !snapshot.text.contains("Buy milk edited")
    });

    // Filter to Completed: it returns.
    let completed = session.by_tag("a", "Completed");
    session.send(Command::Click(completed.index));
    session.wait_for("completed filter", |snapshot| {
        snapshot.text.contains("Buy milk edited")
    });

    // In-page history goes back to Active and forward to Completed.
    session.send(Command::History(-1));
    session.wait_for("history back", |snapshot| {
        !snapshot.text.contains("Buy milk edited")
    });
    session.send(Command::History(1));
    session.wait_for("history forward", |snapshot| {
        snapshot.text.contains("Buy milk edited")
    });

    // Back to All and delete.
    let all = session.by_tag("a", "All");
    session.send(Command::Click(all.index));
    session.wait_for("all filter", |snapshot| {
        snapshot.text.contains("Buy milk edited")
    });
    let delete = session
        .snapshot
        .elements
        .iter()
        .find(|element| element.label.eq_ignore_ascii_case("Clear completed"))
        .or_else(|| {
            session
                .snapshot
                .elements
                .iter()
                .find(|element| element.label.contains("Delete todo"))
        })
        .cloned()
        .expect("delete or clear-completed control");
    session.send(Command::Click(delete.index));
    session.wait_for("todo deleted", |snapshot| {
        !snapshot.text.contains("Buy milk edited")
    });

    session.close();
}

#[test]
#[ignore = "network: real TodoMVC acceptance"]
fn react_todomvc_add_edit_complete_filter_history_delete() {
    exercise_todo_app(REACT_TODO, "New Todo Input");
}

#[test]
#[ignore = "network: real TodoMVC acceptance"]
fn svelte_todomvc_add_edit_complete_filter_history_delete() {
    exercise_todo_app(SVELTE_TODO, "What needs to be done?");
}
