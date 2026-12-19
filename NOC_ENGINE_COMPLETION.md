# NOC Engine Completion Report

Last updated: 2026-12-19 (session 54)

This is the living subsystem report for the shared browser engine. It records
what exists in the repository, what was actually tested, and what is still
missing. Estimates are deliberately conservative and are not release claims.

## How to read this report

- **Implemented** — code exists and the listed tests exercise it.
- **Partial** — code exists for a subset, with named gaps.
- **Planned** — designed/queued, not implemented.
- **Blocked** — an external API or dependency currently prevents it.

## Repository map (verified)

| Path | Role |
|---|---|
| `src/lib.rs` | Parse pipeline, QuickJS runtime, networking, module loader/prefetch, storage, crypto, workers' host bridges, Rust-DOM bootstrap |
| `src/interactive.rs` | Live page session, snapshots, commands, IPC frames, worker entry point |
| `src/worker.rs` | Dedicated classic Web Worker runtime/thread |
| `src/dom/` | Rust-authoritative DOM/CSS/layout core: arena, node model, tree ops, html5ever conversion, handle-based JS bindings, CSS cascade, shared layout tree |
| `src/dom/rust_runtime_shim.js` | Browser environment shims over the Rust DOM (URL, History/Navigator, fetch/XHR/WebSocket helpers, observers, workers, etc.) |
| `src/bin/noc.rs` | TUI supervisor, rendering/input, page-worker process, Windows/Linux confinement |
| `tests/integration_test.rs` | Engine/network/session integration tests |
| `tests/real_site_test.rs` | Ignored React/Svelte TodoMVC acceptance tests |
| `tests/baseline_test.rs` | Ignored live ChatGPT/Claude text-mode baseline checks |
| `tests/worker_test.rs` | Real page-worker IPC/handshake/crash tests |
| `docs/adr/0001-page-isolation.md` | Process isolation and confinement decision |
| `docs/adr/0002-rust-dom-core.md` | Rust-authoritative DOM/CSS/layout migration decision and status |

The live DOM is **owned by the Rust document** in `src/dom/`; the legacy JS
mock DOM (`DOM_MOCK_TEMPLATE` and `NOC_RUST_DOM`) has been removed. QuickJS
reaches Rust through handle-based bindings, and the shared pipeline/interactive
session always runs on that document. Text mode still formats its line-based
snapshot text and control markers in `INTERACTIVE_JS` over the Rust DOM/CSS
(and the Rust `LayoutTree` consumes the same document/CSS for final rendering
and semantic text projection); the TUI snapshot has not yet switched to
`LayoutTree` as its sole text source. Visual and Reader modes are not
implemented.

## Completion summary

| Subsystem | Estimate | Status | Notes |
|---|---:|---|---|
| Networking | 74% | Partial | HTTP(S), redirects, CORS, cookies, SameSite approximation, abort, WebSocket, on-disk HTTP cache with validators, browser-style document navigation headers, and gzip/deflate/brotli text decoding. No download manager or full HTTP cache semantics for every request path; async fetch body decompression is not yet wired for compressed replies. |
| HTML parsing / document construction | 70% | Partial | html5ever bootstrap, runtime `innerHTML` fragments, clone/import, templates, runtime script execution. JS DOM is authoritative after bootstrap. |
| JavaScript runtime | 75% | Partial | QuickJS, classic/module/dynamic scripts, TLA, promises, timers, interruption, initial-load timer budget, dedicated classic Workers. No SharedWorker/module workers; bytecode cache blocked by rquickjs API. |
| DOM | 70% | Partial | Data-only nodes + prototype methods, reflected URL/string attributes, DOMParser, Intersection/ResizeObserver, full capture/target/bubble event phases, custom elements, basic Shadow DOM. Incomplete slots/shadow-aware selectors, some IDL attributes. |
| Rust DOM core | 88% | Partial | Sole live DOM engine (mock removed): arena/generational ids, tree ops, attributes, text, clone/import/adopt, revision, limits, html5ever conversion, handle-based bindings (events, MutationObserver, custom elements, shadow basics, HTML interfaces, TreeWalker/NodeIterator, Range/Selection, attributes/relList, template content, HTML parsing, form controls, link resource load events), compatibility APIs used by React/Claude/ChatGPT. Slots/retargeting, some IDL/live-collection semantics, and full Shadow DOM remain. |
| Rust CSS style engine (new) | 55% | Partial | Parser, selector engine (combinators, attribute operators, `:is/:not/:where/:has`, nth-child variants, of-type, empty/root), cascade/specificity, inheritance, custom properties with `var()` resolution, inline styles, media queries, UA defaults for hidden/script/style/head. No full property set or flex/grid. |
| CSS | 35% | Partial | Parsed display/visibility/custom properties, indexed selectors, cascade subset. No box model, layout properties, media queries, pseudo-elements. |
| Shared layout engine | 55% | Partial | Rust layout tree with block/inline formatting, visibility and hidden handling, basic box model, geometry, invalidation, semantic text projection (headings/lists/tables/images/blank separators), and revision invalidation, over the shared Rust DOM/CSS. No flexbox/grid/positioning/fragmentation; Text Mode's control-marked snapshot still uses JS formatting rather than consuming `LayoutTree` directly. |
| Browser state | 70% | Partial | Navigation/hash/history, cookies, storage quotas, profile persistence for cookies/`localStorage`, basic IndexedDB object stores and Cache API. No service workers, bfcache, multi-tab, or full IDB schema/version semantics. |
| Security | 55% | Partial | Worker process, Job Object/rlimits/seccomp, scrubbed env, policy. No AppContainer, namespaces, or Landlock. |
| Resource management | 45% | Partial | Heap/time/module/request limits, worker kill, source cache. No cache eviction policy, idle worker eviction, downloads, media. |
| Text mode | 75% | Implemented subset | Wrapping, controls, forms, search, yank, history, mouse, Ctrl+C teardown; live unauthenticated ChatGPT homepage and Claude login form render usable inputs on the default Rust engine (ignored baseline tests). Still uses JS snapshot formatting; TUI is not yet a Visual/Reader peer over `LayoutTree`. |
| Visual mode | 0% | Planned | No graphical renderer or layout-to-pixel path. |
| Reader mode | 0% | Planned | No article extraction or reader presentation. |

