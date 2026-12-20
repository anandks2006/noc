# NOC Spike - Progress Log

## Status: Session 74 - nested iframe realms (ADR 0003), terminal file picker, Cache Vary/method, box-sizing (2026-12-20)

---

## Session 74 - 2026-12-20

- **Nested iframe realms (ADR 0003):** frame scripts now run in a dedicated QuickJS context/runtime with its own Rust DOM, isolated `parent`/`top` proxies (postMessage only), and a snapshot handoff back to the shared frame subtree. Cross-origin frames render text but `contentDocument` throws `SecurityError`; frame script cannot touch host DOM. Tests cover realm isolation, postMessage delivery, own-DOM mutation, and cross-origin blocking. This is realm isolation in one worker process, not OS/process-per-frame isolation.
- **Terminal file picker:** focused file inputs open a bounded directory browser (`NOC_UPLOAD_DIR`, default cwd) with Up/Down, Enter (open/choose) and Backspace (parent); selection sends the existing SetValue command to the privileged, command-scoped upload bridge. TUI `d` opens the `noc-downloads:` index.
- **Cache API edge semantics:** page and worker `Cache.match` now key by method + URL, honor response `Vary` headers and request headers, support `ignoreSearch`/`ignoreMethod`/`ignoreVary`, reject non-GET `put`, and return `Request`-like keys. Tests cover Vary hit/miss and method filtering.
- **CSS box model:** percentage `width`/`height` resolve against the available width/viewport height and `box-sizing: border-box` keeps declared dimensions inclusive of padding/border; tests cover percentage and border-box geometry.
- **Verification:** 124 lib + 28 bin + 137 integration + 7 worker passed on Windows; clippy `-D warnings` and fmt clean; ignored React/Svelte TodoMVC passed. ChatGPT unauthenticated baseline passed; Claude baseline timed out on the live site in this retest. The same timeout reproduces on the previous commit (`af90db4`), so it is external site/network variability, not a session-74 regression.
- **Still open:** true process-per-frame/OS isolation for frames, async frame timers/networking, native OS file dialogs, download progress manager, full CSS paint/box-model fidelity, complete service-worker W3C semantics, GUI/Servo compositor, physical e-ink transport, default-on AppContainer/Linux namespaces, and broad authenticated SPA/site validation.

---

## Session 73 - 2026-12-20

- **Iframes:** static inlining now covers cross-origin `src` as a navigation (still policy/ad-tracker checked; scripts/styles stripped) and dynamic `iframe.src`/JS-created iframes via a native bridge; added `HTMLAnchorElement.download`, `iframe.sandbox` token-list reflection, and static sandboxed rendering (no frame scripts). Tests cover static + dynamic frames against a different-origin local server.
- **Downloads:** `a[download]` clicks are saved through a command-scoped native bridge (Content-Disposition/attribute/URL filename, 16 MiB cap) instead of navigating; `noc-downloads:` navigation renders a local index of saved files; allowlisted in navigation policy and shim; tests cover click/save/index.
- **Verification:** 123 lib + 27 bin + 134 integration + 7 worker passed on Windows; clippy `-D warnings` and fmt clean; ignored React/Svelte TodoMVC and ChatGPT/Claude baselines pass (45 s baseline timeout).
- **Still deliberately open (architectural/external):** nested iframe JS realms and cross-origin origin isolation, OS file dialogs, GUI/Servo window compositor, physical e-ink transport, real GPU/audio backends, default-on Windows AppContainer/Linux namespaces, full CSS paint/box-model and service-worker edge semantics, broad authenticated SPA/site validation. These require separate ADRs/dependencies/hardware, not small compatibility fills.

---

## Session 72 - 2026-12-20

- **Iframe scripting surface:** `iframe.contentDocument` now returns a cached Document wrapper over the frame subtree (with `body`/`head`/`documentElement`/`querySelector`/`getElementById` through handle-aware Rust bindings); `contentWindow` exposes document/frameElement/location/postMessage basics; `srcdoc` property and `setAttribute('srcdoc', ...)` re-render frame content. `document.open()/write()/close()` replace shared-DOM content with parsed HTML (scripts/styles/links stripped). No nested JS realm/cross-origin frames.
- **File/Blob APIs:** added `FileReader` (text/ArrayBuffer/DataURL/binary, events, abort), `DOMException`, `btoa`/`atob`, `Blob.slice`/`Blob.stream`, keeping the shared engine's Blob/File model.
- **File uploads:** `input[type=file]` is now a visible/interactive control; typing a path in Text mode reads it through a command-scoped native bridge restricted to `NOC_UPLOAD_DIR` (4 MiB cap), populates `input.files` as a `File`, and multipart form submission emits real filename/content-type/base64 bytes. No OS file dialog; path selection is typed, and the bridge is disabled outside user commands.
- **Verification:** 122 lib + 27 bin + 133 integration + 7 worker passed on Windows; clippy `-D warnings` and fmt clean; ignored React/Svelte TodoMVC and ChatGPT/Claude baselines pass (45 s baseline timeout).
- **Still open:** nested iframe browsing contexts/JS realms, cross-origin frames, OS file dialogs, full download manager, real GPU/audio backends, full CSS layout/paint, authenticated SPA/site breadth.

---

## Session 71 - 2026-12-20

- **CSS:** per-declaration `!important` cascade fix; `@supports` and `@layer` rule blocks parsed/evaluated; nested `@media` intersections; comma media query lists; orientation, aspect-ratio, resolution, prefers-color-scheme/reduced-motion, hover/pointer media features (env overrides `NOC_MEDIA_*`); `::before`/`::after` `content` with quoted strings/escapes/`attr(...)` and private-use icon filtering, rendered in Text and Layout projections.
- **Iframes:** static `srcdoc` and same-origin `src` frame bodies are inlined into the shared DOM for Text/Visual/Reader projections with active script/style/link nodes stripped (cap 8 frames / 2 MiB each / 4 MiB total); embedded scripts do not execute in the parent context. No nested JS browsing context/contentDocument yet.
- **Downloads:** successful navigation responses with `Content-Disposition: attachment` are saved (decoded bytes, sanitized basename, collision suffix) under `NOC_DOWNLOADS_DIR` or `NOC_PROFILE_DIR/downloads` (fallback temp `noc-downloads`), rendering a download confirmation page; RFC 5987 `filename*` percent decoding covered by tests.
- **Compatibility stubs:** `WebGLRenderingContext`/`WebGL2RenderingContext` no-op context with common constants and object/lifecycle methods (getContext webgl/webgl2/experimental-webgl), `OffscreenCanvas`, `CanvasRenderingContext2D` constructors; `AudioContext`/`webkitAudioContext` compatibility nodes/params/analyser buffer helpers. No real GPU/raster or audio backend.
- **Verification:** 120 lib + 27 bin + 132 integration + 7 worker passed on Windows; clippy `-D warnings` and fmt clean; ignored React/Svelte TodoMVC and ChatGPT/Claude baselines pass (45 s baseline timeout due live-site latency).
- **Still open:** real iframe browsing contexts/dynamic contentDocument, file-picker uploads, download attribute/web UI, real Canvas/WebGL/media/audio backends, CSS pseudo-element boxes/paint, broad authenticated SPA/site coverage.

---

## Session 70 - 2026-12-20

- **Security policy in Rust on every path:** new `src/security.rs` centralizes `NOC_ALLOWED_ORIGINS` / `NOC_BLOCK_PRIVATE_NETWORK` checks and applies them to document navigation, scripts/modules/stylesheets (`http_get_text_cached`), CSS `@import`, worker loads/fetches, WebSockets, and every HTTP redirect hop (custom reqwest redirect policy combined with tracker blocking). JS fetch/WebSocket shims retain equivalent checks as defense in depth.
- **OS certificate store:** reqwest and tokio-tungstenite now enable `rustls-tls-native-roots` alongside bundled webpki roots, so rustls honors the Windows/Linux/macOS trust store (TLS-intercepting proxies) without OpenSSL; direct `rustls-native-certs` audit test verifies trust anchors load.
- **Text-mode DOM/forms:** `document.implementation.createHTMLDocument` + `document.implementation.createDocument`, handle-aware `DOMParser` subdocument `body`/`head`/`documentElement`/`getElementById`; constraint validation (`validity`, `willValidate`, `validationMessage`, `setCustomValidity`, `checkValidity`, `reportValidity`, form-level validation) gated into interactive submit; `formaction`/`formmethod`/`formenctype`/`formnovalidate`, image submit coordinates, external `form=` controls, disabled fieldsets; `FormData` + multipart fetch encoding + `DataTransfer`/`input.files` basics; unhandled promise rejections now dispatch `PromiseRejectionEvent`/`unhandledrejection` to page listeners.
- **Verification:** 112 lib + 27 bin + 130 integration + 7 worker passed on Windows; clippy `-D warnings` and fmt clean; new tests cover security policy pure cases, OS trust store loading, subdocuments, form validation/overrides, FormData multipart fetch, and unhandledrejection dispatch.
- **Still open:** default-on AppContainer/ACL policy, Linux namespaces, broad API/CSS/layout/site coverage, TUI file-picker uploads/download manager, iframes/media/WebGL; anti-bot/CAPTCHA/TLS-fingerprint evasion remains intentionally out of scope.

---

## Session 69 - 2026-12-20

- **Native ad/tracker blocking:** `src/adblock.rs` with built-in host/substring rules, `NOC_BLOCKLIST_FILE` extra rules and `NOC_ADBLOCK=0` opt-out; enforced before network in documents, scripts/modules/stylesheets, async fetch, worker fetch and WebSockets; unit test.
- **Verification:** 104 lib + 27 bin + 128 integration + 7 worker pass on Windows; clippy/fmt clean; ignored React/Svelte TodoMVC and ChatGPT/Claude baselines pass with blocking enabled.
- **Still open:** default-on AppContainer policy/ACL handling, Linux namespaces, OS certificate-store audit; broad browser API/CSS/layout/site coverage.

---

## Session 68 - document title/collections + collection namedItem (2026-12-20)

---

## Session 68 - 2026-12-20

- **Document APIs:** `document.title` getter/setter, document collections (`forms`, `images`, `links`, `scripts`, `embeds`, `plugins`, `anchors`, `applets`) and collection `namedItem()` on node-list results; JS binding test.
- **Verification:** 103 lib + 27 bin + 128 integration + 7 worker pass on Windows; clippy/fmt clean.

---

## Session 67 - pseudo-state CSS + canvas/dialog/media/fullscreen compat (2026-12-20)

---

## Session 67 - 2026-12-20

- **Pseudo-state CSS:** Document tracks focus/hover nodes synchronized from JS `focus()`/`blur()` and mouseover/mouseout; CSS matches `:focus/:focus-visible/:focus-within/:hover/:active`; revision invalidation tested.
- **Media/canvas/dialog/fullscreen:** added 2D canvas context stub, canvas width/height/toDataURL/toBlob/captureStream, HTMLDialogElement show/showModal/close/open, media play/pause/load/canPlayType/state props, requestFullscreen/exitFullscreen; JS test.
- **Verification:** 102 lib + 27 bin + 128 integration + 7 worker pass on Windows; clippy/fmt clean.
- **Still open:** full browser API/IDL breadth, full CSS cascade/layout media, iframes/WebGL/media playback, broad authenticated SPA validation; anti-bot remains intentional non-goal.

---

## Session 66 - @import, ordered list numbering, outerHTML/normalize (2026-12-20)

---

## Session 66 - 2026-12-20

- **CSS @import:** recursive relative/file/http import expansion for inline and fetched stylesheets with depth/byte caps; unit test.
- **Ordered lists:** `<ol start>` and `<li value>` honored in Rust Text projecton and semantic LayoutTree markers; tests in both.
- **DOM:** `outerHTML` setter and `Node.normalize()` with JS binding test.
- **Verification:** 100 lib + 27 bin + 128 integration + 7 worker pass on Windows; clippy/fmt clean.
- **Remaining Text gaps:** broad browser API/CSS/layout/media/iframe/canvas/WebGL coverage and broad authenticated SPA validation.

---

## Session 65 - opt-in Windows AppContainer worker launcher (2026-12-20)

---

## Session 65 - 2026-12-20

- **Windows AppContainer:** opt-in `NOC_APPCONTAINER=1` routes worker spawn through `noc --appcontainer-launch --page-worker <url>`. Helper creates/derives `NOC.PageWorker` AppContainer profile/SID, grants internetClient/privateNetworkClientServer capability SIDs, sets `PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES` via extended startup info, launches the real worker with inherited std handles via `CreateProcessW`, waits and propagates exit code. Job Object limit becomes 2 in this mode (helper + worker).
- **Test:** Windows worker test runs real helper with IPC pipes, verifies Ready handshake and clean exit after stdin EOF.
- **Verification:** 96 lib + 27 bin + 128 integration + 7 worker pass; clippy/fmt clean.
- **Limits:** opt-in; AppContainer loopback/profile path ACL policy may require host configuration; Linux namespaces still absent.

---

## Session 64 - persistent service worker cache/registration (2026-12-19)

---

## Session 64 - 2026-12-19

- **Persistent SW cache:** worker `caches` storage loads/saves JSON via native `__native_worker_cache_load__/save__` to `NOC_PROFILE_DIR/service-worker-caches.json` with atomic temp rename; persists across worker/page restarts with a profile.
- **Persistent SW registration:** page bootstrap restores `__noc_sw_registration__` from localStorage after startup and re-registers script/scope; unregister clears it.
- **Verification:** 96 lib + 27 bin + 128 integration + 6 worker pass; clippy/fmt clean; ignored React/Svelte TodoMVC and ChatGPT/Claude baselines pass.
- **Still open:** Windows AppContainer/restricted-token confinement, GUI/Servo window compositor, explicit tab-bar UI, physical e-ink device transport, full SW edge semantics.

---

## Session 63 - live-context bfcache + service worker cache/clients/sync (2026-12-19)

---

## Session 63 - 2026-12-19

- **Live-context bfcache:** replaced the sequential session loop with a per-page live page thread + orchestrator. Navigating suspends the page thread inside `on_ready` keeping QuickJS/DOM/timers alive; back navigation resumes the cached page context and emits a fresh Loaded snapshot without refetching/reexecuting. Multiple suspended page contexts remain cached; worker test proves click counter `clicked:1` survives back navigation and `/a` is requested once.
- **Service Worker expansion:** worker-thread Cache Storage (`caches`), `clients` (`claim/get/matchAll/openWindow/postMessage`), awaited install/activate lifecycle, `sync` events, relative worker fetch URLs, `Response.clone`; page `navigationPreload.enable/disable/getState`, `sync.register/getTags`, controller update and SW client messages. Integration test covers cached `/offline` respondWith, navigationPreload, sync, controller, fallthrough and unregister.
- **Verification:** 96 lib + 27 bin + 128 integration + 6 worker pass; clippy/fmt clean; ignored React/Svelte TodoMVC and ChatGPT/Claude baselines pass.
- **Still open:** Windows AppContainer/restricted-token confinement, GUI/Servo window compositor (headless PPM exists), persistent SW cache/registration across process restarts, explicit multi-tab UI, physical e-ink hardware transport.

---

## Session 62 - headless pixel compositor (2026-12-19)

---

## Session 62 - 2026-12-19

- **Headless pixel compositor:** added `src/pixel.rs` rasterizing `VisualProjection` cells to binary PPM (P6) using a built-in 3x5 bitmap font and parsed CSS/palette colors; unit test checks header/dimensions/fg-bg pixels. This is a dependency-free pixel framebuffer output path, not a Servo/GUI window compositor.
- **Session 61:** added PBM e-ink raster export (`render_text_pbm`/`render_eink_article_pbm`, `noc-spike --pbm <URL>`).
- **Verification:** 96 lib + 27 bin + 128 integration + 5 worker pass; clippy/fmt clean; ignored React/Svelte TodoMVC and ChatGPT/Claude baselines pass.
- **Still open:** true bfcache/multi-tab live JS suspension, Windows AppContainer/restricted-token confinement, GUI/Servo window compositor, full service-worker offline/navigation-preload/background-sync/clients lifecycle, physical e-ink hardware transport, advanced shadow/flex details.

---

## Session 60 - service worker subset, auto-fit/dense grid, slotted CSS, Landlock (2026-12-19)

---

## Session 60 - 2026-12-19

- **Service Worker subset:** `navigator.serviceWorker.register/getRegistration/getRegistrations/ready/unregister`, `ServiceWorkerRegistration`/`ServiceWorker`, worker-thread install/activate lifecycle events, same-origin GET fetch interception via `FetchEvent.respondWith()` with response serialization and fallthrough when unhandled, worker bootstrap lifecycle/fetch event dispatch and richer `Response` constructor. Integration test registers local `/sw.js`, awaits ready, intercepts `/intercepted` (status 201/body from-sw), verifies `/native` falls through, and unregisters.
- **Grid auto-fit/dense/row spans:** `repeat(auto-fill/auto-fit, minmax(...))`, sparse vs `grid-auto-flow: dense`, row-span height reservation; tests for auto-fill columns and row-spanning items.
- **Shadow CSS edge selectors:** added `:host-context(...)`, `::slotted(...)`, and document-level `::part(...)` rules injected into matching shadow trees; updated shadow style test.
- **Linux Landlock:** worker limits install a Landlock ABI v1+ ruleset restricting filesystem writes to `NOC_PROFILE_DIR`/temp while keeping reads/network; best-effort and `NOC_LANDLOCK=0` disables. Windows host does not compile the cfg(target_os="linux") path; Linux CI target covers it.
- **Verification:** 94 lib + 27 bin + 128 integration + 5 worker pass; clippy and fmt clean; ignored React/Svelte TodoMVC and ChatGPT/Claude baselines pass.
- **Still open:** true bfcache/multi-tab JS suspension, Windows AppContainer/restricted-token confinement, graphical Servo/pixel Visual renderer, service-worker offline cache/navigation preload/background sync, advanced shadow CSS, physical e-ink hardware transport.

---

## Session 59 - 2026-12-19

- **Shadow CSS scoping + constructable stylesheets:** shadow roots styled only by their own `<style>` elements and `adoptedStyleSheets` (document styles no longer leak; host inherits in). Added `Document::set_adopted_styles/adopted_styles`, `Stylesheet::extend`, JS `CSSStyleSheet` (`replaceSync`/`replace`/`insertRule`/`deleteRule`/`cssRules`) and `adoptedStyleSheets` accessors on Document/ShadowRoot with native sync. Unit tests for scoped shadow styles and sheet sync.
- **Grid areas/column spans:** quoted `grid-template-areas`, `grid-area` rectangles, `grid-column`/`grid-row` start + `span N`, occupancy-aware sparse auto-placement, spanned track widths/gaps; geometry test.
- **Flex alignment:** row `justify-content` (center/end/space-between/space-around) and `align-items` (center/end) with line/container height; geometry test.
- **E-ink export helper:** `src/eink.rs` deterministic word wrap and `render_eink_article` for device-agnostic export; unit tests.
- **Verification:** 93 lib + 27 bin + 127 integration + 5 worker pass; clippy/fmt clean; ignored React/Svelte TodoMVC and ChatGPT/Claude baselines pass.
- **Still open:** service workers, true bfcache/multi-tab, OS AppContainer/Landlock confinement, graphical Servo/pixel Visual mode, grid auto-fit/dense/row spans, physical e-ink hardware transport.

---

