# Missing APIs & HTTP Probe Report

**Probe run:** `Current run after interactive browser changes (200 modules / 80 MiB / depth 32)`

Executed each fetched site's `<script>` tags and external bundles in `rquickjs` (using ES module evaluation when `type="module"` or top-level `import`/`export` is detected, classic script evaluation otherwise) with the current NOC mocks loaded. All classic scripts on a page share one JS context and run in document order; classic scripts are evaluated in sloppy mode so browser-style implicit globals work. The DOM registry is hydrated from the server-parsed HTML, including element, text, and comment nodes with real parent/child links. ES module specifiers are resolved against the importing module's URL, fetched recursively, and cached by resolved URL; a hard budget stops unbounded dependency graphs. A module-level `SyntaxError` can indicate a QuickJS parser limitation on the fetched source rather than a missing browser API.

## Control Site (TodoMVC React)

- **URL**: `https://todomvc.com/examples/react/dist/`
- **Final URL**: `https://todomvc.com/examples/react/dist/`
- **HTTP Status**: `200`
- **HTML Size**: `645 bytes`
- **Bot Protection**: None detected
- **Scripts Found**: `2`
- **DOM Elements Registered**: `17`
- **DOM Nodes Registered**: `22`

### Module Resolution

- **Budget**: `200 modules / 83886080 bytes / depth 32`
_No ES modules fetched._

### Timer Drain

- `initial: settled (1 callbacks, 0 ms virtual, 9 ms real)`
- `after load: settled (0 callbacks, 0 ms virtual, 0 ms real)`

### Scheduler Stats

```json
{"scheduled":1,"fired":1,"virtualNowMs":0,"queued":0,"queuedNextDueMs":-1,"queuedFarFuture":0,"queuedDueSoon":0,"delayDistinct":1,"delayMin":0,"delayMax":0,"topDelays":[{"ms":0,"count":1}],"messageChannels":1,"messagePosts":1,"byKind":{"message":1},"topCallers":[{"caller":"at postMessage (eval_script:2629:29) | at E (eval_script:2:187989) | at <anonymous> (eval_script:2:189340)","count":1}],"topDurations":[{"caller":"at postMessage (eval_script:2629:29) | at E (eval_script:2:187989) | at <anonymous> (eval_script:2:189340)","count":1,"totalMs":9,"maxMs":9}],"slowCallbacks":[],"fireTrace":[{"seq":1,"id":1,"kind":"message","delayMs":0,"dueMs":0,"durationMs":9,"error":null,"caller":"at postMessage (eval_script:2629:29) | at E (eval_script:2:187989) | at <anonymous> (eval_script:2:189340)"}],"lastError":null}
```

### DOM Root Info

```json
{"created":41,"bodyChildren":3,"mounts":{"root":{"tag":"section","children":3},"__next":null,"app":null,"main":null},"rootChildren":[{"childIndex":0,"nodeType":1,"tag":"header","attrs":{"class":"header","data-testid":"header"},"id":"","cls":"header","hidden":false,"display":"","visibility":"","children":2,"childTags":["h1","input"],"textLen":5,"text":"todos"},{"childIndex":1,"nodeType":1,"tag":"main","attrs":{"class":"main","data-testid":"main","hidden":""},"id":"","cls":"main","hidden":true,"display":"none","visibility":"","children":2,"childTags":["div","ul"],"textLen":16,"text":"Toggle All Input"},{"childIndex":2,"nodeType":1,"tag":"footer","attrs":{"class":"footer","data-testid":"footer","hidden":""},"id":"","cls":"footer","hidden":true,"display":"none","visibility":"","children":3,"childTags":["span","ul","button"],"textLen":46,"text":"0 items left!AllActiveCompletedClear completed"}]}
```

### Script Execution Log

- `[script] https://todomvc.com/examples/react/dist/app.bundle.js (236914 bytes)` → executed without uncaught error
- `[script] https://todomvc.com/examples/react/dist/./base.js (3752 bytes)` → executed without uncaught error

### Missing APIs (deduplicated, sorted by reference count)

_None recorded._

## Target 1: chatgpt.com

- **URL**: `https://chatgpt.com/`
- **Final URL**: `https://chatgpt.com/`
- **HTTP Status**: `200`
- **HTML Size**: `778009 bytes`
- **Bot Protection**: None detected
- **Scripts Found**: `9`
- **DOM Elements Registered**: `61`
- **DOM Nodes Registered**: `95`

### Module Resolution

- **Budget**: `200 modules / 83886080 bytes / depth 32`
- **Modules fetched**: `33`
- **Total module bytes**: `21882697`
- **Max import depth**: `3`

| Depth | Module | Bytes |
|---|---|---|
| 1 | `https://chatgpt.com/cdn/assets/42763.2089183118.js` | 1778 |
| 1 | `https://chatgpt.com/cdn/assets/538990.ff609eedbe.js` | 1784 |
| 1 | `https://chatgpt.com/cdn/assets/687836.a88847cb6a.js` | 5347 |
| 1 | `https://chatgpt.com/cdn/assets/736644.baaaad54b1.js` | 7545 |
| 1 | `https://chatgpt.com/cdn/assets/906348.53956fbea1.js` | 1644 |
| 1 | `https://chatgpt.com/cdn/assets/manifest-e866ce40.js` | 339854 |
| 2 | `https://chatgpt.com/cdn/assets/109308.dc62a172fc.js` | 59625 |
| 2 | `https://chatgpt.com/cdn/assets/155568.5570d5ac61.js` | 2171961 |
| 2 | `https://chatgpt.com/cdn/assets/200429.6c4e136a50.js` | 1415597 |
| 2 | `https://chatgpt.com/cdn/assets/226913.99983a135b.js` | 718509 |
| 2 | `https://chatgpt.com/cdn/assets/227786.94f6703b35.js` | 116936 |
| 2 | `https://chatgpt.com/cdn/assets/257798.a9268e300e.js` | 2336495 |
| 2 | `https://chatgpt.com/cdn/assets/337882.849d244bc2.js` | 106993 |
| 2 | `https://chatgpt.com/cdn/assets/396705.5bb7c83d27.js` | 151859 |
| 2 | `https://chatgpt.com/cdn/assets/399565.9b329429cf.js` | 609131 |
| 2 | `https://chatgpt.com/cdn/assets/418851.99dc53831e.js` | 2113759 |
| 2 | `https://chatgpt.com/cdn/assets/447351.879fb0271f.js` | 194939 |
| 2 | `https://chatgpt.com/cdn/assets/617936.3424c914d5.js` | 703562 |
| 2 | `https://chatgpt.com/cdn/assets/633146.53d5540fd8.js` | 236382 |
| 2 | `https://chatgpt.com/cdn/assets/646436.7b64f35ed7.js` | 1801850 |
| 2 | `https://chatgpt.com/cdn/assets/680612.940c878201.js` | 4588 |
| 2 | `https://chatgpt.com/cdn/assets/698524.6c34229c44.js` | 683791 |
| 2 | `https://chatgpt.com/cdn/assets/7078.e9c1adaf84.js` | 774332 |
| 2 | `https://chatgpt.com/cdn/assets/731863.55ca9784d3.js` | 197223 |
| 2 | `https://chatgpt.com/cdn/assets/76629.4fb0f7ea7a.js` | 843305 |
| 2 | `https://chatgpt.com/cdn/assets/767086.233e56e525.js` | 2082328 |
| 2 | `https://chatgpt.com/cdn/assets/807489.f07dbc2fb8.js` | 1663306 |
| 2 | `https://chatgpt.com/cdn/assets/87162.395121252a.js` | 275697 |
| 2 | `https://chatgpt.com/cdn/assets/955979.056a737c2c.js` | 330862 |
| 2 | `https://chatgpt.com/cdn/assets/956483.dfe83c6405.js` | 1864936 |
| 3 | `https://chatgpt.com/cdn/assets/async/329784.b197f711c1.js` | 694 |
| 3 | `https://chatgpt.com/cdn/assets/async/808145.095568893c.js` | 29022 |
| 3 | `https://chatgpt.com/cdn/assets/async/831843.7510b7f070.js` | 37063 |

### Timer Drain

- `initial: settled (3 callbacks, 16 ms virtual, 0 ms real)`
- `after load: settled (0 callbacks, 0 ms virtual, 0 ms real)`

### Scheduler Stats

