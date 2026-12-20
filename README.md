# NOC (NOCTURNE)

A terminal-native browser spike: fetch a page, parse HTML, execute real
JavaScript in an embedded QuickJS runtime, and browse the rendered text and
interactive controls from a ratatui TUI.

NOC is **not** a full browser. It is an experimental, test-driven engine that
tries to answer a narrow question: how much of a modern web page can run inside
a single Rust binary with a text UI and hard, visible resource limits?

## What works

### Terminal UI (`noc`)

- Loads one URL through the real engine in an isolated page-worker process;
  the TUI stays responsive if that worker crashes.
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
- Shared Text/Visual/Reader projections over one page-worker session:
  `t`/`v`/`r` switch without reloading, and `noc text|visual|reader <url>`
  starts in a chosen view. Text lines/control markers are produced by Rust
  over the shared DOM/CSS; Visual is a lightweight wide-cell-aware terminal
  projection of the shared Rust layout tree (colors, backgrounds, borders,
  text/control markers, marker click-through), not a graphical/Servo renderer.
  Reader extracts clean article text from the same Rust DOM/CSS with `/` search
  and an optional `--eink`/`e` 72-column plain-text profile.

### Engine (`noc-spike` library)

- `html5ever` parsing into the live Rust-authoritative DOM (`src/dom/`) with
  elements, text, comments, attributes, dataset, classList, fragments,
  templates, events, observers, custom elements, Shadow DOM slots/assigned
  nodes/retargeting/scoped styles/constructable stylesheets, flex/grid/
  positioning layout subset, and shared CSS/layout/projections plus e-ink
  export helpers.
- Inline and external scripts, ES modules (static **and** dynamic `import()`,
  including circular graphs), `import.meta.url`, and a bounded module loader.
- Single-threaded Tokio event loop with real `setTimeout`/`setInterval`,
  concurrent `fetch(input, init)` (method, headers, body, response headers),
  streaming response bodies with Rust-side gzip/brotli/deflate decoding, and
  `AbortController`.
- `Request`/`Response`/`Headers`, `URLSearchParams`, `ReadableStream`/
  `WritableStream`/`TransformStream`, and basic Shadow DOM
  (`attachShadow`/`ShadowRoot`/slots).
- A shared RFC 6265 cookie store (`Set-Cookie` across pages and `fetch`),
  a script-visible `document.cookie` that hides `HttpOnly`, origin-scoped
  quota-bounded `localStorage`, viewport/screen/matchMedia environment, and
  top-level-await async module handling.
- Native form POST submission (urlencoded, multipart, text/plain) with
  redirects and HTTP error bodies.
- Browser networking rules: CORS preflight/response checks on every redirect
  hop, credential-aware cookies with SameSite suppression, `AbortSignal`
  cancellation, bounded concurrent requests/redirects, and an HTTP(S)-only
  fetch/navigation policy plus optional origin/private-network allowlists.
- Hash routing and in-page history (`hashchange`, `popstate`,
  `history.pushState/go/back/forward`) plus contenteditable and
  double-click-to-edit interaction.
- `WebSocket` (ws/wss), `customElements` lifecycle, and deeper CSS selector
  support (`:not`/`:is`/`:where`, `~`, attribute operators, of-type variants).
- Hardened page-worker IPC: length-prefixed frames, protocol handshake, frame
  caps, scrubbed environment, Windows Job Object process/memory/UI limits, and
  Linux rlimits + seccomp.
- **Process-isolated pages.** The TUI supervises a `noc --page-worker` child;
  page crashes are recoverable and cannot take down the terminal.
- A practical slice of Web APIs: URL, events, crypto (ECDSA P-256/SHA-256),
  storage, location/history, MutationObserver, TreeWalker/NodeIterator,
  Range/Selection, and more.
- CSS display/visibility evaluation with descendant/`>`/`+` combinators,
  specificity, `:first-child`/`:last-child`/`:nth-child`, and `var()`
  custom properties.
