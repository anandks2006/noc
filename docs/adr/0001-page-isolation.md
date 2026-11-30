# ADR 0001: Isolation model for untrusted pages

- Status: **Accepted** (implemented in session 36)
- Date: 2026-11-30
- Decision owner: NOC browser spike

## Context

NOC currently executes fetched HTML/JavaScript in the same process as the
terminal UI:

- QuickJS runs in-process through `rquickjs`.
- The DOM, timers, URL/crypto bridges, and a growing Web API mock live in the
  same address space.
- Missing API calls and engine parser bugs are already visible on real sites
  (three QuickJS-NG regex/parser reports, one native stack-overflow path).
- The interactive TUI now holds a live page session and accepts input.

The next architectural question is not "which API to add next" but **what is
the trust boundary for a page**. A page is arbitrary code from the network. It
can be buggy, hostile, or both. The current process shares memory, file
descriptors, the terminal, and the Rust host with the page.

### Constraints

- Ship as a **single Rust binary** (platform-specific binaries are acceptable;
  a separate installer/service is not).
- **Sub-second launch** for the common "open one URL" path.
- **Low idle memory** when the user is reading a page.
- Windows and Linux are first-class.
- Incremental delivery: we cannot pause feature work for a six-month sandbox
  project.
- The TUI must survive page crashes, infinite loops, and memory blowups.

## Threat model

1. **Engine bugs**: parser/interpreter bugs in QuickJS or the Rust bindings can
   cause memory corruption, native stack overflow, or process abort.
2. **Resource exhaustion**: infinite JS loops, timer storms, giant module
   graphs, huge DOMs, unbounded allocation.
3. **Host-bridge abuse**: pages call Rust bridges (`__url_parse__`,
   `__native_navigate__`, crypto, timers, future fetch/file APIs). A bug in a
   bridge can cross the JS/Rust boundary.
4. **Data exfiltration**: once real network/file APIs exist, a page must not
   read arbitrary files or contact arbitrary origins without policy.
5. **UI corruption**: a page must not be able to write terminal escape
   sequences outside the TUI rendering path or leave the terminal unusable.

## Options

### Option A — Page-level resource budgets (cheap, partial)

Keep one process, but enforce per-page limits:

- QuickJS memory limit, stack limit, interrupt handler/deadline.
- Module count/bytes/depth (already implemented).
- Timer/fetch/stream caps and a virtual-time or wall-clock budget.
- DOM node/attribute/text caps.
- Recursion/depth guards for Intl, tree walkers, etc.

**Pros**

- Minimal launch and memory overhead; no IPC.
- Reuses the current architecture.
- Directly addresses hangs, memory blowups, and runaway module graphs.
- Easy to add incrementally; useful even if a stronger boundary arrives later.

**Cons**

- **Not a security boundary.** A QuickJS or Rust bridge memory-safety bug still
  compromises the whole process and terminal.
- A page can still corrupt shared host state through any bridge bug.
- No crash containment: a native abort takes the UI with it.
- Budgets are policy, not isolation.

**Fit**: necessary defense-in-depth, but insufficient for untrusted pages.

### Option B — Process-per-page isolation (expensive, thorough)

Run each page in a child process of the same `noc` binary
(`noc --page-worker`). The TUI process owns the terminal and sends commands
over a narrow IPC protocol (JSON lines or length-prefixed messages). The worker
owns QuickJS, the DOM, timers, and page state.

Add OS-level confinement around the worker:

- Windows: Job Object limits (memory, CPU, process count), restricted token /
  AppContainer where available, no inherited handles except IPC pipes.
- Linux: `rlimit`s, seccomp-bpf allowlist, namespaces/cgroups where available,
  no inherited file descriptors except IPC.

**Pros**

- Real crash and memory containment: kill the worker, keep the TUI alive.
- The TUI's terminal state is never owned by page code.
- A worker can be killed on a deadline without unwinding hostile JS.
- Network/file policy can be enforced at the worker boundary.
- Same binary; no new runtime dependency.
- Compatible with later sandbox layers.

**Cons**

- Process spawn + QuickJS/DOM startup cost; must be measured against the
  sub-second target (likely tens of milliseconds for a warm single worker, but
  not free).
- One worker's resident memory is additional to the TUI. With one page, still
  acceptable for a terminal browser; multiple tabs would multiply it.
- IPC serialization of snapshots/commands; must keep the protocol small (text,
  element descriptors, not whole DOMs).
- Lifecycle complexity: startup handshake, navigation, crash/restart, orphan
  cleanup, platform-specific sandbox setup.
- Harder debugging; logs must be forwarded.

**Fit**: the strongest practical boundary that still fits a single-binary,
one-page terminal browser. The cost is real but bounded and incremental.

### Option C — WASM-sandboxed JS execution (middle ground)

Compile QuickJS (or another engine) to WebAssembly and run it inside a WASM
runtime (e.g. wasmtime/wasmi) with:

- memory limits and fuel/epoch interruption;
- no WASI filesystem/network capabilities;
- a narrow host-call interface for DOM snapshots, input, and navigation.

**Pros**

- Memory-safe sandbox boundary around the engine; deterministic resource
  limits; portable across OSes.
- No OS-specific process sandbox code.
- Can run in the same process; lower process-management complexity than B.

**Cons**

- Large dependency and binary-size increase.
- QuickJS/rquickjs integration must be rewritten against a WASM ABI; the DOM
  mock and host bridges cross a WASM boundary, adding serialization and latency
  to every DOM event/query.
- WASM runtime idle memory and cold-start cost can exceed the current
  QuickJS runtime; sub-second launch needs measurement.
- A bug in the host-call bridge can still compromise the trusted host; WASM
  protects the engine's memory, not the bridge's policy.
