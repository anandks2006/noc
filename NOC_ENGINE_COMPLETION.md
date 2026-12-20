# NOC Engine Completion Report

Last updated: 2026-12-20 (session 74)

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
session always runs on that document. Text-mode lines and control markers are
now produced by Rust `src/dom/text.rs` over the shared DOM/CSS, with stable
control indices owned by `Document`; JavaScript only registers controls and
returns element metadata. Visual mode is a terminal-cell projection of the
shared `LayoutTree` (not a graphical/Servo renderer). Reader mode is
deterministic article extraction over the shared Rust DOM/CSS. Text, Visual,
and Reader are projections of one page-worker session, switched without
reloading the page.

## Completion summary

| Subsystem | Estimate | Status | Notes |
|---|---:|---|---|
| Networking | 85% | Partial | HTTP(S), redirects, CORS, cookies, SameSite approximation, abort, WebSocket, on-disk HTTP cache with validators, browser-style document navigation headers, gzip/deflate/brotli decoding for blocking loads and async `fetch()` streams, attachment download saving, `a[download]` clicks (command-scoped bridge, 16 MiB cap), a `noc-downloads:` index page, and typed-path multipart file uploads (`NOC_UPLOAD_DIR`, 4 MiB cap, command-scoped bridge). Streaming chunks use an incremental UTF-8 decoder so split code points survive. No OS file dialog or download-progress manager. |
| HTML parsing / document construction | 74% | Partial | html5ever conversion into the Rust DOM, runtime `innerHTML` fragments (including ShadowRoot/DocumentFragment), clone/import, templates, runtime script execution. The Rust document is authoritative after bootstrap. |
| JavaScript runtime | 75% | Partial | QuickJS, classic/module/dynamic scripts, TLA, promises, timers, interruption, initial-load timer budget, dedicated classic Workers. No SharedWorker/module workers; bytecode cache blocked by rquickjs API. |
| DOM | 91% | Partial | Data-only Rust-backed nodes + prototype methods, reflected URL/string attributes, DOMParser + `implementation.createHTMLDocument`/handle-aware subdocuments, iframe `contentDocument`/`contentWindow`/`srcdoc`/`sandbox` + `document.open/write/close`, static same/cross-origin/dynamic frame inlining plus dedicated per-frame QuickJS realms with isolated globals, postMessage bridge and cross-origin `contentDocument` blocking (ADR 0003), Intersection/ResizeObserver, full capture/target/bubble event phases, target-first composedPath with closed-shadow filtering, custom elements, Shadow DOM slots/assignedNodes/assignedElements/getRootNode(composed)/slotchange scheduling, event retargeting, strict shadow CSS scoping with `<style>`/adopted stylesheets, `CSSStyleSheet`/`replaceSync`/`insertRule`/`deleteRule`, `:host`/`::part` matching, form validation/FormData/DataTransfer/FileReader/input.files, live form-control state synced to Rust, and WebGL/OffscreenCanvas/AudioContext compatibility stubs (no real GPU/audio backend). Some IDL attributes and live-collection semantics remain; frames are realm-isolated but share the worker process and only snapshot DOM changes back. |
| Rust DOM core | 93% | Partial | Sole live DOM engine (mock removed): arena/generational ids, tree ops, attributes, text, clone/import/adopt, revision, limits, html5ever conversion, handle-based bindings (events, MutationObserver, custom elements, slots/shadow, HTML interfaces, TreeWalker/NodeIterator, Range/Selection, attributes/relList, template content, HTML parsing, form controls, link resource load events), live form property state, adopted stylesheet state, stable interactive control registry, and compatibility APIs used by React/Claude/ChatGPT. Some IDL/live-collection and full shadow CSS details remain. |
| Rust CSS style engine (new) | 65% | Partial | Parser, selector engine (combinators, attribute operators, `:is/:not/:where/:has`, nth-child variants, of-type, empty/root, basic `:host`/`::part`), cascade/specificity, inheritance, custom properties with `var()` resolution, inline styles, media queries, UA defaults for hidden/script/style/head, basic color/background/font-weight/text-align/text-decoration exposure to layout, scoped shadow-root style computation (shadow styles + adopted styles only, host inheritance), and constructable stylesheets. No full property set or full CSS Grid semantics. |
| CSS | 65% | Partial | Rust CSS engine drives `LayoutTree` and projections (display flex/inline-flex with justify-content/align-items, grid/inline-grid with px/`fr`/auto/`minmax`/`repeat`/auto-fill/auto-fit/grid-template-areas/grid-column/grid-row spans/dense flow, column/row gaps, position relative/absolute/fixed with offsets, `@import`, per-declaration `!important`, `@supports`/`@layer`, expanded nested/comma/list media queries + orientation/aspect/resolution/prefers-color-scheme/reduced-motion/hover/pointer, `:hover`/`:focus`/`:focus-within`/`:active`, percentage lengths, `box-sizing: border-box`, and `::before`/`::after` `content` strings/`attr()` rendered in text/layout); a JS `getComputedStyle` subset remains for page compatibility. Full box-model/paint fidelity and pseudo-element layout boxes remain incomplete. |
| Shared layout engine | 80% | Partial | Rust layout tree with block/inline flow, flex row/column (+reverse/gap/justify/align), grid tracks (px/`fr`/auto/`minmax`/`repeat`/auto-fill/auto-fit) with areas/row+column spans/dense flow/gaps, relative/absolute/fixed offsets, visibility and hidden handling, box model/geometry, invalidation, semantic text projection with control placeholders/markers, live form values, shadow/slot flattened children, terminal-cell Visual painting, and Rust Reader extraction over the shared Rust DOM/CSS. No full positioning/fragmentation or pixel painting. |
| E-ink export helper | 45% | Partial | `src/eink.rs` provides deterministic word wrap and `render_eink_article` plain-text export for device adapters; TUI `--eink`/`e` profile renders 72 columns. No physical hardware transport/protocol. |
| Browser state | 88% | Partial | Navigation/hash/history, cookies, storage quotas, profile persistence for cookies/`localStorage`, HTTP cache, IndexedDB object stores with indexes/cursors/range queries/unique/autoIncrement basics, transaction snapshot/abort rollback and upgrade rollback, Cache API with method/Vary-aware matching and ignore* options, dedicated classic Workers, per-page live QuickJS context cache with suspended bfcache pages (multiple live contexts retained; back resumes state without refetch), and a Service Worker subset with registration, awaited install/activate lifecycle, worker-thread Cache Storage, same-origin GET `respondWith` interception, navigationPreload state, sync registration/events, basic clients/controller/postMessage, and optional profile persistence of registrations/caches. No explicit multi-tab UI; full W3C SW edge semantics remain approximate. |
| Security | 74% | Partial | Worker process, Job Object/rlimits/seccomp, scrubbed env, native ad/tracker blocking (`NOC_ADBLOCK`/`NOC_BLOCKLIST_FILE`), shared Rust URL/origin/private-network policy enforced on documents, scripts/modules/stylesheets, CSS imports, worker fetches, WebSockets, and redirect hops, OS trust-store loading via rustls-native-certs plus webpki roots, Linux Landlock write-restriction (profile/temp paths, Landlock ABI v1+), and opt-in Windows AppContainer page-worker launcher (`NOC_APPCONTAINER=1`) with network capabilities and inherited IPC handles. Linux namespaces, default-on AppContainer/ACL policy, and full filesystem-read confinement remain incomplete. |
| Resource management | 46% | Partial | Heap/time/module/request limits, worker kill, source cache, visual projection row cap, project/session limits. No cache eviction policy, idle worker eviction, downloads, media. |
| Text mode | 94% | Implemented subset | Wrapping, controls, forms with constraint validation, submitter overrides and typed-path file uploads (now with a terminal directory picker), `FormData`/FileReader/multipart fetch, pseudo-element content rendering, srcdoc/cross-origin/dynamic iframe content with isolated frame realms, `a[download]` + `noc-downloads:` index/confirmation pages, search, yank, history, mouse, Ctrl+C teardown, and in-place switching to Visual/Reader over the same page worker; Rust `text.rs` produces Text lines/control markers from the shared DOM/CSS/registry; JS only scans controls and supplies metadata. Live unauthenticated ChatGPT homepage passed the latest baseline; Claude login shell timed out in the latest live retest (also reproducible on the previous commit, so treated as external site/network variability); broad authenticated/site coverage remains incomplete. |
| Visual mode | 32% | Partial | `noc visual <url>` and `v`: terminal-cell projection of the shared Rust `LayoutTree` (wide-cell-aware text, foreground/background palettes, modifiers, borders, control boxes/markers, scrolling, resize re-projection, click-marker -> shared control activation). Not a graphical/Servo or pixel renderer; no images, CSS Grid, or complex paint. |
| Reader mode | 45% | Partial | `noc reader <url>` and `r`: deterministic Rust DOM/CSS extraction with positive/negative class/id hints, skipping sidebar/comment/ad chrome, title/byline, headings, paragraphs, lists, quotes, pre, tables, image alt; TUI search and an e-ink profile (`--eink`/`e`, 72-column monochrome-friendly wrap, `READER EINK` status). Not full Readability and no hardware e-ink transport. |

