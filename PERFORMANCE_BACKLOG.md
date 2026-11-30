# Performance backlog (documented future work)

Status: **partially implemented**. Items 1 and 7 are implemented (session 40);
item 2 has a session-local source cache but no disk/HTTP cache; item 3 is
blocked by the rquickjs public API. The rest remains documented future work.
Nothing here is a routine change; each item names its tradeoff and the evidence
needed before starting.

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
- Optimized dev/test profiles (`opt-level = 2`) so `cargo run` matches release
  interpreter performance.
- CSS rightmost-selector rule index.
- Parallel static module-graph prefetch into a shared source cache
  (`NOC_MODULE_PREFETCH`, `NOC_MODULE_PREFETCH_THREADS`).
- Process-wide bounded module source cache (`NOC_MODULE_CACHE_MB`).
- Data-only DOM nodes with methods/getters on prototypes.
- Incremental snapshot patches over IPC (`UiEvent::Patched`).


## 1. Parallel speculative module prefetch — implemented (session 40)

**Problem:** the ES module loader is synchronous and serial; every discovered
static import is a blocking round trip. A few hundred small chunks make load
latency additive.

**Implemented:** before executing external scripts/modules, NOC scans sources
for static `import ... from "..."`, `export ... from "..."`, and literal
`import("...")`. It BFS-fetches a bounded frontier concurrently
(`NOC_MODULE_PREFETCH_THREADS`, default 8) into the same `ModuleSourceCache`
the loader reads (`NOC_MODULE_PREFETCH=0` disables). Module count/byte/depth
budgets and a wall-clock deadline bound the work; the synchronous loader stays
authoritative and fetches any miss.

**Measured:** ChatGPT's 31-module graph downloaded in ~5.9–6.4 s with 8 or 16
threads (bandwidth-bound), removing those fetches from module evaluation.
Prefetch is most useful on latency-bound graphs, not large-chunk sites.

**Tradeoff:** extra bandwidth for prefetched modules that are never executed;
budget accounting counts cache hits.

**Tests:** `test_module_prefetch_fetches_static_imports_in_parallel`.

## 2. Persistent asset cache — partial (session-local source cache only)

**Problem:** every navigation and Back refetches the same framework chunks.

**Implemented:** a process-wide, bounded in-memory `ModuleSourceCache`
(`NOC_MODULE_CACHE_MB`, default 64; `NOC_MODULE_CACHE=0` disables) reuses
external script/module bytes across navigations. This is **not** an HTTP cache:
it ignores `Cache-Control`/`ETag`, does not persist across process restarts, and
does not cache documents/CSS/images.

**Remaining:** on-disk cache for content-hashed JS/CSS/asset URLs
(`Cache-Control`/`ETag` revalidation for everything else; never cache
`no-store`). Bounded by size and age.

**Tradeoff:** disk space, invalidation bugs, and stale-content risk. Keep the
HTTP cache semantics honest rather than a blind TTL.

**Gate:** cache hit-rate and byte-savings instrumentation; a correctness test
that a changed `ETag` is revalidated.

**Tests:** `test_module_source_cache_survives_navigation`.

## 3. Bytecode cache — blocked by the rquickjs public API

> **Confirmed blocked in session 40.** rquickjs 0.15 exposes `Module::write`
> only for **evaluated** modules, and QuickJS rejects writing an evaluated
> module ("unsupported object class"). `Module::as_ptr` is `pub(crate)`, so a
> safe pre-eval `JS_WriteObject` is not reachable. Source caching is the current
> mitigation; this needs upstream or a vendored binding change.

**Problem:** re-parsing 10 MB+ bundles dominates revisits.

**Why it is blocked:** rquickjs 0.15 exposes no pre-eval bytecode read/write
API. The vendored QuickJS has the C functions, but the shipped bindings and the
safe wrapper do not surface them. Implementing this means either:

- patching/vendoring `rquickjs-sys`/`rquickjs-core` to expose
  `JS_WriteObject` / `JS_ReadObject` on a declared module before evaluation
  (plus cache invalidation tied to module source hash), or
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

## 7. Delta snapshots over IPC/in-process channel — implemented (session 40)

**Problem:** each update serialized the whole rendered text and rebuilt all
lines in the TUI.

**Implemented:** after `Loaded`, the driver sends `UiEvent::Patched` with a
line-based `TextPatch` (common prefix/suffix + replacement lines) and includes
element descriptors only when the element list changed. The TUI applies patches
in order and falls back to ignoring stale revisions. `TextPatch::between/apply`
has a round-trip unit test. Background and command-driven updates both use it.

**Remaining:** patches still cross the worker as JSON; there is no binary
framing or viewport-window streaming, and a full text scan still happens to
compute the diff.

**Expected:** lower per-command cost on very large documents.

**Tradeoff:** protocol complexity and cache-coherency bugs; revision checks are
the guard against applying a stale patch.

**Tests:** `interactive::tests::text_patch_roundtrips_insert_replace_and_delete`,
live class/style and background-mutation integration tests.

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