These percentages are not additive and are not a release score. The engine is a
credible text-mode prototype, not a v1 three-mode browser yet.

## Session 41 changes (browser compatibility and real-site errors)

Real-site traces exposed browser APIs that looked present but were not:

- **Reflected URL attributes.** `script.src`, `a.href`, `img.src`, `link.href`,
  `iframe.src`, `form.action`, media `src/poster`, and related attributes now
  reflect their attributes and resolve relative URLs against
  `document.baseURI`. `document.baseURI`/`URL`/`documentURI` are real. This
  fixed gtm.js's `new URL(document.currentScript.src)` and webpack's
  "Automatic publicPath is not supported" error on about.google.
- **Runtime scripts.** Scripts created and appended after parse now execute
  (inline synchronously; classic external scripts through a same-process
  loader that does not apply fetch CORS; module scripts through dynamic
  `import()`). Parsed scripts are marked so they never re-run. This is required
  for webpack/rspack chunk loading and third-party tags.
- **Timers.** `setTimeout(fn)` without a delay works (browser default 0);
  `clearTimeout(undefined)`/`clearInterval(undefined)` are safe. Timers and
  microtasks before the `load` event use the initial load budget, not the 3 s
  interactive budget.
- **DOM surface.** Added `DOMParser`, `IntersectionObserver`,
  `ResizeObserver`, array-like/iterable `classList`/`relList`/`attributes`,
  `document.baseURI`/`URL`, `navigator.userAgentData`/`connection`, and
  reflected `script`/`link`/`form`/`input`/`textarea`/`media`/`meta` attributes.
- **ChatGPT host bridge.** The Codex-shaped ChatGPT bundle calls
  `appInfo.getLocaleInfo()`, which its browser host does not implement. A
  non-enumerable locale fallback on `Object.prototype` removes the
  "'getLocaleInfo' is not a function" rejection and lets the shell reach a
  stable error-free load. The app still renders no visible text in this build
  (auth/host-dependent), so ChatGPT is **not** functional.
- **Diagnostics.** Bootstrap evaluation now reports the real QuickJS error
  instead of a generic "Exception generated by QuickJS"; console formatting
  expands `AggregateError.errors` and `cause`.

Measured after these changes (dev `opt-level=2`): about.google executes all six
scripts with no script errors, reaches DOMContentLoaded in ~4.4–6.7 s and load
in ~8.2 s; ChatGPT reaches load in ~11.9 s with no JavaScript errors but no
visible app text. Both figures remain network/CPU dependent.

## Session 42 changes (persistence, HTTP cache, event phases)

- **Disk HTTP cache.** Cacheable text responses (documents, scripts, modules,
  stylesheets) are stored under `NOC_PROFILE_DIR`/`http-cache` (or
  `NOC_HTTP_CACHE_DIR`). Entries honour `Cache-Control: no-store`, `Vary:
  Cookie/Authorization`, and `Set-Cookie`; stale entries revalidate with
  `ETag`/`Last-Modified` and a `304` reuses the body. Bounded by
  `NOC_HTTP_CACHE_MB` (default 128). `NOC_HTTP_CACHE=0` disables it.
- **Persistent profile.** Persistent cookies round-trip through
  `cookies.json`; `localStorage` round-trips through `local-storage.json`.
  The TUI sets a default profile directory (`%LOCALAPPDATA%\noc\profile` /
  `$XDG_DATA_HOME/noc/profile`); library users/tests stay in-memory unless
  `NOC_PROFILE_DIR` is set. `NOC_NO_PROFILE=1` disables the TUI default.
  Session cookies remain session-only, as browsers specify.