These percentages are not additive and are not a release score. The engine is a
credible terminal-first prototype with shared text/visual/reader projections,
not a v1 graphical browser yet.

## Session 74 changes (nested frame realms, file picker, Cache Vary/method, CSS box sizing)

- Added `docs/adr/0003-iframe-realms.md`. Frame scripts execute in a dedicated
  QuickJS runtime/context with a separate Rust DOM, isolated `parent`/`top`
  proxies (postMessage only), and cross-origin `contentDocument` blocking.
  Snapshot handoff renders frame DOM mutations in the shared projections.
- TUI file inputs open a bounded terminal directory picker rooted at
  `NOC_UPLOAD_DIR`; `d` opens the `noc-downloads:` index.
- Page and worker `Cache` now use method+URL keys, `Vary` matching, ignore*
  options, and reject non-GET `put`; keys expose Request-like method/url.
- CSS percentage lengths and `box-sizing: border-box` are honored by layout.
- **Verification:** 124 lib + 28 bin + 137 integration + 7 worker passed on
  Windows; clippy/fmt clean; TodoMVC passed; the latest live Claude baseline
  timed out while ChatGPT passed, so the baseline suite remains network/site
  sensitive.
- **Still open:** process-per-frame/OS isolation, async frame timers/network,
  native OS file dialogs, download progress UI, full CSS paint/box model, full
  service-worker W3C semantics, GUI compositor, physical e-ink, default-on
  AppContainer/namespaces, and authenticated SPA breadth.

## Session 73 changes (cross-origin/dynamic iframes, a[download], downloads index)

- **Iframes:** static inlining now covers cross-origin `src` navigations and
  dynamic `iframe.src` assignments/JS-created frames through a policy-checked
  native bridge. Added `HTMLAnchorElement.download` and `iframe.sandbox`
  token-list reflection. Frame scripts/styles remain stripped (single realm).
- **Downloads:** `a[download]` clicks save through a command-scoped native
  bridge (attribute/Content-Disposition/URL filename, 16 MiB cap) instead of
  navigating; `noc-downloads:` renders a local index of saved files, allowed by
  navigation policy and the JS shim.
- **Verification:** 123 lib + 27 bin + 134 integration + 7 worker passed on
  Windows; clippy/fmt clean; ignored TodoMVC and ChatGPT/Claude baselines pass.
- **Deliberately open:** nested iframe JS realms/cross-origin isolation, OS file
  dialogs, GUI/Servo compositor, physical e-ink transport, real GPU/audio
  backends, default-on AppContainer/Linux namespaces, full CSS paint/box model,
  full service-worker W3C edge semantics, and broad authenticated SPA coverage.
  These are architectural/external work requiring ADRs or hardware, not
  incremental compatibility misses.

## Session 72 changes (iframe scripting surface, Blob/FileReader, typed-path uploads)

- **Iframes:** `contentDocument` returns a cached Document wrapper over the
  shared frame subtree; handle-aware `body`/`head`/`documentElement`/
  `querySelector`/`getElementById` work inside the frame. `contentWindow`
  exposes `document`, `frameElement`, a basic `location`, and `postMessage`.
  `srcdoc` property/`setAttribute` and `document.open()/write()/close()` replace
  frame content with parsed shared-DOM nodes (active script/style/link nodes
  stripped). No nested JS realm or cross-origin frame support.
- **Blob/File APIs:** `FileReader` with events/abort and text/ArrayBuffer/
  DataURL/binary reads, `DOMException`, `btoa`/`atob`, `Blob.slice` and
  `Blob.stream`.
- **File uploads:** file inputs now appear as Text/Visual controls; a typed
  path is read only during a user command via a command-scoped native bridge
  constrained to `NOC_UPLOAD_DIR` (canonicalized contains check, 4 MiB cap),
  populates `input.files`, and multipart submission sends filename, content
  type, and base64 bytes. No OS file dialog.
- **Verification:** 122 lib + 27 bin + 133 integration + 7 worker passed on
  Windows; clippy/fmt clean; ignored TodoMVC and ChatGPT/Claude baselines pass.

## Session 71 changes (CSS modern blocks/media/pseudo, static iframes, downloads, WebGL/Audio stubs)

