# Known limitations — tracked debt

This file records behaviour that is deliberately incomplete or skipped. It is
not a bug list for upstream sites; it is the list of things this browser spike
knows it does not do yet, so they are not quietly lost.

Last updated: 2026-12-20 (session 74).

## MutationObserver

Implemented in session 19: `childList`, `attributes`, `characterData`, basic
`subtree`, `attributeFilter`, old-value options, `takeRecords`, `disconnect`,
and Promise-microtask delivery.

Fixed in session 32: MO-1 (`replaceChild`/`append`/`prepend`/`before`/`after`),
MO-2 (record `previousSibling`/`nextSibling`), MO-3 (`element.style.x = ...`
emits an `attributes` record for `style`), MO-4 (`textContent` records an added
replacement text node), MO-5 (`FILTER_REJECT` prunes the subtree), and MO-6
(TreeWalker child/sibling methods descend through skipped nodes).

| ID | Gap | Consequence |
|---|---|---|
| MO-7 | Shadow-root/subtree crossing is not modelled | Basic `attachShadow`/`ShadowRoot` now exist, so observing a shadow root directly works. Observing a host with `subtree: true` does not cross into its shadow root, and closed-root policy/slot eventing is incomplete |

## Interactive browser session (session 23)

Implemented: numbered links/buttons/inputs, focus navigation, real click and
navigation, text input/textarea editing, checkbox/radio/select toggling, button
activation, and form submit dispatch/serialization.

Tracked gaps:

| ID | Gap |
|---|---|
| IX-3 | ~~`contenteditable` and double-click-to-edit are not implemented~~ **Fixed:** contenteditable text is focusable/editable, labels are registered, and mouse double-click (or `e`) dispatches `dblclick` |
| IX-4 | ~~Form POST is constructed and reported but not sent~~ **Fixed:** POST is sent natively with `application/x-www-form-urlencoded`, `multipart/form-data`, or `text/plain`; redirects and HTTP error bodies are rendered; constraint validation, submitter overrides, image-submit coordinates, external `form=` controls, and file uploads work. Remaining: no native OS file dialog; the TUI offers a bounded terminal directory picker rooted at `NOC_UPLOAD_DIR` |
| IX-5 | ~~Hash links (`#/active`, `#/completed`) are ignored~~ **Fixed:** same-document hash navigation updates URL/history, fires `hashchange`/`popstate`, and does not reload. `history.pushState`/`replaceState`/`go`/`back`/`forward` and `[/]` in-page history work |
| IX-6 | Select controls cycle options with Enter/Space; there is no native dropdown |
| IX-7 | Link/back navigation now suspends/resumes live per-page QuickJS contexts (same worker session); explicit multi-tab UI and cross-process bfcache are not implemented |
| IX-8 | Form serialization covers urlencoded, multipart (including real filename/content-type/base64 file parts), and text/plain enctypes, submitter `formaction`/`formmethod`/`formenctype`/`formnovalidate`, image `.x`/`.y` coordinates, external `form=` controls, and disabled fieldsets. Still missing: native OS file dialog, resumable/large (>4 MiB) uploads, and progress UI; the terminal picker is bounded to `NOC_UPLOAD_DIR` |
| IX-9 | Focus is keyboard-only; there is no mouse/terminal pointer hit-testing |
| IX-10 | Interactive initial settle is capped at 2 s and each post-command pump at 30 ms; timers more than 100 ms away on load (30 ms after commands) stay pending (a responsiveness bound, not a separate engine) |
| IX-11 | Back/forward navigation uses a live per-page context cache (suspends/resumes QuickJS/DOM/timers without refetch) for pages in the same worker session; cross-process bfcache and explicit multi-tab history UI are not implemented. `b` also keeps a bounded in-memory page cache for oversized/reloaded pages |
| IX-12 | `UiEvent::Preview` paints static text before slow modules settle; preview elements are not interactive and activation/focus/back keys are ignored until the final `Loaded` snapshot |
| IX-13 | The Back cache holds at most 6 entries / 4 MiB each / 12 MiB total; larger pages show the normal loading screen on Back instead of being cached |
| IX-14 | Background re-render is coalesced to 80 ms and triggers only on `__dom_version__` changes (tree/attribute/`.style` writes). Layout/paint-only changes and mutations that never touch the mock DOM are not detected. After `Loaded`, updates are sent as ordered line `TextPatch`es plus element lists only when they changed; a full text scan still computes each diff, and patches are JSON over IPC. Element indices are positional, so a re-render that reorders controls can shift what a focused control refers to |
| IX-15 | Semantic rendering is text markers only (no bold). `<ol start>`/`<li value>` are now honored; table cells are flattened to one line (nested blocks in a cell lose structure), and controls inside cells are registered but cell text is collapsed |
| IX-16 | External stylesheets are fetched for `media=all/screen` only; relative/file/http `@import` expansion is implemented with depth/byte caps; `@supports` and `@layer` blocks are parsed/evaluated (layers flattened in source order), but CSP/SRI, true cascade layers, and full load-order fidelity are not. Caps: 16 sheets, 8 MiB total, 2 MiB each |
| IX-17 | CSS selector/layout support covers display/visibility, flex/grid subset, positioning, basic colors, `:focus`/`:hover`/`:focus-within`/`:active`, per-declaration `!important`, percentage lengths, `box-sizing: border-box`, comma/nested media queries with orientation/aspect-ratio/resolution/prefers-color-scheme/reduced-motion/hover/pointer features, and `::before`/`::after` `content` strings/`attr()` rendered in text/layout. Full cascade origin/layers, pseudo-element boxes/paint, `@container`, and full CSS property/paint fidelity remain incomplete. Canvas 2D/WebGL/media/dialog/fullscreen/AudioContext APIs are compatibility stubs with no real raster/GPU/media/audio backend |
| IX-28 | Iframes are inlined for `srcdoc`, same- and cross-origin `src`, and dynamic `src`/JS-created frames, with scripts/styles stripped from the host copy (8 frames/2 MiB each/4 MiB total). Frame scripts run in a dedicated QuickJS realm with an isolated DOM (ADR 0003); `parent`/`top` are postMessage-only proxies, cross-origin `contentDocument` throws `SecurityError`, and final frame DOM is snapshotted back into the shared projection. Still missing: process-per-frame/OS isolation, async frame timers/network, full `contentWindow` API, real `sandbox` capability enforcement (frame scripts never get host privileges, so tokens are mostly decorative), and frame-specific cookie/credential isolation |
| IX-29 | Downloads are saved for attachment navigations and `a[download]` clicks to `NOC_DOWNLOADS_DIR` / profile `downloads/` (fallback temp), with sanitized filenames/collision suffixes, a confirmation page, and a `noc-downloads:` index of saved files. No OS save dialog, progress manager, cancellation/resume, or download-to-URL opening from the index |
| IX-18a | Native tracker/ad blocking uses a small built-in offline rule list plus optional `NOC_BLOCKLIST_FILE`; it is not EasyList/ABP syntax-complete and has no per-site cosmetic filtering |
| IX-18 | QuickJS has a 512 MiB default heap cap (`NOC_JS_HEAP_MB`, `0` disables). Pages over the cap fail with a recoverable "page too heavy" error; a page that legitimately needs more must raise the limit. QuickJS reports allocation failure with an empty exception message, so some failures are classified by the formatted error text or ≥95% heap usage |
| IX-19 | mimalloc is installed only in the `noc` binary; the library, `noc-spike` CLI, and test binaries use the system allocator |
| IX-20 | Visual mode is a bounded terminal-cell projection of the shared Rust `LayoutTree` (max 240 columns × 3000 rows), not a graphical/Servo/pixel renderer. It paints text, basic colors/backgrounds/borders and control placeholders, but not images, flex/grid/positioning, complex painting, or wide-cell-accurate geometry; Visual-mode mouse/controls are read-only (switch to Text to interact) |
| IX-21 | Reader mode uses deterministic heuristic extraction over the shared Rust DOM/CSS; it is not a full Readability implementation, has no e-ink device layer, and has not been validated across live article sites. Visual/Reader view switches reuse the same page worker/session and do not reload the page |
| IX-22 | Async `fetch()` streaming bodies decode gzip/brotli incrementally, while deflate and multi-coding headers are buffered until EOF before decoding. Streaming chunk values remain lossy UTF-8 strings per chunk (multi-byte characters split across chunks can be replaced) |
| IX-23 | Text-mode line/control-marker formatting is now Rust (`src/dom/text.rs`); JS still scans controls and supplies `ElementInfo` metadata (labels/values/options/selected index) for commands |
| IX-24 | Shadow DOM supports basic slot assignment, `assignedSlot`/`assignedNodes`/`assignedElements`, `getRootNode({composed})`, event retargeting, target-first `composedPath()` with closed-shadow filtering, scheduled `slotchange`, scoped shadow-root styling (own `<style>` + `adoptedStyleSheets`, host inheritance), `CSSStyleSheet`, and `:host`/`:host(...)`/`:host-context`/`::part`/`::slotted` matching. Edge features like nested `@import`/CSS scoping details remain incomplete |
| IX-25 | Layout supports flex row/column (+reverse/gap/justify-content/align-items), CSS Grid px/`fr`/auto columns with `repeat`/`minmax`/auto-fill/auto-fit, `grid-template-areas`, `grid-column`/`grid-row` spans, dense/sparse auto placement, row-span height reservation, gaps, and relative/sticky/absolute/fixed offsets; flex-wrap completeness, full fragmentation and pixel paint remain missing |
| IX-26 | Visual mode remains terminal-cell only (no graphical/Servo renderer or images). Wide CJK/emoji cells are tracked as width-2 cells; combining marks/ZWJ grapheme clusters are approximated |
| IX-27 | Reader scoring uses positive/negative class/id hints and prunes sidebar/comment/ad chrome; `--eink`/`e` provides a 72-column plain-text profile and `src/eink.rs` provides device-agnostic wrapped export text, but no physical e-ink device transport/protocol. IndexedDB has object stores plus indexes, cursors, key ranges, unique/autoIncrement basics, and readwrite/upgrade rollback snapshots; concurrency/versionchange semantics remain partial. Service workers implement registration, awaited install/activate lifecycle, worker Cache Storage, same-origin GET `respondWith`, navigationPreload state, sync dispatch and basic clients/controller messaging, and cache/registration persistence via `NOC_PROFILE_DIR` (worker cache JSON + localStorage registration restore), but there is no explicit multi-tab UI and full W3C SW edge semantics are approximate. Back navigation uses a live-context per-page suspension cache (QuickJS/DOM/timers retained) for pages in the same worker session. Linux worker limits add Landlock write restrictions (profile/temp); Windows adds an opt-in AppContainer launcher (`NOC_APPCONTAINER=1`) with inherited IPC handles and network capabilities, though loopback/profile ACL policy is host-dependent; Linux namespaces remain absent |