- Hard resource limits: QuickJS heap cap (`NOC_JS_HEAP_MB`), interactive
  script budget (`NOC_SCRIPT_BUDGET_MS`), larger initial-load and snapshot
  budgets (`NOC_LOAD_SCRIPT_BUDGET_MS` / `NOC_SNAPSHOT_BUDGET_MS`), and module
  count/byte/depth budgets. Failures surface as recoverable `page too heavy` /
  `page unresponsive` errors instead of taking down the TUI.
- Parallel static-import prefetch (`NOC_MODULE_PREFETCH_THREADS`, default 8)
  and a bounded process-wide module/script source cache
  (`NOC_MODULE_CACHE_MB`, default 64).
- On-disk HTTP cache with `ETag`/`Last-Modified` revalidation,
  `Cache-Control`/`Vary`/`Set-Cookie` handling (`NOC_HTTP_CACHE_MB`, default
  128), and a persistent profile for cookies and `localStorage` (the TUI uses
  `%LOCALAPPDATA%\noc\profile` / `$XDG_DATA_HOME/noc/profile` by default;
  `NOC_NO_PROFILE=1` disables it).
- Full event capture/target/bubble ordering with `eventPhase`, plus data-only
  DOM nodes with methods/getters installed once on prototypes, reflected
  URL/attribute properties (`script.src`, `a.href`, `form.action`,
  `document.baseURI`), `DOMParser`, `IntersectionObserver`/`ResizeObserver`,
  and incremental line-patch snapshots (`UiEvent::Patched`).
- Dedicated classic Web Workers (`new Worker`, `postMessage`, `onmessage`,
  `terminate`, worker timers/fetch/`importScripts`) with JSON structured
  clone, plus a basic `Cache API` and `IndexedDB` object stores with indexes,
  cursors, key ranges and unique/autoIncrement basics persisted through the
  profile/localStorage.
- Runtime-inserted scripts execute: inline synchronously, classic external
  scripts through a no-CORS script loader, module scripts through dynamic
  `import()`. This unblocks webpack/rspack chunk loading and third-party tags.
- Timers accept a missing delay (`setTimeout(fn)` = 0 ms) and startup timers
  use the initial-load budget.
- Unhandled promise rejections are logged; navigation drops the old page's
  timers and fetches with its context.
- `NOC_TRACE_FETCH=1` logs outgoing `fetch` method/URL/status for debugging.
- `NOC_TRACE_TIMING=1` profiles HTML parse, bootstrap, script/module fetch and
  eval, settle, module wait, load, and render phases.

ChatGPT's unauthenticated homepage now renders a usable input in the
interactive Text snapshot baseline, and Claude's unauthenticated root serves
its real login form with an email input when browser navigation headers are
sent. These are unauthenticated UI/snapshot baselines only; logged-in chat and
streaming flows are not exercised, and external bot protection can still
affect live loads.

Google's about.google executes all six scripts without the earlier
`Invalid URL`, webpack publicPath, `split`, or `substring` errors, and reaches
`DOMContentLoaded` in ~4–7 s (network-dependent).

Bytecode caching is **not implemented**: rquickjs 0.15 cannot write a declared
module before evaluation and rejects writing an evaluated one. Source caching is
the current mitigation.

The full feature matrix and known gaps live in
[`known_limitations.md`](known_limitations.md). The forward-looking
performance/architecture work is in
[`PERFORMANCE_BACKLOG.md`](PERFORMANCE_BACKLOG.md) and
[`docs/adr/0001-page-isolation.md`](docs/adr/0001-page-isolation.md),
[`docs/adr/0002-rust-dom-core.md`](docs/adr/0002-rust-dom-core.md), and
[`docs/adr/0003-iframe-realms.md`](docs/adr/0003-iframe-realms.md).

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

The dev/test profiles are built at `opt-level = 2` (with debug info). QuickJS
and the DOM/CSS mock are interpreter-heavy; an `-O0` dev build was many times
slower and forced users to raise time budgets. `cargo run` is now usable
without switching to `--release`.

`noc <url>` is the normal interactive entry point. Optional modes:

```bash
# Scripted TodoMVC smoke: add -> complete -> delete (uses "Clear completed")
cargo run --bin noc -- --demo https://todomvc.com/examples/react/dist/

# Load, print interactive elements, type once, quit
cargo run --bin noc -- --smoke https://example.com/

# Start in a shared projection (also switch in-TUI with t / v / r)
cargo run --bin noc -- visual https://example.com/
cargo run --bin noc -- reader https://example.com/
cargo run --bin noc -- --eink reader https://example.com/

# One-shot text output (no TUI)
cargo run --bin noc-spike -- https://example.com/
cargo run --bin noc-spike -- --render https://example.com/

# Netpbm P4 monochrome bitmap output for e-ink tools/device adapters
cargo run --bin noc-spike -- --pbm https://example.com/ > page.pbm
```

`noc_spike::pixel::render_visual_ppm(&projection, scale)` provides a
dependency-free headless PPM pixel framebuffer for the shared Visual
projection; a Servo/GUI window compositor is not bundled.

`noc visual` is a terminal-cell projection, not a GUI window. It shows
computed text/colors/backgrounds and simple boxes from the shared layout tree;
switch back to Text (`t`) to use interactive controls. `noc reader` shows a
clean article projection extracted from the same live DOM/CSS.

## Keys

```text
Tab / Shift+Tab / n / p    focus
0-9 then Enter             numbered jump (auto-commits after 700 ms)
Enter / Space              activate, toggle, or enter input mode
s                          submit the focused form
f / Enter on file input    terminal file picker (NOC_UPLOAD_DIR, Enter choose)
d                          downloads index (noc-downloads:)
j / k / arrows             scroll
PgUp / PgDn / Home / End   page / jump
b                          back (cached repaint, then refresh)
/                          find; Enter/n next match, Esc cancel (Reader supports n/N)
y                          yank visible viewport (OSC 52)
t / v / r                  switch Text / Visual / Reader over the same live session
e                          in Reader: toggle 72-column e-ink profile (or launch --eink)
Esc                        cancel jump/search or exit input mode
q / Ctrl+C                 quit
```

Mouse capture is enabled while the TUI runs; use the terminal's own modifier
for text selection or press `y` to copy the visible viewport.

## Configuration

| Variable | Default | Meaning |
|---|---|---|
| `NOC_JS_HEAP_MB` | `512` | QuickJS heap cap in MiB; `0` disables |
| `NOC_SCRIPT_BUDGET_MS` | `3000` | Interactive command/timer JS budget; `0` disables |
| `NOC_LOAD_SCRIPT_BUDGET_MS` | `15000` | Initial page-script budget; `0` disables |
| `NOC_SNAPSHOT_BUDGET_MS` | `15000` | Snapshot/render budget; `0` disables |
| `NOC_MODULE_BUDGET_MODULES` | `100` | Max modules fetched per page |
| `NOC_MODULE_BUDGET_BYTES` | `20971520` | Max total module bytes per page |
| `NOC_MODULE_BUDGET_DEPTH` | `32` | Max module import depth |
| `NOC_MODULE_PREFETCH` | enabled | Set `0` to disable parallel static-import prefetch |
| `NOC_MODULE_PREFETCH_THREADS` | `8` | Prefetch worker threads |
| `NOC_MODULE_CACHE_MB` | `64` | Process-wide module/script source-cache cap; `0` disables |
| `NOC_PROFILE_DIR` | TUI default profile | Persistent profile directory (cookies, `localStorage`, HTTP cache) |
| `NOC_NO_PROFILE` | unset | Set `1` to disable the TUI's default profile directory |
| `NOC_HTTP_CACHE` | enabled | Set `0` to disable the on-disk HTTP cache |
| `NOC_HTTP_CACHE_DIR` | `<profile>/http-cache` | Override the HTTP cache directory |
| `NOC_HTTP_CACHE_MB` | `128` | On-disk HTTP cache size cap |
| `NOC_PROBE_FULL_STACK` | unset | Set `1` for full probe stack traces |
| `NOC_APPCONTAINER` | unset | Windows: set `1` to launch page workers through the AppContainer helper |
| `NOC_LANDLOCK` | enabled | Linux: set `0` to disable Landlock worker write-confinement |
| `NOC_ADBLOCK` | enabled | Set `0` to disable built-in native tracker/ad blocking |
| `NOC_BLOCKLIST_FILE` | unset | Extra host/URL-substring block rules, one per line |
| `NOC_DOWNLOADS_DIR` | profile `downloads/` | Where attachment/`a[download]` files are saved; navigate to `noc-downloads:` for an index (fallback: temp `noc-downloads`) |
| `NOC_UPLOAD_DIR` | unset | Root directory for the terminal file picker and privileged file uploads (4 MiB cap); uploads are disabled when unset |
| `NOC_MEDIA_COLOR_SCHEME` | `light` | Value matched by CSS `prefers-color-scheme` (`light`/`dark`) |
| `NOC_MEDIA_RESOLUTION_DPPX` | `1` | Device pixel ratio reported to CSS resolution media queries |
| `NOC_MEDIA_REDUCED_MOTION` / `NOC_MEDIA_HOVER` / `NOC_MEDIA_POINTER` | `no-preference` / `hover` / `fine` | Media-feature overrides |