- **CSS cascade/media:** per-declaration `!important` (no longer rule-wide);
  `@supports` and `@layer` blocks evaluated/flattened; nested `@media`
  intersections; comma-separated media query lists; orientation/aspect-ratio/
  resolution/prefers-color-scheme/reduced-motion/hover/pointer features with
  `NOC_MEDIA_*` environment overrides.
- **Pseudo-elements:** `::before`/`::after` style computation with inherited
  properties; `content` quoted strings/escapes/`attr(...)`/quotes plus
  private-use icon filtering; rendered in Rust Text and Layout projections.
- **Iframes:** `srcdoc` and same-origin `src` frame bodies are static-inlined
  into the shared DOM for projections (scripts/styles/link/base/meta/title
  stripped; 8 frames/2 MiB each/4 MiB total caps). Embedded scripts never run
  in the parent context.
- **Downloads:** `Content-Disposition: attachment` on successful navigation
  saves decoded bytes to `NOC_DOWNLOADS_DIR` or profile `downloads/` (fallback
  temp), sanitizes filenames, handles `filename*` percent encoding and name
  collisions, and renders a confirmation page.
- **Compatibility stubs:** WebGL/WebGL2 no-op context (common constants,
  object creation, parameter/lifecycle methods), OffscreenCanvas,
  CanvasRenderingContext2D constructors, and AudioContext nodes/params/analyser
  helpers. No real GPU/raster/audio rendering.
- **Verification:** 120 lib + 27 bin + 132 integration + 7 worker passed on
  Windows; clippy/fmt clean; ignored TodoMVC and ChatGPT/Claude baselines pass.

## Session 70 changes (native policy everywhere, OS trust store, forms/FormData)

- **Native network policy:** `src/security.rs` centralizes
  `NOC_ALLOWED_ORIGINS` / `NOC_BLOCK_PRIVATE_NETWORK`; enforced in
  `http_get_text_cached` (scripts/modules/stylesheets/CSS imports/worker
  loads), document fetches, async fetch spawn, worker fetches, WebSocket
  connects, and every HTTP redirect hop via a custom reqwest redirect policy
  that also re-checks tracker blocking. Parent navigation policy delegates to
  the shared module.
- **OS certificate store:** reqwest and tokio-tungstenite enable
  `rustls-tls-native-roots` in addition to bundled webpki roots; no OpenSSL.
  Direct `rustls-native-certs` audit unit test verifies trust anchors load on
  Windows; Linux CI exercises the same loader with system CAs.
- **Subdocuments:** `document.implementation.createHTMLDocument`/
  `createDocument` and handle-aware `DOMParser` document `body`/`head`/
  `documentElement`/`getElementById`.
- **Forms:** constraint validation API (`validity`, `willValidate`,
  `validationMessage`, `setCustomValidity`, `checkValidity`, `reportValidity`,
  form-level checks, invalid events), submitter overrides
  (`formaction`/`formmethod`/`formenctype`/`formnovalidate`), image-submit
  coordinates, external `form=` controls, disabled-fieldset exclusion, and
  default submitter on Enter.
- **FormData/File basics:** `FormData` constructor/methods/iterators,
  multipart fetch body encoding with boundaries/filenames, minimal
  `DataTransfer`, and `input.files` FileList surface.
- **Promise rejections:** unhandled rejections now dispatch cancelable
  `PromiseRejectionEvent('unhandledrejection')` on `window` with fallback log.
- **Verification:** 112 lib + 27 bin + 130 integration + 7 worker passed on
  Windows; clippy/fmt clean.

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

## Session 55 changes (shared Text/Visual/Reader projections, streaming decompression)

- **Shared projection protocol.** `interactive.rs` adds `ViewMode`
  (`Text`/`Visual`/`Reader`), `Command::SetView { mode, width, height }`, and
  `UiEvent::Visual`/`UiEvent::Reader` events (IPC protocol version 3).
  `SessionDriver` binds the live Rust `Document` and collected stylesheet after
  `bind_page`, keeps them across commands, and re-publishes the active projection
  after snapshot updates and background mutations. Switching views does not
  navigate or recreate the page worker.
- **Rust Reader extraction (`src/dom/reader.rs`).** Deterministic article
  selection over the shared Rust DOM/CSS: scores container candidates by text,
  paragraphs, commas, headings and link ratio, boosts `article`/`main`/`section`,
  skips nav/header/footer/aside/forms/scripts/hidden nodes, and emits
  title/byline plus headings, paragraphs, lists, quotes, preformatted text,
  tables, and image placeholders.
- **Rust Visual projection (`src/dom/projection.rs`).** Projects the shared
  `LayoutTree` into a bounded terminal cell grid (`VisualProjection`) with
  foreground/background palettes, bold/underline/italic/dim modifiers, filled
  backgrounds, simple borders, text alignment, and control boxes/placeholders.
  This is explicitly a terminal-cell projection, not a graphical/Servo/pixel
  renderer; `VISUAL_MAX_WIDTH=240` and `VISUAL_MAX_ROWS=3000` bound payload size.
- **Live form-control state in Rust.** `Document` now records live
  `value`/`checked` properties separately from attributes. The JS bindings sync
  input/textarea/select/checkbox/radio setters into Rust, and `LayoutTree` and
  `VisualProjection` read those live values so edits made through commands or
  app JavaScript appear in Visual mode while preserving DOM property semantics.
- **Shared LayoutTree form placeholders.** Semantic text projection now includes
  `[value]`, `[ ]`/`[x]`, `[selected]`, and textarea placeholders for controls
  that were previously dropped from inline layout.
- **TUI and CLI integration (`src/bin/noc.rs`).** `noc text|visual|reader <url>`
  launches the same worker and starts in that view. In the TUI, `t`/`v`/`r`
  switch between Text, Visual and Reader projections without reloading; Text
  state and controls are preserved, Visual paints projected cells with terminal
  colors/modifiers and re-projects on resize, Reader renders clean article lines
  with `/` search and `n`/`N` jumps. Back/history, yank, scrolling and quit work
  across views; status/legend reflect the active projection.
- **Async fetch streaming decompression.** Streaming `fetch()` bodies now decode
  `Content-Encoding`: gzip and brotli decode incrementally through shared-sink
  writers, while deflate and multi-coding headers buffer to EOF and reuse the
  blocking decoder. Uncompressed streams keep exact chunk boundaries.
- **Tests added.** Projection/reader unit tests; JS live-value sync assertion;
  TUI view-switch/render test; worker end-to-end test proving Reader → edit →
  Visual → Text switches share one live session and make exactly one HTTP
  request; integration test covering gzip, deflate and brotli streamed fetch
  decoding.