## Session 58 - 2026-12-19

- **slotchange:** `Document::all_slot_nodes` + JS assignment snapshot scheduling dispatches `slotchange` when slot distribution changes after DOM/attribute mutations; integration test verifies assignment-change event.
- **IDB rollback:** readwrite `IDBTransaction` snapshots stores and restores on `abort()` / request errors; failed version upgrades restore previous persisted DB. Integration test covers put-then-abort.
- **Grid syntax:** `grid-template-columns` expands `repeat(N, ...)` and `minmax(min,max)` for px/`fr`/auto tracks; geometry test added.
- **Shadow CSS selectors:** basic `:host`, `:host(...)`, and `::part(...)` matching; shadow projection test asserts host and part styles.
- **Verification:** 88 lib + 27 bin + 127 integration + 5 worker pass; clippy and fmt clean; ignored React/Svelte TodoMVC and ChatGPT/Claude baselines pass.
- **Still open:** service workers, true bfcache/multi-tab, OS AppContainer/Landlock confinement, graphical Servo/pixel Visual mode, full CSS Grid areas/spans, full shadow CSS scoping/constructable stylesheets, physical e-ink transport.

---

## Session 57 - 2026-12-19

- **IndexedDB indexes/cursors:** `createIndex`/`deleteIndex`/`index`/`indexNames`, `IDBIndex` get/getKey/getAll/getAllKeys/count/openCursor/openKeyCursor, dotted/array key paths, unique filtering, range/key queries, `nextunique`/`prevunique` object-store cursors. Cursor snapshots are deferred into the queued timer step so requests see earlier `put()` operations in order; object-store `getAll`/`count` accept keys/ranges. Added an index cursor/range/unique round-trip integration test.
- **CSS Grid subset:** `display:grid/inline-grid`, `grid-template-columns` px/`fr`/auto tracks, gap/column-gap/row-gap, row-major auto placement; geometry test for tracks and positions.
- **Closed-shadow composedPath + shadow CSS:** `Event.composedPath` filters closed-shadow internals for outside listeners while preserving them inside; `compute_styles` traverses shadow roots with host inheritance. Added closed-shadow path test and shadow/slot text+style projection test.
- **Verification:** 87 lib + 27 bin + 125 integration + 5 worker pass; clippy and `cargo fmt --all -- --check` clean; ignored React/Svelte TodoMVC and ChatGPT/Claude baselines pass.
- **Still open:** service workers, bfcache/multi-tab, OS AppContainer/Landlock confinement, graphical Servo/pixel Visual mode, advanced CSS Grid, full IDB transaction/upgrade rollback, shadow CSS scoping/`::part`, hardware e-ink transport.

---

## Session 56 - 2026-12-19

Closed several honest gaps across the shared engine and projections.

- **Rust Text projection:** added `src/dom/text.rs` producing semantic lines and stable `[n]` control markers from the shared Rust DOM/CSS. `Document` now owns the interactive control registry (`register_interactive`, `interactive_index/label/kind`), native `__rust_ix_register__` syncs JS wrappers/indices, and `__interactive_render__` now only scans controls and returns `ElementInfo` metadata. `snapshot_with_page` evaluates the scan first, projects text in Rust, and merges control line numbers; existing interactive tests now exercise the Rust text path.
- **Shadow DOM slots/retargeting:** `Document` tracks host→shadow-root, slot assignment, flattened children, composed parents/roots and event target retargeting. JS adds `slot`/`assignedSlot`/`assignedNodes`/`assignedElements`, `getRootNode({composed})`, ShadowRoot/DocumentFragment `innerHTML`, and target-first `composedPath()` (fixing Svelte 5 delegated events). Non-composed paths stop at shadow boundaries; layout/text use flattened shadow/slot children.
- **Layout:** `LayoutNode` now supports `display:flex/inline-flex`, row/column/reverse, gap/column-gap/row-gap, intrinsic item widths, and relative/sticky/absolute/fixed offsets. Tests assert geometry for flex rows/columns and positioning; absolute boxes leave flow.
- **Visual:** blank cells are spaces; `VisualCell.width` tracks CJK/emoji wide cells with continuation cells skipped in row text and TUI spans. Layout control placeholders include `[n]` markers; clicking a marker in Visual mode maps back to the shared Text control (click/toggle/select or switch-to-Text input).
- **Streaming decoding:** added incremental `Utf8StreamDecoder` so UTF-8 code points split across chunks survive; zlib and raw deflate now decode incrementally via header probe in `HttpStreamDecoder` (gzip/brotli already incremental). Tests cover split multibyte chunks and raw deflate.
- **Reader/e-ink:** Reader scoring uses positive/negative class/id hints and prunes sidebar/comment/ad chrome; TUI adds `--eink` and Reader `e` toggle with 72-column plain-text profile and `READER EINK` status.
- **Verification:** 84 lib + 27 bin + 124 integration + 5 worker pass; clippy and `cargo fmt --all -- --check` clean; ignored React/Svelte TodoMVC (2) and ChatGPT/Claude baselines (2) pass.
- **Still open (honest):** full IndexedDB indexes/cursors/schema, service workers, bfcache/multi-tab, Windows AppContainer/Linux Landlock sandboxing, graphical Servo/pixel Visual mode, CSS Grid/full flex alignment, closed-shadow `composedPath` filtering/shadow-aware CSS, and moving remaining `ElementInfo` metadata construction fully into Rust.

---

## Session 55 - 2026-12-19

Added thin-client projections over the shared page worker and closed the async fetch compression gap.

- **Shared projection protocol:** `ViewMode { Text, Visual, Reader }`, `Command::SetView { mode, width, height }`, `UiEvent::Visual/Reader`, IPC protocol version 3. `SessionDriver` binds the live Rust `Document` + stylesheet and republishes the active projection on command/background updates; view changes keep the same page worker, DOM, JS state and cookies without refetching.
- **Reader mode:** `src/dom/reader.rs` deterministic extraction/scoring over shared Rust DOM/CSS (title/byline, headings, paragraphs, lists, quotes, pre, tables, image alt; skips nav/header/footer/aside/forms/scripts/hidden nodes). `noc reader <url>` / `r`, clean lines with `/` search and `n`/`N`.
- **Visual mode:** `src/dom/projection.rs` terminal-cell projection of shared `LayoutTree` (bounded 240×3000 cells, palettes, bold/underline/italic/dim, backgrounds, borders, alignment, control boxes). `noc visual <url>` / `v`, resize re-projection. Explicitly not a graphical/Servo/pixel renderer.
- **Live form values:** `Document` stores live `value`/`checked` properties separately from attributes; JS bindings sync input/textarea/select/checkbox/radio setters; `LayoutTree`/Visual read live values. Semantic layout also emits `[value]`, `[ ]`/`[x]`, `[select]` placeholders and textarea placeholder text.
- **TUI/CLI:** `t`/`v`/`r` switch views in place and preserve Text snapshot lines/elements; status/legend updated; Visual/Reader loading/error handling; Back/history/yank/scroll/quit work in projections.
- **Streaming fetch decompression:** async `fetch()` stream bodies decode `Content-Encoding` in Rust: gzip/brotli incrementally via shared-sink writers, deflate/multi-coding buffered to EOF with the blocking decoder; identity preserves exact chunk boundaries.
- **Tests:** 75 lib + 25 bin + 123 integration + 5 worker pass; clippy and `cargo fmt --all -- --check` clean. New tests cover Rust reader extraction/fallback, visual painting/detection of display:none, live JS form values, TUI view switching/rendering, worker session sharing with one HTTP request across Reader→edit→Visual→Text, and gzip/deflate/brotli streamed fetch decoding.
- **Remaining gaps:** Text snapshot still formats lines/control markers in JS over Rust DOM/CSS rather than consuming `LayoutTree` directly; Visual mode is terminal-cell only (no Servo/images/flex/grid/positioning/pixel layout); Reader is heuristic with no e-ink device layer; Shadow DOM slots/retargeting, full CSS layout, service workers/bfcache, and complete sandboxing remain.

---

## Session 54 - 2026-12-19

Removed the legacy JS mock DOM and made the shared Rust engine pass live ChatGPT/Claude text-mode baselines.

- **Engine default:** deleted DOM_MOCK_TEMPLATE, dom_mock_js, NodeRecord, collect_node_records, node_records_to_js, NodeKind, NOC_RUST_DOM, NOC_JS_MOCK, and set_rust_dom_force; updated examples/tests to Rust DOM directly.
- **Script/runtime behavior:** browser-like ordering (classic non-deferred, then deferred classic + modules in document order); parsed scripts marked started; dynamic script/link load events; speculationrules/importmap ignored as non-JS; MessagePort macrotask delivery fixed React scheduler; stable interactive control indices for streaming DOM updates.
- **Live-site compatibility:** History/CSSOM rule globals, standard navigator fields, NodeList .item, form elements.namedItem, HTML media/image/Image gaps, URL setters/object URLs, broader fetch/Response/IDB/event APIs; gzip/deflate/brotli decode for blocking HTTP text/script/module/document loads; browser navigation headers on top-level document fetches (Claude serves its real login form only with them).
- **Baselines:** added ignored tests/baseline_test.rs probing live chatgpt.com and claude.ai interactive snapshots; both render usable inputs on the default engine.
- **Tests:** 71 lib + 24 bin + 122 integration + 4 worker pass; clippy clean; ignored React/Svelte TodoMVC and ChatGPT/Claude baselines pass.
- **Remaining gaps:** Text snapshot still formats line text/control markers in JS over Rust DOM/CSS rather than consuming LayoutTree directly; async streaming fetch decompression; visual/reader modes; Shadow DOM slots/retargeting; flex/grid/painting.

---

## Status: Session 53 - Rust-DOM local test parity + CSS/layout upgrades (2026-12-01)

---

## Session 53 - 2026-12-01

Brought the Rust-DOM path to parity on all local tests and upgraded CSS/layout.

- **Runtime parity:** included browser runtime compat (crypto, structuredClone, AbortController, console/performance, Intl, streams, TextEncoder/TextDecoder, Blob/File) plus fetch/Headers/Request/Response/WebSocket/Cache API/IndexedDB, cookies, and Workers in the Rust-DOM bootstrap.
- **DOM:** TreeWalker/NodeIterator/NodeFilter, Range/Selection, template.content, live attributes NamedNodeMap/removeAttributeNode, relList, full interface prototype chain (HTML*Element/Document/ShadowRoot/Text/Comment/DocumentFragment/Window/EventTarget), toggleAttribute, append/prepend/before/after/replaceChildren, DOMParser, Intersection/ResizeObserver, MutationRecord + richer records, runtime dynamic script execution.
- **CSS:** right-to-left selector engine with attribute operators, :is/:not/:where/:has, nth-child/nth-last-child/nth-of-type, of-type/empty/root/link/checked/disabled/required; top-level selector list split; custom properties + var() fallback resolution; UA display none for hidden/script/style/head/title/link/template.
- **Layout/Text:** visibility override by descendants, semantic to_text_lines (headings, lists with indentation, table rows, image alt, blank separators), whitespace-collapsed inline text, hidden/script/style skipping.
- **Pipeline:** final innerText matches mock contract (static visible text untouched, visible body text after mutations); runtime scripts/modules/errors aligned.
- **Tests:** all local suites pass under NOC_RUST_DOM=1: 71 lib, 24 bin, 122 integration, 4 worker. Default suite also passes. Ignored real-site React still fails under Rust DOM (React event bundle exception); default remains JS mock.

Verification:
`text
cargo test --offline -j 1
  71 lib + 24 noc bin + 122 integration + 4 worker passed
$env:NOC_RUST_DOM='1'; cargo test --offline -j 1
  71 lib + 24 bin + 122 integration + 4 worker passed
cargo clippy --offline -j 1 --all-targets -- -D warnings  clean
`

---

## Session 52 - 2026-12-01

Made the interactive session run on the Rust DOM behind `NOC_RUST_DOM=1`.

- **Bindings:** innerHTML/outerHTML (Rust parse/serialize), innerText, style/setProperty, classList, dataset, reflected URL/string/boolean attributes, form control properties, focus/blur/click, matches/closest, MouseEvent/KeyboardEvent/FocusEvent/InputEvent, inline on* handlers, legacy _tag/_parent/_children/_text accessors.
- **Shim:** window events, location/history incl. hash navigation and history traversal, document.readyState/URL/baseURI/location, timers, performance.now, storage, and Rust-computed getComputedStyle/__computed_style__.
- **Fix:** element-scoped querySelectorAll now returns document order.
- **Coverage:** all 11 interactive unit tests pass under NOC_RUST_DOM=1; added a permanent Rust-DOM interactive snapshot/command test. Under NOC_RUST_DOM=1, 55/122 integration tests pass; failures identify missing shared runtime pieces (fetch, streams, Blob, Intl, observers/TreeWalker, HTML interface constructors, exact text formatting). Default engine remains the JS mock.

Verification:
`text
cargo test --offline -j 1
  69 lib + 24 noc bin + 122 integration + 4 worker passed
  2 ignored real-site tests passed (React + Svelte TodoMVC)
$env:NOC_RUST_DOM='1'; cargo test --offline -j 1 --lib interactive::tests -- --test-threads=1
  11 passed (Rust DOM interactive)
cargo clippy --offline -j 1 --all-targets -- -D warnings  clean
`

---

## Session 51 - 2026-12-01

Added the first Rust-DOM live pipeline path.

- **NOC_RUST_DOM=1** makes the non-interactive pipeline bootstrap the Rust DOM via handle-based bindings instead of the JS mock. A minimal runtime shim supplies window/location/URL/console/load hooks. Inline scripts mutate the Rust DOM and final text/rendered text come from Rust text_content + Stylesheet/LayoutTree.
- Test: inline script mutates the Rust DOM and renders through shared layout.
- Interactive TUI, fetch, modules, and full browser API coverage still use the JS mock; the next step is the interactive switchover.

Verification:
`text
cargo test --offline -j 1
  66 lib + 24 noc bin + 122 integration + 4 worker passed
  2 ignored real-site tests passed (React + Svelte TodoMVC)
cargo clippy --offline -j 1 --all-targets -- -D warnings  clean
`

---

## Session 50 - 2026-12-01

Expanded Phase 4 on the Rust DOM bindings.

- **MutationObserver:** childList/attributes/characterData records, subtree/filter support, takeRecords, disconnect, microtask delivery.
- **Custom Elements:** customElements.define/get/whenDefined/upgrade, constructor/connectedCallback/disconnectedCallback for created and upgraded parsed elements.
- **Shadow DOM basics:** attachShadow, shadowRoot, getRootNode, Rust-owned shadow root nodes. Slots and event retargeting are not implemented.
- Tests: mutation records, subtree/takeRecords, open shadow root, custom element lifecycle.

Verification:
`text
cargo test --offline -j 1
  65 lib + 24 noc bin + 122 integration + 4 worker passed
  2 ignored real-site tests passed (React + Svelte TodoMVC)
cargo clippy --offline -j 1 --all-targets -- -D warnings  clean
`

---

## Session 49 - 2026-12-01

Added event dispatch to the Phase 3 Rust DOM bindings.

- **Events:** Event/CustomEvent constructors, add/removeEventListener, dispatchEvent, capture/target/bubble phases, eventPhase, stopPropagation, stopImmediatePropagation, preventDefault, cancelBubble, once, target/currentTarget.
- Propagation paths are computed by Rust from the Rust parent chain; listener storage is keyed by stable node handle.
- Tests: capture/target/bubble ordering and stop/preventDefault/once.
- Still pending: live-engine switchover, MutationObserver, Custom Elements, Shadow DOM retargeting, Phase 7 text-mode layout consumption.

Verification:
`text
cargo test --offline -j 1
  61 lib + 24 noc bin + 122 integration + 4 worker passed
  2 ignored real-site tests passed (React + Svelte TodoMVC)
cargo clippy --offline -j 1 --all-targets -- -D warnings  clean
`

---

## Session 48 - 2026-12-01

Landed Phase 3 QuickJS DOM bindings as a handle-based spike.

- **src/dom/js_bindings.rs:** native Rust functions take integer node handles; Node/Element/Document prototypes and accessors are installed from JavaScript; wrapper identity is cached per handle; JavaScript mutations update the Rust document.
- Supported: createElement/createTextNode/createDocumentFragment, append/remove/insertBefore/replaceChild/remove, cloneNode, contains, textContent, attributes, id/className, nodeType/nodeName, parent/child/sibling/children/childNodes, querySelector/querySelectorAll, getElementById, body/head/documentElement, instanceof.
- Tests: JS mutations reach Rust; identity survives; parsed HTML queries/attributes/text; body identity/child lists; remove and fragment insertion.
- Still pending: live-engine switchover, Phase 4 (events, MutationObserver, Custom Elements, Shadow DOM on Rust), Phase 7 (Text Mode consuming layout).

Verification:
`text
cargo test --offline -j 1
  59 lib + 24 noc bin + 122 integration + 4 worker passed
  2 ignored real-site tests passed (React + Svelte TodoMVC)
cargo clippy --offline -j 1 --all-targets -- -D warnings  clean
`

---

## Session 47 - 2026-12-01

Continued the shared DOM/layout rewrite with Phase 6 layout.

- **src/dom/layout.rs:** mode-independent layout tree with block/inline text wrapping, basic box model (margin/padding/border), specified width/height, display:none handling, geometry, and revision-based invalidation.
- `LayoutTree::to_text_lines()` provides a first Text Mode consumer. Visual and Reader modes are not implemented, but both can now consume the same geometry.
- Tests: block stacking/wrapping, display:none, invalidation, and geometry assertions.
- Not done: flexbox/grid, advanced positioning, fragmentation, real text measurement, renderer integration, incremental layout.

Verification:
`text
cargo test --offline -j 1
  54 lib + 24 noc bin + 122 integration + 4 worker passed
  2 ignored real-site tests passed (React + Svelte TodoMVC)
cargo clippy --offline -j 1 --all-targets -- -D warnings  clean
`

---

## Session 46 - 2026-12-01

Continued the shared DOM/layout rewrite with Phase 5 CSS style computation.

- **src/dom/css.rs:** stylesheet parser with comments, declarations, !important, @media blocks, media conditions, specificity heuristic, inline styles, and computed style computation over the Rust DOM.
- Computed styles include inheritance, initial values, cascade ordering, and media-query gating. compute_style/compute_styles are mode-independent.
- Tests: rule parsing, cascade/specificity, inline style, media queries, inheritance, and !important over inline.
- Not done: full property set, layout consumption, live-engine integration, pseudo-elements, and full cascade/inheritance semantics.

Verification:
`text
cargo test --offline -j 1
  50 lib + 24 noc bin + 122 integration + 4 worker passed
  2 ignored real-site tests passed (React + Svelte TodoMVC)
cargo clippy --offline -j 1 --all-targets -- -D warnings  clean
`

---

## Session 45 — 2026-12-01

Continued the shared DOM/layout rewrite.

- **Phase 1 (Rust DOM core)** and **Phase 2 (html5ever conversion)** are
  complete and tested (`src/dom/`, 19 tests).
- **Phase 3 (QuickJS bindings)** was started as an experimental module, but a
  full binding set needs accessor/getter support and identity caching that are
  cleaner to implement after a small binding spike. The experimental module
  was removed from compilation rather than shipping partially working code.
  The next binding approach should expose Rust nodes through handle-based native
  functions and JS-defined accessors, or use a class-based rquickjs binding.
