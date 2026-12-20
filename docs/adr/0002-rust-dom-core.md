# ADR 0002 — Rust-authoritative DOM core and shared layout direction

- Status: Accepted (live engine runs on Rust DOM; Phases 1–6 implemented; Text/Visual/Reader projections share the Rust DOM/CSS/session; frame realms are isolated per ADR 0003; Text snapshot formatting is Rust-owned with JS control metadata; graphical Visual and full CSS paint/layout remain pending)
- Date: 2026-12-01 (updated 2026-12-20)

## Context

The live NOC document is the JavaScript mock DOM in `src/lib.rs`'s
`DOM_MOCK_TEMPLATE`. Rust parses HTML with `html5ever`, hydrates a JavaScript
object graph, and after script execution treats that graph as authoritative.
Text mode renders from a JS-produced string. This makes a shared layout tree,
visual mode, and reader mode difficult: there is no Rust tree to lay out, and
CSS/layout would otherwise be implemented twice.

The product direction is one document, one style computation, and one layout
tree consumed by text, visual, and reader modes. QuickJS remains the JavaScript
engine and mutates the document through bindings.

## Decision

1. Rust becomes the sole owner of the live DOM, CSS computation, and layout.
2. Node storage is a generational arena with `NodeId { index, generation,
   document }`. Stale ids and cross-document ids are rejected.
3. The first milestone is the Rust DOM core, independent of the existing JS
   mock DOM, so it can be tested without destabilizing the working engine.
4. `html5ever` remains the parser. Phase 2 converts its `RcDom` result into the
   Rust core; a direct custom tree sink can replace that conversion later.
5. QuickJS DOM wrappers will map one JS wrapper per `NodeId` and mutate the
   Rust document. This is Phase 3 and is not implemented yet.
6. Text/visual/reader renderers will consume the same layout output. Visual and
   reader mode are explicitly outside the first DOM core milestone.

## Implemented in this phase

- `src/dom/arena.rs`: generational arena, slot reuse, stale-id tests.
- `src/dom/node.rs`: node kinds, `NodeId`, attributes, shadow-root metadata.
- `src/dom/document.rs`: tree operations, cycle/reference validation, document
  child restrictions, attributes, text content, cloning/import, document
  position, revision counter, configurable limits, unit tests.
- `src/dom/parse.rs`: `html5ever` → Rust `Document` conversion with structural,
  malformed-HTML, namespace, and limit tests.
- `src/dom/mod.rs`: public module boundary and re-exports.

The existing engine still uses the JavaScript DOM. This is deliberate: the new
core is additive until bindings, events, observers, custom elements, CSS, and
layout are ready.

## Phase 3 note

Phase 3 is now implemented as a handle-based binding spike in
`src/dom/js_bindings.rs`. Native Rust functions take integer node handles and
the DOM API/prototypes are installed from JavaScript; this avoids rquickjs
`This`/`Ctx` capture-lifetime problems. Wrapper identity is cached per handle,
and JavaScript DOM mutations update the Rust document directly.

**Session 54 update:** the legacy JavaScript mock DOM has been removed. The
live one-shot pipeline and interactive/TUI session now always run on the Rust
document; `NOC_RUST_DOM`/`NOC_JS_MOCK`/`set_rust_dom_force` no longer exist.
All local suites and clippy passed, and ignored React TodoMVC, Svelte TodoMVC,
ChatGPT, and Claude baselines pass on the default Rust engine.

**Session 55 update:** Text/Visual/Reader are now projections of one live
page-worker session. `Command::SetView` switches the projection without
reloading the page (DOM, JS runtime, cookies and state stay in the same worker).
- `src/dom/projection.rs` projects the shared `LayoutTree` into a bounded
  terminal cell grid for Visual mode (`noc visual <url>`, `v`). This is a
  terminal-cell projection, not a graphical/Servo renderer.
- `src/dom/reader.rs` extracts clean article structure from the shared Rust
  DOM/CSS for Reader mode (`noc reader <url>`, `r`).
- `Document` tracks live form-control `value`/`checked` properties so Visual
  and semantic projections reflect edits without mutating attributes.
- Async `fetch()` stream bodies decode gzip/brotli incrementally and
  deflate/multi-coding at EOF (see `HttpStreamDecoder` in `src/lib.rs`).

**Session 56 update:** Text-mode line/control-marker formatting moved to Rust
(`src/dom/text.rs`) with stable control indices owned by `Document`; JS now only
scans controls and returns metadata. Shadow DOM slots/assigned nodes/getRootNode
and event retargeting/composedPath are implemented over the Rust DOM. Layout
adds flex row/column (+gap/reverse) and relative/absolute/fixed positioning;
Layout/Text consume flattened shadow/slot children. Visual cells track wide
glyphs and control-marker clicks map back to shared controls; Reader has
content-hint pruning and an e-ink 72-column profile; streaming fetch decodes
UTF-8 incrementally and deflate incrementally.

**Session 57 update:** closed-shadow `composedPath()` filtering and shadow-root
style computation (with host inheritance) are implemented; CSS Grid basic
px/`fr`/auto tracks + gaps and row-major auto placement landed; IndexedDB now
has indexes/cursors/range and unique queries. **Session 58 update:** slotchange
scheduling, IDB transaction/upgrade rollback, grid `repeat`/`minmax` tracks,
and basic `:host`/`::part` matching landed. **Session 59 update:** shadow CSS scoping and constructable/adopted
stylesheets, grid areas/column spans, flex justify/align, and a device-agnostic
e-ink export helper landed. **Session 60 update:** service-worker lifecycle + same-origin GET fetch
interception subset, grid auto-fit/dense/row spans, `:host-context`/`::slotted`
and document-level `::part` CSS, and Linux Landlock write restrictions landed.
**Session 63 update:** live per-page QuickJS contexts with suspend/resume
bfcache, worker Cache Storage/clients/sync/navigationPreload lifecycle, and
headless PPM pixel output landed. Remaining convergence gaps: Windows
AppContainer confinement, GUI/Servo window compositor, explicitly persisted
service-worker registration/cache across restarts, explicit multi-tab UI, and
physical e-ink transport remain follow-up work.
**Session 74 update:** frames now run in dedicated QuickJS realms with isolated
globals and a postMessage-only parent proxy (ADR 0003); cross-origin frame DOM
is opaque to host script. Cache API matching, CSS percentage/border-box sizing,
and a terminal file picker advanced compatibility. Process-per-frame isolation,
async frame timers/network, and full CSS paint fidelity remain follow-up work.


- The new core has no dependency on QuickJS or the TUI and is independently
  testable.
- Node removal detaches but does not free a node; freeing/reuse is available in
  the arena and will be used when bindings implement lifecycle/GC policy.
- Cross-document access is rejected. `import_node` performs a deep/shallow copy;
  true adoption can be added with explicit source ownership.
- Attribute namespaces are stored per element, but conversion currently copies
  local names/values only.
- MutationObserver/event/custom-element/Shadow DOM state now lives on the Rust
  core (with remaining slot/retargeting gaps); the old duplicate JS mock DOM
  representation is gone.

## Non-goals in this phase (historical; see Session 55 update above)

- Switching the live page worker to the Rust DOM — completed in Session 54.
- Replacing the JS mock DOM wholesale — completed in Session 54.
- Visual/reader rendering — terminal-cell projections landed in Session 55;
  graphical/pixel rendering remains out of scope until a separate ADR.
- Full CSS specification coverage — still partial (display/visibility/basic
  block-inline flow only).
- GPU or OS sandbox work — still out of scope.