- **Honest gaps.** Text mode still formats its control-marked snapshot in
  `INTERACTIVE_JS` over the Rust DOM/CSS instead of consuming `LayoutTree`
  directly. Visual mode is terminal-cell-only (no Servo/GUI dependency, images,
  flex/grid/positioning or real pixel layout). Reader extraction is heuristic,
  not a full Readability clone, and has no dedicated e-ink device integration.
  Shadow DOM slots/retargeting, CSS flex/grid/positioning, and full sandboxing
  remain planned/partial.

## Session 56 changes (Rust text projection, slots/retargeting, flex/positioning, e-ink)

- **Text projection moved to Rust.** `src/dom/text.rs` walks the shared Rust
  DOM/CSS and emits semantic lines, headings, lists, tables, image alt text,
  link/control markers, and a control-index -> line map. `Document` now owns
  the stable interactive control registry (`register_interactive`,
  `interactive_index/label/kind`); JS bindings expose `__rust_ix_register__`;
  `__ix_add__` stores wrappers at the Rust-assigned index. `__interactive_render__`
  now only scans controls/metadata (no text formatting), and `snapshot_with_page`
  merges Rust lines into metadata. This closes the previous JS line-formatting
  gap while preserving stable indices across DOM mutations.
- **Shadow DOM slots and retargeting.** `Document` tracks host -> shadow-root,
  computes slot assignment (`assigned_slot`, `assigned_nodes_for_slot`),
  flattened children (shadow roots replace light children; slots render assigned
  nodes or fallback), composed parents/roots, and event target retargeting.
  JS adds `slot`/`assignedSlot`/`assignedNodes`/`assignedElements`,
  `getRootNode({composed})`, ShadowRoot/DocumentFragment `innerHTML`, and
  `composedPath()` (target-first, fixing Svelte 5 delegated events). Event
  dispatch retargets `event.target` per currentTarget and stops non-composed
  paths at shadow boundaries. Layout/Text projections consume flattened shadow
  children.
- **Layout: Flex and positioning subset.** `LayoutTree` now supports
  `display:flex/inline-flex`, `flex-direction` row/column (+reverse),
  `gap`/`column-gap`/`row-gap`, intrinsic flex item widths, and
  `position: relative/sticky/absolute/fixed` with left/top/right/bottom
  offsets. Absolute boxes leave flow; relative boxes keep their flow slot.
  Tests assert geometry for flex rows/columns and positioning.
- **Visual improvements.** `VisualCell` uses spaces for blank cells and tracks
  terminal width for wide CJK/emoji cells (with continuation cells skipped by
  row text and TUI spans). Layout control placeholders now include stable `[n]`
  markers; clicking a control marker in Visual mode maps back to the shared
  Text control (click/toggle/select or switch to Text input mode).
- **Streaming UTF-8 and incremental deflate.** Async fetch responses use an
  incremental `Utf8StreamDecoder` so multi-byte characters split across chunks
  survive. `HttpStreamDecoder` now decodes zlib and raw deflate incrementally
  (header probe selects the decoder) in addition to gzip/brotli; multi-coding
  headers still buffer to EOF.
- **Reader quality and e-ink profile.** Reader scoring adds positive/negative
  class/id hints and prunes sidebar/comment/ad chrome from stats and output.
  TUI adds `--eink` and `e` toggle in Reader mode: a 72-column plain-text
  profile with `READER EINK` status.
- **Tests added/updated.** Rust text projection (semantics/controls/live
  values), shadow slots/retargeting/composedPath, flex/position geometry,
  wide-cell visual cells, Visual marker click mapping, Reader hint scoring,
  e-ink wrap/toggle, streaming raw deflate and split UTF-8; existing interactive
  tests now run through the Rust text projection. The temporary `svelte` issue
  was traced to `composedPath()` ordering and fixed.
- **Verification (this session):**
  `cargo test --offline -j 1` — 84 lib + 27 bin + 124 integration + 5 worker
  passed; clippy and `cargo fmt --all -- --check` clean; ignored React/Svelte
  TodoMVC and ChatGPT/Claude baselines pass.
- **Not done in this session (honest).** Full IndexedDB index/cursor/schema
  semantics, service workers, and bfcache/multi-tab state remain unimplemented;
  Windows AppContainer and Linux Landlock/namespaces sandboxing remain
  unimplemented; Visual mode is still terminal-cell only (no Servo/pixel
  renderer, images, or CSS Grid); closed-shadow `composedPath()` filtering and
  full shadow-aware CSS selectors are approximate; Reader/e-ink has no hardware
  device transport.

## Session 57 changes (IDB indexes/cursors, CSS Grid subset, closed-shadow CSS/path)

- **IndexedDB indexes and cursor queries.** The JS shim now implements
  `createIndex`/`deleteIndex`/`index`/`indexNames`, `IDBIndex` (`get`,
  `getKey`, `getAll`, `getAllKeys`, `count`, `openCursor`, `openKeyCursor`),
  dotted/array key paths, unique filtering, index range/key queries, and
  `nextunique`/`prevunique` object-store cursors. Cursor snapshots are computed
  inside the queued timer step so requests created after `put()` see the
  committed records in order. Object-store `getAll`/`count` now accept keys/ranges.
  Tested with an index cursor/range/unique round-trip.
- **CSS Grid subset.** `LayoutTree` supports `display:grid/inline-grid`,
  `grid-template-columns` with px/`fr`/auto tracks, `gap`/`column-gap`/`row-gap`,
  and row-major auto placement; tests assert track widths and row/column positions.
- **Closed-shadow composedPath and shadow style traversal.** `Event.composedPath`
  filters nodes inside a closed shadow root when observed from outside it while
  preserving them for listeners inside. `compute_styles` now computes rules for
  shadow-root trees with the host as inheritance parent; Text/Layout already
  consume flattened shadow/slot children. Added tests for closed-shadow path
  filtering and shadow/slot text + style projection.
- **Verification (this session):**
  `cargo test --offline -j 1` — 87 lib + 27 bin + 125 integration + 5 worker
  passed; clippy and `cargo fmt --all -- --check` clean; ignored React/Svelte
  TodoMVC and ChatGPT/Claude baselines pass.
- **Still open (honest).** Service workers, bfcache/multi-tab session state,
  AppContainer/Landlock confinement, graphical Servo/pixel Visual mode, advanced
  CSS Grid (areas/spans/repeat/minmax), full IDB transaction/upgrade rollback
  and schema-version semantics, full shadow CSS scoping/`::part`, and physical
  e-ink transport remain unimplemented.

## Session 58 changes (slotchange, IDB rollback, repeat/minmax grid, :host/::part)

