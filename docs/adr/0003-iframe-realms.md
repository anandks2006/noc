# ADR 0003 — Iframe realms and cross-origin isolation

- Status: Accepted (Phase 1 implemented in session 73/74)
- Date: 2026-12-20

## Context

Text mode renders frames into one shared Rust DOM so Text, Visual and Reader
projections see the same content with one engine. That is correct for layout,
but browsers give each frame its own JavaScript global object (realm) and give
cross-origin frames a separate origin with opaque access rules. Running frame
scripts in the page realm would let a third-party frame mutate the host page,
and exposing the host `window` to a frame would break the security model.

The single-engine rule from the PRD still applies: one DOM/CSS/JS/networking
stack, with presentation modes as thin clients. A full browser process model
(process-per-frame) is out of scope here; QuickJS contexts inside one page
runtime are the practical isolation boundary.

## Decision

1. Frame markup is parsed into its own Rust `Document` and a dedicated QuickJS
   `Context` (`Context::full` on a runtime created with `new_js_runtime`) for
   each frame. Frame scripts execute in that context, never in the host context.
2. Frame contexts receive the same DOM bindings/shims as the host page but are
   initialized with `parent`/`top` proxies that only expose `postMessage`, and
   with `frameElement = null`. Host-side `contentDocument` returns `null` for
   cross-origin frames; same-origin frames can script their own subtree only.
3. Frame scripts run during page setup (bounded by the normal script budget).
   After they settle, the frame document body is serialized back into the
   parent frame subtree so the shared Text/Visual/Reader projections reflect
   DOM mutations. This is a snapshot handoff, not a live shared DOM.
4. `postMessage` from a frame is delivered as a `MessageEvent` on the host
   `<iframe>` after the frame's synchronous scripts finish. Async frame timers
   and networks are not yet bridged.
5. Embedded `<script>`, `<style>`, `<link>`, `<base>`, `<meta>`, `<title>` and
   `<template>` nodes are stripped from frame markup before it enters either
   document: there is no separate CSS realm and no second network stack per
   frame, and frame CSS must not leak into the host cascade.

## Consequences

- Frame globals, `this`, variables and event listeners are isolated from the
  host realm; a frame cannot reach `document.body` of the host page.
- Cross-origin frames render text but their DOM is opaque to host script, and
  frame script cannot read host state; only `postMessage` crosses the boundary.
- This is realm isolation, not OS isolation: both realms share one worker
  process, allocator, QuickJS runtime policy and network policy.
- Full frame API parity (`contentWindow` methods, focus, history, nested
  frames, async frame timers/network) needs a later phase; this ADR deliberately
  bounds phase 1 to deterministic setup-time execution and snapshot handoff.

## Non-goals

- Servo/GUI compositor or process-per-frame.
- Executing third-party frame scripts with host privileges.
- Cross-origin cookie/credential model beyond the existing shared request policy.