## Session 32 scope notes

| Area | Deliberately not done |
|---|---|
| Mouse | Hit-testing maps a cell to the element whose `[n]` marker/label span covers it; it is not glyph-perfect beyond that span. Mouse capture is crossterm-native (WinAPI on Windows, ANSI on Unix). Clicking non-interactive text is a no-op |
| Wrapping | Long lines wrap to terminal width; scroll/mouse/focus use visual rows. Tokens are split at the width boundary, so a marker wider than the entire terminal (never in practice) would split across rows. Wrapping is rebuilt for the whole document on each snapshot/width change; very large pages pay that O(lines) cost |
| Resize | Resize recomputes width, wrapping, viewport height, clamps scroll/visual row, re-ensures focus visibility, and clears/redraws |
| Find | `/` searches literal substrings (ASCII case-insensitive), highlights all matches, `Enter` jumps to the next, `Esc` clears. No regex, whole-word, or reverse search |
| Copy | `y` yanks the visible viewport as newline-joined text using OSC 52 (no clipboard crate). No visual selection UI, no line-range selection, no bracketed-paste handling; terminal paste arrives as ordinary key input |
| Unicode | `unicode-width` is used for marker hit-testing columns. Rendering width is ratatui's; wide CJK/emoji do not shift mouse targets. No grapheme-cluster editing or emoji ZWJ cursor rules |
| CSS | Deferred: full cascade/`!important`/origin, media queries, pseudo-elements, `:hover`/`:focus` state, general sibling `~`, `:not`/`:is`/`:where`, `@import`, and properties beyond `display`/`visibility` (plus custom properties). Hover-only controls (e.g., TodoMVC per-item delete) are correctly hidden and currently unreachable |
| TodoMVC demo | Per-item delete is hover-only and now correctly hidden; `--demo` uses **Clear completed** for the delete step. Add/complete/delete still verified end to end |
| Range/Selection | Minimal programmatic `Range`/`Selection` only (`selectNode`, `selectNodeContents`, `setStart`/`setEnd`, `collapse`, `cloneRange`, `toString`, `addRange`/`removeAllRanges`). No selection UI, contenteditable editing, or multi-range selections |
| Templates | Parsed `<template>` children are moved to `template.content` and excluded from rendering. `innerHTML` parsing for template content is not implemented |
| Fragments | `appendChild`/`insertBefore` move a fragment's children and clear it. `replaceChildren` and fragment `innerHTML` parsing are not implemented |
| Images | Only `alt` is rendered (`[image: alt]` / `[image]`). No `src`, `title`, dimensions, lazy loading, or image decoding |
| Live CSS | Class/attribute/style changes re-render and invalidate the computed-style cache. There is still no `:hover`/`:focus` state, media-query evaluation, or full cascade |
| Modules | Circular and dynamic imports work. Static module evaluation failures are logged and recorded in `__noc_errors__`, but are not catchable by page code (matching browser static-import semantics); dynamic `import()` failures are catchable promises |
| Rejections | Unhandled rejections are logged to stderr (`[js unhandled rejection] ...`). There is no `unhandledrejection` DOM event and no TUI warning surface |
| Teardown | Navigation drops the old context and clears its timers/fetches; a test proves old-page timers do not fire. In-flight host fetch tasks may finish and send to a dropped channel (their results are discarded) |
| Time budget | `NOC_SCRIPT_BUDGET_MS` (default 3000, `0` disables) covers interactive commands/timers. Initial page scripts use `NOC_LOAD_SCRIPT_BUDGET_MS` (default 15000) and snapshots use `NOC_SNAPSHOT_BUDGET_MS` (default 15000), because the worker is process-isolated and the TUI can kill it. All use the QuickJS interrupt handler; blocking module downloads are added back; other blocking Rust bridges inside eval are not individually discounted. A page that legitimately needs more reports "page unresponsive" until the relevant limit is raised |