- **slotchange lifecycle.** `Document::all_slot_nodes` plus JS snapshot tracking
  schedules `slotchange` events when slot assignment changes after DOM/attribute
  mutations; integration test changes `child.slot` and asserts one event.
- **IndexedDB rollback.** Readwrite transactions snapshot store state and
  `abort()` (or request failure) restores it; failed version upgrades restore
  the previous persisted DB. Integration test verifies a put-then-abort leaves
  the old value.
- **Advanced grid syntax subset.** `grid-template-columns` now expands
  `repeat(N, ...)` and `minmax(min, max)` (px/`fr`/auto); added geometry test.
- **Shadow CSS selector subset.** Added `:host`, `:host(...)`, and `::part(...)`
  matching; shadow test asserts host display and part color/font-weight.
- **Verification:** 88 lib + 27 bin + 127 integration + 5 worker passed; clippy
  and `cargo fmt --all -- --check` clean; ignored React/Svelte TodoMVC and
  ChatGPT/Claude baselines pass.
- **Still blocked/large (not faked):** service workers, true bfcache/multi-tab
  JS-state suspension, Windows AppContainer / Linux Landlock confinement,
  graphical Servo/pixel Visual rendering, full CSS Grid alignment/areas/spans,
  full shadow CSS scoping/constructable stylesheets, and physical e-ink
  hardware transport.

## Session 59 changes (shadow style scoping, constructable sheets, grid areas/spans, flex alignment)

- **Strict shadow CSS scoping + constructable stylesheets.** Shadow roots are
  now styled only by their own `<style>` elements and `adoptedStyleSheets`
  (host inherits into the shadow tree); document rules no longer leak into
  shadow trees. Added `Document::set_adopted_styles/adopted_styles`,
  `Stylesheet::extend`, JS `CSSStyleSheet` (`replaceSync`, `replace`,
  `insertRule`, `deleteRule`, `cssRules`/`rules`), and `adoptedStyleSheets`
  accessors on Document and ShadowRoot with native sync. Tests cover scoped
  shadow styles and constructable sheet sync.
- **Grid areas and column spans.** `LayoutTree` parses quoted
  `grid-template-areas`, places `grid-area` items by rectangle, parses
  `grid-column`/`grid-row` start and `span N` forms, tracks occupancy for
  sparse auto-placement, and spans track widths/gaps. Added geometry tests.
- **Flex `justify-content`/`align-items`.** Row flex supports center/end,
  space-between, space-around and vertical center/end alignment against line
  height/container height; tested with centered and spaced item offsets.
- **E-ink export helper.** Added `src/eink.rs` with deterministic plain-text
  wrapping and `render_eink_article` for device-agnostic export; unit tests
  cover wrapping and article rendering.
- **Verification:** 93 lib + 27 bin + 127 integration + 5 worker passed; clippy
  and `cargo fmt --all -- --check` clean; ignored React/Svelte TodoMVC and
  ChatGPT/Claude baselines pass.
- **Still open:** service workers, true bfcache/multi-tab JS suspension,
  Windows AppContainer/Linux Landlock confinement, graphical Servo/pixel
  Visual rendering, grid auto-fit/dense/row spans, and physical e-ink hardware
  transport (device-agnostic export helper exists).

## Session 60 changes (service worker subset, auto-fit/dense grid, slotted CSS, Landlock)

- **Service Worker subset.** Added `navigator.serviceWorker`
  (`register`, `getRegistration`, `getRegistrations`, `ready`, `unregister`),
  `ServiceWorkerRegistration`/`ServiceWorker`, worker-thread install/activate
  event dispatch, and same-origin GET fetch interception through
  `FetchEvent.respondWith()` with response serialization and fallback to normal
  fetch when no handler responds. Worker bootstrap now supports lifecycle and
  fetch control events plus a richer `Response` constructor. Integration test
  registers a local `/sw.js`, awaits `ready`, intercepts `/intercepted` with
  status 201/body `from-sw`, verifies `/native` falls through, and unregisters.
  This is a subset: no offline cache/navigation preload/background sync/clients.
- **Grid auto-fit/dense/row spans.** Added `repeat(auto-fill/auto-fit,
  minmax(...))`, sparse vs `grid-auto-flow: dense` placement, row-span height
  reservation, and tests for auto-fill columns and row-spanning items.
- **Shadow CSS edge selectors.** Added `:host-context(...)`, `::slotted(...)`,
  and document-level `::part(...)` rules applied into matching shadow trees;
  shadow test covers `:host-context`, `::part`, and `::slotted` matching.
- **Linux Landlock.** `apply_worker_limits` now installs a Landlock ABI v1+
  ruleset restricting filesystem writes to `NOC_PROFILE_DIR` and the temp dir
  while keeping reads/network available; failures are best-effort and
  `NOC_LANDLOCK=0` disables. Windows code is unchanged (no AppContainer yet);
  Linux path is compiled/tested by Linux CI, not this Windows host.
- **Verification:** 94 lib + 27 bin + 128 integration + 5 worker passed; clippy
  and `cargo fmt --all -- --check` clean; ignored React/Svelte TodoMVC and
  ChatGPT/Claude baselines pass.
- **Still open:** true bfcache/multi-tab live JS suspension, Windows
  AppContainer/restricted-token confinement, graphical Servo/pixel Visual
  renderer, full service-worker offline/cache lifecycle, advanced shadow CSS
  (`@import`/nested scopes), and physical e-ink transport.

## Session 61 changes (PBM e-ink raster export)

- Added 3x5 bitmap glyph rendering to `src/eink.rs` with `render_text_pbm` and
  `render_eink_article_pbm` producing Netpbm P4 monochrome bitmaps for e-ink
  interchange/device scripts; unit test verifies header dimensions and ink pixels.
- Added `noc-spike --pbm <URL>` one-shot CLI output of a 72-column, 2x-scaled PBM
  rendering of the rendered page; hardware-specific USB/network transfer remains
  an external adapter.
- **Verification:** 95 lib + 27 bin + 128 integration + 5 worker passed; clippy
  and fmt clean.

## Session 62 changes (headless pixel compositor)

- Added `src/pixel.rs`: a dependency-free pixel rasterizer that turns a
  `VisualProjection` cell grid into a binary PPM (P6) framebuffer using the
  built-in 3x5 bitmap font and parsed foreground/background colors. This gives
  a real headless pixel output path for Visual mode exports/tests and future
  window/GUI adapters; there is still no Servo/GUI window compositor.
- Unit test verifies PPM header/dimensions and rendered foreground/background
  pixels.
- **Verification:** 96 lib + 27 bin + 128 integration + 5 worker passed; clippy
  and fmt clean.

## Session 63 changes (live-context bfcache, persistent SW cache/clients/sync)