- **Event phases.** `addEventListener(..., {capture:true})` is now stored and
  dispatched in capture → target → bubble order with `eventPhase` 1/2/3,
  `stopPropagation`, `stopImmediatePropagation`, and `cancelBubble`.
  Non-bubbling events still run capture and target.
- **Not done.** The JS `fetch()` path still bypasses the disk cache; there is
  no download manager, IndexedDB, Cache API, service worker, bfcache, Worker,
  layout engine, visual/reader mode, or AppContainer/Landlock.

Tests added: cookie and `localStorage` profile round-trips, HTTP cache
header/cacheability rules, a real conditional-request 304 test, and event
capture/target/bubble ordering.

## Session 43 changes (Worker, Cache API, IndexedDB basics)

- **Dedicated Web Workers.** `new Worker(url)` runs a classic script in its own
  QuickJS runtime on a dedicated 64 MiB-stack thread. The page and worker
  exchange JSON messages through `postMessage`/`onmessage`/`addEventListener`;
  `terminate`, `close`, `importScripts`, timers, `fetch`, and a minimal
  `Response` are available. Worker messages are integrated into the page event
  loop, and page teardown stops only that page's workers.
  Limitations: structured clone is JSON (no transferables), module workers,
  `SharedWorker`, nested workers, and Blob URLs are not implemented.
- **Cache API basics.** `caches.open/has/delete/keys/match` and
  `Cache.put/add/addAll/match/matchAll/delete/keys` are implemented. Entries
  store status/body/headers and are persisted through `localStorage`; the
  cache is origin-scoped. Request matching is exact-URL only.
- **IndexedDB basics.** `indexedDB.open/deleteDatabase/databases`,
  `onupgradeneeded`, `createObjectStore`/`deleteObjectStore`, transactions,
  and object-store `put/add/get/getAll/delete/clear/count` are implemented
  with `keyPath` and numeric `autoIncrement`. Records are JSON-cloned and
  persisted through `localStorage`.
  Limitations: no indexes, cursors, key ranges, schema upgrade transactions,
  or binary values; transaction completion is approximate.
- **Tests.** Worker round-trip and worker-timer integration tests; Cache API
  put/match/delete; IndexedDB object-store round-trip. Existing React/Svelte
  and worker-IPC suites still pass.

## Session 44 changes (Rust DOM core, Phase 1–2)

The shared DOM/layout rewrite started with the milestone the PRD specifies:
the Rust DOM core, not a layout prototype.

- **Generational arena** (`src/dom/arena.rs`): O(1) insert/get/remove, slot
  reuse with generation bumps, stale-id rejection tests.
- **Node model** (`src/dom/node.rs`): `NodeId { index, generation, document }`,
  Document/DocumentType/Element/Text/Comment/DocumentFragment/ShadowRoot,
  ordered bounded attributes, shadow-root host/mode.
- **Document** (`src/dom/document.rs`): parent/child/sibling traversal,
  append/insert/remove/replace, fragment insertion, cycle prevention,
  document child restrictions, text content, attribute normalization and
  limits, shallow/deep clone, cross-document import, `compareDocumentPosition`,
  mutation revision, configurable node/depth/children/attribute/text limits.
- **HTML integration** (`src/dom/parse.rs`): `html5ever` → Rust `Document`
  conversion preserving structure, attributes, text, comments, doctype,
  template contents, malformed-HTML recovery, and parser limits.
- **Architecture decision**: `docs/adr/0002-rust-dom-core.md`. The existing
  live engine still uses the JavaScript mock DOM; the Rust core is additive
  until the Phase 3 QuickJS bindings land. This is explicitly a temporary
  two-representation state, not a completed migration.

Tests added: arena reuse/stale ids, tree mutation and traversal, cycle and
document-child validation, clone/import, text content, attribute normalization
and limits, revision changes, document position, shadow roots, and HTML parser
structure/malformed/limit cases. `cargo test --lib dom::` currently runs 19
tests.

Not done: QuickJS DOM wrappers/bindings, live-engine switchover, event/
MutationObserver/custom-element/Shadow DOM integration in the Rust core, CSS
style computation, layout, text-renderer migration, visual/reader modes.

## Session 45 changes (Rust DOM core remains additive)

- **Phase 1–2 remain the completed milestone.** Rust DOM core and html5ever
  conversion are implemented and tested.
- **Phase 3 was attempted and deferred.** An experimental QuickJS binding
  module was written but removed from compilation because accessor/getter
  wiring and identity caching need a cleaner binding spike. The next attempt
  should use handle-based native functions with JS-defined accessors or a
  class-based rquickjs binding.
- **No live-engine migration.** The JavaScript mock DOM remains authoritative
  in the running browser; the Rust core is not yet exposed to page scripts.
- **ADR 0002 updated** to record this boundary.

## Session 46 changes (Rust CSS style engine, Phase 5)

- **`src/dom/css.rs`:** stylesheet parser with comments, declarations, `!important`,
  `@media` blocks, media conditions, specificity heuristic, inline styles, and
  computed style computation over the Rust DOM.