- **No live-engine migration occurred.** The JavaScript mock DOM remains the
  live document; the Rust core is additive and independently testable.
- **Phase 5 (CSS) and Phase 6 (layout)** are not started. The PRD order puts
  bindings before CSS, so the next milestone should be Phase 3 bindings.

Verification:

```text
cargo test --offline -j 1
  45 lib + 24 noc bin + 122 integration + 4 worker passed
  2 ignored real-site tests passed (React + Svelte TodoMVC)
cargo clippy --offline -j 1 --all-targets -- -D warnings  clean
```

---

## Session 44 — 2026-12-01

Started the shared DOM/layout rewrite with the PRD's first milestone: the
Rust-authoritative DOM core, not a layout prototype.

- **`src/dom/arena.rs`:** generational arena with slot reuse; stale ids cannot
  resolve to reused nodes.
- **`src/dom/node.rs`:** `NodeId { index, generation, document }`, Document,
  DocumentType, Element, Text, Comment, DocumentFragment, ShadowRoot; ordered
  bounded attributes; shadow-root host/mode metadata.
- **`src/dom/document.rs`:** traversal, append/insert/remove/replace, fragment
  insertion, cycle prevention, document child restrictions, text content,
  attribute normalization/limits, shallow/deep clone, cross-document import,
  `compareDocumentPosition`, mutation revision, node/depth/children/attribute/
  text limits.
- **`src/dom/parse.rs`:** `html5ever` → Rust `Document` conversion preserving
  structure, attributes, text, comments, doctype, template contents, malformed
  recovery, and limits.
- **`docs/adr/0002-rust-dom-core.md`:** architecture decision and migration
  boundary. The live engine still uses the JavaScript mock DOM; the Rust core
  is additive until QuickJS bindings land. This is a deliberate temporary
  two-representation state, not a completed migration.

Tests: 19 new `dom::` tests (arena reuse/stale ids, tree mutation/traversal,
cycles, document children, clone/import, text content, attributes/limits,
revision, document position, shadow roots, parser structure/malformed/limits).

Not done: QuickJS DOM bindings, live-engine switchover, Rust-core event/
MutationObserver/custom-element/Shadow DOM integration, CSS engine, layout,
text-renderer migration, visual/reader modes.

Verification:

```text
cargo test --offline -j 1
  45 lib + 24 noc bin + 122 integration + 4 worker passed
  2 ignored real-site tests passed (React + Svelte TodoMVC)
cargo clippy --offline -j 1 --all-targets -- -D warnings  clean
```

---

## Session 43 — 2026-12-01

Implemented the next state/runtime milestone from the honest status table.

- **Dedicated Web Workers:** `new Worker(url)` runs a classic script in its own
  QuickJS runtime on a 64 MiB-stack thread. Page↔worker messaging is JSON
  `postMessage`/`onmessage`/`addEventListener`; `terminate`, `close`,
  `importScripts`, timers, `fetch`, and a minimal `Response` are present.
  Worker messages feed the page event loop; page teardown stops only that
  page's workers (important because integration tests run in parallel).
- **Cache API basics:** `caches.open/has/delete/keys/match` and
  `Cache.put/add/addAll/match/matchAll/delete/keys`, with status/body/headers
  persisted through `localStorage`.
- **IndexedDB basics:** `indexedDB.open/deleteDatabase/databases`,
  `onupgradeneeded`, object stores, transactions, and
  `put/add/get/getAll/delete/clear/count` with `keyPath`/numeric
  `autoIncrement`, persisted through `localStorage`.
- **Tests:** worker round-trip, worker timer, Cache API put/match/delete, and
  IndexedDB object-store round-trip. Existing React/Svelte and worker-IPC
  suites still pass.

Honest limitations: JSON-only structured clone, no module/shared/service
workers or transferables; Cache API is exact-URL; IndexedDB lacks indexes,
cursors, key ranges, binary values, and accurate transaction completion.
Shared layout/visual/reader, CSS box model/cascade, AppContainer/Landlock,
downloads, and bfcache remain unimplemented.

Verification:

```text
cargo test --offline -j 1
  26 lib + 24 noc bin + 122 integration + 4 worker passed
  2 ignored real-site tests passed (React + Svelte TodoMVC)
cargo clippy --offline -j 1 --all-targets -- -D warnings  clean
```

---

## Session 42 — 2026-12-01

Started closing the persistence/state and event-fidelity gaps from the honest
status table.

- **On-disk HTTP cache.** Blocking text GETs for documents, scripts, modules,
  and stylesheets now use `NOC_PROFILE_DIR/http-cache` (or
  `NOC_HTTP_CACHE_DIR`). Cacheability honours `Cache-Control: no-store`,
  `Vary: Cookie/Authorization`, and `Set-Cookie`; stale entries revalidate with
  `ETag`/`Last-Modified`, and `304` reuses the body. Bounded by
  `NOC_HTTP_CACHE_MB` (default 128); `NOC_HTTP_CACHE=0` disables.
- **Persistent profile.** Persistent cookies save/load through
  `cookies.json`; `localStorage` saves/loads through `local-storage.json`.
  The TUI now creates a default profile directory
  (`%LOCALAPPDATA%\noc\profile`, `$XDG_DATA_HOME/noc/profile`, or a temp
  fallback) unless `NOC_NO_PROFILE=1`; library/tests stay in-memory unless
  `NOC_PROFILE_DIR` is set. Session cookies remain session-only.
- **Real event phases.** `addEventListener` now records `capture`; dispatch
  runs window→parent capture, target, then bubble with `eventPhase` 1/2/3,
  `stopPropagation`/`stopImmediatePropagation`, and `cancelBubble`.
  Non-bubbling events still run capture and target.
- **Tests.** Added cookie and `localStorage` profile round-trips, HTTP cache
  cacheability/header tests, a real 200→conditional 304 server test, and an
  event capture/target/bubble ordering test.

Still not done from the table: Worker, IndexedDB/Cache API/service
workers/bfcache, download manager, full CSS/box model, shared layout, visual
and reader modes, AppContainer/namespaces/Landlock. See
`NOC_ENGINE_COMPLETION.md`.

Verification:

```text
cargo test --offline -j 1
  26 lib + 24 noc bin + 118 integration + 4 worker passed
  2 ignored real-site tests passed (React + Svelte TodoMVC)
cargo clippy --offline -j 1 --all-targets -- -D warnings  clean
```

---

## Session 41 — 2026-12-01

Focused on the errors in the user's about.google/ChatGPT traces and the
missing browser surfaces behind them.

- **about.google now executes all six scripts with no script errors.** Fixed
  `document.currentScript.src` by implementing reflected URL attributes and
  `document.baseURI`; fixed webpack's "Automatic publicPath is not supported"
  by making `script.src`/`img.src`/`a.href` resolve absolute URLs; removed the
  `URL: relative URL without a base` and `split/substring of undefined` errors.
- **Runtime-inserted scripts execute.** Inline scripts run synchronously;
  classic external scripts use a new `__native_load_script__` bridge that
  fetches like a `<script>` (no fetch CORS) and defers evaluation/onload;
  module scripts use dynamic `import()`. This is required for rspack/webpack
  chunk loading and third-party tags.
- **Timer semantics.** `setTimeout(fn)` defaults to 0 ms;
  `clearTimeout(undefined)`/`clearInterval(undefined)` are safe; initial
  timers/microtasks use the load budget instead of the 3 s interactive budget.
  This removed the `Error converting from js 'undefined' into type 'f64'`
  errors on ChatGPT.
- **New DOM surfaces.** `DOMParser`, `IntersectionObserver`, `ResizeObserver`,
  indexable/iterable `classList`/`relList`/`attributes`, `navigator.userAgentData`
  and `connection`, and reflected script/link/form/input/textarea/media/meta
  attributes. `document.baseURI`/`URL`/`documentURI`, `window.self/top/parent/
  frames` are present.
- **ChatGPT host shim.** The Codex-shaped bundle calls
  `appInfo.getLocaleInfo()`, which its browser host lacks. A non-enumerable
  locale fallback on `Object.prototype` removes the rejection. ChatGPT now
  reaches `load` in ~11.9 s with no JS errors, but still renders no visible
  app text; it is **not functional**.
- **Diagnostics.** Bootstrap errors now include the real QuickJS message;
  console formatting expands `AggregateError.errors`/`cause`.
- **Tests/docs.** Added five integration tests for reflected URLs, runtime
  inline/external scripts, delay-less timers, DOMParser/observers, and
  classList; added `NOC_ENGINE_COMPLETION.md` updates and this honest status.

Verification:

```text
cargo test --offline -j 1
  22 lib + 24 noc bin + 117 integration + 4 worker passed
  2 ignored real-site tests passed (React + Svelte TodoMVC)
cargo clippy --offline -j 1 --all-targets -- -D warnings  clean
```

Not done: ChatGPT is still not functional; `Worker`, Windows
AppContainer/Linux namespaces/Landlock, shared layout, visual mode, and reader
mode remain unimplemented. See `NOC_ENGINE_COMPLETION.md` for the subsystem
matrix.

---

## Session 40 — 2026-12-01

Performance work requested after session 39, plus an honest engine audit.

- **Parallel module prefetch.** `prefetch_module_graph` scans external
  scripts/modules for static `import`/`export ... from` and literal dynamic
  `import()`, then BFS-fetches with a bounded thread pool
  (`NOC_MODULE_PREFETCH_THREADS`, default 8; `NOC_MODULE_PREFETCH=0` disables).
  Module count/byte/depth budgets and a deadline bound it. ChatGPT's 31-module
  graph fetched in ~5.9–6.4 s (bandwidth-bound).
- **Process-wide module source cache.** `ModuleSourceCache` reuses external
  script/module bytes across navigations (`NOC_MODULE_CACHE_MB`, default 64;
  `NOC_MODULE_CACHE=0` disables). It is an in-memory source cache, not an HTTP
  cache: no `Cache-Control`/`ETag`, no disk persistence, no CSS/image caching.
- **Bytecode cache removed.** An experimental `BytecodeCache` was written, but
  rquickjs 0.15 only supports `Module::write` after evaluation and QuickJS
  rejects that ("unsupported object class"); the pre-eval pointer is
  `pub(crate)`. Rather than ship dead code or unsafe hacks, bytecode caching is
  documented as blocked. Source caching is the mitigation.
- **Data-only DOM nodes.** `__make_element__` now allocates only data fields
  (`_tag`, `_attrs`, `_children`, ...) and copies the old accessor/method
  descriptors from a one-time template onto node/element prototypes. This
  removes a large per-node closure/function copy. It also restored Svelte 5
  TodoMVC, which enumerates `Element.prototype` to find settable properties.
- **Incremental snapshots.** After `Loaded`, updates carry a line
  `TextPatch` (`UiEvent::Patched`) and only changed element lists. The TUI
  applies patches by revision; tests cover insert/replace/delete round-trips
  and both background and command-driven updates.
- **`NOC_ENGINE_COMPLETION.md`** added: subsystem-by-subsystem
  implemented/tested/partial/planned status, risks, and next milestones. It is
  deliberately conservative and does not claim visual/reader/layout support.

Verification:

```text
cargo test --offline -j 1
  22 lib + 24 noc bin + 111 integration + 4 worker passed
cargo test --offline -j 1 --test real_site_test -- --ignored --test-threads=1
  2 passed (React + Svelte TodoMVC)
cargo clippy --offline -j 1 --all-targets -- -D warnings  clean
```

Known gaps remain: ChatGPT still fails at its app-level
`appInfo.getLocaleInfo` host bridge; `Worker` and AppContainer/namespaces/
Landlock are unimplemented; there is no shared layout engine, visual mode, or
reader mode.

---

## Session 39 — 2026-12-01

The apparent "interpreter is slow" problem was partly a build-profile bug:
`cargo run` used an unoptimized QuickJS/DOM engine. Fixes:

- **Dev/test profiles now use `opt-level = 2` with debug info.** This compiles
  QuickJS and the Rust bridges optimized, matching release behavior for
  interactive use. `cargo run` no longer needs `--release` for real pages.
- **CSS matching index.** Rules are bucketed by the rightmost id/class/tag and
  candidates are sorted by specificity/order. This removed the O(nodes × rules)
  scan; Google's main script fell from ~10.4 s to ~0.55 s (debug -O0) and to
  ~75 ms with optimized builds.
- **Separate load/snapshot budgets.** Initial scripts and snapshots get 15 s,
  interactive commands stay at 3 s. With optimized builds and the CSS index,
  these are safety caps rather than the normal path.
- **Google.com** now loads: ~0.94 s synchronous scripts, ~1.2 s to load event
  (dev opt-level 2), search box interactive.
- **ChatGPT** cold load: ~9.8 s synchronous scripts, ~11.8 s initial settle,
  no `page unresponsive`. It still hits the app-level
  `appInfo.getLocaleInfo` failure and renders its error page.
- **Control labels exclude `<script>`/`<style>` text**, fixing Google's
  style-in-button label dump.
- **Ctrl+C/SIGINT** exits via TUI teardown with a restored terminal.

```text
cargo test --offline -j 1
  21 lib + 24 noc bin + 109 integration + 4 worker passed
  2 real-site acceptance tests pass
cargo clippy --offline -j 1 --all-targets -- -D warnings  clean
```

---

## Session 38 — 2026-11-30

Closed the ADR's remaining isolation/policy gaps as far as the current OS
layers allow:

- **IPC hardening.** Length-prefixed frames (64 MiB cap), protocol handshake,
  bounded event queue, malformed/oversized-frame rejection. Worker env is
  scrubbed to OS essentials, proxies, and `NOC_*`.
- **Windows confinement.** Job Object now adds `ACTIVE_PROCESS=1` (no page
  child processes), per-job memory, die-on-unhandled-exception, and UI
  restrictions (clipboard/desktop/global atoms/display/exit).
- **Linux confinement.** `RLIMIT_CORE=0`, non-dumpable, `no_new_privs`, and a
  seccomp-BPF denylist for exec/process-creation, mount/namespace changes,
  ptrace, kernel modules/keyrings, and similar escape syscalls. Best-effort;
  `NOC_NO_SECCOMP=1` opts out.
- **Policy.** `NOC_ALLOWED_ORIGINS`, `NOC_BLOCK_PRIVATE_NETWORK=1`, HTTP(S)
  fetch / file-navigation rules, CORS per redirect hop, SameSite Strict/Lax
  suppression on cross-site subresources.
- **WebSocket.** Real ws/wss client over tokio-tungstenite with text/binary,
  ping/pong, close/error, policy checks.
- **Custom elements.** `customElements.define/get/whenDefined/upgrade`,
  constructor path via `Reflect.construct`, connected/disconnected/
  attributeChanged callbacks, in-place upgrade for already-parsed trees.
- **CSS depth.** `:not`/`:is`/`:where`, `~`, attribute operators, `:empty`,
  of-type and nth-last variants, and a parenthesis-aware selector splitter.

Still not implemented, and explicitly not claimed: Windows
AppContainer/restricted token, Linux namespaces/Landlock, and `Worker`.

Follow-up fixes after `google.com` failed at the 3 s budget:

- Initial page scripts and snapshots now have separate 15 s budgets
  (`NOC_LOAD_SCRIPT_BUDGET_MS`, `NOC_SNAPSHOT_BUDGET_MS`) while interactive
  commands/timers stay at 3 s.
- CSS rule matching is indexed by the rightmost id/class/tag. Google's main
  bootstrap script dropped from ~10.4 s to ~0.55 s and synchronous scripts from
  ~12.2 s to ~2.1 s; the page now loads and is usable.
- Control labels exclude script/style text (Google puts a `<style>` inside a
  button, which previously dumped CSS into the button label).
- Windows Ctrl+C / Unix SIGINT now exits through the normal TUI teardown path
  (terminal restored, clean exit) instead of terminating mid-frame.

```text
cargo test --offline -j 1
  21 lib + 24 noc bin + 109 integration + 4 worker passed
  2 ignored real-site tests (React/Svelte TodoMVC) pass
cargo clippy --offline -j 1 --all-targets -- -D warnings  clean
```

---

## Session 37 — 2026-11-30

Finished the P0/P1 review list and added DOM compatibility needed by real SPAs:

- **Networking rules.** Cross-origin `fetch` now sends `Origin`, performs
  preflight for non-simple requests, enforces CORS response headers, and
  applies credential rules (cookies omitted for default/omit; `include`
  requires exact origin + ACAC). `AbortSignal` cancels native requests with
  `AbortError`. Concurrent fetches (`NOC_FETCH_MAX_CONCURRENT`, 64) and
  redirects (`NOC_MAX_REDIRECTS`, 10) are bounded. Fetch accepts only HTTP(S);
  navigation blocks `javascript:`/`data:` and remote→file.
- **Hash routing and history.** Same-document hash navigation updates
  URL/history and fires `hashchange` + `popstate` without reloading.
  `history.pushState/replaceState/go/back/forward` are real; the TUI maps
  `[`/`]` and Alt+Left/Right to in-page history.
- **Real TodoMVC acceptance.** Added `tests/real_site_test.rs` (ignored):
  React and Svelte builds pass add → double-click edit → complete →
  Active/Completed → history back/forward → delete.
- **Svelte 5 compatibility.** Installed Node/Element/Text accessor descriptors
  on prototypes, added runtime `innerHTML` fragment parsing, `cloneNode`/
  `importNode`, `composedPath()`, reflected `hidden`/`isContentEditable`,
  `HTMLMediaElement`, and double-click/label/contenteditable interaction.
- **Correct innerText.** Removed stale per-parent text accumulation; body text
  is recomputed from the live tree after mutations, so removed React/Svelte
  nodes disappear from snapshots.

```text
cargo test --offline -j 1
  21 lib + 24 noc bin + 106 integration + 2 worker passed
  2 ignored real-site tests (React/Svelte TodoMVC) pass when run explicitly
cargo clippy --offline -j 1 --all-targets -- -D warnings  clean
```

Still open: Workers, WebSocket, custom-element lifecycle, full CORS
redirect-hop fidelity, SameSite request context, deeper CSS.

---

## Session 36 — 2026-11-30

Executed the P0 list from the review:

- **Real page isolation.** `noc` now spawns `noc --page-worker <url>`; the TUI
  and engine only exchange line-delimited JSON commands/events. Worker stdout
  is protocol-only, stderr is diagnostics. Drop sends `Quit`, waits 500 ms,
  then kills. A crash becomes a recoverable UI error; `r` reloads. Windows uses
  a Job Object with a memory cap and kill-on-close; Unix applies `RLIMIT_AS`
  (and opt-in `RLIMIT_CPU`). The engine runs on a large-stack worker thread.
  New tests: `tests/worker_test.rs` (real child process, orphan guard).
- **Module lifecycle.** Module completion is the evaluation promise settling.
  `load` now waits for pending async modules bounded by
  `NOC_MODULE_SETTLE_MS` (default 1000 ms). Rejections are recorded but do not
  block; deadline expiry records `module-settle-deadline` and proceeds. Tests
  cover readiness ordering, rejection, never-resolving deadline, and the
  interactive driver path.
- **Cookie model.** Replaced `reqwest::cookie::Jar` with a custom RFC 6265
  store so `document.cookie` reflects server cookies while hiding `HttpOnly`
  ones. Tests cover Path/Domain/Secure/SameSite/expiry/deletion, redirects,
  and cross-origin isolation; loopback is treated as a secure context.