- Most invasive change to the current codebase.

**Fit**: attractive long-term for portable sandboxing, but the highest
architectural churn for this stage and not clearly better than B for a
single-page terminal browser.

## Comparison

| Criterion | A: budgets | B: process-per-page | C: WASM sandbox |
|---|---|---|---|
| Crash containment | none | strong | engine-only |
| Memory-safety boundary | none | OS process | WASM linear memory |
| Host-bridge abuse | shared address space | IPC policy boundary | narrow host calls, still trusted host |
| Launch cost | ~0 | process + engine startup | WASM runtime + engine startup |
| Idle memory | baseline | + one worker | + WASM runtime/engine |
| Implementation cost | low | high | very high |
| Single-binary fit | excellent | excellent (self-spawn) | good but dependency-heavy |
| Platform work | none | Windows + Linux sandboxing | mostly portable |
| Incremental path | immediate | staged | rewrite |

## Decision

Adopt **Option B, process-per-page isolation**, with **Option A budgets as a
mandatory defense-in-depth layer inside the worker**.

Rationale:

- NOC will execute arbitrary web JavaScript. Budgets alone cannot contain an
  engine or bridge memory-safety bug, and cannot keep the terminal alive after a
  native abort.
- Process isolation is the only option that gives crash containment and a
  policy boundary without replacing the JS engine or the DOM architecture.
- It still ships as one binary: `noc` re-executes itself as a worker.
- The cost is bounded and can be staged; WASM can be revisited later as a
  portable inner sandbox, but it is not the first boundary to build.

## Staged path

1. **Now / before real network APIs**: keep page-level budgets (memory, stack,
   timers, modules, DOM size) and the TUI host separate from page code.
2. **Worker split**: move the live `interactive::Page` into `noc --page-worker`;
   define a small JSON IPC protocol (load, snapshot, focus/click/input/submit,
   navigation, shutdown); TUI owns the terminal.
3. **OS confinement**: Job Object limits on Windows; rlimits/seccomp on Linux;
   no inherited handles except IPC; kill on budget/crash.
4. **Policy**: explicit allow/deny for schemes/origins/file access; fetch stays
   behind the worker boundary.
5. **Optional later**: WASM engine sandbox inside the worker if portable
   multi-tenant execution becomes a requirement.

## Consequences

- The TUI becomes a supervisor, not a page executor.
- Page snapshots become serialized messages; keep them compact.
- Page crashes become recoverable events ("page crashed — reload").
- Sub-second launch must be measured after the worker split; if process startup
  dominates, consider a pre-warmed worker or lazy engine initialization.
- Idle memory increases by one worker; acceptable for one page, needs a tab
  policy before multiple pages.
- Testing must cover worker death, IPC framing, timeout kills, and terminal
  restoration independently of page behavior.

## Implementation status (session 38)

Implemented:

- `noc --page-worker <url>` runs the engine in a child process; the TUI parent
  only speaks **length-prefixed JSON frames** with a protocol version
  handshake, a 64 MiB frame cap, a bounded event channel, and explicit
  malformed/oversized-frame handling.
- The worker starts with a **scrubbed environment**: only OS essentials,
  proxy variables, and `NOC_*` settings are inherited. User API keys and
  unrelated secrets are not exposed to page code.
- `WorkerSession` owns the child, sends `Quit` on drop, kills after a 500 ms
  grace period, and reports an unexpected exit as a recoverable error. `r`
  respawns a worker for the current URL.
- Windows: Job Object with `KILL_ON_JOB_CLOSE`, per-process and per-job memory
  limits (`NOC_WORKER_MEMORY_MB`), `ACTIVE_PROCESS=1` (no child processes),
  die-on-unhandled-exception, and UI restrictions that deny clipboard,
  desktop, global atom, display-setting, and exit-Windows access.
- Linux: `RLIMIT_AS`, optional `RLIMIT_CPU`, `RLIMIT_CORE=0`, non-dumpable,
  `no_new_privs`, and a seccomp-BPF denylist for exec/fork-adjacent process
  creation, mount/namespace changes, ptrace, kernel module and keyring
  operations, and similar escape primitives. Threads and network stay
  available. `NOC_NO_SECCOMP=1` opts out.
- Fetch/navigation policy: HTTP(S)-only fetch; `file:` navigation only from a
  file document; optional `NOC_ALLOWED_ORIGINS` allowlist and
  `NOC_BLOCK_PRIVATE_NETWORK=1`; CORS is checked on **every redirect hop**;
  SameSite Strict/Lax cookies are suppressed for cross-site subresources.
- The worker engine runs on a large-stack thread, preserving the pre-split
  stack budget.
- Tests cover worker handshake/load/IPC frames, oversized frames, malformed
  commands, stdin-EOF orphan cleanup, spawned WebSocket traffic, custom
  elements, CSS selector depth, and the React/Svelte TodoMVC acceptance flow.

Still not implemented:

- Windows AppContainer/restricted-token creation. The Job Object is the
  practical confinement layer; AppContainer requires granting package access
  to the executable and a profile lifecycle that is not yet built.
- Linux mount/user namespaces or Landlock path confinement. Seccomp and
  rlimits are the current Linux layer.
- Multi-page/tab workers, idle eviction, binary snapshot compression, and a
  pre-warmed worker for the sub-second launch target.

## Open questions

- Exact IPC framing and backpressure policy.
- Windows AppContainer availability versus Job Objects only.
- Linux seccomp profile scope for QuickJS and TLS.
- Whether `file://` is allowed at all, and under what policy.
- Multi-page model (one worker per page vs. one worker with multiple contexts).
- Whether a future WASM engine can reuse the same IPC boundary.