- **True live-context bfcache / multi-page contexts.** `run_session_bounded` now
  runs each page in its own live page thread with a page-control channel and
  orchestrator. Navigating away suspends the current page thread inside
  `SessionDriver::on_ready` (QuickJS runtime, Rust DOM, JS globals, timers and
  form state remain alive); navigating back resumes the exact context and emits
  a fresh Loaded snapshot without refetching/re-executing. Multiple suspended
  pages remain live in the page cache. Added worker test proving back
  navigation preserves a click counter (`clicked:1` -> back -> `clicked:2`) and
  issues only one HTTP request for `/a`.
- **Service Worker lifecycle expansion.** Worker bootstrap now has Cache Storage
  (`caches.open/match/put/add/addAll/delete/keys`), `clients.claim/get/matchAll/
  openWindow/client.postMessage`, awaited install/activate lifecycle replies,
  `sync` event dispatch with tags, relative URL resolution for worker `fetch`,
  and `Response.clone`. Page registration now waits for install/activate
  completion, exposes `navigationPreload.enable/disable/getState`, `sync.register/
  getTags`, updates `controller` on activation, and dispatches SW client
  messages. Integration test covers cached `/offline` served through `respondWith`,
  navigationPreload state, sync, controller, normal fetch fallthrough and unregister.
- **Verification:** 96 lib + 27 bin + 128 integration + 6 worker passed; clippy
  and fmt clean; ignored React/Svelte TodoMVC and ChatGPT/Claude baselines pass.
- **Still open:** Windows AppContainer/restricted-token confinement; GUI/Servo
  window compositor (headless PPM pixel output exists); fully persistent SW
  cache/registration across process restarts; explicit multi-tab UI; physical
  e-ink hardware transport (PBM/text exports exist).

## Session 64 changes (persistent service-worker registration/cache)

- Worker Cache Storage now loads/saves to
  `NOC_PROFILE_DIR/service-worker-caches.json` through native worker cache
  load/save bridges, so cached responses survive worker/page restarts when a
  persistent profile is enabled (atomic temp-file rename on save).
- Page bootstrap restores `/__noc_sw_registration__` from localStorage on a
  later timer and re-registers the saved script/scope, preserving registrations
  across process restarts while leaving unregister cleanup intact.
- **Verification:** 96 lib + 27 bin + 128 integration + 6 worker passed; clippy
  and fmt clean.
- **Still open:** Windows AppContainer/restricted-token confinement, GUI/Servo
  window compositor (headless PPM pixel compositor exists), explicit tab-bar UI
  (multiple live page contexts are retained internally), physical e-ink device
  transport (PBM/text exports exist), and full W3C service-worker edge semantics.

## Session 65 changes (Windows AppContainer launcher)

- Added opt-in Windows AppContainer confinement (`NOC_APPCONTAINER=1`).
  `WorkerSession::spawn` launches a helper process
  (`noc --appcontainer-launch --page-worker <url>`) inside the Job Object;
  the helper creates/derives the `NOC.PageWorker` AppContainer profile/SID,
  grants `internetClient` and `privateNetworkClientServer` capability SIDs,
  initializes an extended startup-info attribute list with
  `PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES`, and launches the real
  page-worker via `CreateProcessW` using inherited stdin/stdout/stderr
  handles, then waits and propagates its exit code. The Windows Job Object
  allows exactly helper + worker when this mode is enabled.
- Added Windows worker test running the real `noc --appcontainer-launch
  --page-worker ...` helper and verifying the `Ready` IPC handshake and clean
  exit after stdin EOF.
- **Verification:** 96 lib + 27 bin + 128 integration + 7 worker passed on
  Windows; clippy and fmt clean.
- **Limits:** AppContainer is opt-in; loopback networking and profile path
  access under AppContainer may need Windows loopback-exemption/ACL policy,
  and Linux namespaces remain unimplemented (Landlock write confinement exists).

## Session 66 changes (Text compatibility fills: @import, list numbering, outerHTML/normalize)