## Page isolation, session state, and module readiness (session 36)

Implemented:

- **Process-per-page.** The TUI is a supervisor. Every page runs in a child
  `noc --page-worker <url>` process; the parent and child exchange
  line-delimited JSON `Command`/`UiEvent` messages over stdin/stdout. A worker
  crash is a recoverable UI error (`r` reloads); it cannot take down the
  terminal. Windows assigns the child to a Job Object with a memory cap
  (`NOC_WORKER_MEMORY_MB`, default 3072, `0` disables) and kill-on-close.
  Unix applies `RLIMIT_AS` and optionally `RLIMIT_CPU`
  (`NOC_WORKER_CPU_SECONDS`, default off). The engine runs on a large-stack
  worker thread, not the process main thread.
- **Module lifecycle.** A module is complete when its evaluation promise
  settles. `load` is delayed until async modules settle, bounded by
  `NOC_MODULE_SETTLE_MS` (default 1000, `0` skips waiting). Rejections are
  recorded but do not block; a module still pending at the deadline is
  recorded as a `module-settle-deadline` error and load proceeds.
- **Cookie model.** A custom RFC 6265 store backs document requests, modules,
  and `fetch()`. `document.cookie` now exposes eligible server cookies while
  hiding `HttpOnly` ones; `Path`, `Domain`, `Secure`, `SameSite`, expiry,
  deletion, and redirect `Set-Cookie` follow the store's rules. Loopback is a
  secure context, matching browser localhost behavior.
- **Persistent storage limits.** `localStorage` is process-wide and
  origin-scoped with per-item (1 MiB), per-origin (5 MiB), and total (50 MiB)
  quotas (`NOC_STORAGE_ITEM_QUOTA_KB`, `NOC_STORAGE_ORIGIN_QUOTA_MB`,
  `NOC_STORAGE_TOTAL_QUOTA_MB`). Over-quota `setItem` throws a
  `QuotaExceededError` and leaves the store unchanged. Storage is **not**
  written to disk; profile persistence is a later milestone.
- **Native POST forms.** `method=post` forms are submitted with the form's
  enctype, follow redirects, and render 4xx/5xx bodies. Submit events can still
  `preventDefault()`.

Still missing:

| ID | Gap |
|---|---|
| ISO-1 | One worker per page, no tab model yet; idle worker memory is not evicted |
| ISO-2 | Confinement is layered but not a complete sandbox: Windows Job Object (opt-in AppContainer via `NOC_APPCONTAINER=1`), Unix rlimits/seccomp/no_new_privs, Linux Landlock write-restriction to profile/temp. Linux namespaces and default-on AppContainer/ACL handling remain absent |
| ISO-3 | IPC is JSON frames; after `Loaded`, text updates are line patches, but element lists and full snapshots are still copied whole and there is no binary protocol |
| CO-1 | `SameSite` context is not modelled for cross-site subresource requests; CORS is not enforced |
| CO-2 | `HttpOnly` is hidden from `document.cookie`; persistent cookies are restored from `NOC_PROFILE_DIR/cookies.json`, but there is only one profile and no per-profile isolation |
| ST-1 | Persistent cookies and `localStorage` survive restarts when `NOC_PROFILE_DIR` is enabled; there is no IndexedDB, Cache API, service worker, or full history/session profile |

## Interaction and networking (session 37)

Implemented:

- **Real TodoMVC acceptance.** React (`/react/dist/`) and Svelte
  (`/svelte/dist/`) pass an ignored end-to-end suite covering add, double-click
  edit, complete, Active/Completed filters, in-page history back/forward, and
  delete (Clear completed). Run with
  `cargo test --test real_site_test -- --ignored`.