- Computed styles include inheritance, initial values, cascade ordering, and
  media-query gating. `compute_style`/`compute_styles` are mode-independent.
- Tests: rule parsing, cascade/specificity, inline style, media queries,
  inheritance, and `!important` over inline.
- Not done: full property set, layout consumption, live-engine integration,
  pseudo-elements, and full cascade/inheritance semantics.

## Session 47 changes (Rust shared layout engine, Phase 6)

- **`src/dom/layout.rs`:** mode-independent layout tree with block/inline text
  wrapping, basic box model (margin/padding/border), specified width/height,
  display:none handling, geometry, and revision-based invalidation.
- `LayoutTree::to_text_lines()` provides a first Text Mode consumer. Visual and
  Reader modes are not implemented, but both can now consume the same geometry.
- Tests: block stacking/wrapping, display:none, invalidation, and geometry
  assertions.
- Not done: flexbox/grid, advanced positioning, fragmentation, real text
  measurement, renderer integration, incremental layout.

## Session 48 changes (Phase 3 QuickJS DOM bindings)

- **`src/dom/js_bindings.rs`:** handle-based QuickJS bindings for the Rust DOM.
  Native functions take integer handles; wrappers cache identity per handle;
  Node/Element/Document prototypes and accessors are installed from JavaScript.
- Supported in the spike: createElement/createTextNode/createDocumentFragment,
  appendChild/removeChild/insertBefore/replaceChild/remove, cloneNode, contains,
  textContent get/set, attributes, id/className, nodeType/nodeName, parent/child/
  sibling/children/childNodes getters, querySelector/querySelectorAll,
  getElementById, body/head/documentElement, `instanceof` Node/Element/Document.
- Tests: JS mutations reach the Rust document; wrapper identity survives;
  parsed HTML queries/attributes/text; body identity and child lists; remove and
  fragment insertion.
- Still pending: live-engine switchover, Phase 4 (events, MutationObserver,
  Custom Elements, Shadow DOM on the Rust core), and Phase 7 (Text Mode
  consuming the layout tree).

## Session 49 changes (Rust DOM event system)

- **Event dispatch in the handle-based bindings.** `Event` and `CustomEvent`
  constructors, `addEventListener`/`removeEventListener`/`dispatchEvent`,
  capture/target/bubble phases, `eventPhase`, `stopPropagation`,
  `stopImmediatePropagation`, `preventDefault`, `cancelBubble`, `once`, and
  target/currentTarget.
- Propagation paths are computed by Rust (`__rust_event_path__`) from the Rust
  parent chain, so moved/detached nodes behave correctly. Listener storage is
  keyed by stable node handle.
- Tests: capture/target/bubble ordering and stop/preventDefault/once.
- Still pending: live-engine switchover, MutationObserver, Custom Elements,
  Shadow DOM event retargeting, and Phase 7 text-mode layout consumption.

## Session 50 changes (Rust DOM MutationObserver, Custom Elements, Shadow DOM basics)

- **MutationObserver:** childList/attributes/characterData records, subtree and
  attribute filters, `takeRecords`, `disconnect`, microtask delivery.
- **Custom Elements:** `customElements.define/get/whenDefined/upgrade`,
  constructor/connectedCallback/disconnectedCallback lifecycle for elements
  created through `document.createElement` and for upgraded parsed elements.
- **Shadow DOM basics:** `element.attachShadow({mode})`, `shadowRoot`,
  `getRootNode`, and Rust-owned shadow root nodes. Slots and event retargeting
  are not implemented.
- Tests: childList/attribute records, subtree + takeRecords, open shadow root,
  custom element construction/connection/disconnection.
- Still pending: live-engine switchover, full Shadow DOM/slots, Phase 7 text
  layout consumption, and Phase 8.

## Session 51 changes (Rust-DOM pipeline path)

- **`NOC_RUST_DOM=1` non-interactive pipeline path.** `run_pipeline_inner_ext`
  can now bootstrap the Rust DOM via `install_dom_bindings` instead of the JS
  mock DOM. A minimal runtime shim (`src/dom/rust_runtime_shim.js`) supplies
  `window`, `location`, `URL`/`URLSearchParams`, console, window events, and
  the module/load hooks. Inline scripts run against the Rust bindings, and the
  final text + rendered text come from Rust `text_content` and
  `Stylesheet`/`LayoutTree`.
- **Tests:** Rust-DOM pipeline runs an inline script that mutates the Rust DOM
  and renders through the shared layout engine.
- **Scope:** the path is currently only used when there is no interactive
  driver. The TUI/reader/worker session still uses the JS mock DOM. Fetch,
  modules, and the full browser API surface are not yet complete in Rust mode.

## Session 52 changes (Rust DOM interactive compatibility layer)

- **Interactive session works on the Rust DOM behind `NOC_RUST_DOM=1`.**
  `run_pipeline_inner_ext` now enables the Rust DOM for interactive drivers too.
  The shared `INTERACTIVE_JS` snapshot/command layer runs against the Rust
  bindings without a separate interactive implementation.