- **Native POST forms.** POST is actually sent (`urlencoded`, `multipart`,
  `text/plain`), follows redirects, and renders 4xx/5xx bodies. End-to-end test
  asserts the method, content type, body, redirect target, and error page;
  `preventDefault()` still cancels.
- **Bounded storage.** `localStorage` now enforces per-item (1 MiB),
  per-origin (5 MiB), and total (50 MiB) quotas and throws
  `QuotaExceededError`. Disk persistence is explicitly deferred.
- **Profiling.** Added `NOC_TRACE_TIMING=1` phase timings and per-script/module
  fetch timings.

ChatGPT profile (30 s budget, 37 modules, 1024 MiB heap):

| Phase | Time |
|---|---|
| HTML parse | 13 ms |
| Bootstrap JS | 783 ms |
| Module fetches (serial) | 9,182 ms total |
| Inline app module #5 | 19,978 ms |
| Initial settle + load | 22,925 ms |
| Peak heap | ~203 MiB |

The bottleneck is serial module fetch + parse/eval, not DOM construction.
ChatGPT reaches `Done` with this budget but still logs
`cannot read property 'status' of undefined` and renders no app text.
It remains non-functional.

```text
cargo test --offline     17 lib + 24 noc bin + 105 integration + 2 worker passed
cargo clippy --offline --all-targets -- -D warnings  clean
```

---

## Session 35 — 2026-11-30

Continued the PRD-facing engine work after the ChatGPT API chain:

- **Shared cookie jar.** Page fetches, external scripts/module fetches, and the
  async `fetch()` bridge now share a process-wide `reqwest::cookie::Jar`.
  `Set-Cookie` persists across requests and navigations; `document.cookie`
  writes are also added to the jar. Added `reqwest`'s `cookies` feature.
- **Persistent localStorage.** A process-wide, origin-scoped store backs
  `localStorage` across page loads. Inline `run_pipeline(html)` (no origin)
  keeps the old per-context store, so tests stay isolated.
- **Window environment surface.** Added viewport dimensions,
  `devicePixelRatio`, `screen`, `visualViewport`, `matchMedia` width/orientation
  evaluation, `getComputedStyle` (display/visibility/custom properties),
  `queueMicrotask`, `requestIdleCallback`, richer `navigator`, document
  visibility/focus, and `document.fonts`.
- **Top-level await modules no longer deadlock.** If a module promise is still
  pending after `drain_jobs`, the engine attaches a JS watcher and returns to
  the event loop instead of calling `promise.finish()` (which deadlocked on
  async modules). Rejections are recorded/logged asynchronously.
- **Teardown GC fix.** Pending module promises are deleted and `Runtime::run_gc`
  runs on both success and error paths before the context drops, fixing the
  `gc_obj_list` assertion seen at script #5.

ChatGPT status after these changes: with a 10 s script budget it reaches
`page unresponsive` while executing the app's inline module; with the budget
disabled it remains in Loading beyond 25 s with no fetch traffic. The wall is
now heavy execution/app state and performance, not missing browser primitives.
It is still not functional.

```text
cargo test --offline     11 lib + 24 noc bin + 97 integration passed
cargo clippy --offline --all-targets -- -D warnings  clean
```

---

## Session 34 — 2026-11-30

Started from the concrete ChatGPT failure rather than adding surface area. I
fetched the failing minified module and read the exact failing call site, then
fixed each missing API in order.

Fixed (each with an integration test):

- **URLSearchParams** was missing `delete`/`append`/`getAll`/`entries`/`keys`/
  `values`/`forEach`/`size`/`sort` and iterable/record constructors. This was
  the original `not a function` at `617936...js:184:3925` (`i.delete(...)`).
- **Shadow DOM basics**: `Element.prototype.attachShadow`, `ShadowRoot`,
  `shadowRoot`, `getRootNode`, `Node.*_NODE` constants, basic
  `assignedNodes`/`assignedElements`. Fixes the scoped-custom-element
  registry polyfill's `attachShadow.__origAttachShadow` crash.
- **MessageEvent / ErrorEvent / PromiseRejectionEvent**.
- **WritableStream / TransformStream** with ordered writer queues and
  transform/flush support.
- **Request / Response / Headers**, and `fetch(input, init)` now sends
  method, headers, and body, and exposes response headers. Added
  `NOC_TRACE_FETCH=1` request/status logging.
- **Live `attributes` NamedNodeMap** (Proxy-backed, not a stale snapshot),
  `relList.supports`, `toggleAttribute`, common element methods
  (`matches`/`closest`/rects/visibility/animate), and
  `style.setProperty`/`removeProperty`/`getPropertyValue`.
- **setInterval / clearInterval** with repeating timers and cancellation.

Current ChatGPT status: the module graph now executes 33 modules / ~21.9 MB
and the page reaches **application-level** failures instead of basic missing
browser APIs. Current remaining errors are `getLocaleInfo` (app host bridge),
`status` of undefined in app state, and occasional stack exhaustion. It is not
functional yet; these are app-integration/state issues, not leaf stubs.

```text
cargo test --offline     11 lib + 24 noc bin + 91 integration passed
cargo clippy --offline --all-targets  clean
```

---

## Session 33 — 2026-11-30

Six tracks:

- **A — wrapping.** The TUI now builds visual rows by wrapping document lines
  to the terminal width. Scroll is in visual rows; each visual row carries
  owner ranges `(start col, end col, element)` so mouse clicks on wrapped
  continuation rows still activate the right element. Focus visibility maps
  the focused document line to its first visual row. Long-link capture showed
  4 visual rows from one label; the wrapped-second-row click test activates
  element 1.
- **B — images.** `<img alt="...">` renders `[image: ...]`; missing/empty alt
  renders `[image]`. Links whose only content is an image keep the alt text in
  the link label.
- **C — live CSS.** Class and `style.display` changes already flow through
  `__dom_version__` → background snapshot → CSS cache invalidation. Proven by
  a real session test and a TUI capture where both texts disappear and
  `KEEP_TEXT` remains.
- **D — modules.** Circular A↔B imports evaluate (`ab`), dynamic `import()`
  resolves (`dynamic:ok`) and rejects catchably (`caught:...`), and module
  failures are recorded in `__noc_errors__` and logged. Static evaluation
  errors are reported through the Rust result.
- **E — promises/teardown.** Unhandled rejections are logged as
  `[js unhandled rejection] Error: ...`. A navigation test proves a 500 ms
  timer scheduled on page A never fires `/leak` after navigating to B.
- **F — time budget.** QuickJS gets an interrupt-handler deadline
  (`NOC_SCRIPT_BUDGET_MS`, default 3000; `0` disables). Tight loops are
  interrupted as `Error: interrupted` and surface as a recoverable
  `page unresponsive` error. Module-download time inside eval is added back to
  the budget. Real TUI capture stays alive and shows the error.

Real outputs:

```text
cycle:      ab
dynamic:    dynamic:ok
dyn error:  caught:Error loading module '.../missing.js': HTTP 404
bad page:   errors:1:Error: boom
rejection:  [js unhandled rejection] Error: unhandled-boom
budget:     page unresponsive: synchronous JavaScript exceeded the time budget
wrapped:    [1] wrapped-link-text ... (4 visual rows)
```

Tests: wrapping mouse/focus/resize, image alt (one-shot + interactive), live
class/style rerender, circular/dynamic/static module errors, unhandled
rejection counter, navigation teardown, tight-loop interruption.

```text
cargo test --offline     11 lib + 24 noc bin + 79 integration passed
cargo clippy --offline --all-targets  clean
```

`--demo` TodoMVC still exits 0 with add → complete → delete (Clear completed).

---

## Session 32 — 2026-11-30

Five tracks:

- **A — mouse.** `EnableMouseCapture` (WinAPI on Windows, ANSI elsewhere)
  plus left-click hit-testing: terminal row → document line, column → the
  element whose `[n]` marker/label span contains it. Clicks call
  `focus_index` + `activate`, the existing keyboard path. Wheel scrolls three
  lines. Plain-text clicks are no-ops.
- **B — terminal.** Resize recomputes viewport/scroll and clears. `/` find mode
  highlights matches, `Enter` jumps to the next, `Esc` clears. `y` yanks the
  visible viewport via OSC 52 (hand-rolled base64, no crate). Mouse/find
  columns use `unicode-width`, not bytes. Horizontal wrapping is explicitly
  deferred (long lines clip).
- **C — CSS.** Descendant, `>`, and `+` combinators; specificity ordering;
  `:first-child`/`:last-child`/`:nth-child(an+b|odd|even)`; custom properties
  and `var()` for `display`/`visibility`. Rule matching is shared with
  `querySelector(All)`. Deferred: full cascade/importance, media queries,
  pseudo-elements, `~`.
- **D — MO-1..MO-6.** `replaceChild`/`append`/`prepend`/`before`/`after`;
  record `previousSibling`/`nextSibling`; `style.x =` attribute records;
  `textContent` replacement text-node record; FILTER_REJECT prunes;
  TreeWalker descends through skipped nodes. MO-7 stays deferred because
  Shadow DOM itself is not built.
- **E — fragments/templates/Range.** Fragment children move and clear on
  insert; parsed `<template>.content` lives in a separate contents document
  (html5ever `template_contents`); minimal Range/Selection singleton.
  Fragment `querySelector` is now scoped correctly (nodeType 11).

Real TUI capture (local page; external CSS hidden items absent):

```text
# Track C
VIS_A
VIS_ID
- VIS_ONE
VIS_VAR
你 好  🙂  unicode 世 界
FRAG
TPL_B|0|你 好  🙂  unicode 世 界
```

Tests added: mouse hit/activation/no-op/wheel, wide-char columns, search
jump, visible-yank extraction, base64+OSC 52 bytes, resize, CSS combinators
and specificity, querySelector combinators, mutation records, TreeWalker
reject/siblings, fragments/template, Range/Selection.

One behavior change surfaced: with descendant selectors now correct,
TodoMVC's per-item `.destroy` button is hidden by its `:hover` CSS (no hover
support), so the demo's delete step uses the visible **Clear completed**
button instead. Add → complete → delete still passes end to end; the final
screen shows the empty list.

```text
cargo test --offline     10 lib + 19 noc bin + 69 integration passed
cargo clippy --offline --all-targets  clean
```

---

## Session 31 — 2026-11-30

Verified the three rendering tasks from Session 30 are still present and
passing, then added two low-risk performance items:

- **Shared line buffers.** `App.lines` and `HistoryEntry.lines` are now
  `Arc<[String]>`. Pushing a page onto the Back stack is an `Arc::clone`
  (O(1)) instead of copying up to 4 MiB of `String`s. New test asserts
  `Arc::ptr_eq` between the live buffer and the history entry.
- **mimalloc.** Added `mimalloc 0.1` and installed `MiMalloc` as the TUI
  binary's global allocator.
- **QuickJS heap cap.** `new_js_runtime` now calls
  `Runtime::set_memory_limit`, default **512 MiB**, override with
  `NOC_JS_HEAP_MB` (`0` disables). Script/module heap exhaustion is detected
  from the engine's `out of memory` error and returned as a recoverable
  `page too heavy: ...` error; the TUI stays alive and displays it. Errors
  whose heap usage is ≥95% of the cap are annotated the same way.
- **Explicit error preservation.** A session `Error` event followed by
  channel disconnect used to be overwritten by "session stopped
  unexpectedly"; the generic message now only replaces `Loading`.

Real check with `NOC_JS_HEAP_MB=8` and an infinite allocator script:

```text
Error: page too heavy: JavaScript heap limit reached (~7 MiB used of 8 MiB).
       Raise NOC_JS_HEAP_MB or try a lighter page.
```

`PERFORMANCE_BACKLOG.md` records the unimplemented proposal (prefetch, asset
cache, bytecode cache, bfcache, lazy DOM, streaming parse, delta snapshots,
process isolation) with tradeoffs. Bytecode caching is flagged as requiring a
`rquickjs-sys`/upstream patch and an explicit decision.

```text
cargo test --offline     10 lib + 11 noc bin + 63 integration passed
cargo clippy --offline --all-targets  clean
```

---

## Session 30 — 2026-11-30

Three text-rendering tasks:

1. **Background DOM mutations re-render automatically.** The DOM mock now keeps
   a monotonic `__dom_version__` counter bumped by every tree mutation
   (`textContent`/`innerText`, attributes, childList) and by `.style` writes
   (lazy `Proxy`, so no per-node cost until `style` is touched). The session
   loop checks the counter on its idle tick and pushes an `Updated` snapshot
   when it changes, coalesced to at most one push per **80 ms**. No keypress is
   required. Real capture of a timer mutation showed `before` → `after` on
   screen with no input.
2. **Semantic structure.** Both renderers now emit:
   - headings: `#`, `##`, … `######`
   - list items: `- ` for `<ul>`, `1. `, `2. ` … for `<ol>`, two-space nesting
   - table rows: one line per `<tr>`, cells joined with ` | `
   Interactive controls inside table cells are still registered (`[n]`).
3. **External stylesheets.** `<link rel="stylesheet" href="…">` is fetched
   (relative and absolute URLs, `file://` too) and appended to the same CSS
   text used by inline `<style>`, so `display`/`visibility` rules apply
   identically. Caps: 16 sheets / 8 MiB total / 2 MiB each. `disabled`,
   non-`text/css`, and print-only `media` sheets are skipped.

Real TUI capture (local HTTP server, external CSS, timer mutation, no input):

```text
# Top heading
## Second heading
visible CHANGED
- alpha item
- beta item
  - nested item
1. first step
2. second step
Name | Age
```

`SMOKING GUN` / `HIDDEN2` (hidden by the two external stylesheets) were absent.

Tests added: background mutation pushes `Updated` over the real session loop,
semantic rendering in both renderers, and external-CSS display rules over real
HTTP. TodoMVC `--demo` still completes add → complete → delete (exit 0).

```text
cargo test --offline     8 lib + 10 noc bin + 63 integration passed
cargo clippy --offline --all-targets  clean
```

---

## Session 29 — 2026-11-30

Latency/resource work on the page-session side (the TUI input path was
addressed in Session 28):

- **First paint before settle.** Added `InteractiveDriver::on_preview`, called
  after DOMContentLoaded and before the bounded timer/fetch settle. The session
  sends `UiEvent::Preview` and the TUI paints the static shell while slow
  modules load. Previews are text-only: element indices are not interactable
  until the real `Loaded` snapshot arrives, so no stale commands are sent.
- **Instant Back.** The back stack now stores the rendered lines, elements,
  focus and scroll of the previous page (bounded to 6 entries / 4 MiB each /
  12 MiB total; oversized pages are not cached). `b` repaints the cached page
  immediately, then refreshes it in the background, restoring focus when the
  fresh snapshot arrives.
- **Shared blocking HTTP client.** Page, script and module fetches now use one
  process-wide `reqwest::blocking::Client`, so TLS sessions and pooled
  connections are reused across navigations and Back. The async `fetch()`
  client stays per-pipeline because sharing it across short-lived runtimes (as
  tests do) strands pooled connections.
- **Teardown leak fixed.** JS globals hold `Rc` clones of the event-loop
  state; pending timers/fetches kept `Persistent` callbacks alive past context
  teardown. This tripped QuickJS's `gc_obj_list` assertion in an interactive
  test and leaked per-page state across navigations. Pending timers, fetches,
  reads and streams are now cleared while the context is still alive.
- Keys while `Loading` are limited to quit and scrolling; activation/focus/
  back keys are ignored until the page has settled.

New tests: preview-before-settle (with a far-future timer), cached-back
restoration, oversized-history rejection, and non-interactive preview gating.

```text
cargo test --offline     8 lib + 10 noc bin + 59 integration passed
cargo clippy --offline --all-targets  clean
```

---

## Session 28 — 2026-11-30

Measured and fixed the remaining TUI responsiveness bottlenecks:

- **Input loop**: 100 ms poll + one event per loop → **16 ms poll** and drain
  all queued key events. `KeyEventKind::Repeat` is now accepted.
- **Focus path**: every focus move did a full session round-trip + 500 ms pump
  + snapshot. Focus commands now dispatch JS focus but skip the pump/snapshot;
  local highlight moves immediately.
- **Command pumps**: 500 ms → **30 ms**; session wake-up poll 50 ms → 10 ms.
- **Initial settling**: interactive pump now stops waiting for timers due more
  than **100 ms** in the future (30 ms per command). Far-future timers stay
  pending, so a 30-minute heartbeat no longer makes a page look frozen.
- **Rendering**: interactive renderer tracks line numbers with a counter instead
  of `out.split('\n')` per element; TUI redraws only when dirty (plus loading
  animation), instead of every 16 ms.
- **Draw cost is now O(viewport), not O(document)**: the TUI used to build a
  styled `Line` for every line in the page on every redraw (tens of thousands
  of allocations on large pages) and then let `Paragraph::scroll` clip it. It
  now slices only the visible line window before building rows, so PageUp/PgDn
  and scroll keys stay flat regardless of page size.
- **Loading feedback**: status shows elapsed load seconds.
- **Back navigation**: added a back stack; `b` reloads the previous page through
  `Command::Navigate`. No forward history yet.
- Legend now includes `b back`.

Measured real runs:

```text
TodoMVC --smoke:   1.68 s (includes 0.8 s smoke hold)
chatgpt --smoke:  15.45 s (metadata fetch + 20 MB module graph + parse)
```

chatgpt is now dominated by module downloading/parsing, not timer waits or
input handling. Further gains there require a module/source cache, early shell
rendering, or process/worker prefetch — a larger change than this pass.

```text
cargo test --offline     8 lib + 8 noc bin + 58 integration passed
cargo clippy --offline --all-targets  clean
```

---

## Session 27 — 2026-11-30

Root causes found in the TUI input path:

1. **100 ms polling + one event per loop** made navigation feel sluggish.
   Now the TUI polls every **16 ms** and drains all immediately available
   events in one loop iteration.
2. **Key repeat events were ignored** (`KeyEventKind::Repeat` was dropped), so
   holding a navigation key often did nothing. `Press` and `Repeat` are now
   both accepted.
3. **Every focus change triggered a full session round-trip**: command →
   500 ms pump → full DOM snapshot → redraw. Focus commands now update the
   JS focus event but **skip the pump/snapshot**; the TUI moves focus locally
   immediately. Other commands still snapshot.
4. **Post-command pumps were capped at 500 ms**, allowing the command queue to
   back up. Reduced to **30 ms** per command; the session wake-up poll is
   **10 ms**. The initial 2 s settle remains.
5. Numbers now show a dedicated `JUMP to #N` status, auto-commit after 700 ms
   or on Enter. `Esc` cancels the jump and does not quit; `q`/`Ctrl+C` quit.

TodoMVC `--demo` still passes (add → complete → delete) and the legend is
visible. Tests:

```text
cargo test --offline     8 lib + 7 noc bin + 58 integration passed
cargo clippy --offline --all-targets  clean
```

---

## Session 26 — 2026-11-30

- Fixed numbered focus jumps:
  - Digits accumulate in a visible `JUMP to #N` status line.
  - `Enter` jumps immediately; if no further digit is typed, the jump also
    auto-commits after **700 ms**.
  - `Esc` cancels a pending jump.
- Fixed `Esc` closing the program:
  - In navigation mode `Esc` now only cancels a pending jump (or does
    nothing); it no longer quits.
  - In input mode `Esc` still exits input mode.
  - `q` / `Ctrl+C` remain the quit keys.