- **DOM prototype fidelity.** Node/Element/Text accessors are also installed on
  prototypes (`Object.getOwnPropertyDescriptor(Node.prototype, 'firstChild')`),
  runtime `innerHTML` fragments are parsed into a real tree, `cloneNode` /
  `importNode` work, `composedPath()` exists, `hidden`/`isContentEditable`
  reflect attributes, and `HTMLMediaElement` is defined. These fixed Svelte 5's
  template cloning and delegated-event paths.
- **Correct `innerText` after removal.** Text is no longer accumulated into
  every parent's `_text`; body text is recomputed from the live tree after
  mutations, so removed React/Svelte nodes disappear from snapshots.
- **Hash routing + in-page history.** `location.hash`, `hashchange`,
  `popstate`, `history.pushState/replaceState/go/back/forward` are real. The
  TUI exposes `[`/`]` (and Alt+Left/Right) for in-page history; `b` remains the
  full-page Back cache.
- **Contenteditable and double-click.** Contenteditable elements are focusable,
  editable snapshots show their text, and mouse double-click / `e` dispatches
  `dblclick` (used by TodoMVC edit).
- **CORS.** Cross-origin `fetch` sends `Origin`, preflights non-simple requests,
  enforces `Access-Control-Allow-Origin/Methods/Headers/Credentials`, and
  filters non-exposed response headers. Cookies are suppressed for
  `credentials: omit/same-origin`; `include` requires an exact origin and
  `Access-Control-Allow-Credentials: true`.
- **Abort and limits.** `AbortSignal` cancels in-flight native requests
  (`AbortError`), concurrent requests are capped
  (`NOC_FETCH_MAX_CONCURRENT`, default 64), and redirects are bounded
  (`NOC_MAX_REDIRECTS`, default 10). POST→303 becomes GET; 307 preserves
  method/body/headers.
- **Scheme policy.** `fetch` accepts only HTTP(S); navigation accepts HTTP(S),
  plus `file:` only from an already-file document. `javascript:`/`data:` links
  from web pages are ignored.

Still missing:

| ID | Gap |
|---|---|
| NET-1 | ~~CORS is checked only on the final response~~ **Fixed:** fetch follows redirects in JS and checks CORS/credentials/method rules per hop. Intermediate cross-origin redirects no longer skip validation |
| NET-2 | SameSite context is approximate: cross-origin subresources omit Strict/Lax cookies, but same-site/cross-origin subdomains and top-level cross-site navigation are not distinguished |
| DOM-1 | `customElements.define`/constructor/connected/attributeChanged lifecycle is implemented for elements created after definition and upgraded in place for existing trees. Constructor fields are not retroactively initialized for already-parsed elements. `document.implementation.createHTMLDocument`/`createDocument` and handle-aware `DOMParser` subdocuments are implemented |
| DOM-2 | Classic dedicated `Worker` is implemented (JSON postMessage, separate QuickJS thread, fetch/timers, terminate). Module workers, SharedWorker, transferables/structured-clone breadth, nested workers, and Blob URLs remain limited |
| DOM-3 | ~~`WebSocket` is not implemented~~ **Fixed:** `WebSocket` supports ws/wss, text/binary messages, ping/pong, close/error events, and policy/private-network checks |
| DOM-4 | CSS supports `:not`/`:is`/`:where`/`:has`, `~`, attribute operators, `:empty`, of-type/nth-last variants, and `:focus`/`:focus-visible`/`:focus-within`/`:hover`/`:active`. Still missing full cascade/origin/importance fidelity, full media-query evaluation, and pseudo-element (`::before`/`::after`) painting |

## Isolation and policy hardening (session 38)

Security posture, stated precisely:

- **Process boundary:** real child process per page, length-prefixed IPC with a
  version handshake and 64 MiB frame cap, bounded event queues, malformed frame
  rejection, crash detection, and reload.
- **Secrets:** the worker environment is cleared except OS essentials, proxy
  settings, and `NOC_*` configuration.
- **Windows:** Job Object memory/job limits, `ACTIVE_PROCESS=1` (pages cannot
  spawn processes; helper mode allows helper + worker), die-on-unhandled-exception,
  clipboard/desktop/UI restrictions, and an opt-in AppContainer worker launcher
  (`NOC_APPCONTAINER=1`) with internet/private-network capabilities and inherited
  IPC handles. AppContainer remains opt-in because loopback/profile ACL policy is
  host-dependent; it is not yet default-on.
