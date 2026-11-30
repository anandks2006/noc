# Performance backlog (documented future work)

Status: **not implemented**. This file records the remaining options from the
performance review so they are not lost or re-litigated from scratch. Nothing
here is a routine change; each item names its tradeoff and the evidence needed
before starting.

Already landed (for context, keep these out of the backlog):

- 16 ms input poll, all queued key events drained, key repeat accepted.
- Focus commands skip the pump/snapshot round-trip.
- 30 ms post-command pumps; interactive settling ignores far-future timers.
- TUI redraws only when dirty; draw cost is O(viewport), not O(document).
- 80 ms coalesced background re-render on DOM mutations.
- Static-shell preview before slow modules settle.
- Back repaints a bounded snapshot immediately, then refreshes.
- Back history shares `Arc<[String]>` line buffers (no per-entry copy).
- Shared process-wide blocking HTTP client (TLS/connection reuse).
- Pending JS timers/fetches are released at page teardown.
- mimalloc global allocator in the TUI.
- QuickJS heap cap (`NOC_JS_HEAP_MB`, default 512) with a recoverable
  "page too heavy" error.

## 1. Parallel speculative module prefetch

**Problem:** the ES module loader is synchronous and serial; every discovered
static import is a blocking round trip. A few hundred small chunks make load
latency additive.

**Approach:** before executing external scripts/modules, scan sources for
static `import ... from "..."`, `export ... from "..."`, and literal
`import("...")`. BFS the graph and fetch a bounded frontier concurrently into
the same source cache the loader reads. Strict caps (modules/bytes/depth/wall
clock) and a deadline; the synchronous loader stays authoritative and fetches
any miss.

**Expected:** 2–4× on latency-bound module graphs.

**Tradeoff:** extra bandwidth for prefetched modules that are never executed;
needs budget accounting that counts cache hits.

**Gate:** measure time-to-`DOMContentLoaded` and total module bytes on 3–5 real
sites before/after; reject if bytes grow more than ~20%.

## 2. Persistent asset cache

**Problem:** every navigation and Back refetches the same framework chunks.

**Approach:** on-disk cache for content-hashed JS/CSS/asset URLs
(`Cache-Control`/`ETag` revalidation for everything else; never cache
`no-store`). Bounded by size and age.

**Expected:** large reduction in repeat network use; Back on heavy sites still
re-executes but stops re-downloading.

**Tradeoff:** disk space, invalidation bugs, and stale-content risk. Keep the
HTTP cache semantics honest rather than a blind TTL.

**Gate:** cache hit-rate and byte-savings instrumentation; a correctness test
that a changed `ETag` is revalidated.

## 3. Bytecode cache — needs an explicit decision

> **Requires patching `rquickjs-sys` or upstream rquickjs. This is not a
> routine task; get an explicit decision before attempting it.**

**Problem:** re-parsing 10 MB+ bundles dominates revisits.

**Why it is blocked:** rquickjs 0.15 exposes no bytecode read/write API. The
vendored QuickJS has the C functions, but the shipped bindings and the safe
wrapper do not surface them. Implementing this means either:

- patching/vendoring `rquickjs-sys`/`rquickjs-core` to expose
  `JS_WriteObject` / `JS_ReadObject` (and cache invalidation tied to module
  source hash), or
- contributing the API upstream first.

**Expected:** large win on revisits of heavy bundles.

**Tradeoff:** a fork/vendor patch is a maintenance and supply-chain commitment;
bytecode is engine-version-specific and must be invalidated on any engine or
source change.

**Gate:** an ADR-level decision, not a backlog pull. Decide fork vs upstream,
versioning/invalidation scheme, and cache size/eviction before writing code.

## 4. bfcache (live page context)

**Problem:** Back re-executes the page even with the instant snapshot.

**Approach:** keep one previous QuickJS context + DOM alive and switch back to
it; drop it on a timeout or when another page needs the slot.

**Expected:** truly instant Back with preserved JS state.

**Tradeoff:** 30–100 MB per cached page, lifecycle/ownership complexity, and a
deliberate increase in idle memory. Conflicts with "low resource" unless the
cache is explicitly opt-in.

**Gate:** measure resident memory for TodoMVC/chatgpt contexts; cap at one
entry and a time budget.

## 5. Lazy or arena-backed DOM

**Problem:** every parsed node becomes a JS object and every element carries
a listener map, dataset proxy, style proxy slot, etc.

**Approach:** lazy element materialization or arena storage with stable
handles; only nodes touched by scripts/rendering become full JS objects.

**Expected:** lower startup CPU and memory on large pages; likely the biggest
memory win available.

**Tradeoff:** the largest refactor in this list — every DOM bridge, selector,
event path, and renderer depends on the current object model. High regression
risk.

**Gate:** profiling on a 10k-node page, then a prototype behind a feature flag.

## 6. Streaming HTML parse and earlier shell

**Problem:** parsing waits for the full document; preview only appears after
`DOMContentLoaded`.

**Approach:** incremental parse + incremental node registration, painting the
shell as bytes arrive.

**Expected:** better time-to-first-paint on slow servers.

**Tradeoff:** partial DOM must be clearly non-interactive; parser and registry
correctness work; interacts with script ordering.

**Gate:** TTFB-style measurement on a throttled local server.

## 7. Delta snapshots over IPC/in-process channel

**Problem:** each update serializes the whole rendered text and rebuilds all
lines in the TUI.

**Approach:** send a content hash plus a line diff, or only the viewport window
plus a page hash.

**Expected:** lower per-command cost on very large documents.

**Tradeoff:** protocol complexity and cache-coherency bugs; easy to get wrong.

**Gate:** profile a 1 MB rendered page under repeated keystrokes.

## 8. Process-per-page worker (containment, not speed)

**Problem:** engine bugs, infinite loops, and aborts take the TUI with them.

**Approach:** self-spawn `noc --page-worker`; the TUI supervises over a small
IPC protocol. Budgets stay inside the worker. See
`docs/adr/0001-page-isolation.md`.

**Expected:** crash/hang containment, hard memory/CPU limits, no terminal
corruption by page code.

**Tradeoff:** IPC serialization latency and process startup. This makes the app
**more robust, not faster**. Do not sell it as a performance feature.

**Gate:** the ADR is already proposed; implementation is a separate decision.

## 9. Smaller follow-ups (only if profiling demands them)

- Throttle/adjust the 80 ms background snapshot window per page.
- Cache the rendered element list between identical snapshots.
- Avoid re-serializing unchanged `ElementInfo` fields.
- Replace the remaining per-key allocations in the TUI status line.

## Measurement harness (prerequisite for the above)

Before any of items 1–7, add a repeatable benchmark that reports:

- DNS/connect/TLS/first-byte/total for the page document;
- module count/bytes/depth and total module wall time;
- time to first preview, time to `Loaded`, time per command;
- peak RSS and peak QuickJS heap (`Runtime::memory_usage`).

Without that, changes here are guesses. The current numbers (TodoMVC demo
~2.5–3.3 s end-to-end; chatgpt smoke 15–37 s, network-variable) are not enough
to attribute time precisely.