## Tests

```bash
cargo test
cargo clippy --all-targets
```

The suite includes unit tests for the TUI/layout/input and integration tests
that exercise the real engine against local bare-TCP mock servers (HTTP,
streaming, modules, navigation, cookies, POST forms, storage quotas, mutation
records, fragments/templates, selection, wrapping, images, live CSS, teardown,
and time budgets). `tests/worker_test.rs` drives a real `noc --page-worker`
child process over its JSON protocol. `tests/real_site_test.rs` is an ignored
network acceptance suite: React and Svelte TodoMVC exercise add, edit,
complete, filters, in-page history, and delete.

## Project layout

```text
src/lib.rs                 shared engine: fetch, parse, event loop, modules,
                           resource limits, runtime shims
src/dom/                   live Rust-authoritative DOM/CSS/layout core
                           (arena, tree ops, bindings, css, layout,
                           text.rs, projection.rs, reader.rs)
src/worker.rs              dedicated classic Web Worker runtime/thread
src/interactive.rs         live page session, snapshots, commands, driver
src/bin/noc.rs             ratatui TUI: layout, wrapping, input, mouse, search,
                           yank, history
src/main.rs                one-shot CLI (noc-spike)
examples/probe_sites.rs    real-site API probe
tests/integration_test.rs  end-to-end engine tests
tests/worker_test.rs       real child-process page-worker IPC tests
tests/real_site_test.rs    ignored network acceptance (React/Svelte TodoMVC)
docs/adr/                  architecture decision records
known_limitations.md       tracked gaps and scope notes
PERFORMANCE_BACKLOG.md     unimplemented performance work and tradeoffs
progress.md / handover.md  session log and engineering handover
```

## Design notes

- **One engine, two front ends.** The TUI keeps a live QuickJS context alive
  between keypresses; the one-shot CLI uses the same parse/execute/settle
  pipeline.
- **Process isolation.** The TUI is a supervisor; pages run in a
  `noc --page-worker` child process behind length-prefixed JSON frames. Memory
  and process-spawn limits are enforced with a Windows Job Object or Unix
  rlimits/seccomp.
- **Explicit limits over silent failure.** Heap, time, module, and storage
  budgets return explicit errors; malformed pages do not take the terminal
  with them.
- **Text first.** The renderer intentionally produces readable text with
  semantic markers instead of attempting layout fidelity.

## Status and license

This is an experimental spike, not a production browser. Pages run in a
separate worker process with length-prefixed IPC, a scrubbed environment,
Windows Job Object limits (including no child processes), and Linux rlimits +
seccomp. Linux workers also get a best-effort Landlock write restriction
(profile/temp paths; `NOC_LANDLOCK=0` disables), and Windows can opt into an
AppContainer worker launcher with `NOC_APPCONTAINER=1` (loopback/profile ACL
policy is host-dependent, so it is not default-on). Network requests use
rustls with OS trust-store anchors plus bundled webpki roots, and native
ad/tracker blocking plus optional `NOC_ALLOWED_ORIGINS` /
`NOC_BLOCK_PRIVATE_NETWORK` policy are enforced inside the Rust network paths.
This is still not a complete OS sandbox: Linux user/mount namespaces are not
implemented, Linux reads remain unrestricted, and AppContainer is opt-in, so
treat the worker boundary as strong crash containment plus a partial OS policy
layer. No license has been chosen yet — add one before distributing.