```json
{"scheduled":3,"fired":3,"virtualNowMs":16,"queued":0,"queuedNextDueMs":-1,"queuedFarFuture":0,"queuedDueSoon":0,"delayDistinct":2,"delayMin":0,"delayMax":16,"topDelays":[{"ms":16,"count":2},{"ms":0,"count":1}],"messageChannels":0,"messagePosts":0,"byKind":{"timeout":3},"topCallers":[{"caller":"at qXzS (https://chatgpt.com/cdn/assets/698524.6c34229c44.js:15:530916) | at call (native) | at m (https://chatgpt.com/cdn/assets/633146.53d5540fd8.js:1:191)","count":1},{"caller":"at requestAnimationFrame (eval_script:1529:56) | at <eval> (eval_script:1:22)","count":1},{"caller":"at requestAnimationFrame (eval_script:1529:56) | at $RC (eval_script:2:200) | at <eval> (eval_script:2:321)","count":1}],"topDurations":[{"caller":"at requestAnimationFrame (eval_script:1529:56) | at $RC (eval_script:2:200) | at <eval> (eval_script:2:321)","count":1,"totalMs":1,"maxMs":1},{"caller":"at qXzS (https://chatgpt.com/cdn/assets/698524.6c34229c44.js:15:530916) | at call (native) | at m (https://chatgpt.com/cdn/assets/633146.53d5540fd8.js:1:191)","count":1,"totalMs":0,"maxMs":0},{"caller":"at requestAnimationFrame (eval_script:1529:56) | at <eval> (eval_script:1:22)","count":1,"totalMs":0,"maxMs":0}],"slowCallbacks":[],"fireTrace":[{"seq":1,"id":1,"kind":"timeout","delayMs":0,"dueMs":0,"durationMs":0,"error":null,"caller":"at qXzS (https://chatgpt.com/cdn/assets/698524.6c34229c44.js:15:530916) | at call (native) | at m (https://chatgpt.com/cdn/assets/633146.53d5540fd8.js:1:191)"},{"seq":2,"id":2,"kind":"timeout","delayMs":16,"dueMs":16,"durationMs":0,"error":null,"caller":"at requestAnimationFrame (eval_script:1529:56) | at <eval> (eval_script:1:22)"},{"seq":3,"id":3,"kind":"timeout","delayMs":16,"dueMs":16,"durationMs":1,"error":null,"caller":"at requestAnimationFrame (eval_script:1529:56) | at $RC (eval_script:2:200) | at <eval> (eval_script:2:321)"}],"lastError":null}
```

### DOM Root Info

```json
{"created":99,"bodyChildren":14,"mounts":{"root":{"tag":"div","children":21},"__next":null,"app":null,"main":null},"rootChildren":[{"childIndex":0,"nodeType":8,"tag":"#comment","attrs":{},"id":"","cls":"","hidden":false,"display":"","visibility":"","children":0,"childTags":[],"textLen":1,"text":"$"},{"childIndex":1,"nodeType":1,"tag":"span","attrs":{"aria-hidden":"true","hidden":""},"id":"","cls":"","hidden":true,"display":"none","visibility":"","children":0,"childTags":[],"textLen":0,"text":""},{"childIndex":2,"nodeType":8,"tag":"#comment","attrs":{},"id":"","cls":"","hidden":false,"display":"","visibility":"","children":0,"childTags":[],"textLen":1,"text":"$"},{"childIndex":3,"nodeType":8,"tag":"#comment","attrs":{},"id":"","cls":"","hidden":false,"display":"","visibility":"","children":0,"childTags":[],"textLen":1,"text":"$"},{"childIndex":4,"nodeType":8,"tag":"#comment","attrs":{},"id":"","cls":"","hidden":false,"display":"","visibility":"","children":0,"childTags":[],"textLen":1,"text":"$"},{"childIndex":5,"nodeType":8,"tag":"#comment","attrs":{},"id":"","cls":"","hidden":false,"display":"","visibility":"","children":0,"childTags":[],"textLen":2,"text":"/$"},{"childIndex":6,"nodeType":8,"tag":"#comment","attrs":{},"id":"","cls":"","hidden":false,"display":"","visibility":"","children":0,"childTags":[],"textLen":1,"text":"$"},{"childIndex":7,"nodeType":8,"tag":"#comment","attrs":{},"id":"","cls":"","hidden":false,"display":"","visibility":"","children":0,"childTags":[],"textLen":1,"text":"$"},{"childIndex":8,"nodeType":8,"tag":"#comment","attrs":{},"id":"","cls":"","hidden":false,"display":"","visibility":"","children":0,"childTags":[],"textLen":1,"text":"$"},{"childIndex":9,"nodeType":8,"tag":"#comment","attrs":{},"id":"","cls":"","hidden":false,"display":"","visibility":"","children":0,"childTags":[],"textLen":2,"text":"/$"},{"childIndex":10,"nodeType":8,"tag":"#comment","attrs":{},"id":"","cls":"","hidden":false,"display":"","visibility":"","children":0,"childTags":[],"textLen":2,"text":"/$"},{"childIndex":11,"nodeType":8,"tag":"#comment","attrs":{},"id":"","cls":"","hidden":false,"display":"","visibility":"","children":0,"childTags":[],"textLen":2,"text":"/$"},{"childIndex":12,"nodeType":8,"tag":"#comment","attrs":{},"id":"","cls":"","hidden":false,"display":"","visibility":"","children":0,"childTags":[],"textLen":1,"text":"$"},{"childIndex":13,"nodeType":8,"tag":"#comment","attrs":{},"id":"","cls":"","hidden":false,"display":"","visibility":"","children":0,"childTags":[],"textLen":1,"text":"$"},{"childIndex":14,"nodeType":8,"tag":"#comment","attrs":{},"id":"","cls":"","hidden":false,"display":"","visibility":"","children":0,"childTags":[],"textLen":2,"text":"/$"},{"childIndex":15,"nodeType":8,"tag":"#comment","attrs":{},"id":"","cls":"","hidden":false,"display":"","visibility":"","children":0,"childTags":[],"textLen":2,"text":"/$"},{"childIndex":16,"nodeType":1,"tag":"div","attrs":{"hidden":"","inert":""},"id":"","cls":"","hidden":true,"display":"none","visibility":"","children":0,"childTags":[],"textLen":0,"text":""},{"childIndex":17,"nodeType":8,"tag":"#comment","attrs":{},"id":"","cls":"","hidden":false,"display":"","visibility":"","children":0,"childTags":[],"textLen":2,"text":"/$"},{"childIndex":18,"nodeType":8,"tag":"#comment","attrs":{},"id":"","cls":"","hidden":false,"display":"","visibility":"","children":0,"childTags":[],"textLen":2,"text":"/$"},{"childIndex":19,"nodeType":1,"tag":"div","attrs":{"class":"pointer-events-none fixed inset-0 z-60 zoom-adjusted-viewport h-[calc(100dvh/var(--codex-window-zoom))] contain-layout [&>*]:pointer-events-auto"},"id":"","cls":"pointer-events-none fixed inset-0 z-60 zoom-adjusted-viewport h-[calc(100dvh/var(--codex-window-zoom))] contain-layout [&>*]:pointer-events-auto","hidden":false,"display":"","visibility":"","children":0,"childTags":[],"textLen":0,"text":""},{"childIndex":20,"nodeType":8,"tag":"#comment","attrs":{},"id":"","cls":"","hidden":false,"display":"","visibility":"","children":0,"childTags":[],"textLen":2,"text":"/$"}]}
```

### Script Execution Log

- `[script] inline #1` → executed without uncaught error
- `[script] inline #2` → executed without uncaught error
- `inline #3` → skipped non-JS `<script type="application/json">`
- `[script] inline #4` → executed without uncaught error
- `[module] inline #5` → threw `TypeError: not a function [at <anonymous> (https://chatgpt.com/cdn/assets/617936.3424c914d5.js:184:3925)]`
- `[script] inline #6` → executed without uncaught error
- `[script] inline #7` → executed without uncaught error
- `[script] inline #8` → executed without uncaught error
- `[script] inline #9` → executed without uncaught error

### Missing APIs (deduplicated, sorted by reference count)

| Count | Missing API / Error |
|---|---|
| 1 | not a function: could not resolve callee (TypeError) |

## Target 2: claude.ai

- **URL**: `https://claude.ai/`
- **Final URL**: `https://claude.ai/login`
- **HTTP Status**: `200`
- **HTML Size**: `187457 bytes`
- **Bot Protection**: None detected
- **Scripts Found**: `31`
- **DOM Elements Registered**: `190`
- **DOM Nodes Registered**: `247`

### Module Resolution

- **Budget**: `200 modules / 83886080 bytes / depth 32`
- **Modules fetched**: `23`
- **Total module bytes**: `5947958`
- **Max import depth**: `5`

