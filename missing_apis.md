# Missing APIs & HTTP Probe Report

Executed each fetched site's `<script>` tags and external bundles in `rquickjs` (using ES module evaluation when `type="module"` or top-level `import`/`export` is detected, classic script evaluation otherwise) with the current NOC mocks loaded.

## Control Site (TodoMVC React)

- **URL**: `https://todomvc.com/examples/react/dist/`
- **Final URL**: `https://todomvc.com/examples/react/dist/`
- **HTTP Status**: `200`
- **HTML Size**: `645 bytes`
- **Bot Protection**: None detected
- **Scripts Found**: `2`

### Script Execution Log

- `[script] https://todomvc.com/examples/react/dist/app.bundle.js (236914 bytes)` → threw `Error: Minified React error #299; visit https://react.dev/errors/299 for the full message or use the non-minified dev environment for full errors and additional helpful warnings. [at <anonymous> (eval_script:2:174056)]`
- `[script] https://todomvc.com/examples/react/dist/./base.js (3752 bytes)` → threw `TypeError: not a function [at <anonymous> (eval_script:1:3533)]`

### Missing APIs (deduplicated, sorted by reference count)

| Count | Missing API / Error |
|---|---|
| 1 | Error: Minified React error #299; visit https://react.dev/errors/299 for the full message or use the non-minified dev environment for full errors and additional helpful warnings. [at <anonymous> (eval_script:2:174056)] |
| 1 | not a function: `if` (TypeError) |

## Target 1: chatgpt.com

- **URL**: `https://chatgpt.com/`
- **Final URL**: `https://chatgpt.com/`
- **HTTP Status**: `200`
- **HTML Size**: `776575 bytes`
- **Bot Protection**: None detected
- **Scripts Found**: `9`

### Script Execution Log

- `[script] inline #1` → threw `TypeError: cannot read property 'dataset' of undefined [at initializeBrowserTheme (eval_script:7:22)]`
- `[script] inline #2` → threw `TypeError: cannot read property 'pathname' of undefined [at <anonymous> (eval_script:24:7)]`
- `inline #3` → skipped non-JS `<script type="application/json">`
- `[script] inline #4` → threw `ReferenceError: ReadableStream is not defined [at <eval> (eval_script:1:404)]`
- `[module] inline #5` → threw `ReferenceError: could not load module '/cdn/assets/manifest-dcff8492.js'`
- `[script] inline #6` → threw `TypeError: cannot read property 'enqueue' of undefined [at <eval> (eval_script:1:1)]`
- `[script] inline #7` → executed without uncaught error
- `[script] inline #8` → threw `TypeError: cannot read property 'close' of undefined [at <eval> (eval_script:1:1)]`
- `[script] inline #9` → threw `ReferenceError: $RB is not defined [at <eval> (eval_script:1:1)]`

### Missing APIs (deduplicated, sorted by reference count)

| Count | Missing API / Error |
|---|---|
| 1 | global `$RB` (ReferenceError: not defined) |
| 1 | global `ReadableStream` (ReferenceError: not defined) |
| 1 | global `could not load module '/cdn/assets/manifest-dcff8492.js` (ReferenceError: not defined) |
| 1 | property `.close` on undefined/null (TypeError) |
| 1 | property `.dataset` on undefined/null (TypeError) |
| 1 | property `.enqueue` on undefined/null (TypeError) |
| 1 | property `.pathname` on undefined/null (TypeError) |

## Target 2: claude.ai

- **URL**: `https://claude.ai/`
- **Final URL**: `https://claude.ai/login`
- **HTTP Status**: `200`
- **HTML Size**: `184539 bytes`
- **Bot Protection**: None detected
- **Scripts Found**: `31`

### Script Execution Log

- `[script] inline #1` → threw `ReferenceError: URL is not defined [at <eval> (eval_script:1:2148)]`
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
- `[module] https://assets-proxy.anthropic.com/claude-ai/v2/assets/v1/index-Dhdyd8N1.js (370 bytes)` → threw `ReferenceError: could not load module 'https://assets-proxy.anthropic.com/claude-ai/v2/assets/v1/shared-500-Bz6pzMnM.js'`
- `[script] inline #15` → executed without uncaught error
- `[script] inline #16` → executed without uncaught error
- `[script] inline #17` → executed without uncaught error
- `[script] inline #18` → executed without uncaught error
- `[script] inline #19` → executed without uncaught error
- `[script] inline #20` → threw `TypeError: cannot read property 'setAttribute' of undefined [at <eval> (eval_script:1:1)]`
- `inline #21` → skipped non-JS `<script type="application/json">`
- `inline #22` → skipped non-JS `<script type="application/ld+json">`
- `[script] inline #23` → executed without uncaught error
- `[script] inline #24` → executed without uncaught error
- `[script] inline #25` → threw `TypeError: not a function [at <anonymous> (eval_script:1:3403)]`
- `[script] inline #26` → executed without uncaught error
- `[script] inline #27` → threw `TypeError: not a function [at <eval> (eval_script:1:44)]`
- `[script] inline #28` → threw `TypeError: cannot read property 'dataset' of undefined [at <anonymous> (eval_script:1:1115)]`
- `[script] inline #29` → executed without uncaught error
- `inline #30` → skipped non-JS `<script type="application/json">`
- `[script] inline #31` → executed without uncaught error

### Missing APIs (deduplicated, sorted by reference count)

| Count | Missing API / Error |
|---|---|
| 1 | global `URL` (ReferenceError: not defined) |
| 1 | global `could not load module 'https://assets-proxy.anthropic.com/claude-ai/v2/assets/v1/shared-500-Bz6pzMnM.js` (ReferenceError: not defined) |
| 1 | not a function: `.test` (TypeError) |
| 1 | not a function: `performance.mark` (TypeError) |
| 1 | property `.dataset` on undefined/null (TypeError) |
| 1 | property `.setAttribute` on undefined/null (TypeError) |