- **CSS `@import` expansion.** Stylesheet text from inline `<style>` and fetched
  external sheets now recursively expands `@import "..."` / `@import url(...)`
  targets (relative to the sheet URL, including file:// paths), with depth 6 and
  8 MiB total import budget. Unit test covers parsing targets and file imports.
- **Ordered list numbering.** `TextProjection` and `LayoutTree::to_text_lines`
  now honor `<ol start>` and `<li value>` when emitting markers, consistent
  between Text and semantic layout; added tests in both modules.
- **DOM compatibility.** Added `outerHTML` setter (native parse/import/replace
  with mutation notification) and `Node.normalize()` (adjacent text merge/empty
  text cleanup); added JS binding test.
- **Verification:** 100 lib + 27 bin + 128 integration + 7 worker passed on
  Windows; clippy and fmt clean.
- **Remaining Text gaps:** full browser API surface, CSS cascade/pseudo-state
  fidelity, complex layout/media/iframes/canvas/WebGL, broad authenticated SPA
  coverage, and tests for live-site breadth.

## Session 67 changes (pseudo-state CSS, canvas/dialog/media/fullscreen compat)

- **Focus/hover pseudo-classes in the shared CSS engine.** `Document` tracks
  focus and hover nodes (native bindings called from `focus()`/`blur()` and
  mouseover/mouseout dispatch); `matches_pseudo` handles `:focus`,
  `:focus-visible`, `:focus-within`, `:hover`, and `:active`, and changing state
  bumps document revision so computed-style/layout caches invalidate.
  Added computed-style test for input focus/hover and ancestor focus-within.
- **Canvas/dialog/media/fullscreen compatibility.** Added a 2D canvas context
  stub (common drawing no-ops, gradients, measureText, ImageData, toDataURL,
  toBlob, captureStream), `HTMLDialogElement.show/showModal/close/open` mapped
  for `<dialog>`, `HTMLMediaElement` play/pause/load/canPlayType/paused/ended/
  duration/currentTime, and Element/Document fullscreen Promise methods.
  Added JS binding test.
- **Verification:** 102 lib + 27 bin + 128 integration + 7 worker passed on
  Windows; clippy and fmt clean.

## Session 68 changes (document title/collections + collection namedItem)

- Added `Document.title` getter/setter (creates/updates `<title>`), plus
  `document.forms`, `images`, `links`, `scripts`, `embeds`, `plugins`,
  `anchors`, and `applets` collection getters.
- Added HTMLCollection-style `namedItem()` to node-list results (matches
  element `id` or `name`), alongside `.item()`.
- Added JS binding test covering title mutation and collection APIs.
- **Verification:** 103 lib + 27 bin + 128 integration + 7 worker passed on
  Windows; clippy and fmt clean.

## Session 69 changes (native engine-level ad/tracker blocking)

- Added `src/adblock.rs`: built-in offline tracker/ad host rules, URL-substring
  rules (for path-specific pixels like `facebook.com/tr`), optional user rules
  from `NOC_BLOCKLIST_FILE`, and `NOC_ADBLOCK=0` opt-out.
- Enforcement runs in Rust before network I/O across document navigation,
  scripts/modules/stylesheets (`http_get_text_cached`), async `fetch()`,
  worker `fetch()`, and WebSocket connections.
- Added unit tests for blocked trackers, path-specific pixels, and allowed
  normal URLs; ignored React/Svelte TodoMVC and ChatGPT/Claude baselines still
  pass with blocking enabled.
- **Verification:** 104 lib + 27 bin + 128 integration + 7 worker passed on
  Windows; clippy and fmt clean; ignored real-site/baseline suites pass.
- This closes the PRD native ad/tracker blocking non-negotiable. Remaining
  security work: default-on AppContainer policy/ACL handling, Linux namespaces,
  and OS certificate-store audit.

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
- Streaming response bodies via native streams, with `Content-Encoding`
  decoding: gzip/brotli and zlib/raw-deflate incrementally, multi-coding buffered
  at EOF, and an incremental UTF-8 decoder preserving split code points.
- Blocking document/script/module/text loads decode gzip/deflate/brotli
  explicitly and send browser-style navigation headers (`Accept: text/html`,
  `Accept-Language`, `Sec-Fetch-*`, `Upgrade-Insecure-Requests`).
- On-disk HTTP cache with `ETag`/`Last-Modified` revalidation,
  `Cache-Control`/`Vary`/`Set-Cookie` handling and size cap; persistent profile
  for cookies and `localStorage`.
- Concurrency (`NOC_FETCH_MAX_CONCURRENT`, 64) and redirect
  (`NOC_MAX_REDIRECTS`, 10) limits.
- WebSocket ws/wss text/binary, ping/pong, close/error.

Partial / missing:

- The JS `fetch()` path bypasses the disk HTTP cache.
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

- The Rust `Document` is the live authority; JS wrappers are handle-based views
  onto it.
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

- Dedicated classic `Worker` exists; `SharedWorker`, module workers, nested
  workers, and full structured-clone transferables are not implemented.
- Bytecode caching: rquickjs 0.15 exposes `Module::write` only for **evaluated**
  modules; QuickJS rejects writing evaluated modules ("unsupported object
  class"). A pre-eval bytecode API is not exposed. Source caching is implemented;
  bytecode caching is blocked upstream.
- `requestIdleCallback`, some observer/API fidelity is approximate.
- Event-loop fairness/backpressure is coarse.

Tests: module graph, TLA, timer/fetch ordering, teardown, custom elements,
WebSocket, source cache and prefetch tests.

## Subsystem D - DOM

Implemented:

- Live DOM is the Rust `src/dom/` core; QuickJS wrappers use integer handles and
  cached identity per handle.
- Node/Element/Text/Comment/DocumentFragment/Document, attributes/classList/
  dataset/style, clone/import/adopt, templates, tree traversal, limits.
- Capture/target/bubble event dispatch with `eventPhase` and target-first
  `composedPath()` with closed-shadow filtering, MutationObserver,
  TreeWalker/NodeIterator, Range/Selection subset, custom elements lifecycle,
  Shadow DOM slots/getRootNode(composed)/event retargeting/shadow-root style
  traversal, reflected URL/string/boolean attributes, DOMParser,
  Intersection/ResizeObserver.
- Form-control properties (`value`/`checked`/`selectedIndex`) with live Rust
  state for projections, form submission, stable Rust control registry/
  interactive metadata, and compatibility APIs used by React/Claude/ChatGPT.

Partial / missing:

- Full shadow CSS edge semantics beyond scoped style elements/adopted sheets
  (nested `@import`, `::slotted`, `:host-context`) remain approximate.
- Some IDL attributes and live HTMLCollection semantics remain approximate.
- `compareDocumentPosition`/`normalize`/`outerHTML` edge cases need audit.

Relevant symbols: `src/dom/js_bindings.rs`, `Document::set_live_value`,
`__dispatch_event__`, `customElements`, `__rust_set_live_value__`.

Tests: Rust DOM unit tests, JS binding compatibility tests, DOM mutation,
events, custom elements, Shadow DOM basics, selector depth, live form values.

## Subsystem E — CSS

Implemented:

- Shared Rust CSS engine in `src/dom/css.rs`: inline/style element/external
  stylesheet collection, display/visibility/custom properties, type/class/id/
  universal/attribute selectors, descendant/child/adjacent/general-sibling
  combinators, `:not/:is/:where/:has`, structural pseudos and of-type/nth-last
  variants, specificity/order sorting, rightmost-selector index, inheritance,
  `!important`, `var()` resolution, media queries, UA hidden defaults, and
  basic color/background/font-weight/text-align/text-decoration for layout and
  projections.
- Layout consumes display flex/inline-flex, grid/inline-grid with px/`fr`/auto
  `grid-template-columns`, gap/column-gap/row-gap, flex-direction (row/column
  and reverse), and position relative/sticky/absolute/fixed with
  left/top/right/bottom offsets.
- Shadow-root trees get rule matching and style computation with the host as
  inheritance parent.
- A JS `getComputedStyle` subset remains for page compatibility.

Missing:

- Full box-model/layout property coverage, advanced CSS Grid
  (areas/spans/repeat/minmax), full flex wrapping/align/justify semantics,
  fragmentation, pseudo-element painting, dynamic `:hover`/`:focus` fidelity,
  shadow CSS scoping/`::part`, and full CSSOM beyond the compatibility surface.

Tests: `test_css_specificity_combinators_nth_and_custom_properties`,
`test_css_selector_depth_is_and_not_and_siblings`, Rust CSS unit tests, live
class/style re-render, visual projection color/modifier tests.

## Subsystem F - Shared layout engine

Status: **Partial (74%)**.

`src/dom/layout.rs` builds a mode-independent Rust `LayoutTree` from the shared
Rust DOM and CSS stylesheet: block/inline flow, flex row/column with gaps and
reverse order, basic CSS Grid row-major tracks (px/`fr`/auto) with gaps,
relative/absolute/fixed offsets, basic box model/geometry, visibility/hidden
skipping, flattened shadow/slot children, revision-based invalidation, semantic
text projection (headings/lists/tables/image alt/blank separators/form-control
placeholders with stable markers), and live form values. `src/dom/text.rs`
produces Text-mode lines and control lines directly from the shared
DOM/CSS/registry. `src/dom/projection.rs` paints the same tree into a bounded
terminal-cell `VisualProjection` with wide-cell tracks, colors, backgrounds,
borders, text and controls. `src/dom/reader.rs` extracts a clean article view
from the same document/CSS with positive/negative content hints. Advanced CSS
Grid (areas/spans/repeat/minmax), full positioning/fragmentation, pixel
painting, and complete wide-cell/emoji grapheme layout are not implemented.

## Subsystem G — Browser state

Implemented: URL/navigation, same-document hash/history, pushState/replaceState/
back/forward, cookies, origin-scoped localStorage with quotas, sessionStorage,
profile persistence for cookies/localStorage, on-disk HTTP cache, worker
lifecycle, Cache API basics, IndexedDB object stores with indexes, cursors,
key ranges, unique filtering, autoIncrement basics and persisted metadata,
page teardown, and one page-worker session shared across Text/Visual/Reader
projections.

Missing: service workers, bfcache, multi-page/tab model, idle eviction,
download manager.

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

- **Text mode:** implemented and tested; Rust `src/dom/text.rs` produces line
  text and stable `[n]` control markers from the shared DOM/CSS/registry; JS
  scans controls and supplies metadata only. Live ChatGPT/Claude
  unauthenticated pages render usable inputs (ignored baselines). The TUI can
  switch to Visual/Reader and restores preserved Text snapshot state without
  reloading.
- **Visual mode:** partial implementation. `src/dom/projection.rs` paints the
  shared `LayoutTree` into a bounded terminal cell grid with wide-cell tracks,
  foreground/background palettes, modifiers, borders, text and control markers.
  `noc visual <url>` starts there; `v` switches from a live Text session.
  Clicking a `[n]` control marker in Visual maps back to the shared Text
  control (click/toggle/select or switch to Text input mode). This is not a
  graphical or Servo renderer; images, CSS Grid, complex paint, and pixel
  layout remain unsupported.
- **Reader mode:** partial implementation. `src/dom/reader.rs` extracts a clean
  article from the shared Rust DOM/CSS, scoring positive/negative class/id hints
  and skipping sidebar/comment/ad chrome; `noc reader <url>` starts there and
  `r` switches in place. The TUI renders clean lines with `/` search and `n`/`N`
  jumps. `--eink` or `e` in Reader mode toggles a 72-column plain-text e-ink
  profile (`READER EINK`). Extraction is deterministic and heuristic, not a full
  Readability clone; no physical e-ink transport is implemented.

Mode switching uses **one** `noc --page-worker` process with the same live
Rust DOM, JavaScript runtime, cookies, storage and navigation state. The TUI is
the thin client that changes its projection with `Command::SetView`; the worker
never refetches the page for a view change (verified by an HTTP request counter
in `tests/worker_test.rs`). Back/history and reload still create a new page
load within that same worker process; the TUI retains cached Text state across
in-session view switches.

## Test and build status

Last executed in this session:

```text
cargo test --offline -j 1
  96 lib + 27 noc bin + 128 integration + 7 worker passed (Windows)
cargo clippy --offline -j 1 --all-targets -- -D warnings
  clean
cargo fmt --all -- --check
  clean
cargo test --offline -j 1 --test real_site_test -- --ignored --test-threads=1
  2 passed (React + Svelte TodoMVC)
NOC_BASELINE_TIMEOUT_MS=20000 cargo test --offline -j 1 --test baseline_test -- --ignored --test-threads=1
  2 passed (ChatGPT + Claude unauthenticated input/snapshot baselines)
```

Network-dependent tests (`tests/real_site_test.rs` React/Svelte TodoMVC and
`tests/baseline_test.rs` ChatGPT/Claude unauthenticated snapshots) are ignored by
default and must be run explicitly with `--ignored --test-threads=1`.
Cross-platform Linux sandbox code was not compiled/tested in this Windows
environment; the CI workflow is the intended Linux check.

## Architectural risks

1. **JS control scan still supplies metadata.** Text lines/markers are Rust,
   but `__interactive_render__` still walks the DOM to register controls and
   produce `ElementInfo` (options/labels/selected index) for JS commands.
   Moving metadata construction fully into Rust is the remaining Text
   convergence step.
2. **Visual mode is terminal-cell only.** It is useful as a lightweight shared
   projection but is not a graphical/Servo renderer; images, CSS Grid, complex
   paint and full grapheme/emoji layout are not accurate.
3. **Reader extraction is heuristic.** Container scoring is deterministic and
   tested on representative HTML with positive/negative hints, but not a full
   Readability algorithm and not broadly validated on live article sites yet.
4. **Large engine files.** The pipeline/runtime bridge and runtime shims remain
   large and hard to review.
5. **CSS/layout coverage is partial.** Block/inline, flex row/column with
   gaps/justify/align, grid tracks with areas/row+column spans and auto-fit/
   dense flow, and basic positioning work; flex wrapping completeness,
   fragmentation and pixel painting are missing.
6. **Streaming buffer policy.** Gzip/brotli/zlib/raw-deflate decode
   incrementally with UTF-8 buffering; multi-coding headers still buffer until
   EOF.
7. **Bytecode caching blocked by rquickjs API.** Source caching is the current
   mitigation.
8. **No AppContainer/namespaces.** Linux adds Landlock write restrictions
   (not compiled/tested on this Windows host; covered by Linux CI target);
   Windows AppContainer/restricted-token confinement is still absent.
9. **Browser state gaps.** Service Worker subset covers lifecycle and
   same-origin GET `respondWith`, but offline cache/navigation preload/background
   sync, bfcache/multi-tab live JS suspension, and full SW lifecycle semantics
   remain unimplemented. Shadow CSS edge scoping remains partial.

## Recommended next milestones

1. **Finish control metadata in Rust.** Move remaining `ElementInfo` fields
   (options/labels/checked/selected) into the shared document projection so JS
   only executes commands/events.
2. **Graphical Visual mode ADR/implementation.** Choose and document a minimal
   GUI/Servo dependency if pixel rendering is required; keep terminal-cell
   Visual as the lightweight default. Add advanced CSS Grid/flex alignment and
   image boxes.
3. **Reader/e-ink follow-up.** Validate extraction on real articles, add
   theme/refresh controls, and treat hardware e-ink transport as a separate
   device layer.
4. **Remaining browser compatibility gaps.** Shadow CSS scoping/`::part`, live
   collections/IDL, and live-site-driven fixes.
5. **Browser state projects.** Full IDB transaction/upgrade rollback, service
   workers, and bfcache as concrete app failures require.
6. **Security confinement** next layer (AppContainer/Landlock) and reproducible
   cross-platform sandbox tests.
7. **Benchmark harness** for startup/idle/load/CPU/teardown across modes.