| Depth | Module | Bytes |
|---|---|---|
| 1 | `https://assets-proxy.anthropic.com/claude-ai/v2/assets/v1/shared-500-D_kdSsEt.js` | 345219 |
| 2 | `https://assets-proxy.anthropic.com/claude-ai/v2/assets/v1/preload-helper-Du9gyeig.js` | 4588 |
| 2 | `https://assets-proxy.anthropic.com/claude-ai/v2/assets/v1/rolldown-runtime-C-a5mgu_.js` | 1239 |
| 2 | `https://assets-proxy.anthropic.com/claude-ai/v2/assets/v1/shared-l-p-m-w-14-B1gMmv_u.js` | 331088 |
| 2 | `https://assets-proxy.anthropic.com/claude-ai/v2/assets/v1/shared-m-500-CHOTeAII.js` | 331487 |
| 2 | `https://assets-proxy.anthropic.com/claude-ai/v2/assets/v1/shared-m-501-BupuZDdw.js` | 381061 |
| 2 | `https://assets-proxy.anthropic.com/claude-ai/v2/assets/v1/shared-p-m-w-0-CDVTkuLA.js` | 31231 |
| 3 | `https://assets-proxy.anthropic.com/claude-ai/v2/assets/v1/shared-frame-CKd3jq_P.js` | 622811 |
| 3 | `https://assets-proxy.anthropic.com/claude-ai/v2/assets/v1/shared-l-m-0-WoGj28mQ.js` | 213190 |
| 3 | `https://assets-proxy.anthropic.com/claude-ai/v2/assets/v1/shared-l-p-m-w-0-DE74I8iE.js` | 341039 |
| 3 | `https://assets-proxy.anthropic.com/claude-ai/v2/assets/v1/shared-l-p-m-w-1-BgJ56AAG.js` | 317726 |
| 3 | `https://assets-proxy.anthropic.com/claude-ai/v2/assets/v1/shared-l-p-m-w-4-4IBliGyr.js` | 564917 |
| 3 | `https://assets-proxy.anthropic.com/claude-ai/v2/assets/v1/shared-l-p-m-w-5-DcArJzrq.js` | 296992 |
| 3 | `https://assets-proxy.anthropic.com/claude-ai/v2/assets/v1/shared-p-m-0-Q-A_zd5v.js` | 254363 |
| 3 | `https://assets-proxy.anthropic.com/claude-ai/v2/assets/v1/vendor-all-m-w-0-DwUpxibc.js` | 149895 |
| 3 | `https://assets-proxy.anthropic.com/claude-ai/v2/assets/v1/vendor-frame-CJPfWZOI.js` | 490988 |
| 3 | `https://assets-proxy.anthropic.com/claude-ai/v2/assets/v1/vendor-zod-DJERoBsT.js` | 100344 |
| 4 | `https://assets-proxy.anthropic.com/claude-ai/v2/assets/v1/shared-frame-boot-C8drRm0y.js` | 6530 |
| 4 | `https://assets-proxy.anthropic.com/claude-ai/v2/assets/v1/shared-l-p-m-w-3-4dWLSLTo.js` | 297037 |
| 4 | `https://assets-proxy.anthropic.com/claude-ai/v2/assets/v1/shared-l-p-m-w-8-hXDwx5Bn.js` | 478355 |
| 4 | `https://assets-proxy.anthropic.com/claude-ai/v2/assets/v1/vendor-all-l-p-m-w-0-DpsYm3SB.js` | 209676 |
| 4 | `https://assets-proxy.anthropic.com/claude-ai/v2/assets/v1/vendor-datadog--CPzK8a8.js` | 127496 |
| 4 | `https://assets-proxy.anthropic.com/claude-ai/v2/assets/v1/vendor-query-CW7QbsMJ.js` | 50686 |

### Timer Drain

- `initial: drain reached the virtual-time horizon (next timer due at 61000 ms virtual, horizon 60000 ms; fired 73 callbacks, 270 ms real)`
- `after load: drain reached the virtual-time horizon (next timer due at 1805000 ms virtual, horizon 120000 ms; fired 2 callbacks, 3 ms real)`

### Scheduler Stats

