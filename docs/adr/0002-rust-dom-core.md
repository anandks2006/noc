# ADR 0002 — Rust-authoritative DOM core and shared layout direction

- Status: Accepted (Phases 1, 2, 5, 6 implemented; Phase 3 bindings landed as a handle-based spike; live engine not migrated; Phases 4/7 pending)
- Date: 2026-12-01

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

The live page pipeline still uses the JavaScript mock DOM by default; a
Rust-DOM path exists behind `NOC_RUST_DOM=1` for both the one-shot pipeline and
the interactive session (the shared `INTERACTIVE_JS` snapshot/command layer
runs on the Rust bindings). All local test suites (71 lib, 24 bin, 122
integration, 4 worker) pass under the flag, including the runtime APIs (fetch,
streams, Blob, Intl, crypto, storage, cookies, Workers), selector engine,
semantic layout/text projection, and dynamic script execution. The ignored
React TodoMVC real-site test still fails under the flag (React event bundle
exception), so the default has not switched and the mock cannot yet be removed.
Slots/event retargeting and the React compatibility gap remain.


- The new core has no dependency on QuickJS or the TUI and is independently
  testable.
- Node removal detaches but does not free a node; freeing/reuse is available in
  the arena and will be used when bindings implement lifecycle/GC policy.
- Cross-document access is rejected. `import_node` performs a deep/shallow copy;
  true adoption can be added with explicit source ownership.
- Attribute namespaces are stored per element, but conversion currently copies
  local names/values only.
- MutationObserver/event/custom-element state is not yet built on the Rust core.
- Until Phase 3–7 land, there are temporarily two DOM representations: the live
  JS mock and the new Rust core. The success metric is reducing that to one.

## Non-goals in this phase

- Switching the live page worker to the Rust DOM.
- Replacing the JS mock DOM wholesale.
- Visual/reader rendering.
- Full CSS specification coverage.
- GPU or OS sandbox work.
