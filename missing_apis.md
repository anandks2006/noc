# Missing APIs & HTTP Probe Report

Executed each fetched site's `<script>` tags and external bundles in `rquickjs` with the current NOC mocks loaded.

## Control Site (TodoMVC React)

- **URL**: `https://todomvc.com/examples/react/dist/`
- **Final URL**: `https://todomvc.com/examples/react/dist/`
- **HTTP Status**: `200`
- **HTML Size**: `645 bytes`
- **Bot Protection**: None detected
- **Scripts Found**: `2`

### Script Execution Log

- `https://todomvc.com/examples/react/dist/app.bundle.js (236914 bytes)` → threw `Error: Minified React error #299; visit https://react.dev/errors/299 for the full message or use the non-minified dev environment for full errors and additional helpful warnings.`
- `https://todomvc.com/examples/react/dist/./base.js (3752 bytes)` → threw `TypeError: not a function`

### Missing APIs (deduplicated, sorted by reference count)

| Count | Missing API / Error |
|---|---|
| 1 | Error: Minified React error #299; visit https://react.dev/errors/299 for the full message or use the non-minified dev environment for full errors and additional helpful warnings. |
| 1 | missing function/method (TypeError: not a function) |

## Target 1: chatgpt.com

- **URL**: `https://chatgpt.com/`
- **Final URL**: `https://chatgpt.com/`
- **HTTP Status**: `200`
- **HTML Size**: `776996 bytes`
- **Bot Protection**: None detected
- **Scripts Found**: `9`

### Script Execution Log

- `inline #1` → threw `TypeError: cannot read property 'dataset' of undefined`
- `inline #2` → threw `TypeError: cannot read property 'pathname' of undefined`
- `inline #3` → threw `SyntaxError: expecting ';'`
- `inline #4` → threw `ReferenceError: ReadableStream is not defined`
- `inline #5` → threw `SyntaxError: Unexpected string`
- `inline #6` → threw `TypeError: cannot read property 'enqueue' of undefined`
- `inline #7` → threw `ReferenceError: requestAnimationFrame is not defined`
- `inline #8` → threw `TypeError: cannot read property 'close' of undefined`
- `inline #9` → threw `ReferenceError: $RB is not defined`

### Missing APIs (deduplicated, sorted by reference count)

| Count | Missing API / Error |
|---|---|
| 1 | SyntaxError: Unexpected string |
| 1 | SyntaxError: expecting ';' |
| 1 | global `$RB` (ReferenceError: not defined) |
| 1 | global `ReadableStream` (ReferenceError: not defined) |
| 1 | global `requestAnimationFrame` (ReferenceError: not defined) |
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

- `inline #1` → threw `ReferenceError: addEventListener is not defined`
- `inline #2` → executed without uncaught error
- `inline #3` → executed without uncaught error
- `inline #4` → executed without uncaught error
- `inline #5` → executed without uncaught error
- `inline #6` → executed without uncaught error
- `inline #7` → executed without uncaught error
- `inline #8` → executed without uncaught error
- `inline #9` → executed without uncaught error
- `inline #10` → executed without uncaught error
- `inline #11` → threw `TypeError: not a function`
- `inline #12` → executed without uncaught error
- `inline #13` → executed without uncaught error
- `https://assets-proxy.anthropic.com/claude-ai/v2/assets/v1/index-Dhdyd8N1.js (370 bytes)` → threw `SyntaxError: Unexpected token '{'`
- `inline #15` → executed without uncaught error
- `inline #16` → executed without uncaught error
- `inline #17` → executed without uncaught error
- `inline #18` → executed without uncaught error
- `inline #19` → executed without uncaught error
- `inline #20` → threw `TypeError: cannot read property 'setAttribute' of undefined`
- `inline #21` → threw `SyntaxError: expecting ';'`
- `inline #22` → threw `SyntaxError: expecting ';'`
- `inline #23` → executed without uncaught error
- `inline #24` → executed without uncaught error
- `inline #25` → threw `TypeError: not a function`
- `inline #26` → threw `ReferenceError: requestAnimationFrame is not defined`
- `inline #27` → threw `TypeError: not a function`
- `inline #28` → threw `TypeError: cannot read property 'dataset' of undefined`
- `inline #29` → threw `ReferenceError: self is not defined`
- `inline #30` → executed without uncaught error
- `inline #31` → executed without uncaught error

### Missing APIs (deduplicated, sorted by reference count)

| Count | Missing API / Error |
|---|---|
| 3 | missing function/method (TypeError: not a function) |
| 2 | SyntaxError: expecting ';' |
| 1 | SyntaxError: Unexpected token '{' |
| 1 | global `addEventListener` (ReferenceError: not defined) |
| 1 | global `requestAnimationFrame` (ReferenceError: not defined) |
| 1 | global `self` (ReferenceError: not defined) |
| 1 | property `.dataset` on undefined/null (TypeError) |
| 1 | property `.setAttribute` on undefined/null (TypeError) |