```json
{"scheduled":76,"fired":75,"virtualNowMs":64605.39869999999,"queued":1,"queuedNextDueMs":1805000,"queuedFarFuture":1,"queuedDueSoon":0,"delayDistinct":15,"delayMin":16,"delayMax":1800000,"topDelays":[{"ms":1000,"count":61},{"ms":6000,"count":2},{"ms":16,"count":1},{"ms":5000,"count":1},{"ms":1800000,"count":1},{"ms":5977.8014,"count":1},{"ms":5952.156,"count":1},{"ms":5934.6469,"count":1},{"ms":5908.2633000000005,"count":1},{"ms":5879.054,"count":1},{"ms":5849.5116,"count":1},{"ms":5819.6222,"count":1},{"ms":5789.8175,"count":1},{"ms":5759.7515,"count":1},{"ms":5734.7743,"count":1}],"messageChannels":0,"messagePosts":0,"byKind":{"timeout":76},"topCallers":[{"caller":"at <anonymous> (eval_script:1:9277) | at Te (eval_script:1:4756) | at e (eval_script:1:9250)","count":60},{"caller":"at Ae (eval_script:1:6246) | at Ie (eval_script:1:7643) | at __run_timer_once__ (eval_script:2672:53)","count":10},{"caller":"at Ae (eval_script:1:6246) | at <anonymous> (eval_script:1:9200) | at <eval> (eval_script:1:9834)","count":1},{"caller":"at <anonymous> (eval_script:1:9224) | at <eval> (eval_script:1:9834)","count":1},{"caller":"at <anonymous> (eval_script:1:9237) | at <eval> (eval_script:1:9834)","count":1},{"caller":"at requestAnimationFrame (eval_script:1529:56) | at <anonymous> (eval_script:1:1631) | at <eval> (eval_script:1:1846)","count":1},{"caller":"at <anonymous> (eval_script:1:3549) | at <anonymous> (eval_script:1:3548) | at <eval> (eval_script:1:3548)","count":1},{"caller":"at u (eval_script:1:1531) | at s (eval_script:1:1658) | at __run_timer_once__ (eval_script:2672:53)","count":1}],"topDurations":[{"caller":"at <anonymous> (eval_script:1:9277) | at Te (eval_script:1:4756) | at e (eval_script:1:9250)","count":60,"totalMs":258,"maxMs":6},{"caller":"at <anonymous> (eval_script:1:9224) | at <eval> (eval_script:1:9834)","count":1,"totalMs":4,"maxMs":4},{"caller":"at <anonymous> (eval_script:1:9237) | at <eval> (eval_script:1:9834)","count":1,"totalMs":3,"maxMs":3},{"caller":"at Ae (eval_script:1:6246) | at Ie (eval_script:1:7643) | at __run_timer_once__ (eval_script:2672:53)","count":10,"totalMs":1,"maxMs":1},{"caller":"at requestAnimationFrame (eval_script:1529:56) | at <anonymous> (eval_script:1:1631) | at <eval> (eval_script:1:1846)","count":1,"totalMs":0,"maxMs":0},{"caller":"at <anonymous> (eval_script:1:3549) | at <anonymous> (eval_script:1:3548) | at <eval> (eval_script:1:3548)","count":1,"totalMs":0,"maxMs":0},{"caller":"at Ae (eval_script:1:6246) | at <anonymous> (eval_script:1:9200) | at <eval> (eval_script:1:9834)","count":1,"totalMs":0,"maxMs":0}],"slowCallbacks":[],"fireTrace":[{"seq":1,"id":4,"kind":"timeout","delayMs":16,"dueMs":16,"durationMs":0,"error":null,"caller":"at requestAnimationFrame (eval_script:1529:56) | at <anonymous> (eval_script:1:1631) | at <eval> (eval_script:1:1846)"},{"seq":2,"id":3,"kind":"timeout","delayMs":1000,"dueMs":1000,"durationMs":3,"error":null,"caller":"at <anonymous> (eval_script:1:9237) | at <eval> (eval_script:1:9834)"},{"seq":3,"id":6,"kind":"timeout","delayMs":1000,"dueMs":2000,"durationMs":3,"error":null,"caller":"at <anonymous> (eval_script:1:9277) | at Te (eval_script:1:4756) | at e (eval_script:1:9250)"},{"seq":4,"id":7,"kind":"timeout","delayMs":1000,"dueMs":3000,"durationMs":3,"error":null,"caller":"at <anonymous> (eval_script:1:9277) | at Te (eval_script:1:4756) | at e (eval_script:1:9250)"},{"seq":5,"id":8,"kind":"timeout","delayMs":1000,"dueMs":4000,"durationMs":3,"error":null,"caller":"at <anonymous> (eval_script:1:9277) | at Te (eval_script:1:4756) | at e (eval_script:1:9250)"},{"seq":6,"id":5,"kind":"timeout","delayMs":5000,"dueMs":5000,"durationMs":0,"error":null,"caller":"at <anonymous> (eval_script:1:3549) | at <anonymous> (eval_script:1:3548) | at <eval> (eval_script:1:3548)"},{"seq":7,"id":9,"kind":"timeout","delayMs":1000,"dueMs":5000,"durationMs":4,"error":null,"caller":"at <anonymous> (eval_script:1:9277) | at Te (eval_script:1:4756) | at e (eval_script:1:9250)"},{"seq":8,"id":1,"kind":"timeout","delayMs":6000,"dueMs":6000,"durationMs":0,"error":null,"caller":"at Ae (eval_script:1:6246) | at <anonymous> (eval_script:1:9200) | at <eval> (eval_script:1:9834)"},{"seq":9,"id":2,"kind":"timeout","delayMs":6000,"dueMs":6000,"durationMs":4,"error":null,"caller":"at <anonymous> (eval_script:1:9224) | at <eval> (eval_script:1:9834)"},{"seq":10,"id":11,"kind":"timeout","delayMs":1000,"dueMs":6000,"durationMs":5,"error":null,"caller":"at <anonymous> (eval_script:1:9277) | at Te (eval_script:1:4756) | at e (eval_script:1:9250)"},{"seq":11,"id":13,"kind":"timeout","delayMs":1000,"dueMs":7000,"durationMs":3,"error":null,"caller":"at <anonymous> (eval_script:1:9277) | at Te (eval_script:1:4756) | at e (eval_script:1:9250)"},{"seq":12,"id":14,"kind":"timeout","delayMs":1000,"dueMs":8000,"durationMs":3,"error":null,"caller":"at <anonymous> (eval_script:1:9277) | at Te (eval_script:1:4756) | at e (eval_script:1:9250)"},{"seq":13,"id":15,"kind":"timeout","delayMs":1000,"dueMs":9000,"durationMs":3,"error":null,"caller":"at <anonymous> (eval_script:1:9277) | at Te (eval_script:1:4756) | at e (eval_script:1:9250)"},{"seq":14,"id":16,"kind":"timeout","delayMs":1000,"dueMs":10000,"durationMs":4,"error":null,"caller":"at <anonymous> (eval_script:1:9277) | at Te (eval_script:1:4756) | at e (eval_script:1:9250)"},{"seq":15,"id":17,"kind":"timeout","delayMs":1000,"dueMs":11000,"durationMs":2,"error":null,"caller":"at <anonymous> (eval_script:1:9277) | at Te (eval_script:1:4756) | at e (eval_script:1:9250)"},{"seq":16,"id":12,"kind":"timeout","delayMs":5977.8014,"dueMs":11977.8014,"durationMs":1,"error":null,"caller":"at Ae (eval_script:1:6246) | at Ie (eval_script:1:7643) | at __run_timer_once__ (eval_script:2672:53)"},{"seq":17,"id":18,"kind":"timeout","delayMs":1000,"dueMs":12000,"durationMs":2,"error":null,"caller":"at <anonymous> (eval_script:1:9277) | at Te (eval_script:1:4756) | at e (eval_script:1:9250)"},{"seq":18,"id":20,"kind":"timeout","delayMs":1000,"dueMs":13000,"durationMs":2,"error":null,"caller":"at <anonymous> (eval_script:1:9277) | at Te (eval_script:1:4756) | at e (eval_script:1:9250)"},{"seq":19,"id":21,"kind":"timeout","delayMs":1000,"dueMs":14000,"durationMs":3,"error":null,"caller":"at <anonymous> (eval_script:1:9277) | at Te (eval_script:1:4756) | at e (eval_script:1:9250)"},{"seq":20,"id":22,"kind":"timeout","delayMs":1000,"dueMs":15000,"durationMs":3,"error":null,"caller":"at <anonymous> (eval_script:1:9277) | at Te (eval_script:1:4756) | at e (eval_script:1:9250)"},{"seq":21,"id":23,"kind":"timeout","delayMs":1000,"dueMs":16000,"durationMs":3,"error":null,"caller":"at <anonymous> (eval_script:1:9277) | at Te (eval_script:1:4756) | at e (eval_script:1:9250)"},{"seq":22,"id":24,"kind":"timeout","delayMs":1000,"dueMs":17000,"durationMs":3,"error":null,"caller":"at <anonymous> (eval_script:1:9277) | at Te (eval_script:1:4756) | at e (eval_script:1:9250)"},{"seq":23,"id":19,"kind":"timeout","delayMs":5952.156,"dueMs":17929.9574,"durationMs":0,"error":null,"caller":"at Ae (eval_script:1:6246) | at Ie (eval_script:1:7643) | at __run_timer_once__ (eval_script:2672:53)"},{"seq":24,"id":25,"kind":"timeout","delayMs":1000,"dueMs":18000,"durationMs":2,"error":null,"caller":"at <anonymous> (eval_script:1:9277) | at Te (eval_script:1:4756) | at e (eval_script:1:9250)"},{"seq":25,"id":27,"kind":"timeout","delayMs":1000,"dueMs":19000,"durationMs":6,"error":null,"caller":"at <anonymous> (eval_script:1:9277) | at Te (eval_script:1:4756) | at e (eval_script:1:9250)"},{"seq":26,"id":28,"kind":"timeout","delayMs":1000,"dueMs":20000,"durationMs":4,"error":null,"caller":"at <anonymous> (eval_script:1:9277) | at Te (eval_script:1:4756) | at e (eval_script:1:9250)"},{"seq":27,"id":29,"kind":"timeout","delayMs":1000,"dueMs":21000,"durationMs":4,"error":null,"caller":"at <anonymous> (eval_script:1:9277) | at Te (eval_script:1:4756) | at e (eval_script:1:9250)"},{"seq":28,"id":30,"kind":"timeout","delayMs":1000,"dueMs":22000,"durationMs":4,"error":null,"caller":"at <anonymous> (eval_script:1:9277) | at Te (eval_script:1:4756) | at e (eval_script:1:9250)"},{"seq":29,"id":31,"kind":"timeout","delayMs":1000,"dueMs":23000,"durationMs":5,"error":null,"caller":"at <anonymous> (eval_script:1:9277) | at Te (eval_script:1:4756) | at e (eval_script:1:9250)"},{"seq":30,"id":26,"kind":"timeout","delayMs":5934.6469,"dueMs":23864.6043,"durationMs":0,"error":null,"caller":"at Ae (eval_script:1:6246) | at Ie (eval_script:1:7643) | at __run_timer_once__ (eval_script:2672:53)"},{"seq":31,"id":32,"kind":"timeout","delayMs":1000,"dueMs":24000,"durationMs":6,"error":null,"caller":"at <anonymous> (eval_script:1:9277) | at Te (eval_script:1:4756) | at e (eval_script:1:9250)"},{"seq":32,"id":34,"kind":"timeout","delayMs":1000,"dueMs":25000,"durationMs":4,"error":null,"caller":"at <anonymous> (eval_script:1:9277) | at Te (eval_script:1:4756) | at e (eval_script:1:9250)"},{"seq":33,"id":35,"kind":"timeout","delayMs":1000,"dueMs":26000,"durationMs":5,"error":null,"caller":"at <anonymous> (eval_script:1:9277) | at Te (eval_script:1:4756) | at e (eval_script:1:9250)"},{"seq":34,"id":36,"kind":"timeout","delayMs":1000,"dueMs":27000,"durationMs":5,"error":null,"caller":"at <anonymous> (eval_script:1:9277) | at Te (eval_script:1:4756) | at e (eval_script:1:9250)"},{"seq":35,"id":37,"kind":"timeout","delayMs":1000,"dueMs":28000,"durationMs":5,"error":null,"caller":"at <anonymous> (eval_script:1:9277) | at Te (eval_script:1:4756) | at e (eval_script:1:9250)"},{"seq":36,"id":38,"kind":"timeout","delayMs":1000,"dueMs":29000,"durationMs":5,"error":null,"caller":"at <anonymous> (eval_script:1:9277) | at Te (eval_script:1:4756) | at e (eval_script:1:9250)"},{"seq":37,"id":33,"kind":"timeout","delayMs":5908.2633000000005,"dueMs":29772.867599999998,"durationMs":0,"error":null,"caller":"at Ae (eval_script:1:6246) | at Ie (eval_script:1:7643) | at __run_timer_once__ (eval_script:2672:53)"},{"seq":38,"id":39,"kind":"timeout","delayMs":1000,"dueMs":30000,"durationMs":5,"error":null,"caller":"at <anonymous> (eval_script:1:9277) | at Te (eval_script:1:4756) | at e (eval_script:1:9250)"},{"seq":39,"id":41,"kind":"timeout","delayMs":1000,"dueMs":31000,"durationMs":4,"error":null,"caller":"at <anonymous> (eval_script:1:9277) | at Te (eval_script:1:4756) | at e (eval_script:1:9250)"},{"seq":40,"id":42,"kind":"timeout","delayMs":1000,"dueMs":32000,"durationMs":5,"error":null,"caller":"at <anonymous> (eval_script:1:9277) | at Te (eval_script:1:4756) | at e (eval_script:1:9250)"}],"lastError":null}
```