- Updated the persistent legend:
  `0-9 jump (Enter)` and `Esc back/cancel`.
- Added `number_jump_and_esc_do_not_quit` test covering multi-digit jump,
  auto-commit, and Esc cancellation/non-quit.
- Real `noc --demo` run shows the updated legend and still exits cleanly with
  terminal restoration.

```text
cargo test --offline     8 lib + 7 noc bin + 58 integration passed
cargo clippy --offline --all-targets  clean
```

---

## Session 25 — 2026-11-30

- Added a persistent two-line key legend at the bottom of `noc`, always visible
  in loading/done/error states:
  - `Tab/Shift+Tab/n/p focus   0-9+Enter jump   Enter/Space activate   s submit`
  - `j/k/Up/Down scroll   PgUp/PgDn page   Home/End   Esc exit input   q quit`
- The legend shares the bottom 3-row block with the status line (status first,
  then two legend rows), so it does not rely on spare terminal height.
- Confirmed the plain entry point: `noc <url>` is the real interactive session.
  `--demo` and `--smoke` are optional automation modes, not required.
- Real run check with plain `noc https://todomvc.com/examples/react/dist/`
  showed `Loading`, the TodoMVC content, the status line, and both legend rows.
- Tests updated for the reduced content height (7 rows in a 10-row test
  terminal) and legend presence.

```text
cargo test --offline     8 lib + 6 noc bin + 58 integration passed
cargo clippy --offline --all-targets  clean
```

---

## Session 24 — 2026-11-30

### Unification

The live interactive session now uses the **same engine** as the one-shot
pipeline; the parallel interactive runtime is gone.

- `run_pipeline_inner_ext(html, base_url, load_external, extra_js, driver, settle_budget)`
  is the shared path.
- `pump_events(...)` was extracted from the old inline event loop and is used
  both for the initial settle and after every interactive command.
- `execute_script_tags(...)` handles external `<script src>` fetching,
  `type="module"`, `import`/`export` detection, `install_module_loader`, and
  classic script evaluation. It replaces the old inline-only script loop for
  URL mode.
- `InteractiveDriver` is a narrow trait: `on_ready(ctx, navigation, pump)`.
  The page keeps its DOM/JS state alive; the driver runs the command loop.
- `run_interactive_page(html, base_url, driver, extra_js)` opens the shared
  engine with the interactive JS layer.
- `interactive::run_session` now only fetches HTML and drives
  `run_interactive_page`; it no longer owns a QuickJS runtime, stubbed
  `fetch()`, or a separate timer/MessageChannel queue.
- Real fetch/streaming, timers, and module loading now apply to interactive
  pages. TodoMVC React uses the pipeline's real `setTimeout` scheduler path.

### Bounded interactive settling

- Initial interactive settle is capped at **2 s** wall clock; each
  post-command pump at **500 ms**. Far-future timers are left pending rather
  than stretching the TUI. This is a responsiveness bound on the shared
  engine, not a separate timer implementation.
- One-shot `run_pipeline*` keeps its existing unbounded settle behavior.

### Acceptance

- **TodoMVC interactive test unchanged and passing**:
  `noc --demo https://todomvc.com/examples/react/dist/` exits 0; the key-path
  frames show `[3] [ ] Test todo` → `[3] [x]` with `0 items left!` → the todo
  deleted, final `2/2` elements. Terminal restored (`?1049l`/`?25h`).
- **chatgpt.com interactive smoke** (`noc --smoke`, 200 modules / 80 MiB /
  depth 32) loads through the real module loader and reaches the same blocker
  as the one-shot probe:

  ```text
  [noc-spike] module promise error: Error: not a function
      at <anonymous> (https://chatgpt.com/cdn/assets/617936.3424c914d5.js:184:3925)
      ...
  [smoke] url=https://chatgpt.com/ lines=1 elements=0
  [smoke] no text input found
  ```

  No stub-specific errors; no new blockers. The page does not reach a message
  input at the current module/API gap, which is expected.

### Tests / checks

```text
cargo test --offline
  8 lib + 6 noc bin + 58 integration passed

cargo clippy --offline --all-targets
  clean
```

`examples/interactive_todo.rs` was removed because its `Page` wrapper no longer
exists; the TUI `--demo`/`--smoke` paths and session-based interactive tests
cover the same behavior.

---

## Session 23 — 2026-11-30

### Interactive live session

Added `src/interactive.rs` with a live `Page` that keeps the QuickJS context,
DOM, listeners, and React state alive between keypresses. It reuses the shared
DOM mock, event dispatch, `location.href` navigation bridge, URL/crypto
bridges, and a JS timer/MessageChannel queue. The one-shot pipeline is
unchanged.

Scoped down in the live session:

- `fetch()` is a never-resolving stub (the one-shot pipeline keeps real fetch).
- External module scripts with imports are not loaded; classic TodoMVC bundles
  work.
- No contenteditable/double-click editing.
- Form POST is constructed and reported but not sent; GET navigates.

### Link discovery + numbering

`__interactive_render__()` walks the DOM and emits:

```text
[1] [What needs to be done?]
[2] [ ] Toggle All Input
[3] [ ] Test todo[4]
```

Links/buttons get `[n]`, text inputs/selects/textarea get `[n] [value]`,
checkboxes/radios get `[n] [ ]` / `[n] [x]`. Hidden/disabled controls are
skipped. Each marker has an element descriptor (tag/type/name/id/label/value/
checked/selectedIndex/options/line).

### Focus + selection

- `Tab` / `Shift+Tab`, `n` / `p` move focus; digits + `Enter` jump to a number.
- The focused element's rendered line is highlighted (`DarkGray` background).
- The TUI sends `Command::Focus(n)` so the page's `focus`/`focusin` events run.
- Status line shows `focus #i/n <tag> <label> | NAV/INPUT`.

### Activation / input / controls

- Link/button `Enter`/`Space` dispatches a real `click` and follows
  `location.href` if not prevented.
- Text input/textarea `Enter` enters input mode; typed characters update
  `.value` through the DOM and dispatch `input`; `Backspace` edits; `Enter`
  commits + submits; `Esc` returns to nav.
- Checkbox/radio `Space` toggles `checked`, dispatches `click`, `input`, and
  `change`; radio siblings are unchecked.
- Select `Enter`/`Space` cycles options and dispatches `input`/`change`.
- Buttons dispatch `click`; submit buttons submit their form.
- Added form-control DOM properties (`value`, `checked`, `selected`,
  `selectedIndex`, `options`, `form`, `type`, `name`, `disabled`).
- Added `KeyboardEvent`, `document.activeElement`, `element.focus()`/`blur()`
  with `focus`/`focusin`/`blur`/`focusout`, and a `getSelection` stub needed by
  React's change plugin.
- Fixed element-scoped `querySelector`/`querySelectorAll` (previously searched
  the whole document, which broke TodoMVC checkbox labels).

### Form submission

- Dispatches a real cancelable `submit` event; `preventDefault()` is respected.
- Serializes successful controls (named, enabled, checked checkbox/radio,
  select/textarea, submitter included) with form-urlencoded encoding.
- GET appends the query and navigates; POST is constructed/reported but not
  sent.
- Tests cover GET serialization + navigation and prevented submit.

### TodoMVC acceptance (real TUI output)

`noc --demo https://todomvc.com/examples/react/dist/` drives the real key path
(focus → Enter → type "Test todo" → Enter, Space on the item checkbox, Enter on
Delete). Reconstructed frames from the captured ANSI:

```text
[1] [ ] Test todo
1 item left!
Done ... | 22 lines | focus #3/8 input Test todo | NAV [enter (no form)]

[3] [x] Test todo
0 items left!
[8] Clear completed
Done ... | 24 lines | focus #4/9 button Delete todo | NAV [checked ]

todos
[1] [What needs to be done?]
Double-click to edit a todo
...
Done ... | 10 lines | focus #2/2 a TodoMVC | NAV [click button]
```

Exit code 0; terminal restored with `?1049l` / `?25h`. Add → complete → delete
all worked through the live session and TUI key handler.

### Tests

- 4 new lib tests in `interactive::tests`: form GET serialization/navigation,
  prevented submit, input/toggle/link commands, select change.
- 6 TUI tests: rendering/status, line/page scroll, focus + input command path,
  demo/quit keys, loading/error, page-size minimum.
- 2 new integration tests: element-scoped querySelector, form-control
  properties.
- Total: 8 lib + 6 bin + 58 integration.

### Security ADR

Added `docs/adr/0001-page-isolation.md` (architecture only, no implementation).
It compares:

- page-level resource budgets (cheap, partial, not a security boundary),
- process-per-page isolation (expensive, thorough, crash containment),
- WASM-sandboxed JS execution (middle ground, high rewrite cost).

Recommendation: **process-per-page**, self-spawned from the same binary, with
page-level budgets as mandatory defense-in-depth. Staged path: worker split →
OS confinement (Windows Job Objects / Linux rlimits+seccomp) → network/file
policy → optional WASM inner sandbox later.

### Verification

```text
cargo test --offline
  8 lib + 6 noc bin + 58 integration passed

cargo clippy --offline --all-targets
  clean
```

---

## Session 22 — 2026-11-30

### Minimal interactive reader

Added `ratatui 0.30` + `crossterm 0.29` and a new `noc` binary
(`src/bin/noc.rs`). The existing `noc-spike` binary is unchanged.

Behavior:

- `noc <url>` loads one URL in a background thread via
  `run_pipeline_render_from_url` (unchanged).
- The terminal switches to the alternate screen and shows the extracted visible
  text in a full-height/full-width `Paragraph`.
- Keys: `j`/`Down` and `k`/`Up` scroll one line; `PageDown`/`PageUp` scroll one
  page; `Home`/`End` jump; `q`, `Esc`, and `Ctrl+C` quit.
- The bottom status line shows `Loading <url>…` or
  `Done <url> | N lines | scroll X/Y | q quit`, or the load error.
- Scroll positions clamp to the bottom; page size is `max(viewport - 1, 1)`.
- Out of scope as requested: live re-render, page input, tabs, address bar.

Terminal restoration:

- RAII `TerminalGuard` disables raw mode, leaves the alternate screen, and shows
  the cursor on normal exit and on early error.
- A panic hook does the same before the previous hook runs.
- `--panic-test` (debug builds) deliberately panics after entering the TUI;
  real output ended with `?1049l` (leave alternate screen) and `?25h` (show
  cursor) and exited 101. Terminal restored on panic.
- SIGTERM/force-kill cannot run either path; this is not covered.
- The pipeline's `eprintln!` logs go to stderr while loading; the TUI does a full
  terminal clear when loading completes so the final frame is clean. Logs can
  still flash briefly during the load.

### Real terminal runs

TodoMVC (`noc --demo https://todomvc.com/examples/react/dist/`) decoded from
the captured ANSI frames:

```text
Loading https://todomvc.com/examples/react/dist/ ...  |  q quit
Double-click to edit a todo

Created by the TodoMVC Team

Part of TodoMVC
Done  https://todomvc.com/examples/react/dist/  |  5 lines  |  scroll 0/0  |  q quit
```

A local 40-paragraph page (79 rendered lines) was used to exercise scrolling
with `--demo` (Down + PageDown, then q):

```text
status before: 79 lines | scroll 0/30
status after:  79 lines | scroll 30/30
content after: lines 15..39 visible
exit:          0
tail escapes:  ?1049l (leave alternate screen), ?25h (show cursor)
```

### Automated tests (5 new bin tests)

- `renders_content_and_status_in_full_screen` — content, URL, Done/5 lines,
  viewport height 9 for a 60x10 terminal.
- `line_and_page_keys_scroll_and_clamp` — `j`/`k`, arrows, PageUp/PageDown,
  Home/End, bottom clamp, status `scroll 1/21` and `scroll 9/21`; frame changes.
- `quit_keys_are_handled` — `q`, `Esc`, `Ctrl+C`.
- `loading_and_error_states_render_feedback` — loading text/status and error
  text/status.
- `page_size_has_a_minimum_of_one`.

Verified automatically: render frames, status text, scroll math/clamping, key
handling, clean-exit restoration, panic restoration.
Needs human eyes on a real interactive terminal: actual arrow/j/k keypresses
and resize behavior. The logic and frames are tested with `TestBackend`; the
real ANSI runs above exercise the crossterm backend and restoration.

### Verification

```text
cargo test --offline
  4 lib tests + 5 noc bin tests + 56 integration tests passed

cargo clippy --offline --all-targets
  clean
```

---

## Session 21 — 2026-11-30

### Task 1: quickjs-ng test262 and upstream status

Sources checked:

- [test262.fyi qjs_ng results](https://test262.fyi/#|qjs_ng), linked from
  quickjs-ng's `docs/docs/es_features.md`; data from
  `https://data.test262.fyi/index.json` (fetched 2026-11-30).
- `test262_errors.txt` in quickjs-ng master — the known-failure file configured
  by `errorfile=test262_errors.txt` in `test262.conf` (64 lines).
- `test262.conf` feature list and `[exclude]` section.
- GitHub issue search on `quickjs-ng/quickjs`.

Overall test262 results for qjs_ng:

```text
overall:    44,924 / 53,822 = 83.47%
language:   23,394 / 23,832 = 98.16%
built-ins:  18,956 / 23,895 = 79.32%
intl402:        23 /  3,405 =  0.68%
```

The low overall number is dominated by `intl402` (qjs_ng does not implement
Intl). Excluding `intl402`, the rate is about 89.1%.

Relevant regexp directories:

```text
language/literals/regexp:        240 / 240
built-ins/RegExp:              1,879 / 1,879
built-ins/RegExp/unicodeSets:    114 / 114
```

`test262_errors.txt` contains **no** entries matching `regexp`, `regex`,
`unicode_sets`, `character class`, `capture`, or `v flag`.

Upstream issue search:

| Bug | Exact match? | Related findings |
|---|---|---|
| invalid number literal (`if(1)/[0-9a]/`) | **No exact issue** | #1886 / #1887 are the same `is_regexp_allowed` mechanism but the template-literal case |
| invalid character in class (`/-/v`) | **No** | #228 (v-flag tracking, closed) mentions `/[a-]/v` inside a class; #1598 (escaped dash in `\q`, closed); #1354 (char-class OOB, closed) |
| too many captures (255 groups) | **No** | #1548 (register-based regexp engine port, closed) is not a capture-limit issue |

Conclusion: none of the three bugs has a matching upstream issue or
known-failure entry. #1886/#1887 are the closest for bug 1 but cover a
different token. The relevant test262 directories pass fully, so these are
coverage gaps. Upstream-status sections were added to all three reports.

### Task 2: small leaf batch

- **File**: `File(parts, name, {type, lastModified})` reuses `Blob.call(this, ...)`
  and adds `.name` / `.lastModified`. Test:
  `x.txt|123|text/plain|3|true|true|abc`.
- **classList.replace**: replaces a token, returns `false` if absent, avoids
  duplicates. Test: `true|a d c|true|d c|false|d c`.
- **document.currentScript**: script elements are indexed after hydration;
  `__enter_script__(src, body)` matches the executing script and clears after
  evaluation. The library and probe both call it. Test:
  `sync=first|async=null`.
- **performance.mark**: returns
  `{name, entryType:'mark', startTime, duration:0}` and stores the same object.
  Added `performance.timeOrigin`. Test:
  `m1|mark|number|0|true|true|0`.
- **performance responseStart**: the caller is YouTube's `ytcsi`:
  `ytcsi.setStart(w.performance?w.performance.timing.responseStart:null)`.
  It is client-side instrumentation only, not layout/business logic. A static
  zero-valued `performance.timing` is reasonable; real Navigation Timing data
  is not needed for correctness. Added the zero object and tracked the absence
  of real Navigation Timing as PERF-3.

### Full 8-site probe after the batch

`missing_apis.md` regenerated at 200 modules / 80 MiB / depth 32:

- **SvelteKit hn.svelte.dev: `_None recorded._`** — `document.currentScript`
  cleared the hydration blocker; both inline scripts execute cleanly.
- chatgpt.com: advanced past `.startTime`; now
  `TypeError: not a function` at `617936.*.js:184:3925` (JS-1, not diagnosed).
- hoppscotch.io: `File` cleared; now `not a function: r.append` (API-1,
  not diagnosed).
- vaadin.com: `classList.replace` and `createTreeWalker` cleared; still
  `CSS is not defined` (3×) before `customElements.define`.
- youtube.com: `responseStart` cleared; still `createHTMLDocument` (DOM-1),
  `getContext` (CANVAS-1), and `polyfillWrapFlushCallback` / custom elements.
- claude.ai and tradingview.com unchanged (QuickJS parser bugs; WebSocket).

### Verification

```text
cargo test --offline
  4 unit tests passed
  56 integration tests passed

cargo clippy --offline --all-targets
  clean
```

`known_limitations.md` updated: removed File / classList.replace /
currentScript / performance.mark / responseStart; added JS-1, API-1, PERF-3.

---

## Session 20 — 2026-11-30

### Task 1: `URL.prototype.searchParams`

- Added a `searchParams` getter to `URL`, returning
  `new URLSearchParams(this._search)`.
- Test `test_url_search_params_accessor`:
  `https://example.com/p?a=1&b=two` →
  `1|two|a=1&b=two|true`.
- Real chatgpt.com re-run (33 modules / 21,882,697 B / depth 3) advances
  inline #5 past the old blocker and stops at a new one:

  ```text
  TypeError: cannot read property 'startTime' of undefined
    at 155568.5570d5ac61.js:14:699149
  ```

  Cause: `performance.mark()` returns `undefined` in the mock, and the bundle
  does `performance.timeOrigin + performance.mark(...).startTime`. Tracked as
  PERF-1; not fixed this round.

### Task 2: `Blob` and `NodeFilter` (+ tree walkers)

`Blob`:

- Constructor accepts strings, `ArrayBuffer`, typed-array views, and other
  `Blob`s; stores UTF-8 bytes and a lowercased `type`.
- `.size`, `.type`, `.text()` (Promise<string>), `.arrayBuffer()`
  (Promise<ArrayBuffer>).
- No `File` inheritance, `slice`, or streams.
- Test `test_blob_basic`:
  `new Blob(['hi', ' ', 'there'], {type:'Text/Plain'})` →
  `8|text/plain|true|hi there|8|104`.

`NodeFilter` + traversal:

- `NodeFilter` constants (`FILTER_ACCEPT/REJECT/SKIP`,
  `SHOW_ALL/ELEMENT/TEXT/COMMENT/DOCUMENT/DOCUMENT_FRAGMENT/...`).
- `document.createTreeWalker(root, whatToShow, filter)` returns a
  `TreeWalker` with `currentNode`, `nextNode`, `previousNode`, `parentNode`,
  `firstChild`, `lastChild`, `nextSibling`, `previousSibling`.
- `document.createNodeIterator(root, whatToShow, filter)` returns a
  `NodeIterator` with `referenceNode`, `pointerBeforeReferenceNode`,
  `nextNode`, `previousNode`, `detach`.
- Both accept a filter function or an object with `acceptNode`.
- Test `test_node_filter_tree_walker_and_iterator`:
  `a,b|root,a,b|5|4294967295|3|function|function`.

Real rechecks:

- **hoppscotch.io** advanced past `Blob` and now stops at
  `ReferenceError: File is not defined`. Tracked as WEB-1.
- **youtube.com** advanced past `NodeFilter`; `webcomponents-sd.js` now stops at
  `document.createHTMLDocument` (DOM-1), and the main 9.8 MB bundle still stops
  at `.polyfillWrapFlushCallback` because `window.customElements` is absent.
- **vaadin.com** advanced past `createTreeWalker` and now stops at
  `ReferenceError: CSS is not defined` in `vaadin-button.js` (constructable
  stylesheets, CSS-1), before `customElements.define`.

### Task 3: tracked debt

Created `known_limitations.md`. It records:

- MO-1: `replaceChild` / `append` / `prepend` / `before` / `after` emit no
  records (APIs not implemented).
- MO-2: `MutationRecord.previousSibling` / `nextSibling` are always `null`.
- MO-3: direct `element.style.x = ...` does not emit attribute records.
- MO-4: element `textContent` records removed children but not a replacement
  text node.
- MO-5: `FILTER_REJECT` is treated like `FILTER_SKIP` during traversal.
- MO-6: `TreeWalker` sibling/child methods only inspect direct relationships.
- MO-7: no shadow-root traversal.
- Current non-MutationObserver blockers: WEB-1 `File`, CSS-1 `CSS`,
  DOM-1 `createHTMLDocument`, PERF-1 `performance.mark().startTime`,
  PERF-2 `responseStart`, DOM-2 `classList.replace`, DOM-3
  `document.currentScript`, NET-1 `WebSocket`.
- Structural gaps: custom elements + Shadow DOM, WebSocket, canvas, and
  constructable stylesheets.

### Verification

```text
cargo test --offline
  4 unit tests passed
  52 integration tests passed

cargo clippy --offline --all-targets
  clean
```

`missing_apis.md` regenerated from the current 8-site run.

---

## Session 19 — 2026-11-30

### Task 1: safe stack defaults in the library runtime

- Added `new_js_runtime()` and `DEFAULT_JS_STACK_SIZE = 4 MiB` to `src/lib.rs`.
- `run_pipeline`, `run_pipeline_render`, `run_pipeline_from_url`, and
  `run_pipeline_render_from_url` now execute the whole pipeline on a
  `PIPELINE_THREAD_STACK_SIZE = 64 MiB` OS thread; no environment variable is
  required.
- `run_pipeline_inner` creates its QuickJS runtime through `new_js_runtime()`.
- Added two tests:
  - `test_deep_native_call_recursion_is_catchable` — inline script with
    `descend.call(null, n + 1)` recursion; expects a catchable `RangeError` /
    `InternalError`, not a process abort.
  - `test_deep_module_native_recursion_is_catchable` — a real ES module
    evaluated on a 64 MiB thread with `new_js_runtime()`, same native-call
    recursion.
- Both pass. This is the same sizing that fixed the probe: 64 MiB OS stack +
  4 MiB QuickJS stack.

### Task 2: two more QuickJS-NG parser repros

Prepared two reports in the same format as `quickjs_bug_report.md`:

- `quickjs_bug_report_v_mode_hyphen.md` — a bare `-` outside a character class
  in a `v`-mode regex is rejected:

  ```js
  var r = /-/v;
  // QuickJS: SyntaxError: invalid character in class in regular expression
  // Node 24.22.1: accepts
  ```

  Original occurrence: Vaadin `template_main.min.js` line 2 col 149044,
  `/^(?:no|nn)(?<suffix>-|$)/v`.

- `quickjs_bug_report_capture_limit.md` — 255+ capturing groups are rejected:

  ```js
  var r = /(a)(a)...(a)/; // 255 groups
  // QuickJS: SyntaxError: too many captures
  // Node 24.22.1: accepts (also 256 / 1000)
  ```

  Measured boundary: 254 OK, 255 fails. Original occurrence: TradingView
  `runtime.b56d...js` lines 67 and 69, a 5,618-byte generated alternation with
  332 capturing groups.

- Both were checked with rquickjs `Module::declare` on QuickJS-NG 0.18.0 and
  `node --check` on Node 24.22.1. Not filed upstream.

### Task 3: chatgpt `.get` of undefined is `URL.searchParams`

The exact call is:

```js
new URL(window.location.href).searchParams.get("initialRoute")
```

in `956483.59f5880cf8.js`. Our `URL` mock implements `href`, `pathname`,
`search`, `hostname`, `origin`, `protocol`, `host`, `port`, and `hash`, but not
`searchParams`. So `URL.searchParams` is undefined and `.get(...)` throws.

Real repro through the library:

```text
TypeError: cannot read property 'get' of undefined
```

It is not a Map, `Headers`, or an internal registry. It is a **leaf gap**:
expose `URL.prototype.searchParams` as a `URLSearchParams` built from
`this._search`. Diagnosis only this round; no fix was made.

### Task 4: first MutationObserver implementation

Implemented in the shared DOM mock:

- `MutationObserver` and `MutationRecord` globals.
- `observe(target, options)`, `disconnect()`, `takeRecords()`.
- Types: `childList`, `attributes`, `characterData`.
- Options: `childList`, `attributes`, `characterData`, `subtree`,
  `attributeOldValue`, `characterDataOldValue`, `attributeFilter`.
- Real records from `appendChild`, `insertBefore`, `removeChild`,
  `setAttribute`, `removeAttribute`, `dataset` set/delete, `classList`
  (via `setAttribute`), text/comment `.data` / `.nodeValue`, and
  `textContent`.
- Delivery uses `Promise.resolve().then(...)`, so the existing
  `ctx.drain_jobs()` microtask plumbing runs callbacks; there is no new
  scheduler.
- `document` now has `nodeType: 9` / `nodeName: '#document'`; observing
  `document` with `subtree: true` matches all DOM-node mutations.

Tests (3 new):

- `test_mutation_observer_child_attributes_character_data`
- `test_mutation_observer_take_records_and_disconnect`
- `test_mutation_observer_document_subtree`

Scope skipped, documented rather than hidden:

- `replaceChild`, `remove()`, `append()`, `prepend()`, `before()`, `after()`
  are not implemented, so mutations through those APIs cannot be observed.
- Direct `element.style.x = ...` assignments do not emit attribute records;
  only `setAttribute` / `removeAttribute` / `classList` / `dataset` do. `style`
  is still a plain object in the mock.
- Setting `textContent` on an element records the removed children but not an
  added replacement text node.
- `MutationRecord.previousSibling` / `nextSibling` are always `null`.
- Shadow-root/subtree crossing is not modelled (Shadow DOM itself is still a
  structural gap).
- Option validation is permissive; it does not throw for every spec-invalid
  combination.

Real rechecks after the implementation:

- **hoppscotch.io** now advances past `MutationObserver` and stops at:

  ```text
  ReferenceError: Blob is not defined
  at index-D12jShaZ.js:2:569068
  ```

- **youtube.com** advances past `MutationObserver`; `webcomponents-sd.js` now
  stops at `ReferenceError: NodeFilter is not defined`, and the 9.8 MB main
  bundle still stops at `.polyfillWrapFlushCallback` of undefined because
  `window.customElements` remains a structural gap.

### Verification

```text
cargo test --offline
  4 unit tests passed
  49 integration tests passed

cargo clippy --offline --all-targets
  clean
```

---

## Session 18 — 2026-11-29

Measurement round: no fixes, only broadened targets. All numbers below are
from one real cross-site run at 200 modules / 80 MiB / depth 32.

### Targets picked

| Category | Site | Why |
|---|---|---|
| Vue 3 | `https://hoppscotch.io/` | Vue 3 + Vite API client; bundle contains `createApp`, `effectScope`, `reactive` |
| SvelteKit | `https://hn.svelte.dev/` | Real SvelteKit Hacker News client; HTML contains 248 Svelte references, `_app/immutable` chunks |
| Web Components | `https://www.vaadin.com/` | Renders `vaadin-*` custom elements in the HTML; component bundle contains `customElements.define`, `attachShadow`, `adoptedStyleSheets`, `CSSStyleSheet` |
| WebSocket | `https://www.tradingview.com/chart/` | Live chart data; calls `new WebSocket` during page load |
| Large non-React SPA | `https://www.youtube.com/` | Huge Polymer/custom-elements app; HTML has 60 `ytd-*` tags and loads `webcomponents-sd` |

### Per-site results

| Site | HTTP | Bot protection | HTML | Scripts | Module graph | Missing APIs |
|---|---|---|---|---|---|---|
| TodoMVC (control) | 200 | none | 645 B | 2 | none fetched | none |
| chatgpt.com | 200 | none | 777,183 B | 9 | 33 modules / 21,912,256 B / depth 3 | `.get` of undefined |
| claude.ai | 200 | none | 184,539 B | 31 | 23 modules / 5,977,628 B / depth 5 | QuickJS `invalid number literal` |
| hoppscotch.io | 200 | none | 5,219 B | 4 | top-level module 14,272,007 B; no recursively imported modules resolved | `MutationObserver` |
| hn.svelte.dev | 200 | none | 37,958 B | 2 | none fetched | `document.currentScript` (seen as `.parentElement` of undefined) |
| vaadin.com | 200 | none | 178,412 B | 30 | 2 modules / 176,052 B / depth 1 | `document.createTreeWalker`, `classList.replace`, `styles`, plus site-specific errors |
| tradingview.com | 200 | none | 85,150 B | 61 | none fetched | `WebSocket`; QuickJS `too many captures` |
| youtube.com | 200 | none | 945,992 B | 41 | none fetched | `MutationObserver`, `HTMLCanvasElement.getContext`, `customElements` polyfill, Navigation Timing `responseStart` |

Site notes:

- **Hoppscotch (Vue 3):** the 14.27 MB entry bundle is fetched and evaluated as
  a top-level module, then throws at `MutationObserver` before any of its
  dynamic imports run. No recursive module graph was resolved.
- **hn.svelte.dev (SvelteKit):** the server-rendered page has 924 DOM nodes and
  redirects to `/top/1`. Hydration fails in the inline bootstrap at
  `document.currentScript.parentElement`; `document.currentScript` is missing.
  The page is otherwise DOM-rich, so this is a single leaf gap with a large
  effect.
- **Vaadin (Web Components):** the HTML contains 1,071 elements including
  `vaadin-icon`, `vaadin-button`, `vaadin-grid-column`, etc. The runtime never
  reaches `customElements.define`: the demo bundle stops on DOM APIs such as
  `document.createTreeWalker` and `classList.replace`, and a HubSpot script
  trips the QuickJS regex parser. Static bundle evidence still confirms
  `customElements.define` (2), `attachShadow` (1), `adoptedStyleSheets` (6),
  and `CSSStyleSheet` (6) in `vaadin-button.js`.
- **TradingView (WebSocket):** 61 classic scripts, no ES modules. The chart
  bootstrap calls `new WebSocket` and throws
  `ReferenceError: WebSocket is not defined` at `connect (eval_script:2:2066)`.
  `runtime.b56d...js` also hits QuickJS `SyntaxError: too many captures`.
  This is the first real runtime evidence that WebSocket is required.
- **YouTube (large non-React SPA):** HTML has 60 `ytd-*` custom tags.
  `webcomponents-sd.js` fails at `MutationObserver`; the 9.8 MB
  `ytmainappweb` bundle fails at `.polyfillWrapFlushCallback` of undefined
  because `window.customElements` does not exist. Canvas `getContext` and
  Navigation Timing `responseStart` are also missing.

### Exploratory candidates (not in the 8-site aggregate)

- `lichess.org`: HTTP 403, Cloudflare challenge; blocked before JS.
- `mempool.space`: reqwest network/TLS error; never reached JS.
- `flashscore.com`: 200, 252 modules / 2,144,947 B / depth 7; stopped on
  `setInterval`, `Request`, and `IntersectionObserver`. It never reached
  WebSocket.
- `fotmob.com`: 200, all classic scripts executed, **zero missing APIs**; it
  did not open a WebSocket on the homepage.
- `web.telegram.org/k/`: 200, 140 modules / 666,940 B; failed early at
  `not a function` in its state module, before WebSocket.

### Cross-site frequency (8 sites)

Conventional Web API / DOM gaps:

| Gap | Sites | Count | Kind |
|---|---|---|---|
| `MutationObserver` | hoppscotch.io, youtube.com | **2** | Web API; needs DOM-mutation plumbing |
| custom elements + Shadow DOM | vaadin.com, youtube.com | **2** | structural DOM subsystem (runtime + static evidence) |
| `document.currentScript` | hn.svelte.dev | 1 | small leaf |
| `document.createTreeWalker` | vaadin.com | 1 | medium leaf |
| `classList.replace` | vaadin.com | 1 | small leaf |
| constructable stylesheets (`styles`, `adoptedStyleSheets`, `CSSStyleSheet`) | vaadin.com | 1 | Shadow-DOM styling subsystem |
| `WebSocket` | tradingview.com | 1 | structural network subsystem |
| `HTMLCanvasElement.getContext` | youtube.com | 1 | structural if real drawing is required |
| Navigation Timing `responseStart` | youtube.com | 1 | small Performance extension |
| `hbspt` global | vaadin.com | 1 | site-specific HubSpot global |
| `.get` / `.hostname` / `.location` of undefined | chatgpt.com, vaadin.com | 1 each | app/third-party runtime state |

QuickJS parser limitations (not Web APIs):

| Failure | Sites | Count |
|---|---|---|
| `invalid number literal` | claude.ai | 1 |
| `invalid character in class in regular expression` | vaadin.com | 1 |
| `too many captures` | tradingview.com | 1 |
| **All regex/parser variants** | claude.ai, vaadin.com, tradingview.com | **3** |

Interpretation:

- **No conventional Web API appears on 3+ independent sites.** The only
  Web API on 2 sites is `MutationObserver`.
- The strongest cross-site signal is the **QuickJS regex/parser limitation**
  (3 of 8 sites), but that is an engine issue, not a missing mock.
- `Shadow DOM / custom elements` and `WebSocket` are each seen on one site at
  runtime, but both are structural subsystems and should not be built without
  a check-in. MutationObserver is also structural because it requires wiring
  every DOM mutation into an observer queue.

### Structural gaps — flagged, not built

1. **Custom elements + Shadow DOM (Vaadin, YouTube).** Needs
   `customElements.define/get/whenDefined`, lifecycle callbacks, `attachShadow`,
   `ShadowRoot` query/text/HTML, slots, shadow-aware `querySelector`/style, and
   likely `adoptedStyleSheets` + `CSSStyleSheet`. This is a DOM subsystem, not a
   stub.
2. **WebSocket (TradingView).** Needs a real async TCP/TLS WebSocket client
   bridged into the QuickJS event loop, plus `WebSocket` readyState constants,
   `send`/`close`, `open`/`message`/`error`/`close` events (and `MessageEvent`/
   `CloseEvent`), binary frames, and backpressure. This is a network subsystem,
   not a stub.
3. **MutationObserver (Hoppscotch, YouTube).** Requires mutation records from
   every DOM operation (append/remove/attribute/text) and observer delivery on
   the microtask queue. Moderate structural change to the DOM mock.
4. **Canvas `getContext` (YouTube).** A no-op context may unblock code, but real
   2D/WebGL rendering is a separate subsystem.

### Verification

```text
cargo test --offline
  4 unit tests passed
  44 integration tests passed

cargo clippy --offline --all-targets
  clean
```

`missing_apis.md` regenerated from the full 8-site run. The probe now also
accepts `NOC_PROBE_URL` for one-off targets.

---

## Session 17 — 2026-11-29

### Task 1: guarded `supportedLocalesOf` is now installed globally

- `Intl.Collator/NumberFormat/DateTimeFormat/PluralRules.supportedLocalesOf`
  now point at the guarded `__supported_locales_of__` helper (depth cap 8,
  `finally` decrement). A self-referential input throws
  `Intl.*.supportedLocalesOf recursion depth exceeded` instead of recursing.
- New test `test_intl_supported_locales_of_guard` covers normal calls and a
  `toString` cycle; 4 unit + 44 integration tests pass.
- Real chatgpt.com run (80 MiB module budget, 200 modules, depth 32) logs:

  ```text
  [intl] supportedLocalesOf depth=1 type=[object String]
  [intl] getCanonicalLocales depth=1 type=[object String]
  [intl] supportedLocalesOf depth=1 type=[object String]
  [intl] getCanonicalLocales depth=1 type=[object String]
  ```

  The react-intl `supportedLocalesOf` blocker is cleared. It was not a loop.

### New cascading blocker: native stack overflow during module init

At the default QuickJS 256 KiB stack and the default OS main-thread stack, the
probe now **aborts the process** in inline #5:

```text
thread 'main' has overflowed its stack
exit=-1073741571 (0xC00000FD, STATUS_STACK_OVERFLOW)
```

Track J's timer bound and the locale depth guard do not apply: this is not a
timer drain or an Intl recursion. The stack is chatgpt's rspack
`__webpack_require__` chain (`m` → module factory → `m` → …), which is deep but
finite.

Measured safe-failure ladder:

- **64 MiB OS thread stack + 256 KiB QuickJS stack**: catchable
  `RangeError: Maximum call stack size exceeded` (no process abort).
- **64 MiB OS stack + 4 MiB QuickJS stack**: the module chain completes.
  chatgpt.com now fetches **33 modules / 21,912,256 bytes / depth 3**, and
  inline #5 advances to a new error:

  ```text
  TypeError: cannot read property 'get' of undefined
    at 956483.59f5880cf8.js:4:656528
  ```

- 192 KiB QuickJS breaks the TodoMVC control (`app.bundle.js` RangeError);
  224 KiB makes a TodoMVC timer callback throw RangeError. Those limits are too
  low, so they are not defaults.
- TodoMVC is clean again at 4 MiB and its rendered output is unchanged.
- claude.ai is unchanged: still `SyntaxError: invalid number literal` at
  `shared-m-501-BfmkguUV.js:50:25580`.

The probe now runs its whole body on a **64 MiB OS thread stack** and defaults
to a **4 MiB QuickJS stack**; `NOC_PROBE_QJS_STACK_BYTES` overrides the latter.
The 4 MiB limit still turns genuinely unbounded recursion into a catchable
`RangeError`.

### Task 2: virtual-horizon caveat recorded

Added explicitly under Session 16 (Track M): the 60 s virtual horizon is a
**probe measurement limit**, not a statement about real browsers or the
library's Tokio event loop. Real browsers retain 30-minute timers; the probe
stops measuring at 60 s.

### Verification

```text
cargo test --offline
  4 unit tests passed
  44 integration tests passed

cargo clippy --offline --all-targets
  clean
```

`missing_apis.md` was regenerated from the 80 MiB / 4 MiB-stack run.

---

## Session 16 — 2026-11-29

### Track M: simulated clock for the probe drain

- Timers now carry `due = virtual now + declared delay`. The drain picks the
  earliest `due` (tie-break by id), advances the virtual clock directly to it,
  and fires it with no real sleeping.
- Bounds are unchanged in spirit and remain unconditional: **5000 callbacks**,
  **2 s real time** (anti-hang backstop / runaway-callback interrupt), and a
  new **60 s virtual-time horizon per drain**. The horizon covers 16 ms frame
  callbacks, 5–6 s retry loops, and 30 s timeouts, while excluding 30-minute
  heartbeat timers.
- Results are reported as `settled (N callbacks, V ms virtual, R ms real)` or
  `drain reached the virtual-time horizon (next timer due at ... )`.
- TodoMVC: no regression — same rendered output; 1 MessageChannel callback at
  0 ms virtual, `settled (1 callbacks, 0 ms virtual)`.
- chatgpt.com: `settled (2 callbacks, 16 ms virtual, 0 ms real)`; both rAF
  callbacks fired at due 16 ms.
- claude.ai due order (new, not FIFO): 16, 5000, 6000, 6000, then the ~6 s poll
  loop at ~11995, ~17987, ~23979, … up to ~65917 ms. The 30-minute heartbeat
  never fired: after the last callback the earliest due was 1,805,000 ms, far
  beyond the horizon. Initial drain fired 13 callbacks; after-load fired the
  one pending 65917 ms callback and then stopped at the 30-minute timer.
- Known inconsistency: the ~6 s poll computes its next delay from real
  `Date.now()`, so its declared delay shrinks slightly per virtual jump
  (~5995 → ~5990 ms) while the virtual clock advances a full 6 s. `Date.now()`
  is not coupled to the virtual clock; that is a documented limitation.

> **Measurement-tool caveat — the virtual horizon is not real event-loop
> behavior.** The 60 s virtual-time horizon is a limit of this probe's
> measurement harness, not a statement about the real browser event loop or
> about `noc-spike`'s library event loop. Real browsers retain 30-minute timers
> and would eventually run claude.ai's client-health heartbeat; the probe stops
> simulating at 60 s per drain so a run terminates. The library's Tokio event
> loop has no such horizon — it uses real wall-clock timers and keeps running.
> Do not cite "claude.ai's 30-minute timer never fires" as browser or library
> behavior; it only means the probe stopped measuring.

### Track N: chatgpt.com `#root` content (inspection only)

Real dump of the 21 children:

- 18 comment nodes: React Suspense boundary markers (`$`, `/$`, `$?`, etc.)
- 1 `<span aria-hidden="true" hidden>` with no children and no text
- 1 `<div hidden inert>` with no children and no text
- 1 visible `<div class="pointer-events-none fixed inset-0 z-60 zoom-adjusted-viewport …">` with no children and no text

There is **zero text** in `#root`; no loading message, consent banner, or
sign-in prompt. The raw server HTML for `<div id="root">` is identical, so this
is a pre-hydration streaming-SSR shell. It is not a legitimate minimal
logged-out homepage: the visible page is supposed to be produced by the client
bundle, and that bundle never hydrates. The default-budget run fails at the
module byte budget (20 MiB); a larger budget advances to react-intl's
`Intl.NumberFormat.supportedLocalesOf` `TypeError`.

### Track O: `URLSearchParams`

- Added a leaf stub with `get`, `set`, `has`, and `toString`, parsing
  `application/x-www-form-urlencoded` (`+` → space, percent-decoding,
  percent-encoding on output, duplicate keys, `set` replaces the first and
  drops later duplicates).
- Test: `test_url_search_params` (4 unit + 43 integration tests pass).
- claude.ai's client-health callback no longer throws
  `ReferenceError: URLSearchParams is not defined`; `lastError` is now null in
  the timer stats.

### Verification

```text
cargo test --offline
  4 unit tests passed
  43 integration tests passed

cargo clippy --offline --all-targets
  clean
```

`missing_apis.md` was regenerated from the default-budget run.

---

## Session 15 — 2026-11-29

### Track J: unconditional timer-drain safety bound

- The probe's JS timer drain is now bounded by **5000 callbacks** and
  **2000 ms wall clock per drain**. Both limits are unconditional and
  independent; hitting either returns a diagnostic string instead of hanging.
- 5000/2 s was chosen because the control React page settles in 1–2 callbacks
  and a normal scheduler burst is far below 5000, while 2 s keeps a failed
  probe run short. The bound is enforced on the probe-local JS queue only; the
  library's Tokio event loop is unchanged.
- A single callback that runs too long is also bounded: `Runtime::set_interrupt_handler`
  aborts QuickJS when the per-drain deadline expires, then the handler is cleared
  before the next step so diagnostics can still be read.
- Drain results are reported as `settled (N callbacks, M ms)` or
  `drain did not settle, hit the safety bound (...)`.
- Added instrumentation: schedule counts by kind/delay/caller, per-callback
  duration, slow-callback list, last error, the currently-running callback, and
  a shallow `#root` child dump.

### Track K: chatgpt.com's non-settling drain

Real probe result after the bound was added:

- Only **2** timers were scheduled, both `setTimeout(fn, 16)` from
  `requestAnimationFrame`; **zero** `MessageChannel` constructions and **zero**
  `port.postMessage` calls. There was no `setTimeout(fn, 0)` loop.
- The drain did not settle because **one rAF callback never returned**; the
  interrupt handler aborted it after 2 s. Its stack was `$RC` (React 19's
  streaming SSR `completeBoundary`) → `requestAnimationFrame($RV...)`.
- Root cause was our DOM mock, not the site: `insertBefore` / `appendChild`
  appended a node without detaching it from its old parent. React's reveal
  loop `for (; e.firstChild; ) f.insertBefore(e.firstChild, c)` therefore never
  advanced (`e.firstChild` stayed in `e`). Fixed both methods to perform a real
  DOM move (remove from the old parent, ignore `child === ref`).
- After the fix, chatgpt.com settles: **2 callbacks, 0 ms**, with both rAF
  callbacks completing in 0 ms. So K was not MessageChannel and not a timer
  loop; it was an infinite React SSR reveal loop caused by our DOM move
  semantics.
- Rendering is still empty: `#root` has 21 children, but they are React
  boundary comments, `hidden` spans/divs, and one empty overlay div. That is a
  separate renderer/gap question, not a drain problem.

### Track L: claude.ai's empty-but-fast result

Real probe result:

- **No** `MessageChannel` / `postMessage` traffic.
- The drain scheduled **10,001** timeouts and hit the 5000-callback bound.
  Delays were mostly **1.797M–1.800M ms (~30 min)**, plus a ~6,000 ms loop;
  there were 3,369 distinct delay values. The drain ignores intended delay, so
  these far-future timers fire immediately and look like a tight loop.
- 7,497 schedules came from an inline client-health script (`u`, dumped as
  `probe_script_28.js`): a 30-minute heartbeat
  `setTimeout(u, n + l() - Date.now())`, where `l()` is 18e5 ms visible /
  72e5 ms hidden. 2,499 came from `ye`/`Ee` with ~6 s delays.
- The health-check callback itself also throws
  `ReferenceError: URLSearchParams is not defined` — a genuine missing API.
- `#root` children = **0**. The app genuinely never mounted; 249 elements were
  created by non-app inline scripts but nothing was appended to `#root`.
- Stall point: the single app entry module
  `index-Bq_Cc7ls.js` cannot instantiate because dependency
  `shared-m-501-BfmkguUV.js:50:25580` hits the known QuickJS-NG parse bug
  (`SyntaxError: invalid number literal`). The module graph never executes, so
  mount never starts.

### Shared root cause?

K and L are **not** the same problem. K was our DOM `insertBefore` move bug; L
is delayed-timer semantics (the drain ignores due times) plus the already-known
QuickJS parser bug. Neither site used MessageChannel. The only MessageChannel
traffic in the probe was the TodoMVC control (1 channel, 1 post), which settles.

### Decision raised (Track L stopped here)

Should the probe honour timer due times (virtual clock: only run timers whose
delay has elapsed, leave far-future timers queued) instead of firing the FIFO
queue regardless of `ms`? That would make claude.ai settle without the bound,
but it changes probe semantics: real pages do eventually run 30-minute timers,
and the probe is not modelling 30 minutes. This was not implemented.

### Verification

```text
cargo test --offline
  4 unit tests passed
  42 integration tests passed

cargo clippy --offline --all-targets
  clean
```

`missing_apis.md` was regenerated from a real default-budget run (chatgpt.com:
23 modules / 20,156,521 bytes / depth 2; claude.ai: 23 modules / 5,977,628
bytes / depth 5).

---

## Session 14 — 2026-11-29

### Track G: proper HTML interface identity

- Replaced the generic DOM constructors with a real prototype chain:
  `EventTarget -> Node -> Element -> HTMLElement -> HTMLDivElement`,
  `HTMLSpanElement`, `HTMLInputElement`, `HTMLIFrameElement`, etc.
- Parsed elements and `createElement()` results are assigned the matching
  interface prototype (`Object.setPrototypeOf`), so `instanceof` checks work
  generally: div/span/input/iframe/body/document/window, `HTMLElement`,
  `Element`, `Node`, `EventTarget`.
- `document` is an `HTMLDocument`; `window` is a `Window`; text/comment nodes
  are `Text`/`Comment`.
- Test: `test_html_element_interface_identity` checks positive and negative
  `instanceof` cases.
- Probe re-run: no new clearing beyond the known blockers. chatgpt.com still
  33 modules / 21,912,256 bytes / depth 3 with react-intl's
  `Intl.NumberFormat.supportedLocalesOf(...)` `TypeError`; claude.ai still
  23 modules / 5,977,628 bytes / depth 5 with the QuickJS parser bug.

### Track H: stylesheet-based display/visibility

- Parse `<style type="text/css">` contents into the DOM mock.
- Minimal CSS parser supports only simple selectors: `#id`, `.class`, `tag`,
  and `tag#id.class` combinations. At-rules, descendants, combinator,
  pseudo-classes, and attribute selectors are skipped.
- Cascade is source order only; inline `style` and script-set
  `element.style` override stylesheet rules. There is no specificity or
  external `<link rel=stylesheet>` fetching yet.
- `display:none` skips the subtree. `visibility:hidden` is inherited; a
  descendant with `visibility:visible` can still render.
- Test page with an actual stylesheet (not inline style):
  `test_pages/stylesheets.html`; renderer output:

```text
child shown

visible inline

shown class
```

- `test_render_respects_stylesheet_display_and_visibility` passes.

### Track I: renderer against the real SPAs

Existing renderer, as-is, no site-specific fixes:

- **chatgpt.com, no timer drain:** empty rendered output.
- **chatgpt.com, timer drain enabled:** did not settle within 10 minutes; the
  process was stopped. The opt-in JS timer queue can run indefinitely against
  the real SPA.
- **claude.ai, no timer drain:** empty rendered output.
- **claude.ai, timer drain enabled:** empty rendered output; finished quickly.

This is the real gap: the crude DOM-to-text renderer gets real text from a
simple React demo but nothing useful from the two SPAs in their current
partially-executed state.

### Verification

```text
cargo test --offline
  4 unit tests passed
  42 integration tests passed

cargo clippy --offline --all-targets
  clean
```

---

## Session 13 — 2026-11-29

### Track D: `supportedLocalesOf` recursion, isolated

- Re-added `__supported_locales_of__` as a guarded helper, but it is **not
  installed** on `Intl.*` in the shared mock. Tests install it explicitly.
- Direct calls (`'en-US'`, arrays, array-likes, `undefined`) and
  `Intl.NumberFormat`/`DateTimeFormat` construction/formatting work normally.
- The only self-referential path found in the mock is:
  `supportedLocalesOf -> Intl.getCanonicalLocales -> String(locales[i]) ->
  element.toString -> supportedLocalesOf`. A locale element whose `toString`
  re-enters `supportedLocalesOf` with the same array reproduces it.
- A depth guard of 50 was too deep: QuickJS hit
  `Maximum call stack size exceeded` first. Lowering the guard to 8 turns it
  into the catchable error `Intl.*.supportedLocalesOf recursion depth exceeded`.
- Tests: `test_intl_supported_locales_of_direct` and
  `test_intl_supported_locales_of_recursion_guard` pass.
- The real react-intl overflow was **not** reproduced in isolation, and the
  real bundle was not re-run with the statics enabled, so `supportedLocalesOf`
  stays disabled globally. The current probe therefore reports the clean
  `TypeError: not a function` instead of risking another process crash.

### Track E: clean baseline

- Full probe across TodoMVC, chatgpt.com, and claude.ai with Track A/B fixes,
  `supportedLocalesOf` disabled, 200 modules / 80 MiB / depth 32.
- TodoMVC: clean, no missing APIs.
- chatgpt.com: 33 modules / 21,912,256 bytes / depth 3; inline #5 fails at
  `399565.9b329429cf.js:2:91541` on react-intl's
  `Intl.NumberFormat.supportedLocalesOf(...)`.
- claude.ai: 23 modules / 5,977,628 bytes / depth 5; same QuickJS
  `invalid number literal` parser dead end.

### Track F: first DOM-to-text renderer

- Added `__render_visible_text__()` to the shared DOM mock:
  document-order walk of the live DOM, skips
  `script`/`style`/`noscript`/`template`/`head`, `hidden`, and inline
  `style="display:none"`; inserts blank lines between block-level elements;
  normalizes whitespace.
- Added `run_pipeline_render`, `run_pipeline_render_from_url`, and a
  `--render` CLI flag. The probe has `NOC_PROBE_RENDER`/`NOC_PROBE_TARGET`
  and an opt-in JS timer drain (`NOC_PROBE_RUN_TIMERS`).
- Synthetic renderer test passes (`Title`, nested inline text, skipped hidden
  elements, dynamically appended text).
- Real TodoMVC probe render initially extracted only the static footer because
  React's scheduler needs timers/`instanceof` checks. Added a probe-local JS
  timer queue and minimal HTML element constructors
  (`HTMLIFrameElement`, `HTMLElement`, etc.), which let React mount.
- Real TodoMVC render output:

```text
todos

Double-click to edit a todo

Created by the TodoMVC Team

Part of TodoMVC
```

- This is the crude first renderer, not a polished one: no layout/visibility,
  no input placeholder/value extraction, and the empty-todo app has hidden
  `main`/`footer`.

### Verification

```text
cargo test --offline
  4 unit tests passed
  40 integration tests passed

cargo clippy --offline --all-targets
  clean
```

---

## Session 12 — 2026-11-29

### Track A: Web Crypto (subtle)

- Added real ECDSA P-256 + SHA-256 via Rust **`p256`** + **`sha2`**
  (`rand_core`/`OsRng` for key generation).
- `crypto.subtle.generateKey`, `.sign`, `.verify`, `.digest`, and `.exportKey`
  are implemented in the DOM mock, backed by `__crypto_*__` Rust bridges.
- `CryptoKey` is opaque: JS only holds an integer id plus metadata; private key
  material lives in `CryptoState` Rust-side and never crosses into JS.
  Non-extractable keys refuse `exportKey` with `InvalidAccessError`.
- Tests: generate pair, sign, verify true, altered message verifies false,
  non-extractable export refused, SHA-256 digest checked byte-for-byte.
- Probe: `CryptoKey is not defined` is gone. Inline #5 then hit
  `EventTarget is not defined` (added under Track B), then
  `TypeError: not a function` in react-intl at
  `399565.9b329429cf.js:2:91541` calling
  `Intl.NumberFormat.supportedLocalesOf(...)`.
- **Track A stopped here:** adding `supportedLocalesOf` made the bundle enter
  the Intl/react-intl formatting path and the probe process hit a native stack
  overflow (`STATUS_STACK_OVERFLOW`). That is an Intl/formatting design issue,
  not a WebCrypto leaf stub; the change was reverted.

### Track B: events, lifecycle, navigation

- `addEventListener` / `removeEventListener` / `dispatchEvent` now use a real
  listener registry with `once`, `stopPropagation`,
  `stopImmediatePropagation`, `preventDefault`, `target`/`currentTarget`, and
  **bubble-phase** propagation up the parsed DOM tree to document/window.
  Capture phase is ignored.
- Added `Event`, `CustomEvent`, `MouseEvent`, and `EventTarget`.
- `DOMContentLoaded` fires once after parsing + synchronous scripts, with
  `document.readyState` going `loading` → `interactive` → `complete`.
  `load` fires once after the initial timer/fetch/stream pass settles.
- `history.pushState` / `replaceState` update `location` and `history.state`/
  `length` without navigating.
- `location.href = ...` (and `assign`/`replace`/`reload`) resolves against the
  current URL, records a navigation target, and `run_pipeline_from_url`
  re-fetches it (up to 5 hops). **Limitations:** no back/forward history,
  popstate, bfcache, or capture phase.
- Tests: bubbling click, DOMContentLoaded exactly once after parsing,
  `EventTarget` subclass, `history` update without navigation, and
  `location.href` re-fetch to a second page.

### Track C: CI

- Added `.github/workflows/ci.yml`: `cargo build --all-targets` and
  `cargo test --all-targets` on `ubuntu-latest` and `windows-latest`, with
  stable Rust and cargo caching. No release packaging or Rust-version matrix.
- YAML parsed successfully locally; Windows build/tests pass locally. Linux
  execution will be first validated by the CI run on push.

### Verification

```text
cargo test --offline
  4 unit tests passed
  37 integration tests passed

cargo clippy --offline --all-targets
  clean
```

Chatgpt.com module graph: 33 modules / 21,912,256 bytes / depth 3.
Claude.ai unchanged: 23 modules / 5,977,628 bytes / depth 5, then the QuickJS
`invalid number literal` parser bug.

---

## Session 11 — 2026-11-29

### Batch 1: Minimal Intl + probe loop

- Added **minimal, English-centric** `Intl` stubs:
  `Intl.Collator` (sensitivity/numeric-aware lexical compare),
  `Intl.NumberFormat` (decimal/percent/currency, grouping, fraction digits),
  `Intl.DateTimeFormat` (common date/time parts, local time), and
  `Intl.PluralRules` (English cardinal/ordinal rules).
- **These are deliberately not ICU-correct.** Locale data, calendars, time
  zones, currency localization, plural rules beyond English, and full
  collation are not implemented.
- Probe loop (200 modules / 80 MiB, depth 32), logging each iteration in
  `missing_apis.md`:
  1. Intl + storage/cookie → `TextEncoder is not defined`
     (`418851.*.js:12:370`)
  2. `TextEncoder` → `AbortController is not defined`
     (`807489.*.js:20:758331`)
  3. `AbortController`/`AbortSignal` → `structuredClone is not defined`
     (`617936.*.js:74:9389`)
  4. `structuredClone` → **`CryptoKey is not defined`**
     (`807489.*.js:17:131046`)
- **Stopped at iteration 4.** `CryptoKey` is not a leaf stub: the surrounding
  code calls `crypto.subtle.generateKey({name:"ECDSA", namedCurve:"P-256"}, ...)`.
  Real WebCrypto/ECDSA support (or a deliberate fake-key strategy) is a
  design/architecture decision, so no fifth iteration was attempted.
- Added `TextEncoder` (`encode`/`encodeInto`), `AbortController`/`AbortSignal`
  (abort/listeners/`throwIfAborted`/`timeout`/`any`), and `structuredClone`
  (objects/arrays/Date/RegExp/Map/Set/typed arrays/cycles).

### Batch 2: Storage + cookies

- `localStorage` / `sessionStorage` now implement
  `getItem`, `setItem`, `removeItem`, `clear`, `key(index)`, and `.length`.
  They are in-memory and scoped per JS context/page; no per-origin isolation
  or cross-process persistence.
- `document.cookie` now has a per-page in-memory jar:
  - getter returns alive `name=value` pairs joined by `; `
  - setter parses one `name=value` with attributes
  - `max-age` takes precedence over `expires`; `max-age<=0` deletes
  - expired `expires` cookies are dropped; session cookies live for the page
  - other attributes (`path`, `domain`, `secure`, `samesite`) are ignored

### Tests / checks

```text
cargo test --offline             4 unit + 31 integration tests passed
cargo clippy --offline --all-targets   clean
```

---

## Session 10 — 2026-11-29

- Added a minimal UTF-8 `TextDecoder` to the shared DOM mock:
  `new TextDecoder(encoding)`, `.decode(buffer)`.
- Accepts `ArrayBuffer`, typed arrays (including `.subarray()` results),
  `DataView`, array-like byte buffers, and plain strings (fetch streams still
  yield strings). Handles ASCII, 2/3/4-byte UTF-8, surrogate pairs, BOM
  stripping by default, and U+FFFD for invalid bytes.
- Supports `utf-8` / `utf8` / `unicode-1-1-utf-8`; other labels throw
  `RangeError: unsupported encoding: ...`.
- Test: `test_text_decoder_utf8` covers `hé`, `😀`, BOM, array-like,
  `ArrayBuffer`, `.subarray()`, invalid `0xFF`, and unsupported `utf-16le`.
- **chatgpt.com re-run (200 modules / 80 MiB):** `TextDecoder` is no longer
  missing. Inline #5 advances to a new real missing API:
  `ReferenceError: Intl is not defined` at
  `617936.255fdc1f7b.js:199:19722`, where the bundle does
  `new Intl.Collator(void 0,{sensitivity:"base"})`. Inline #5 does **not**
  fully clear yet; `Intl` is the next blocker.
- claude.ai unchanged: 23 modules / 5,977,628 bytes / depth 5, then the same
  QuickJS `invalid number literal` dead end.

### Checks

```text
cargo test --offline             4 unit + 25 integration tests passed
cargo clippy --offline --all-targets   clean
```

---

## Session 9 — 2026-11-29

### Task 1: Isolate the QuickJS-NG parser bug

- Reduced the claude.ai failure to a 32-byte rquickjs repro:
  `import"x";({m(){if(1)/[0-9a]/}})`
  → `Error: invalid number literal` at `1:26`.
- Pure syntax trigger (standalone `qjs` 0.18.0, script or module):
  `({m(){if(1)/[0-9a]/}})` → same error at `1:16`. Node 24.22.1 accepts both.
- Actual cause: a **regex-literal-vs-division ambiguity in
  `js_parse_skip_parens_token()`**. After `if(1)` the next `/` is a regex, but
  the lookahead sees `last_tok == ')'`; `is_regexp_allowed(')')` returns false,
  so the `/` is treated as division and `[0-9a]` is lexed as source. `9a` then
  triggers `invalid number literal`. Not a numeric-separator issue.
- The import is not the root cause; it forces rquickjs/QuickJS to compile the
  object method body during module linking. Without it, rquickjs lazily accepts
  the body; standalone `qjs` fails with or without an import.
- Pinned versions: rquickjs 0.15.0 (latest, 2026-11-27) → rquickjs-sys 0.15.0
  → QuickJS-NG 0.18.0. Upstream latest quickjs-ng release is also v0.18.0
  (2026-11-01); no related fix in its changelog or post-release commits through
  2026-11-29. Related open issue #1886 / PR #1887 touches the same
  `is_regexp_allowed()` lookahead code.
- Full write-up: `quickjs_bug_report.md`. Not filed upstream.

### Task 2: Bounded chatgpt.com module re-run (200 modules / 80 MiB / depth 32)

- Added env overrides to the probe:
  `NOC_MODULE_BUDGET_MODULES`, `NOC_MODULE_BUDGET_BYTES`,
  `NOC_MODULE_BUDGET_DEPTH` (defaults remain 100 / 20 MiB / 32). Also added
  `NOC_PROBE_FULL_STACK=1` for full stack traces.
- **chatgpt.com result:** 30 modules, 21,845,477 bytes, max depth 2,
  **no budget stop**. The graph was finite; the previous 20 MiB cap was just
  below its real size.
- **First new signal:** inline #5 reached
  `https://chatgpt.com/cdn/assets/633146.94b2200cc7.js`, which does
  `m.b = new URL("../", import.meta.url)`. rquickjs's `Module::declare` left
  `import.meta.url` **undefined**, so `URL` threw
  `TypeError: Invalid URL: relative URL without a base`.

### Task 3: `import.meta.url` hook (follow-up)

- A hook **does** exist: rquickjs exposes `Module::meta()` (wrapping QuickJS's
  `JS_GetImportMeta`). There is no dedicated `set_import_meta` safe method, but
  the returned object is writable. QuickJS's `js_module_set_import_meta()` in
  `quickjs-libc.c` is not linked by rquickjs-sys, but its behavior reduces to
  getting the meta object and setting `url`.
- Added `set_module_meta_url()`. `HttpModuleLoader::load` sets `url` for every
  fetched module, and the probe sets it for the top-level module before
  `module.eval()`.
- Re-ran chatgpt.com with the 200 / 80 MiB budget: the `Invalid URL` error is
  **gone**. Inline #5 now advances to a new real missing API:
  `ReferenceError: TextDecoder is not defined` in
  `617936.255fdc1f7b.js:169:9184` (`new TextDecoder("utf-8").decode(...)`).
  So inline #5 does **not** fully clear yet; `TextDecoder` is the next blocker.
- Tests added: `test_set_module_meta_url_for_declared_module` and
  `test_module_loader_sets_import_meta_url` (24 integration tests total).
- **claude.ai result:** unchanged at 23 modules, 5,977,628 bytes, max depth 5,
  then the same QuickJS `invalid number literal` dead end in
  `shared-m-501-*.js:50:25580`.

### Checks

```text
cargo test --offline             4 unit + 24 integration tests passed
cargo clippy --offline --all-targets   clean
```

---

## Session 8 — 2026-11-29

### Task 1: Global ReadableStream constructor

- Added a real `ReadableStream` class to the shared DOM mock with `{ start, pull, cancel }` underlying sources, `controller.enqueue/close/error`, `getReader()`, `pipeTo()`, and `pipeThrough()`.
- Fetch response bodies are now `ReadableStream` instances too (`__readable_stream_from_native__`), read through the same reader. The native byte source for fetch remains the Rust `__native_stream_read__` bridge; constructed streams use the same reader over a JS queue. There is one stream/reader implementation, not two.
- Added `TextEncoderStream` (readable + writable, UTF-8 encodes writes) because chatgpt inline #4 pipes through it.
- **chatgpt.com result:** inline #4, #6, and #8 all execute without uncaught errors. `streamController.enqueue(...)` and `.close()` now work.

### Task 2: The `.data` / text-node gap in `$RC`

- The error was **not** a missing `document.createTextNode`. `$RC("B:0","S:0")` found `a = document.getElementById("B:0")` (a real `<template>`), then executed `a.previousSibling.data = "$~"`. `previousSibling` was null because the registry was flat: it held elements only and had no parent/child/sibling links.
- The real previous sibling in the source is the React streaming marker comment `<!--$?-->` (nodeType 8), which was never registered. The fix was structural: collect element, text, and comment nodes with `parent`/`children` indices, hydrate the real tree, and give text/comment nodes a working `.data` getter/setter. `document.createTextNode` now also registers its node in the same registry and returns nodeType 3.
- **chatgpt.com result:** inline #9 `$RC("B:0","S:0")` executes without an uncaught error (it writes `$~` to the real `<!--$?-->` comment).

### Task 3: Recursive ES module resolution

- Added `UrlResolver` + `HttpModuleLoader` (both `rquickjs` `Resolver`/`Loader`) and `install_module_loader`. Specifiers resolve against the importing module's URL (top-level inline modules use a synthetic `page#inline-N` base). The loader fetches synchronously, declares the module, and QuickJS recursively calls it for nested imports. Sources are cached by resolved URL, so a shared module is fetched once.
- Added `ModuleBudget` defaults: 100 modules, 20 MiB total, depth 32. A budget stop sets `ModuleLoaderState.stopped_reason` and is reported, never silently hidden.
- **chatgpt.com result:** 23 modules fetched, 20,156,521 bytes, max depth 2, then stopped by the 20 MiB budget while fetching `76629.e621ea89a8.js` (843,646 bytes) at depth 2. The depth-2 route chunks are each 4.5 KB–2.3 MB; their own imports had not been traversed yet, so the graph was still expanding. This is a deliberate safety stop, not a missing API.
- **claude.ai result:** 23 modules fetched, 5,977,348 bytes, max depth 5, then a dead end: QuickJS rejected `shared-m-501-Dm27HrN3.js` with `SyntaxError: invalid number literal` at `50:25580`. Node's parser accepts the same module (`node --check` exit 0), and replacing the regex at that location makes QuickJS parse it, so this is a QuickJS parser limitation, not a missing browser API. The other 30 non-JSON inline scripts and the recursive chain before that module run.

### Tests / checks

```text
cargo test --offline
  4 unit tests passed
  22 integration tests passed (new: parsed comment sibling + data, parsed text .data,
  createTextNode registry, ReadableStream start/pull, TextEncoderStream, recursive
  module loader cache/depth, module budget stop)
cargo clippy --offline --all-targets
  clean
```

---

## Session 7 — 2026-11-29

### Task 1: Populate the DOM registry from the parsed HTML

- `src/lib.rs` now walks the html5ever tree with `collect_element_records()` and registers every element (tag, id, all attributes, direct text) through the shared JS element factory. `element_records_to_js()` serializes the records into the bootstrap.
- `document.getElementById(id)`, `document.querySelector(sel)`, `document.querySelectorAll(sel)`, `document.body`, `document.head`, and `document.documentElement` now resolve against that registry. `#root` is the real `<div id="root">` from the page source.
- Added real `getAttribute` / `setAttribute` / `removeAttribute` / `hasAttribute` / `getAttributeNames` and a `dataset` Proxy (camelCase ⇄ `data-*`) on both server-parsed and script-created elements. Also added `classList`, `style`, `nodeType`, `parentNode`, sibling/child accessors, and simple `tag#id.class[attr=value]` selector matching.
- `examples/probe_sites.rs` uses the same shared DOM mock (`noc_spike::dom_mock_js`) and reports `DOM Elements Registered`.

**TodoMVC control-site before/after (actual probe logs):**

Before:
```
- [script] .../app.bundle.js → threw Error: Minified React error #299 ...
- [script] .../base.js → threw TypeError: not a function [at <anonymous> (eval_script:1:3533)]
| 1 | Error: Minified React error #299 ... |
| 1 | not a function: `if` (TypeError) |
```

After:
```
- **DOM Elements Registered**: `17`
- [script] .../app.bundle.js → executed without uncaught error
- [script] .../base.js → executed without uncaught error

### Missing APIs
_None recorded._
```

React error #299 was thrown by `createRoot` when the container had no `nodeType` (it was receiving the old body stub). The real parsed `<div id="root">` has `nodeType === 1`, so React mounts and both TodoMVC scripts now finish cleanly.

### Task 2: URL constructor + performance stub

- Added `url = "2"` and `serde_json = "1"` to `Cargo.toml`. `url_parse_json()` uses `url::Url` and `Url::join` for relative URLs; `__url_parse__` bridges it to JS.
- JS `URL` exposes `.href` (setter re-parses), `.pathname`, `.search`, `.hostname`, plus `.origin`, `.protocol`, `.host`, `.port`, `.hash`, `toString()` and `toJSON()`.
- `performance.now()` returns monotonic milliseconds from a Rust `Instant`; `performance.mark(name)` only records `{name, startTime}` in `__performance_marks__` (documented as not real User Timing). `getEntriesByName()` / `clearMarks()` are included for convenience.

### Task 3: Callee-extraction bug + script execution model

- **Bug:** QuickJS stack columns are 0-based, but the old `extract_callee_from_source` subtracted 1. On minified code that moved the lookup one character left into an earlier `if (` and reported `not a function: if`. Fixed by using the reported column (with a 1-based fallback), searching forward to the call's `(`, and rejecting JS keywords. If no real callee can be resolved it now reports `not a function: could not resolve callee (TypeError)`.
- **Direct answer:** the inline scripts were **already** executed in one shared QuickJS context per page, in document order. They were not isolated. The actual reason `$RB` was missing is that `rquickjs` evaluates with `EvalOptions.strict = true` by default, so the browser-style implicit global `$RB=[]` threw a `ReferenceError`. Classic scripts now use `strict: false` (modules remain strict, as required by the spec).
- **chatgpt.com result:** `$RB` resolves. Inline #9 now fails later at `TypeError: cannot set property 'data' of null [at $RC (eval_script:2:83)]`, because the mock's `previousSibling` is null; `$RB` is not an external global. Inline #1 and #2 now execute cleanly thanks to `document.documentElement`, `dataset`, and `window = globalThis`.
- **New cascading failures reported, not hidden:** chatgpt.com still needs `ReadableStream`/`TextEncoderStream` (inline #4) and real ES-module resolution for `/cdn/assets/manifest-*.js` (inline #5); the `enqueue`/`close` failures cascade from #4. claude.ai still needs module resolution for `shared-500-*.js`; all 31 inline scripts otherwise execute.

### Tests (actual `cargo test --offline`)

```
running 4 tests  (src/lib.rs callee tests)
test callee_tests::keyword_operand_is_rejected ... ok
test callee_tests::minified_call_resolves_to_real_callee_not_if ... ok
test callee_tests::simple_and_member_calls_resolve ... ok
test callee_tests::unresolvable_callee_returns_none ... ok
test result: ok. 4 passed; 0 failed

running 15 tests  (tests/integration_test.rs)
test test_parsed_dom_registry_attributes_and_dataset ... ok
test test_created_element_attributes_and_dataset ... ok
test test_url_constructor_and_performance_stub ... ok
test test_inline_scripts_share_sloppy_global_context ... ok
... existing 11 tests ...
test result: ok. 15 passed; 0 failed; 0 ignored; finished in 2.05s
```

---

## Session 6 — 2026-11-28

### Task 2: Real-site JS probe, ES module evaluation & cheap global stubs

- **Module-mode evaluation (`examples/probe_sites.rs`)**: detects `<script type="module">` or top-level `import`/`export` statements and evaluates them with `rquickjs::Module::evaluate` (draining jobs + awaiting the module Promise) instead of `ctx.eval`, while skipping non-JS `<script type="application/json">` / `application/ld+json` tags. This eliminated all 4 `SyntaxError`s from the initial probe and exposed real `import` resolution gaps (`could not load module '...'`).
- **Stubs added (`src/lib.rs` & `examples/probe_sites.rs`)**: `self = globalThis`, `requestAnimationFrame`/`cancelAnimationFrame` (timer-backed `setTimeout(cb, 16)`/`clearTimeout`), and `addEventListener`/`removeEventListener` on `globalThis` + `document` (no-op listener-storing stub; does not fire events yet).
- **Improved error capture**: `extract_callee_from_source` parses `(line:col)` from QuickJS stack traces to record the actual callee on `TypeError: not a function` (e.g., `performance.mark`, `.test`).
- **Tests**: `cargo test --offline` remains **11 passed, 0 failed**. Full probe results are in `missing_apis.md`.

### Task 1: Why the test suite went from 0.21s to 2.04s

Investigated — here's the specific cause and why it's fine for now: temporary wall-clock and thread-ID instrumentation across all 11 tests under `cargo test -- --test-threads=4` proved that tests are **not** serialized; they overlap normally across distinct worker threads (`ThreadId(2)`–`ThreadId(17)`), and 10 of the 11 tests finish within 426.1ms total. The entire 2.04s runtime comes from a single test, `test_fetch_network_error_rejects`, which took 2037.9ms (from 11.9ms to 2049.8ms on `ThreadId(12)`) because Windows's TCP stack takes ~2 seconds to fail a connection attempt to an unbound `127.0.0.1` port (`WSAECONNREFUSED` SYN retry backoff) inside `reqwest`/`hyper`. This is an OS-level loopback refusal delay specific to that negative test, not contention or serialization in our Tokio/QuickJS architecture, so it's fine for now.

---

## Session 5 — 2026-11-28

### Task 1: Concurrent fetches
- Added `test_pages/fetch_concurrent.html` and `test_concurrent_fetches` in `tests/integration_test.rs`.
- Fires two concurrent `fetch()` calls (200ms returning `"A"`, 50ms returning `"B"`), asserting `"order:B,A|A=A|B=B"`.

### Task 2: HTTP non-200 vs network error paths
- Updated `fetch()` in `src/lib.rs` so HTTP responses resolve `Promise` once headers arrive with `ok: status >= 200 && status < 300` and `status`, while network-level errors from `reqwest` reject the `Promise`.
- Added `test_pages/fetch_404.html` (`test_fetch_404_resolves_with_ok_false` → `"resolved:ok=false,status=404,body=not found"`) and `test_pages/fetch_network_error.html` (`test_fetch_network_error_rejects` → `"rejected:true"`).

### Task 3: Streaming response bodies (`response.body.getReader()`)
- Enabled `reqwest` `"stream"` feature and added `futures-util = "0.3"` in `Cargo.toml`.
- Wired `resp.bytes_stream()` to a per-stream Tokio task pulled on demand by `__native_stream_read__` when JS calls `reader.read()`.
- Each chunk resolves `{ done: false, value: chunkString }` incrementally as bytes arrive over TCP; EOF resolves `{ done: true, value: undefined }`.
- `response.text()` is now implemented in JS by pumping `this.body.getReader()`.
- Mock server in `tests/integration_test.rs` (`spawn_chunked_streaming_server`) uses `Transfer-Encoding: chunked` with 3 separate writes + `flush()` + 50ms delays.
- Added `test_pages/fetch_streaming.html` and `test_fetch_streaming_chunks`, asserting `"count=3|body=alpha-beta-gamma"`.
- **What is still simplified**: `value` is a UTF-8 lossy `String` rather than `Uint8Array`; `response.headers`, `reader.cancel()`, and non-GET methods are not implemented.

### Actual `cargo test --offline` output (Session 5)

```
    Finished `test` profile [unoptimized + debuginfo] target(s) in 7.41s
     Running unittests src\lib.rs (target\debug\deps\noc_spike-1fc0a89ae51e5635.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running unittests src\main.rs (target\debug\deps\noc_spike-98ba6a0892bc1873.exe)

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests\integration_test.rs (target\debug\deps\integration_test-cbb5cdde5737ff3d.exe)

running 11 tests
test test_static_html ... ok
test test_dynamic_js_sets_innertext ... ok
test test_dom_mutation_appends_text ... ok
test test_fetch_404_resolves_with_ok_false ... ok
test test_clear_timeout_cancels_timer ... ok
test test_settimeout_callback_runs ... ok
test test_fetch_and_timer_concurrency ... ok
test test_fetch_streaming_chunks ... ok
test test_timer_order_respects_wall_clock_delay ... ok
test test_concurrent_fetches ... ok
test test_fetch_network_error_rejects ... ok

test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.04s

   Doc-tests noc_spike

running 0 tests

test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
```

---

## Previous sessions

- **Session 4**: Non-blocking `tokio::runtime::Builder::new_current_thread()` + `tokio::select!` event loop; async `fetch()` + `test_fetch_and_timer_concurrency` (`7 passed, 0 failed`).
- **Session 3**: Real wall-clock `setTimeout`/`clearTimeout` with `Instant` (`6 passed, 0 failed`).
- **Session 2**: Refactored to `src/lib.rs` + `src/main.rs`; `createElement`/`appendChild`/`querySelector` (`4 passed, 0 failed`).
- **Session 1**: Initial `noc-spike` proof of concept (`static.html` and `dynamic.html`).