- **Binding compatibility additions:** `innerHTML`/`outerHTML` (Rust-side
  fragment parse and serialization), `innerText`, `style`/`setProperty`,
  `classList`, `dataset`, reflected URL/string/boolean attributes, form control
  properties (`value`, `defaultValue`, `checked`, `selected`, `selectedIndex`,
  `options`, `form`, `elements`, `type`, `isContentEditable`), `focus`/`blur`/
  `click`, `matches`/`closest`, `MouseEvent`/`KeyboardEvent`/`FocusEvent`/
  `InputEvent`, inline `on*` handler properties, and legacy `_tag`/`_parent`/
  `_children`/`_text` accessors used by the interactive renderer.
- **Runtime shim:** window events with target/phase, `location`/`history`
  (same-document hash navigation, `pushState`/`replaceState`, `go/back/forward`,
  `hashchange`/`popstate`), `document.readyState`/`URL`/`baseURI`/`location`,
  timers, `performance.now`, local/session storage, and Rust-computed
  `getComputedStyle`/`__computed_style__` backed by the page stylesheet.
- **Rust DOM fix:** element-scoped `querySelectorAll` now returns descendants in
  document order (previously root-level children were visited in reverse).
- **Tests:** all 11 interactive unit tests pass with `NOC_RUST_DOM=1`; a
  permanent unit test drives the Rust-DOM interactive snapshot/command loop.
  Under `NOC_RUST_DOM=1`, 55 of 122 integration tests pass; the remaining
  failures are missing shared runtime/API pieces (fetch, streams, Blob, Intl,
  full observers/TreeWalker, HTML interface constructors, exact mock text
  formatting), so the default engine is still the JS mock.
- **Honest scope:** `NOC_RUST_DOM=1` is not yet a complete browser pipeline.
  Default behavior is unchanged.

## Session 53 changes (Rust-DOM near-parity and shared CSS/layout upgrades)

- **Local test parity under `NOC_RUST_DOM=1`: all 122 integration tests pass**
  (plus 71 lib, 24 bin, 4 worker tests), up from 55/122. The Rust-DOM path now
  loads the browser-runtime APIs it was missing: crypto/WebCrypto,
  structuredClone, AbortController, console/performance, Intl, streams,
  TextEncoder/TextDecoder, Blob/File, fetch/Headers/Request/Response,
  WebSocket, Cache API, IndexedDB, cookies, and Workers.
- **Bindings/DOM:** TreeWalker/NodeIterator/NodeFilter, Range/Selection,
  template.content, live NamedNodeMap attributes (`removeAttributeNode`),
  `relList`, Element/Node interface prototype chain (HTMLDivElement,
  HTMLTextAreaElement, HTMLDocument, ShadowRoot, Text, Comment,
  DocumentFragment, Window, EventTarget), `toggleAttribute`, sizing/animation
  stubs, `append/prepend/before/after/replaceWith/replaceChildren`, more event
  classes, DOMParser and viewport observers, MutationRecord and richer
  childList/attribute/characterData records.
- **CSS:** real selector matching engine (right-to-left combinators, attribute
  operators, `:is/:not/:where/:has`, nth-child/nth-last-child/nth-of-type,
  of-type/empty/root/link/checked/disabled/required), top-level selector-list
  splitting, custom property inheritance with `var()`/fallbacks, UA display
  defaults for hidden/script/style/head/title/link/template.
- **Layout/Text projection:** visibility can be overridden by descendants,
  hidden/script/style/head content is skipped, image alt text uses
  `[image: alt]`/`[image]`, headings/lists/tables produce semantic markers and
  blank separators, list indentation/numbering preserved, and inline text is
  whitespace-collapsed. `run_pipeline_render` output matches the semantic
  snapshot fixtures.
- **Runtime pipeline:** Rust-DOM final innerText now matches the mock contract:
  untouched pages use the original static visible text (including title); after
  mutations it reads visible body text excluding script/style/template content.
  Dynamic inline/external runtime scripts execute, and module/storage globals
  needed by the shared runtime are present.
- **Real-site caveat:** the ignored React TodoMVC real-site test still fails on
  `NOC_RUST_DOM=1` (React's event bundle hits a missing/undefined property and a
  secondary `not a function`); the Svelte run failed with a network reset.
  Therefore the default engine remains the JS mock until real-site parity is
  proven. This is not a default switchover.

## Session 54 changes (Rust DOM default, mock removal, ChatGPT/Claude baselines)

- **Legacy JS mock DOM removed.** `DOM_MOCK_TEMPLATE`, `dom_mock_js`,
  `NodeRecord`/`collect_node_records`/`node_records_to_js`, `NodeKind`,
  `NOC_RUST_DOM`, `NOC_JS_MOCK`, and `set_rust_dom_force` are gone. All
  pipelines/sessions now run on the shared Rust DOM; examples and tests were
  updated to boot Rust DOM directly.