### DOM Root Info

```json
{"created":333,"bodyChildren":23,"mounts":{"root":{"tag":"div","children":0},"__next":null,"app":null,"main":null},"rootChildren":[]}
```

### Script Execution Log

- `[script] inline #1` → executed without uncaught error
- `[script] inline #2` → executed without uncaught error
- `[script] inline #3` → executed without uncaught error
- `[script] inline #4` → executed without uncaught error
- `[script] inline #5` → executed without uncaught error
- `[script] inline #6` → executed without uncaught error
- `[script] inline #7` → executed without uncaught error
- `[script] inline #8` → executed without uncaught error
- `[script] inline #9` → executed without uncaught error
- `[script] inline #10` → executed without uncaught error
- `[script] inline #11` → executed without uncaught error
- `[script] inline #12` → executed without uncaught error
- `[script] inline #13` → executed without uncaught error
- `[module] https://assets-proxy.anthropic.com/claude-ai/v2/assets/v1/index-Cb8emEC3.js (370 bytes)` → threw `SyntaxError: invalid number literal [at https://assets-proxy.anthropic.com/claude-ai/v2/assets/v1/shared-m-501-BupuZDdw.js:50:25624]`
- `[script] inline #15` → executed without uncaught error
- `[script] inline #16` → executed without uncaught error
- `[script] inline #17` → executed without uncaught error
- `[script] inline #18` → executed without uncaught error
- `[script] inline #19` → executed without uncaught error
- `[script] inline #20` → executed without uncaught error
- `inline #21` → skipped non-JS `<script type="application/json">`
- `inline #22` → skipped non-JS `<script type="application/ld+json">`
- `[script] inline #23` → executed without uncaught error
- `[script] inline #24` → executed without uncaught error
- `[script] inline #25` → executed without uncaught error
- `[script] inline #26` → executed without uncaught error
- `[script] inline #27` → executed without uncaught error
- `[script] inline #28` → executed without uncaught error
- `[script] inline #29` → executed without uncaught error
- `inline #30` → skipped non-JS `<script type="application/json">`
- `[script] inline #31` → executed without uncaught error

### Missing APIs (deduplicated, sorted by reference count)

