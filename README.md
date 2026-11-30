# NOC (NOCTURNE)

A terminal-native browser spike: fetch a page, parse HTML, execute real
JavaScript in an embedded QuickJS runtime, and browse the rendered text and
interactive controls from a ratatui TUI.

NOC is **not** a full browser. It is an experimental, test-driven engine that
tries to answer a narrow question: how much of a modern web page can run inside
a single Rust binary with a text UI and hard, visible resource limits?

## What works

### Terminal UI (`noc`)

- Loads one URL through the real async pipeline on a background thread.
- Numbered controls: links/buttons/inputs as `[n]`, checkboxes/radios as
  `[ ]`/`[x]`, text controls as `[value]`.
- Keyboard focus, numbered jumps, activation, text input, form submission,
  scrolling, Back, and a persistent key legend.
- Mouse: left-click activates the element under the cursor (including
  wrapped continuation rows); the wheel scrolls.
- Find-in-page (`/`), visible-viewport yank to the system clipboard via
  OSC 52 (`y`), and correct wide-character (CJK/emoji) column handling.
- Long lines wrap to the terminal width; resize reflows the layout.
- Rendered output is semantic: headings `#`, lists `- `/`1. `, table rows
  `cell | cell`, images `[image: alt]`.
- Live updates: background DOM mutations, class changes, and inline style
  changes trigger automatic re-renders.

### Engine (`noc-spike` library)

- `html5ever` parsing with a DOM mock covering elements, text, comments,
  attributes, dataset, classList, fragments, and template contents.
- Inline and external scripts, ES modules (static **and** dynamic `import()`,
  including circular graphs), `import.meta.url`, and a bounded module loader.
- Single-threaded Tokio event loop with real `setTimeout`/`setInterval`,
  concurrent `fetch(input, init)` (method, headers, body, response headers),
  streaming response bodies, and `AbortController`.
- `Request`/`Response`/`Headers`, `URLSearchParams`, `ReadableStream`/
  `WritableStream`/`TransformStream`, and basic Shadow DOM
  (`attachShadow`/`ShadowRoot`/slots).
- A shared HTTP cookie jar (`Set-Cookie` across pages and `fetch`),
  origin-scoped persistent `localStorage`, viewport/screen/matchMedia
  environment, and top-level-await async module handling.
- A practical slice of Web APIs: URL, events, crypto (ECDSA P-256/SHA-256),
  storage, location/history, MutationObserver, TreeWalker/NodeIterator,
  Range/Selection, and more.
- CSS display/visibility evaluation with descendant/`>`/`+` combinators,
  specificity, `:first-child`/`:last-child`/`:nth-child`, and `var()`
  custom properties.
- Hard resource limits: QuickJS heap cap (`NOC_JS_HEAP_MB`), synchronous
  script time budget (`NOC_SCRIPT_BUDGET_MS`), and module count/byte/depth
  budgets. Failures surface as recoverable `page too heavy` /
  `page unresponsive` errors instead of taking down the TUI.
- Unhandled promise rejections are logged; navigation drops the old page's
  timers and fetches with its context.
- `NOC_TRACE_FETCH=1` logs outgoing `fetch` method/URL/status for debugging.

ChatGPT's bundles now reach **application execution** rather than missing
browser primitives: with a raised script budget the inline app module hits the
time budget, and with the budget disabled it stays Loading beyond 25 s. That is
progress, not parity: the target SPAs are still not functional end to end.

The full feature matrix and known gaps live in
[`known_limitations.md`](known_limitations.md). The forward-looking
performance/architecture work is in
[`PERFORMANCE_BACKLOG.md`](PERFORMANCE_BACKLOG.md) and
[`docs/adr/0001-page-isolation.md`](docs/adr/0001-page-isolation.md).

## Requirements

- Rust (stable; edition 2021)
- A C toolchain for the vendored QuickJS and mimalloc builds
  (MSVC or clang on Windows; build-essential/clang on Linux)
- Network access for live pages and for the first dependency fetch

## Build and run

```bash
cargo build --release
cargo run --release --bin noc -- https://todomvc.com/examples/react/dist/
```

`noc <url>` is the normal interactive entry point. Optional modes:

```bash
# Scripted TodoMVC smoke: add -> complete -> delete (uses "Clear completed")
cargo run --bin noc -- --demo https://todomvc.com/examples/react/dist/

# Load, print interactive elements, type once, quit
cargo run --bin noc -- --smoke https://example.com/

# One-shot text output (no TUI)
cargo run --bin noc-spike -- https://example.com/
cargo run --bin noc-spike -- --render https://example.com/
```

## Keys

```text
Tab / Shift+Tab / n / p    focus
0-9 then Enter             numbered jump (auto-commits after 700 ms)
Enter / Space              activate, toggle, or enter input mode
s                          submit the focused form
j / k / arrows             scroll
PgUp / PgDn / Home / End   page / jump
b                          back (cached repaint, then refresh)
/                          find; Enter next match, Esc cancel
y                          yank visible viewport (OSC 52)
Esc                        cancel jump/search or exit input mode
q / Ctrl+C                 quit
```

Mouse capture is enabled while the TUI runs; use the terminal's own modifier
for text selection or press `y` to copy the visible viewport.

## Configuration

| Variable | Default | Meaning |
|---|---|---|
| `NOC_JS_HEAP_MB` | `512` | QuickJS heap cap in MiB; `0` disables |
| `NOC_SCRIPT_BUDGET_MS` | `3000` | Synchronous JS wall-clock budget; `0` disables |
| `NOC_MODULE_BUDGET_MODULES` | `100` | Max modules fetched per page |
| `NOC_MODULE_BUDGET_BYTES` | `20971520` | Max total module bytes per page |
| `NOC_MODULE_BUDGET_DEPTH` | `32` | Max module import depth |
| `NOC_PROBE_FULL_STACK` | unset | Set `1` for full probe stack traces |

## Tests

```bash
cargo test
cargo clippy --all-targets
```

The suite includes unit tests for the TUI/layout/input and integration tests
that exercise the real engine against local bare-TCP mock servers (HTTP,
streaming, modules, navigation, mutation records, fragments/templates,
selection, wrapping, images, live CSS, teardown, and time budgets).

## Project layout

```text
src/lib.rs                 shared engine: fetch, parse, DOM mock, event loop,
                           modules, resource limits
src/interactive.rs         live page session, snapshots, commands, driver
src/bin/noc.rs             ratatui TUI: layout, wrapping, input, mouse, search,
                           yank, history
src/main.rs                one-shot CLI (noc-spike)
examples/probe_sites.rs    real-site API probe
tests/integration_test.rs  end-to-end engine tests
docs/adr/                  architecture decision records
known_limitations.md       tracked gaps and scope notes
PERFORMANCE_BACKLOG.md     unimplemented performance work and tradeoffs
progress.md / handover.md  session log and engineering handover
```

## Design notes

- **One engine, two front ends.** The TUI keeps a live QuickJS context alive
  between keypresses; the one-shot CLI uses the same parse/execute/settle
  pipeline.
- **Visible limits over silent failure.** Heap, time, and module budgets return
  explicit errors; malformed pages do not take the terminal with them.
- **Text first.** The renderer intentionally produces readable text with
  semantic markers instead of attempting layout fidelity.
- **Isolation is a future decision.** The recommended architecture is
  process-per-page workers with page budgets as defense in depth; see the ADR.

## Status and license

This is an experimental spike, not a production browser. It intentionally
executes untrusted page code in-process today; do not treat it as a security
boundary. No license has been chosen yet — add one before distributing.