- **Script ordering and runtime loading.** Classic non-deferred scripts run
  first, then classic `defer` and module scripts in document order. Parsed
  scripts are marked started so React Suspense/hydration moves do not re-execute
  them. Runtime classic scripts dispatch `load`/`error`; dynamically appended
  `<link>` resource hints dispatch async `load` so boot/recovery code is not
  left hanging. Dynamically inserted module scripts still take the runtime
  classic path or are ignored (not a full module loader for DOM insertion).
- **QuickJS/Fetch compatibility fixes found by live sites.** Restored
  MessageChannel (macrotask delivery, needed by React scheduler), added standard
  navigator fields, History/Location-style interface globals, CSSOM rule
  interfaces (including `CSSLayerBlockRule`), NodeList `.item`, form
  `elements.namedItem`, `HTMLMediaElement`/`Image` gaps via runtime shims; added
  extra-arg setTimeout/setInterval forwarding, `Response` stream/static helpers,
  broader IDB transaction/key-range/cursor behavior, `URL` setters/object URLs,
  pointer/wheel/clipboard/composition/animation events, and DOM utility APIs.
- **HTTP decoding/navigation.** Reqwest is intentionally built without its
  compression feature; blocking text/script/module/document loads now decode
  `Content-Encoding` gzip/deflate/brotli explicitly (fixes stored-gzip
  `s-cdn.anthropic.com` scripts). Top-level document fetches send browser
  navigation headers (`Accept: text/html`, `Accept-Language`, `Sec-Fetch-*`,
  `Upgrade-Insecure-Requests`), which is required for Claude to serve its real
  login form document instead of the JS shell.
- **Performance/interaction fixes.** QuickJS control-flow regex workaround was
  generalized to modules/runtime scripts; CSS rule matching is precomputed per
  selector and computed styles cached per document revision. Interactive
  control indices are stable across background/streaming DOM mutations, and
  command lookup rejects detached nodes. React TodoMVC, Svelte TodoMVC, ChatGPT
  and Claude baselines now pass on the default engine.
- **Baseline harness:** added ignored `baseline_test.rs` live checks for
  `https://chatgpt.com/` and `https://claude.ai/` (default 45s timeout override
  via `NOC_BASELINE_TIMEOUT_MS`). They verify a non-error load and a usable
  input in the interactive snapshot. They intentionally do not authenticate or
  exercise logged-in chat streaming; Claude/ChatGPT login can still be affected
  by external bot protection.
- **Honest gaps:** Text mode snapshot text/control formatting still lives in
  `INTERACTIVE_JS` over the Rust DOM/CSS rather than consuming `LayoutTree`
  directly; visual/reader modes remain 0%; async `fetch()` streaming bodies do
  not yet decompress compressed responses in Rust; Shadow DOM slots/retargeting
  and full CSS flex/grid/positioning remain partial/planned.
- **Verification (this session):**
  `cargo test --offline -j 1` — 71 lib + 24 bin + 122 integration + 4 worker
  passed; `cargo clippy --offline -j 1 --all-targets -- -D warnings` clean;
  ignored `real_site_test` React + Svelte TodoMVC passed; ignored
  `baseline_test` ChatGPT + Claude passed.

## Subsystem A - Networking

Implemented:

- HTTP/HTTPS via `reqwest` with rustls; shared blocking/async clients.
- Redirect handling in JS for fetch (manual per-hop CORS/credential checks);
  blocking document/script/module requests use reqwest's bounded redirect policy.
- Request/response headers; `Request`/`Response`/`Headers` shims.
- RFC 6265 cookie store with HttpOnly/Secure/Path/Domain/expiry; SameSite
  Strict/Lax suppression for cross-origin subresources.
- CORS preflight/response validation; credentialed fetch rules.
- `AbortController`/`AbortSignal` cancellation of native requests.
- Streaming response bodies via native streams.
- Concurrency (`NOC_FETCH_MAX_CONCURRENT`, 64) and redirect
  (`NOC_MAX_REDIRECTS`, 10) limits.
- WebSocket ws/wss text/binary, ping/pong, close/error.

Partial / missing:

- No HTTP cache/store (only a session-local module/script source cache).
- No download manager; no content-disposition handling.
- SameSite is cross-site-approximate, not a full site-for-cookies model.
- CORS redirect handling is implemented in the JS fetch path; document
  navigation has no CORS semantics (correct) but intermediate credential
  stripping is delegated to reqwest.
- No request timeout setting beyond client defaults.
- DNS/pool behavior is not configurable.

Relevant symbols: `shared_blocking_client`, `NocCookieStore`,
`__native_fetch__`, `fetch`, `prefetch_module_graph`, `module_cache_*`,
`HttpModuleLoader`, `__native_ws_connect__`.

Tests: `test_fetch_cors_abort_scheme_and_redirects`,
`test_fetch_cookie_jar_persists_set_cookie`,
`test_cookie_model_matches_browser_visibility_rules`,
`test_document_cookie_write_reaches_fetch_cookie_jar`,
`test_websocket_connect_message_and_close`,
`test_module_prefetch_fetches_static_imports_in_parallel`,
`test_module_source_cache_survives_navigation`.