| Count | Missing API / Error |
|---|---|
| 1 | SyntaxError: invalid number literal [at https://assets-proxy.anthropic.com/claude-ai/v2/assets/v1/shared-m-501-BupuZDdw.js:50:25624] |

## Target 3: Vue 3 - hoppscotch.io

- **URL**: `https://hoppscotch.io/`
- **Final URL**: `https://hoppscotch.io/`
- **HTTP Status**: `200`
- **HTML Size**: `5219 bytes`
- **Bot Protection**: None detected
- **Scripts Found**: `4`
- **DOM Elements Registered**: `55`
- **DOM Nodes Registered**: `112`

### Module Resolution

- **Budget**: `200 modules / 83886080 bytes / depth 32`
_No ES modules fetched._

### Timer Drain

- `initial: settled (1 callbacks, 200 ms virtual, 0 ms real)`
- `after load: settled (0 callbacks, 0 ms virtual, 0 ms real)`

### Scheduler Stats

```json
{"scheduled":1,"fired":1,"virtualNowMs":200,"queued":0,"queuedNextDueMs":-1,"queuedFarFuture":0,"queuedDueSoon":0,"delayDistinct":1,"delayMin":200,"delayMax":200,"topDelays":[{"ms":200,"count":1}],"messageChannels":0,"messagePosts":0,"byKind":{"timeout":1},"topCallers":[{"caller":"at schedule (https://hoppscotch.io/assets/index-BYcCFfNv.js:2:8411519) | at <anonymous> (https://hoppscotch.io/assets/index-BYcCFfNv.js:2:8976807) | at _deliver (https://hoppscotch.io/assets/index-BYcCFfNv.js:2:8400595)","count":1}],"topDurations":[{"caller":"at schedule (https://hoppscotch.io/assets/index-BYcCFfNv.js:2:8411519) | at <anonymous> (https://hoppscotch.io/assets/index-BYcCFfNv.js:2:8976807) | at _deliver (https://hoppscotch.io/assets/index-BYcCFfNv.js:2:8400595)","count":1,"totalMs":0,"maxMs":0}],"slowCallbacks":[],"fireTrace":[{"seq":1,"id":1,"kind":"timeout","delayMs":200,"dueMs":200,"durationMs":0,"error":null,"caller":"at schedule (https://hoppscotch.io/assets/index-BYcCFfNv.js:2:8411519) | at <anonymous> (https://hoppscotch.io/assets/index-BYcCFfNv.js:2:8976807) | at _deliver (https://hoppscotch.io/assets/index-BYcCFfNv.js:2:8400595)"}],"lastError":null}
```

### DOM Root Info

```json
{"created":121,"bodyChildren":5,"mounts":{"root":null,"__next":null,"app":{"tag":"div","children":0},"main":null}}
```

### Script Execution Log

- `[module] https://hoppscotch.io/assets/polyfills-B9QC9tel.js (16087 bytes)` → executed without uncaught error
- `[script] inline #2` → executed without uncaught error
- `[module] https://hoppscotch.io/assets/index-BYcCFfNv.js (14275135 bytes)` → threw `TypeError: not a function [at _Ui (https://hoppscotch.io/assets/index-BYcCFfNv.js:2:8550892)]`
- `[script] inline #4` → executed without uncaught error

### Missing APIs (deduplicated, sorted by reference count)

| Count | Missing API / Error |
|---|---|
| 1 | not a function: `r.append` (TypeError) |

## Target 4: SvelteKit - hn.svelte.dev

- **URL**: `https://hn.svelte.dev/`
- **Final URL**: `https://hn.svelte.dev/top/1`
- **HTTP Status**: `200`
- **HTML Size**: `39927 bytes`
- **Bot Protection**: None detected
- **Scripts Found**: `2`
- **DOM Elements Registered**: `296`
- **DOM Nodes Registered**: `922`

### Module Resolution

- **Budget**: `200 modules / 83886080 bytes / depth 32`
- **Modules fetched**: `11`
- **Total module bytes**: `97310`
- **Max import depth**: `6`

| Depth | Module | Bytes |
|---|---|---|
| 1 | `https://hn.svelte.dev/_app/immutable/entry/app.wxNqC6Uf.js` | 2535 |
| 1 | `https://hn.svelte.dev/_app/immutable/entry/start.Bg8SjjWi.js` | 626 |
| 2 | `https://hn.svelte.dev/_app/immutable/chunks/B1RXobj7.js` | 1896 |
| 2 | `https://hn.svelte.dev/_app/immutable/chunks/BaNbYf_w.js` | 1398 |
| 2 | `https://hn.svelte.dev/_app/immutable/chunks/DfPh4vEb.js` | 74 |
| 2 | `https://hn.svelte.dev/_app/immutable/entry/payload.DSmR2FwN.js` | 65 |
| 3 | `https://hn.svelte.dev/_app/immutable/chunks/D8WjZJDy.js` | 41965 |
| 4 | `https://hn.svelte.dev/_app/immutable/chunks/B6yLXkSS.js` | 1384 |
| 4 | `https://hn.svelte.dev/_app/immutable/chunks/CIoR8KZH.js` | 42562 |
| 4 | `https://hn.svelte.dev/_app/immutable/chunks/CyIp_DcB.js` | 4724 |
| 5 | `https://hn.svelte.dev/_app/immutable/chunks/DYrviY11.js` | 81 |

### Timer Drain

- `initial: drain reached the virtual-time horizon (next timer due at 3600000 ms virtual, horizon 60000 ms; fired 0 callbacks, 0 ms real)`
- `after load: drain reached the virtual-time horizon (next timer due at 3600000 ms virtual, horizon 60000 ms; fired 0 callbacks, 0 ms real)`

### Scheduler Stats

```json
{"scheduled":1,"fired":0,"virtualNowMs":0,"queued":1,"queuedNextDueMs":3600000,"queuedFarFuture":1,"queuedDueSoon":0,"delayDistinct":1,"delayMin":3600000,"delayMax":3600000,"topDelays":[{"ms":3600000,"count":1}],"messageChannels":0,"messagePosts":0,"byKind":{"timeout":1},"topCallers":[{"caller":"at <anonymous> (https://hn.svelte.dev/_app/immutable/chunks/CyIp_DcB.js:1:4588)","count":1}],"topDurations":[],"slowCallbacks":[],"fireTrace":[],"lastError":null}
```

### DOM Root Info

```json
{"created":936,"bodyChildren":3,"mounts":{"root":null,"__next":null,"app":null,"main":null}}
```

### Script Execution Log

- `[script] inline #1` → executed without uncaught error
- `[script] inline #2` → executed without uncaught error

### Missing APIs (deduplicated, sorted by reference count)

_None recorded._

## Target 5: Web Components - vaadin.com

- **URL**: `https://www.vaadin.com/`
- **Final URL**: `https://vaadin.com/`
- **HTTP Status**: `200`
- **HTML Size**: `179073 bytes`
- **Bot Protection**: None detected
- **Scripts Found**: `31`
- **DOM Elements Registered**: `1076`
- **DOM Nodes Registered**: `2965`

### Module Resolution

- **Budget**: `200 modules / 83886080 bytes / depth 32`
- **Modules fetched**: `2`
- **Total module bytes**: `176052`
- **Max import depth**: `1`

| Depth | Module | Bytes |
|---|---|---|
| 1 | `https://website.vaadin.com/hubfs/Home/vaadin-components-demo/markdown-helpers.js` | 64245 |
| 1 | `https://website.vaadin.com/hubfs/Home/vaadin-components-demo/vaadin-button.js` | 111807 |

### Timer Drain

- `initial: settled (1 callbacks, 2000 ms virtual, 13 ms real)`
- `after load: drain reached the virtual-time horizon (next timer due at 67000 ms virtual, horizon 62000 ms; fired 13 callbacks, 1 ms real)`

### Scheduler Stats

```json
{"scheduled":15,"fired":14,"virtualNowMs":62000,"queued":1,"queuedNextDueMs":67000,"queuedFarFuture":1,"queuedDueSoon":0,"delayDistinct":3,"delayMin":0,"delayMax":5000,"topDelays":[{"ms":5000,"count":13},{"ms":0,"count":1},{"ms":2000,"count":1}],"messageChannels":1,"messagePosts":0,"byKind":{"timeout":15},"topCallers":[{"caller":"at startAuthenticationStateChecker (eval_script:287:82) | at <anonymous> (eval_script:287:74) | at __run_timer_once__ (eval_script:2672:53)","count":12},{"caller":"at <anonymous> (eval_script:1:380) | at <eval> (eval_script:1:386)","count":1},{"caller":"at startAuthenticationStateChecker (eval_script:287:82) | at initMenu (eval_script:212:61) | at <anonymous> (eval_script:334:21)","count":1},{"caller":"at t (eval_script:1:13214) | at <anonymous> (eval_script:1:13194) | at call (native)","count":1}],"topDurations":[{"caller":"at <anonymous> (eval_script:1:380) | at <eval> (eval_script:1:386)","count":1,"totalMs":14,"maxMs":14},{"caller":"at startAuthenticationStateChecker (eval_script:287:82) | at <anonymous> (eval_script:287:74) | at __run_timer_once__ (eval_script:2672:53)","count":11,"totalMs":1,"maxMs":1},{"caller":"at t (eval_script:1:13214) | at <anonymous> (eval_script:1:13194) | at call (native)","count":1,"totalMs":0,"maxMs":0},{"caller":"at startAuthenticationStateChecker (eval_script:287:82) | at initMenu (eval_script:212:61) | at <anonymous> (eval_script:334:21)","count":1,"totalMs":0,"maxMs":0}],"slowCallbacks":[],"fireTrace":[{"seq":1,"id":1,"kind":"timeout","delayMs":2000,"dueMs":2000,"durationMs":14,"error":null,"caller":"at <anonymous> (eval_script:1:380) | at <eval> (eval_script:1:386)"},{"seq":2,"id":3,"kind":"timeout","delayMs":0,"dueMs":2000,"durationMs":0,"error":null,"caller":"at t (eval_script:1:13214) | at <anonymous> (eval_script:1:13194) | at call (native)"},{"seq":3,"id":2,"kind":"timeout","delayMs":5000,"dueMs":7000,"durationMs":0,"error":null,"caller":"at startAuthenticationStateChecker (eval_script:287:82) | at initMenu (eval_script:212:61) | at <anonymous> (eval_script:334:21)"},{"seq":4,"id":4,"kind":"timeout","delayMs":5000,"dueMs":12000,"durationMs":0,"error":null,"caller":"at startAuthenticationStateChecker (eval_script:287:82) | at <anonymous> (eval_script:287:74) | at __run_timer_once__ (eval_script:2672:53)"},{"seq":5,"id":5,"kind":"timeout","delayMs":5000,"dueMs":17000,"durationMs":1,"error":null,"caller":"at startAuthenticationStateChecker (eval_script:287:82) | at <anonymous> (eval_script:287:74) | at __run_timer_once__ (eval_script:2672:53)"},{"seq":6,"id":6,"kind":"timeout","delayMs":5000,"dueMs":22000,"durationMs":0,"error":null,"caller":"at startAuthenticationStateChecker (eval_script:287:82) | at <anonymous> (eval_script:287:74) | at __run_timer_once__ (eval_script:2672:53)"},{"seq":7,"id":7,"kind":"timeout","delayMs":5000,"dueMs":27000,"durationMs":0,"error":null,"caller":"at startAuthenticationStateChecker (eval_script:287:82) | at <anonymous> (eval_script:287:74) | at __run_timer_once__ (eval_script:2672:53)"},{"seq":8,"id":8,"kind":"timeout","delayMs":5000,"dueMs":32000,"durationMs":0,"error":null,"caller":"at startAuthenticationStateChecker (eval_script:287:82) | at <anonymous> (eval_script:287:74) | at __run_timer_once__ (eval_script:2672:53)"},{"seq":9,"id":9,"kind":"timeout","delayMs":5000,"dueMs":37000,"durationMs":0,"error":null,"caller":"at startAuthenticationStateChecker (eval_script:287:82) | at <anonymous> (eval_script:287:74) | at __run_timer_once__ (eval_script:2672:53)"},{"seq":10,"id":10,"kind":"timeout","delayMs":5000,"dueMs":42000,"durationMs":0,"error":null,"caller":"at startAuthenticationStateChecker (eval_script:287:82) | at <anonymous> (eval_script:287:74) | at __run_timer_once__ (eval_script:2672:53)"},{"seq":11,"id":11,"kind":"timeout","delayMs":5000,"dueMs":47000,"durationMs":0,"error":null,"caller":"at startAuthenticationStateChecker (eval_script:287:82) | at <anonymous> (eval_script:287:74) | at __run_timer_once__ (eval_script:2672:53)"},{"seq":12,"id":12,"kind":"timeout","delayMs":5000,"dueMs":52000,"durationMs":0,"error":null,"caller":"at startAuthenticationStateChecker (eval_script:287:82) | at <anonymous> (eval_script:287:74) | at __run_timer_once__ (eval_script:2672:53)"},{"seq":13,"id":13,"kind":"timeout","delayMs":5000,"dueMs":57000,"durationMs":0,"error":null,"caller":"at startAuthenticationStateChecker (eval_script:287:82) | at <anonymous> (eval_script:287:74) | at __run_timer_once__ (eval_script:2672:53)"},{"seq":14,"id":14,"kind":"timeout","delayMs":5000,"dueMs":62000,"durationMs":0,"error":null,"caller":"at startAuthenticationStateChecker (eval_script:287:82) | at <anonymous> (eval_script:287:74) | at __run_timer_once__ (eval_script:2672:53)"}],"lastError":null}
```

### DOM Root Info

```json
{"created":3036,"bodyChildren":54,"mounts":{"root":null,"__next":null,"app":null,"main":null}}
```

### Script Execution Log

- `[script] https://vaadin.com/vaadincom/haas-service/v2/haas-loader.js?theme=login (20395 bytes)` → executed without uncaught error
- `inline #2` → skipped non-JS `<script type="application/ld+json">`
- `inline #3` → skipped non-JS `<script type="application/ld+json">`
- `[module] https://website.vaadin.com/hubfs/Home/vaadin-components-demo/vaadin-markdown.js (548 bytes)` → threw `ReferenceError: CSS is not defined [at <anonymous> (https://website.vaadin.com/hubfs/Home/vaadin-components-demo/vaadin-button.js:1:23859)]`
- `[module] https://website.vaadin.com/hubfs/Home/vaadin-components-demo/markdown-helpers.js (64245 bytes)` → executed without uncaught error
- `[module] https://website.vaadin.com/hubfs/Home/vaadin-components-demo/vaadin-button.js (111807 bytes)` → threw `ReferenceError: CSS is not defined [at <anonymous> (https://website.vaadin.com/hubfs/Home/vaadin-components-demo/vaadin-button.js:1:23859)]`
- `[module] https://website.vaadin.com/hubfs/Home/vaadin-components-demo/hero.js (9932 bytes)` → threw `ReferenceError: CSS is not defined [at <anonymous> (https://website.vaadin.com/hubfs/Home/vaadin-components-demo/vaadin-button.js:1:23859)]`
- `[script] inline #8` → executed without uncaught error
- `inline #9` → skipped non-JS `<script type="application/ld+json">`
- `inline #10` → skipped non-JS `<script type="application/ld+json">`
- `inline #11` → skipped non-JS `<script type="application/ld+json">`
- `inline #12` → skipped non-JS `<script type="application/ld+json">`
- `inline #13` → skipped non-JS `<script type="application/ld+json">`
- `inline #14` → skipped non-JS `<script type="application/ld+json">`
- `[script] https://website.vaadin.com/hubfs/hub_generated/template_assets/1/199629328405/1794851538609/template_demo-components-hero.min.js (33207 bytes)` → executed without uncaught error
- `[module] https://website.vaadin.com/hubfs/hub_generated/template_assets/1/199629328404/1794851539059/template_demo-components-gallery.min.js (8445 bytes)` → executed without uncaught error
- `[script] inline #17` → executed without uncaught error
- `[script] https://website.vaadin.com/hs/hsstatic/content-cwv-embed/static-1.1293/embed.js (13757 bytes)` → executed without uncaught error
- `[script] inline #19` → executed without uncaught error
- `[script] https://website.vaadin.com/hs/hsstatic/cos-i18n/static-1.53/bundles/project.js (1243 bytes)` → executed without uncaught error
- `[script] https://website.vaadin.com/hubfs/hub_generated/template_assets/1/48783625035/1795599432719/template_main.min.js (158404 bytes)` → threw `SyntaxError: invalid character in class in regular expression`
- `[script] https://website.vaadin.com/hubfs/hub_generated/template_assets/1/225625784207/1794851539703/template_hero-prompt-markdown.min.js (12482 bytes)` → executed without uncaught error
- `[script] https://website.vaadin.com/hubfs/hub_generated/module_assets/1/211372240747/1781095816662/module_copy-code-command.min.js (1405 bytes)` → executed without uncaught error
- `[script] https://website.vaadin.com/hubfs/hub_generated/module_assets/1/222590648995/1791980786245/module_content-table-with-tabs.min.js (1445 bytes)` → executed without uncaught error
- `[script] https://vaadin.com/_hcms/forms/v2.js (608323 bytes)` → threw `TypeError: cannot read property 'hostname' of undefined [at e (eval_script:2:369179)]`
- `[script] inline #26` → threw `ReferenceError: hbspt is not defined [at <eval> (eval_script:75:9)]`
- `[script] https://website.vaadin.com/hubfs/hub_generated/template_assets/1/225741237764/1796029948622/template_video.min.js (1776 bytes)` → executed without uncaught error
- `[script] inline #28` → executed without uncaught error
- `[script] https://website.vaadin.com/hs/scriptloader/1840687.js (2637 bytes)` → executed without uncaught error
- `[script] inline #30` → executed without uncaught error
- `[script] https://website.vaadin.com/hs/hsstatic/HubspotToolsMenu/static-1.640/js/index.js (15413 bytes)` → threw `TypeError: cannot read property 'location' of undefined [at q (eval_script:1:14827)]`

### Missing APIs (deduplicated, sorted by reference count)

| Count | Missing API / Error |
|---|---|
| 3 | global `CSS` (ReferenceError: not defined) |
| 1 | SyntaxError: invalid character in class in regular expression |
| 1 | global `hbspt` (ReferenceError: not defined) |
| 1 | property `.hostname` on undefined/null (TypeError) |
| 1 | property `.location` on undefined/null (TypeError) |

## Target 6: WebSocket - tradingview.com

- **URL**: `https://www.tradingview.com/chart/`
- **Final URL**: `https://www.tradingview.com/chart/`
- **HTTP Status**: `200`
- **HTML Size**: `85192 bytes`
- **Bot Protection**: None detected
- **Scripts Found**: `61`
- **DOM Elements Registered**: `203`
- **DOM Nodes Registered**: `409`

### Module Resolution

- **Budget**: `200 modules / 83886080 bytes / depth 32`
_No ES modules fetched._

### Timer Drain

- `initial: settled (0 callbacks, 0 ms virtual, 0 ms real)`
- `after load: settled (0 callbacks, 0 ms virtual, 0 ms real)`

### Scheduler Stats

```json
{"scheduled":0,"fired":0,"virtualNowMs":0,"queued":0,"queuedNextDueMs":-1,"queuedFarFuture":0,"queuedDueSoon":0,"delayDistinct":0,"delayMin":0,"delayMax":0,"topDelays":[],"messageChannels":0,"messagePosts":0,"byKind":{},"topCallers":[],"topDurations":[],"slowCallbacks":[],"fireTrace":[],"lastError":null}
```

### DOM Root Info

```json
{"created":409,"bodyChildren":14,"mounts":{"root":null,"__next":null,"app":null,"main":null}}
```

### Script Execution Log

- `[script] inline #1` → executed without uncaught error
- `[script] inline #2` → executed without uncaught error
- `[script] https://static.tradingview.com/static/bundles/en.78844.f4e1092e80bfca2d1834.js (3837 bytes)` → executed without uncaught error
- `[script] https://static.tradingview.com/static/bundles/93253.906969f2685d2a77cabb.js (62933 bytes)` → executed without uncaught error
- `[script] https://static.tradingview.com/static/bundles/promo_footer.400d88c3a126679160b1.js (556 bytes)` → executed without uncaught error
- `[script] https://static.tradingview.com/static/bundles/runtime.b56d238530b430fb6cbe.js (211628 bytes)` → threw `SyntaxError: too many captures`
- `[script] https://static.tradingview.com/static/bundles/en.52901.944ac92f0e3ffe296ad8.js (89716 bytes)` → executed without uncaught error
- `[script] https://static.tradingview.com/static/bundles/en.44755.183567824b5e564ae482.js (78129 bytes)` → executed without uncaught error
- `[script] https://static.tradingview.com/static/bundles/en.15496.107595fd8247c6326361.js (1069 bytes)` → executed without uncaught error
- `[script] https://static.tradingview.com/static/bundles/14041.9a9e08dd2261a49814f5.js (132792 bytes)` → executed without uncaught error
- `[script] https://static.tradingview.com/static/bundles/45885.2c3ca860d52bacc890cf.js (20925 bytes)` → executed without uncaught error
- `[script] https://static.tradingview.com/static/bundles/69540.9b85898891fc4375373a.js (23637 bytes)` → executed without uncaught error
- `[script] https://static.tradingview.com/static/bundles/77836.1b78c0abd2517996fdb2.js (16977 bytes)` → executed without uncaught error
- `[script] https://static.tradingview.com/static/bundles/83156.093c7e24a3cbb7352650.js (88966 bytes)` → executed without uncaught error
- `[script] https://static.tradingview.com/static/bundles/62155.763ccf27511760702fa2.js (6277 bytes)` → executed without uncaught error
- `[script] https://static.tradingview.com/static/bundles/21485.8092ff6aa08049126ec4.js (12605 bytes)` → executed without uncaught error
- `[script] https://static.tradingview.com/static/bundles/59818.e050ed616fd11b75bd84.js (44368 bytes)` → executed without uncaught error
- `[script] https://static.tradingview.com/static/bundles/32560.ec3cd7541761349eba2b.js (36561 bytes)` → executed without uncaught error
- `[script] https://static.tradingview.com/static/bundles/90374.d71e0b05fd1e7f1635d3.js (31702 bytes)` → executed without uncaught error
- `[script] https://static.tradingview.com/static/bundles/79894.836c63a5f78bc01e905e.js (34445 bytes)` → executed without uncaught error
- `[script] https://static.tradingview.com/static/bundles/84078.e0f0c2fbfbafc9a9af1e.js (47788 bytes)` → executed without uncaught error
- `[script] https://static.tradingview.com/static/bundles/76108.10714fa7202ff8b00193.js (78390 bytes)` → executed without uncaught error
- `[script] https://static.tradingview.com/static/bundles/42986.1a5a393e15630bfb6a68.js (30790 bytes)` → executed without uncaught error
- `[script] https://static.tradingview.com/static/bundles/90275.5bb728098a1c8e982a32.js (81536 bytes)` → executed without uncaught error
- `[script] https://static.tradingview.com/static/bundles/79193.1b7fd6a7cf6d6744564f.js (36717 bytes)` → executed without uncaught error
- `[script] https://static.tradingview.com/static/bundles/32712.4e4c71839c0a071e1df3.js (43503 bytes)` → executed without uncaught error
- `[script] https://static.tradingview.com/static/bundles/64515.e3632c506ff825cd8cd9.js (81952 bytes)` → executed without uncaught error
- `[script] https://static.tradingview.com/static/bundles/70862.7bd428eeb493962fca36.js (142029 bytes)` → executed without uncaught error
- `[script] https://static.tradingview.com/static/bundles/84989.1d84be0342108be7ff68.js (33786 bytes)` → executed without uncaught error
- `[script] https://static.tradingview.com/static/bundles/87382.a74b0a2b562e74df7e99.js (30772 bytes)` → executed without uncaught error
- `[script] https://static.tradingview.com/static/bundles/88582.191aaf38b088e8d234ea.js (58046 bytes)` → executed without uncaught error
- `[script] https://static.tradingview.com/static/bundles/47339.f15624176fcd536295eb.js (41276 bytes)` → executed without uncaught error
- `[script] https://static.tradingview.com/static/bundles/14969.65d9bc62a2840dce14f4.js (25502 bytes)` → executed without uncaught error
- `[script] https://static.tradingview.com/static/bundles/4187.2c08fdfb9bca08c2acc6.js (48971 bytes)` → executed without uncaught error
- `[script] https://static.tradingview.com/static/bundles/82145.b155db8e170843e6c695.js (57328 bytes)` → executed without uncaught error
- `[script] https://static.tradingview.com/static/bundles/52842.5036cea04d5cc5718dfb.js (28891 bytes)` → executed without uncaught error
- `[script] https://static.tradingview.com/static/bundles/25597.a7ca475e8752a44edf6b.js (33526 bytes)` → executed without uncaught error
- `[script] https://static.tradingview.com/static/bundles/37113.ac7f0c53ded8cd4f23ea.js (27190 bytes)` → executed without uncaught error
- `[script] https://static.tradingview.com/static/bundles/98994.72c2d0e07e349139d119.js (215987 bytes)` → executed without uncaught error
- `[script] https://static.tradingview.com/static/bundles/35063.823eaec4eed709209342.js (93056 bytes)` → executed without uncaught error
- `[script] https://static.tradingview.com/static/bundles/61635.8a44ee8e362eb79bdad4.js (53265 bytes)` → executed without uncaught error
- `[script] https://static.tradingview.com/static/bundles/84135.ea99c1ab2cc7cbdb9c19.js (36933 bytes)` → executed without uncaught error
- `[script] https://static.tradingview.com/static/bundles/76614.af9cdba9b5607964c040.js (24216 bytes)` → executed without uncaught error
- `[script] https://static.tradingview.com/static/bundles/2958.9c87437adca3895f0fad.js (1453219 bytes)` → executed without uncaught error
- `[script] https://static.tradingview.com/static/bundles/19787.64ad0fdc114c551c31b7.js (25004 bytes)` → executed without uncaught error
- `[script] https://static.tradingview.com/static/bundles/38704.90e99fd25da2db30b8ea.js (360192 bytes)` → executed without uncaught error
- `[script] https://static.tradingview.com/static/bundles/main_chart.8cfd88c4a69067f16043.js (141661 bytes)` → executed without uncaught error
- `[script] inline #48` → executed without uncaught error
- `[script] inline #49` → executed without uncaught error
- `[script] inline #50` → executed without uncaught error
- `[script] inline #51` → threw `ReferenceError: WebSocket is not defined [at connect (eval_script:2:2066)]`
- `[script] inline #52` → executed without uncaught error
- `[script] inline #53` → executed without uncaught error
- `[script] inline #54` → executed without uncaught error
- `[script] inline #55` → executed without uncaught error
- `[script] inline #56` → executed without uncaught error
- `inline #57` → skipped non-JS `<script type="application/json">`
- `[script] inline #58` → executed without uncaught error
- `[script] inline #59` → executed without uncaught error
- `inline #60` → skipped non-JS `<script type="application/prs.init-data+json">`
- `inline #61` → skipped non-JS `<script type="application/prs.init-data+json">`

### Missing APIs (deduplicated, sorted by reference count)

| Count | Missing API / Error |
|---|---|
| 1 | SyntaxError: too many captures |
| 1 | global `WebSocket` (ReferenceError: not defined) |

## Target 7: Large non-React SPA - youtube.com

- **URL**: `https://www.youtube.com/`
- **Final URL**: `https://www.youtube.com/`
- **HTTP Status**: `200`
- **HTML Size**: `938880 bytes`
- **Bot Protection**: None detected
- **Scripts Found**: `40`
- **DOM Elements Registered**: `415`
- **DOM Nodes Registered**: `467`

### Module Resolution

- **Budget**: `200 modules / 83886080 bytes / depth 32`
_No ES modules fetched._

### Timer Drain

- `initial: settled (0 callbacks, 0 ms virtual, 0 ms real)`
- `after load: settled (0 callbacks, 0 ms virtual, 0 ms real)`

### Scheduler Stats

```json
{"scheduled":0,"fired":0,"virtualNowMs":0,"queued":0,"queuedNextDueMs":-1,"queuedFarFuture":0,"queuedDueSoon":0,"delayDistinct":0,"delayMin":0,"delayMax":0,"topDelays":[],"messageChannels":0,"messagePosts":0,"byKind":{},"topCallers":[],"topDurations":[],"slowCallbacks":[],"fireTrace":[],"lastError":null}
```

### DOM Root Info

```json
{"created":470,"bodyChildren":26,"mounts":{"root":null,"__next":null,"app":null,"main":null}}
```

### Script Execution Log

- `[script] inline #1` → executed without uncaught error
- `[script] inline #2` → executed without uncaught error
- `[script] inline #3` → executed without uncaught error
- `[script] inline #4` → executed without uncaught error
- `[script] inline #5` → executed without uncaught error
- `[script] inline #6` → executed without uncaught error
- `[script] https://www.youtube.com/s/desktop/c52980d1/jsbin/webcomponents-sd.vflset/webcomponents-sd.js (78940 bytes)` → threw `TypeError: cannot read property 'createHTMLDocument' of undefined [at <anonymous> (eval_script:28:144)]`
- `[script] https://www.youtube.com/s/desktop/c52980d1/jsbin/intersection-observer.min.vflset/intersection-observer.min.js (5559 bytes)` → executed without uncaught error
- `[script] inline #9` → executed without uncaught error
- `[script] inline #10` → executed without uncaught error
- `[script] inline #11` → executed without uncaught error
- `[script] inline #12` → executed without uncaught error
- `[script] https://www.youtube.com/s/desktop/c52980d1/jsbin/scheduler.vflset/scheduler.js (8197 bytes)` → executed without uncaught error
- `[script] https://www.youtube.com/s/desktop/c52980d1/jsbin/www-i18n-constants-en_GB.vflset/www-i18n-constants.js (6232 bytes)` → executed without uncaught error
- `[script] https://www.youtube.com/s/desktop/c52980d1/jsbin/spf.vflset/spf.js (38482 bytes)` → executed without uncaught error
- `[script] inline #16` → executed without uncaught error
- `[script] https://www.youtube.com/s/desktop/c52980d1/jsbin/network.vflset/network.js (14351 bytes)` → executed without uncaught error
- `[script] inline #18` → executed without uncaught error
- `[script] inline #19` → executed without uncaught error
- `[script] inline #20` → executed without uncaught error
- `[script] inline #21` → executed without uncaught error
- `[script] inline #22` → executed without uncaught error
- `[script] inline #23` → executed without uncaught error
- `[script] inline #24` → executed without uncaught error
- `[script] inline #25` → executed without uncaught error
- `[script] inline #26` → executed without uncaught error
- `[script] https://www.youtube.com/s/_/ytmainappweb/_/js/k=ytmainappweb.kevlar_base.en_US.O2ombKKCIBU.2021.O/am=AAAAABAAAACAAEgJ/d=1/rs=AGKMywE5of2OYH6fn1TpatEZ2xZpqcRWgQ/m=kevlar_base_module,kevlar_main_module,kevlar_base_sync_mod_chunk (9848952 bytes)` → threw `TypeError: cannot read property 'polyfillWrapFlushCallback' of undefined [at <anonymous> (eval_script:7442:214)]`
- `[script] inline #28` → executed without uncaught error
- `[script] inline #29` → executed without uncaught error
- `[script] inline #30` → executed without uncaught error
- `[script] inline #31` → executed without uncaught error
- `[script] inline #32` → executed without uncaught error
- `[script] inline #33` → executed without uncaught error
- `[script] inline #34` → executed without uncaught error
- `inline #35` → skipped non-JS `<script type="application/json">`
- `[script] inline #36` → executed without uncaught error
- `[script] inline #37` → executed without uncaught error
- `[script] inline #38` → executed without uncaught error
- `[script] inline #39` → executed without uncaught error
- `[script] inline #40` → executed without uncaught error

### Missing APIs (deduplicated, sorted by reference count)

| Count | Missing API / Error |
|---|---|
| 1 | property `.createHTMLDocument` on undefined/null (TypeError) |
| 1 | property `.polyfillWrapFlushCallback` on undefined/null (TypeError) |