- **Linux:** rlimits, no core dumps, non-dumpable, `no_new_privs`, a seccomp
  denylist blocking process creation, mount/namespace changes, ptrace, kernel
  modules/keyrings, and similar escape syscalls, plus best-effort Landlock write
  restriction to profile/temp paths (ABI v1+, `NOC_LANDLOCK=0` disables).
  Linux user/mount namespaces are not implemented; reads remain allowed so
  TLS/system libraries and `file://` keep working.
- **Network policy:** HTTP(S)/WS(S)-only network requests; file navigation only
  from file documents; optional `NOC_ALLOWED_ORIGINS` and
  `NOC_BLOCK_PRIVATE_NETWORK=1` enforced in Rust across documents, scripts,
  modules, stylesheets, CSS `@import`, worker loads/fetches, WebSockets, and
  every redirect hop (JS fetch/WebSocket shims double-check); native ad/tracker
  blocking via `NOC_ADBLOCK`/`NOC_BLOCKLIST_FILE`; CORS per redirect hop;
  SameSite Strict/Lax suppression for cross-site subresources. TLS uses rustls
  with OS trust-store anchors (`rustls-native-certs`) plus bundled webpki roots.
- **Unchanged limitation:** this is not yet a complete OS sandbox. A
  memory-safety bug in a host bridge or in QuickJS is contained to the worker
  process, but the worker still runs with the user's network identity; Linux
  workers retain filesystem read access, Windows AppContainer is opt-in, and
  `NOC_ALLOWED_ORIGINS`/`NOC_BLOCK_PRIVATE_NETWORK` are opt-in policy knobs
  rather than default-deny private-network isolation.

## Performance profile: ChatGPT (session 36)

With `NOC_TRACE_TIMING=1`, module budgets 200 modules / 80 MiB / depth 32, a
1024 MiB JS heap, and a 30 s script budget, a cold ChatGPT load produced:

| Phase | Time |
|---|---|
| HTML parse | 13 ms |
| Bootstrap JS (DOM mock + fetch shim) | 783 ms |
| 37 module fetches (serial, on the JS thread) | 9,182 ms total |
| Inline app module (#5) eval incl. recursive fetches | 19,978 ms |
| All synchronous scripts | 20,820 ms |
| Initial settle + module wait + load | 22,925 ms |
| Peak QuickJS heap | ~203 MiB |

Conclusion: the dominant cost is **serial module fetching plus parse/eval**,
not HTML parsing or DOM construction. Raising the budget makes the page reach
`Load`, but ChatGPT still logs `cannot read property 'status' of undefined` and
renders no app text. Parallel module prefetch/bytecode reuse and the remaining
app-state bridge are the next targets.

### Session 39 re-measurement

After `[profile.dev] opt-level = 2` and the CSS rule index (dev build):

| Page | Synchronous scripts | Load event | Result |
|---|---:|---:|---|
| google.com | ~0.94 s | ~1.2 s | loads; search interactive |
| chatgpt.com | ~9.8 s | ~11.8 s | loads app shell, then `appInfo.getLocaleInfo` failure |

The earlier 20 s ChatGPT figure was mostly an unoptimized (-O0) QuickJS/dev
build. The 15 s load budget is now a safety cap rather than the normal path.
Remaining ChatGPT cost is ~5.5 s of serial module fetches plus app startup; the
blocker is the desktop host bridge, not the time budget.

### Session 40 re-measurement

- **Google.com:** ~0.86 s synchronous scripts, ~1.1 s load event; search
  interactive.
- **ChatGPT:** parallel prefetch downloaded the 31-module graph in ~5.9–6.4 s
  (8 or 16 threads; bandwidth-bound). Inline module #5 evaluation dropped to
  ~3.9 s, synchronous scripts to ~10.6–11.1 s, load to ~12.7 s. The page still
  fails at `appInfo.getLocaleInfo is not a function` and renders the app's
  "hit a snag" screen — an app-level host bridge, not a performance budget
  failure.
- **Limits:** prefetch adds bandwidth for modules that may never run. The
  process-local source cache is separate from the on-disk HTTP cache, which
  honours HTTP validators but does not cache the JS `fetch()` path.
- **DOM:** data-only nodes + prototype accessors reduce per-node allocation but
  do not change the JS-authoritative DOM architecture.
- **Snapshots:** line patches reduce per-update payload after `Loaded`, but the
  diff still scans the full text and crosses IPC as JSON.

Bytecode caching was attempted and removed: rquickjs 0.15 cannot write a
declared-but-unevaluated module, and QuickJS rejects writing evaluated modules.

### Session 41 browser-compatibility notes

- **Runtime script execution is synchronous at the fetch boundary.**
  Appended classic scripts are fetched through the blocking client before the
  `load` event is queued. This avoids applying fetch CORS to third-party
  scripts, but a slow script blocks the page worker. Module scripts use dynamic
  `import()` and the normal module loader.
- **Dynamic script policy.** The script loader currently follows the shared
  HTTP client/redirect policy; it does not apply the `NOC_ALLOWED_ORIGINS`
  origin allowlist. Static scripts have the same existing behavior.
- **`appInfo.getLocaleInfo` is a compatibility shim.** ChatGPT's Codex-shaped
  bundle expects a desktop host method that its browser host lacks. A
  non-enumerable fallback is installed on `Object.prototype` returning the
  navigator locale. It removes the rejection, but ChatGPT still renders no
  visible app text in this environment; do not treat it as functional.
- **Reflected attributes are a practical subset.** URL reflection, form/input
  string and boolean attributes, media state, meta, and link/script attributes
  are covered. Not every IDL attribute or validation behavior is implemented.
- **Observers are real but coarse.** IntersectionObserver reports every target
  as fully intersecting; ResizeObserver reports the viewport-sized box. They
  unblock reveal-on-scroll code but do not model actual geometry.
- **Initial-load timer budget.** Timers/microtasks before `load` use
  `NOC_LOAD_SCRIPT_BUDGET_MS`. This prevents startup work from tripping the 3 s
  interactive budget, at the cost of a potentially long initial load.

### Session 42 storage/cache/event notes

- **HTTP cache scope.** Only blocking text GETs (documents, static/dynamic
  scripts, modules, stylesheets) use the disk cache. The JS `fetch()` path
  keeps its streaming/CORS implementation and does not read or write it.
- **HTTP cache correctness.** `no-store`, `Vary: Cookie/Authorization`, and
  responses with `Set-Cookie` are not stored. Entries without `max-age` or a
  validator are not cached. The cache is single-profile.
- **Profile defaults.** The TUI creates `%LOCALAPPDATA%\noc\profile` (Windows)
  or `$XDG_DATA_HOME/noc/profile` (Unix) unless `NOC_NO_PROFILE=1`. Library
  callers and tests remain in-memory unless `NOC_PROFILE_DIR` is set.
- **Event phases are real, but shadow retargeting is not.** Capture/target/
  bubble order, `eventPhase`, and stop flags are implemented. Events crossing
  shadow boundaries are not retargeted to the host.
- **Downloads (session 71 partial).** Navigation responses with
  `Content-Disposition: attachment` save to `NOC_DOWNLOADS_DIR` or profile
  `downloads/` (fallback temp `noc-downloads`) and show a confirmation page.
  There is no download manager/progress UI, `a[download]`, resume, or
  cancellation flow.

### Session 43 Worker / Cache / IndexedDB notes

- **Workers are classic-only and JSON-cloned.** `new Worker(url)` starts a
  separate QuickJS runtime/thread; `postMessage` uses
  `JSON.stringify`/`JSON.parse`. There are no transferables, module workers,
  `SharedWorker`, or nested workers; a separate service-worker runtime exists
  but is not a general Worker. Worker `fetch` is a blocking Rust bridge with a
  minimal `Response`; worker errors are surfaced as an `error` event on the
  page-side Worker object.
- **Cache API is localStorage-backed with method/Vary-aware matching.**
  `cache.match` keys by method + URL, checks `Vary` headers, supports
  `ignoreSearch`/`ignoreMethod`/`ignoreVary`, and rejects non-GET `put`.
  Range requests, full Response streaming, and cache strategy edge cases are
  still absent; large bodies can hit the localStorage quota.
- **IndexedDB is a basic object-store subset.** It supports `open`,
  `onupgradeneeded`, `createObjectStore`, `transaction`, and
  `put/add/get/getAll/delete/clear/count` with `keyPath`/numeric
  `autoIncrement`. It does not support indexes, cursors, key ranges, binary
  values, schema migrations inside a versionchange transaction, or accurate
  transaction completion. Persistence uses `localStorage`.
- **Page teardown terminates only that page's workers.** This avoids
  cross-test/cross-page interference; worker ids remain process-global.

## Other currently known gaps

These were observed during the session-20/21 rechecks and are not fixed in this
round.

| ID | Gap | Observed at |
|---|---|---|
| JS-1 | Original `not a function` was `URLSearchParams.delete` (fixed). After the session-storage/cookie/TLA fixes, ChatGPT reaches `page unresponsive` inside the inline app module at a 10 s script budget; with the budget disabled it remains Loading beyond 25 s with no fetch traffic. The remaining wall is app execution/state/performance, not leaf API stubs | chatgpt.com |
| API-1 | `r.append` was most likely `URLSearchParams.append`; the full collection is now implemented. Not re-probed on hoppscotch after the fix | hoppscotch.io |
| CSS-1 | ~~`CSS` / `CSSStyleSheet` / `adoptedStyleSheets` are not implemented~~ **Fixed:** constructable stylesheets and adopted stylesheet state are implemented (shadow/style tests) |
| DOM-1 | ~~`document.createHTMLDocument` is not implemented~~ **Fixed:** `document.implementation.createHTMLDocument`/`createDocument` and handle-aware subdocuments are implemented |
| PERF-3 | `performance.timing` is a static zero-valued Navigation Timing object, not real navigation data; `getEntriesByType('navigation')` / `PerformanceNavigationTiming` are not implemented | accepted for YouTube's telemetry-only `responseStart` read; real navigation metrics would need actual data |
| CANVAS-1 | ~~`HTMLCanvasElement.getContext` is not implemented~~ **Partial:** 2D and WebGL/WebGL2 contexts plus `OffscreenCanvas` and `AudioContext` are compatibility stubs (no-op drawing/GL lifecycle, common constants/parameters, analyser buffer helpers); no real raster/GPU/audio backend | youtube.com |
| NET-WS | `WebSocket` was implemented in session 38; the old tradingview probe result is stale |

## Structural gaps (not leaf stubs)

These remain deliberately unbuilt because they are subsystems, not small fixes:

1. **Full Shadow DOM** — `attachShadow`/`ShadowRoot`/`getRootNode`/
   `assignedNodes`, open/closed roots, slotchange, retargeting, scoped
   shadow CSS, and constructable stylesheets exist; edge slot/scoping details
   remain incomplete.
2. **Canvas/media backends** — `HTMLCanvasElement.getContext` 2D, WebGL/WebGL2,
   `OffscreenCanvas`, `AudioContext`, dialog, fullscreen, and media APIs are
   compatibility stubs; no real raster/GPU renderer or audio/video playback
   backend.
3. **Workers** — classic dedicated `Worker` exists with JSON postMessage and
   basic fetch/timers; `SharedWorker`, module workers, transferables/structured
   clone breadth, and Worker/Service Worker edge semantics remain incomplete.
4. **Browser session persistence** — cookies, `localStorage`, HTTP cache,
   IndexedDB/Cache/SW registrations persist with `NOC_PROFILE_DIR`; downloads
   manager, multi-tab UI, and full history/session serialization are absent.
5. **Host/desktop bridges** — ChatGPT's `appInfo.getLocaleInfo` and similar
   app-specific native bridges are not part of the web platform and are not
   stubbed. Pages that detect a desktop shell may fail here.
6. **Iframes/media/file pickers** — iframes have dedicated QuickJS realms but
   share one worker process and only snapshot DOM back (ADR 0003); uploads use
   a terminal picker rooted at `NOC_UPLOAD_DIR` rather than an OS dialog, and
   downloads use a `noc-downloads:` index rather than a progress manager;
   authenticated SPA/streaming coverage remains open.

## Recently cleared

- Session 34: full `URLSearchParams` (`delete`/`append`/`getAll`/iterators/size),
  basic Shadow DOM (`attachShadow`/`ShadowRoot`/`getRootNode`/`assignedNodes`/
  `Node.*_NODE`), `MessageEvent`/`ErrorEvent`/`PromiseRejectionEvent`,
  `WritableStream`/`TransformStream`, `Request`/`Response`/`Headers`,
  fetch method/headers/body + response headers, live `element.attributes`,
  `relList.supports`, `toggleAttribute`, common element methods,
  `style.setProperty`/`removeProperty`, and `setInterval`/`clearInterval`.
- `URL.prototype.searchParams` (session 20).
- `Blob` with `size` / `type` / `text()` / `arrayBuffer()` (session 20).
- `NodeFilter`, `document.createTreeWalker`, and `document.createNodeIterator`
  (session 20).
- `File` with `name` / `lastModified` on top of `Blob` (session 21).
- `classList.replace` (session 21).
- `document.currentScript` (session 21).
- `performance.mark()` returning a `PerformanceEntry`-shaped object with
  `startTime` (session 21).
- `performance.timing.responseStart` (static zero object; cleared the
  YouTube instrumentation read, session 21).
- Numbered interactive controls, focus/highlight, real click/navigation, text
  input/textarea, checkbox/radio/select, form submit dispatch + GET
  serialization (session 23). See the IX-* gaps above for the intentional
  limits.
- Interactive session unified onto the real async engine: real fetch/
  streaming, timers, and module loader; the separate stub runtime is gone
  (session 24).