## Subsystem B — HTML parsing and document construction

Implemented:

- html5ever parse into `RcDom`; static text/style collection.
- Node records hydrated into the JS DOM with parent/child links.
- Runtime `innerHTML` fragment parser (tags, attrs, comments, entities,
  templates, void elements, raw-text elements).
- `cloneNode`/`importNode`, template content cloning.
- Fragment append/insert semantics.

Partial / missing:

- The JS DOM is the live authority; Rust cannot inspect or lay out the final
  tree without executing JS/render snapshots.
- Namespace handling is minimal (SVG element class exists, no full namespace
  behavior).
- Full HTML fragment parsing context nuances are approximated.

Relevant symbols: `run_pipeline_inner_ext`, `collect_node_records`,
`__parse_html_fragment__`, `__clone_node__`, `__make_element__`.

Tests: parser/integration suites including templates, fragments, mutation and
malformed HTML cases.

## Subsystem C — JavaScript runtime

Implemented:

- QuickJS via rquickjs; classic scripts, ES modules, recursive loader,
  dynamic import, top-level await handling.
- Event loop with timers, microtasks, fetch, streams, WebSocket.
- Script interruption and load/snapshot budgets.
- Promise rejection logging; teardown clears timers/fetches/streams/websockets.
- Parallel static module prefetch and a process-local source cache.

Partial / missing:

- `Worker`/`SharedWorker` not implemented.
- Bytecode caching: rquickjs 0.15 exposes `Module::write` only for **evaluated**
  modules; QuickJS rejects writing evaluated modules ("unsupported object
  class"). A pre-eval bytecode API is not exposed. Source caching is implemented;
  bytecode caching is blocked upstream.
- `requestIdleCallback`, some observer/API fidelity is approximate.
- Event-loop fairness/backpressure is coarse.

Tests: module graph, TLA, timer/fetch ordering, teardown, custom elements,
WebSocket, source cache and prefetch tests.

## Subsystem D — DOM

Implemented:

- Data-only node allocation with methods/getters on `Node.prototype`,
  `Element.prototype`, `HTMLElement.prototype` (perf refactor in session 40).
- Node/Element/Text/Comment/DocumentFragment/Document, attributes/classList/
  dataset/style, clone/import, templates.
- Capture/bubble dispatch (single listener list, see gaps), composedPath,
  MutationObserver, TreeWalker/NodeIterator, Range/Selection subset.
- Custom elements lifecycle and basic Shadow DOM/slots.
- Reflected `hidden`/`isContentEditable`, `HTMLMediaElement`.

Partial / missing:

- Event phases are approximated; capture listeners are not separately ordered.
- Full Shadow DOM slot eventing, closed-root traversal policy, shadow-aware
  style/selectors, constructable stylesheets.
- `compareDocumentPosition`, `normalize`, full `outerHTML`, `insertAdjacentHTML`
  completeness, Attr/NamedNodeMap fidelity need audit.
- `HTMLCollection` live semantics are limited.

Relevant symbols: `__make_element_full__` (prototype template),
`__make_element__` (data-only instances), `__dispatch_event__`, `__pseudo_matches__`,
`customElements`, `__clone_node__`.

Tests: DOM mutation, events, custom elements, Shadow DOM basics, selector depth.

## Subsystem E — CSS

Implemented:

- Inline/style element/external stylesheet collection.
- Display/visibility/custom properties.
- Type/class/id/universal/attribute selectors, descendant/child/adjacent/general
  sibling combinators, `:not/:is/:where`, structural pseudos, of-type,
  nth-last variants.
- Specificity/order sorting and a rightmost-selector rule index.
- `getComputedStyle` subset; body text rendering consumes it.

Missing:

- Box model/layout properties, margins, padding, borders, width/height,
  positioning, flexbox/grid.
- Inheritance and `!important`/origin cascade are incomplete.
- Media queries, pseudo-elements, dynamic `:hover`/`:focus`, `:has`.
- No CSSOM beyond a minimal surface.

Tests: `test_css_specificity_combinators_nth_and_custom_properties`,
`test_css_selector_depth_is_and_not_and_siblings`, live class/style re-render.

## Subsystem F - Shared layout engine

Status: **Partial (55%)**.

`src/dom/layout.rs` builds a mode-independent Rust `LayoutTree` from the shared
Rust DOM and CSS stylesheet: block/inline flow, basic box model/geometry,
visibility/hidden skipping, revision-based invalidation, and semantic text
projection (headings/lists/tables/image alt/blank separators). `run_pipeline`
and `layout_document` consume it. Text Mode's interactive snapshot still uses
JS formatting (`INTERACTIVE_JS`) to attach stable control numbers and element
metadata; migrating that snapshot to consume `LayoutTree` directly is the next
step before visual/reader projections. Flexbox, Grid, positioning,
fragmentation, painting, and pixel rendering are not implemented.

## Subsystem G — Browser state

Implemented: URL/navigation, same-document hash/history, pushState/replaceState/
back/forward, cookies, origin-scoped localStorage with quotas, sessionStorage,
worker lifecycle, page teardown.

Missing: disk profile, cookie/storage persistence across restarts, Cache API,
IndexedDB, service workers, bfcache, multi-page/tab model, idle eviction.

## Subsystem H — Security

Implemented: process-per-page, length-prefixed IPC/handshake/frame caps,
scrubbed env, Windows Job Object (memory/process/UI restrictions), Linux
rlimits/seccomp/no_new_privs, navigation schemes, origin/private-network
allowlists, CORS/credentials, cookie isolation.

Missing: Windows AppContainer/restricted token, Linux namespaces/Landlock,
full filesystem policy, download restrictions, permission prompts, OS
certificate store. See `docs/adr/0001-page-isolation.md`.

## Subsystem I — Resource management and performance

Implemented: JS heap cap, interactive/load/snapshot budgets, module counts/bytes/
depth, request concurrency/redirect limits, worker kill and cleanup, source
cache, CSS rule index, optimized dev/test builds.

Measured (dev `opt-level=2`, local Windows machine):

| Measurement | Before | After |
|---|---:|---:|
| google.com synchronous scripts | ~2.1 s (post-CSS-index, -O0) | ~0.86 s |
| google.com load event | ~4.2 s | ~1.1 s |
| chatgpt.com inline module eval | ~9.1 s | ~3.9 s with prefetch |
| chatgpt.com initial settle | ~11.8 s | ~10.6–13 s (network-dependent) |

The earlier 20 s ChatGPT figure was mostly unoptimized QuickJS. Prefetching
31 modules takes ~6 s on the current network; it removes fetch time from module
evaluation but total wall time remains bandwidth-bound. Source caching makes
re-navigation avoid refetching unchanged module URLs.

Missing: reproducible benchmark harness, startup/idle/CPU measurements, cache
eviction/size policy, idle worker eviction, image/media lifecycle, downloads.

## Presentation modes

- **Text mode:** implemented and tested; consumes the shared Rust DOM/CSS and
  interactive snapshot metadata, and live ChatGPT/Claude unauthenticated pages
  render usable inputs (ignored baselines). Its line text/control markers are
  still produced by JS snapshot formatting rather than directly by `LayoutTree`.
- **Visual mode:** not implemented. No graphical dependency chosen yet.
- **Reader mode:** not implemented.

Mode switching does not create a new session today because there are no other
modes yet; the TUI retains the worker/session across Back/reload within one
page.

## Test and build status

Last executed in this session:

```text
cargo test --offline -j 1
  71 lib + 24 noc bin + 122 integration + 4 worker passed
cargo clippy --offline -j 1 --all-targets -- -D warnings
  clean
cargo test --offline -j 1 --test real_site_test -- --ignored --test-threads=1
  2 passed (React + Svelte TodoMVC)
NOC_BASELINE_TIMEOUT_MS=20000 cargo test --offline -j 1 --test baseline_test -- --ignored --test-threads=1
  2 passed (ChatGPT + Claude unauthenticated input/snapshot baselines)
```

Network-dependent tests are ignored by default and must be run explicitly.
Cross-platform Linux sandbox code was not compiled/tested in this Windows
environment; the CI workflow is the intended Linux check.

## Architectural risks

1. **Text snapshot still has a JS formatting layer.** It runs over the Rust
   DOM/CSS, but `LayoutTree` is not yet the sole source of Text Mode lines and
   control markers; visual/reader projections need that convergence.
2. **Large engine files.** The legacy mock removal shrank `src/lib.rs` by
   thousands of lines, but the pipeline/runtime bridge and runtime shims remain
   large and hard to review.
3. **CSS/layout coverage is partial.** Display/visibility/basic block-inline
   layout work; flexbox/grid/positioning/painting are missing.
4. **Compression asymmetry.** Blocking document/script/module loads decode
   gzip/deflate/brotli; async `fetch()` stream bodies do not yet decode
   compressed responses.
5. **Bytecode caching blocked by rquickjs API.** Source caching is the current
   mitigation.
6. **No AppContainer/namespaces/Landlock.** Process boundary is strong crash
   containment, not a complete sandbox.
7. **No visual/reader mode.** The three-mode architecture is a target, not a
   current capability.

## Recommended next milestones

1. **Finish Text Mode migration to `LayoutTree`.** Have the interactive
   snapshot consume Rust layout output (with control markers/geometry) instead
   of JS line formatting; preserve command indices and streaming updates.
2. **Async fetch decompression and remaining browser compatibility gaps.**
   Decode compressed streaming bodies, extend Shadow DOM slots/live collections
   and CSSOM/DOM IDL coverage as live-site tests require.
3. **Visual renderer foundation** after layout; choose a minimal GUI stack and
   document the dependency/ADR.
4. **Reader extraction** over the shared document/session.
5. **Security confinement** next layer (AppContainer/Landlock) and reproducible
   cross-platform sandbox tests.
6. **Benchmark harness** for startup/idle/load/CPU/teardown across modes.
