# RegExp parser rejects more than 254 capturing groups (`too many captures`)

## Summary

QuickJS-NG rejects a valid regex literal with 255 or more capturing groups:

```js
// 255 capturing groups
var r = /(a)(a)(a)...(a)/;
```

```text
SyntaxError: too many captures
```

Node 24.22.1 accepts the same regex, up to its own much larger limit. The
ECMAScript grammar does not impose a 255-group limit; this is a QuickJS
implementation cap that rejects real-world generated regexes.

## Environment

- quickjs-ng **v0.18.0** (also reproduced through rquickjs 0.15.0 /
  rquickjs-sys 0.15.0, which bundles QuickJS-NG 0.18.0)
- Windows x86_64
- Node v24.22.1 as the reference parser
- Reproduced with both `Module::declare` (rquickjs) and `node --check`

## Reproducer

The literal has 255 capturing groups. A generator for the exact source text is:

```js
var source = "/" + "(a)".repeat(255) + "/";
```

For a pure literal form:

```js
var r = /(a)(a)(a)...(a)/; // 255 groups
```

```text
rquickjs Module::declare -> SyntaxError: too many captures
node --check              -> exit 0
```

Measured boundary:

| Capturing groups | QuickJS-NG 0.18.0 | Node 24.22.1 |
|---:|---|---|
| 254 | OK | OK |
| 255 | **too many captures** | OK |
| 256 | **too many captures** | OK |
| 1000 | **too many captures** | OK |

The original occurrence is in TradingView's
`runtime.b56d238530b430fb6cbe.js`:

- line 67, column 37
- line 69, column 31
- the regex is **5,618 bytes** long and contains **332 capturing groups**
- it is a generated numeric-alternation pattern beginning:

```js
/^(1(0(2(13|51|78|94)|4(59|89|90|96)|8(08|5|60|99)|103|32|582|741|906)|1(4(04|11|16)|...
```

`runtime.b56d...js` fails to parse as a whole with `too many captures`.

## Expected behavior

The regex is valid JavaScript and is accepted by Node/V8. Expected: parse and
evaluate normally.

## Actual behavior

QuickJS-NG hard-caps the capture count at 255 in `libregexp.c`:

```c
#define CAPTURE_COUNT_MAX 255
...
if (s->capture_count >= CAPTURE_COUNT_MAX)
    return re_parse_error(s, "too many captures");
```

The check fires on the 255th group. Any generated regex above that size is
rejected at parse time, even if it is otherwise valid and never executed.

## Why this matters

Large alternation regexes with many capturing groups are commonly generated
for numeric ranges, country/timezone tables, and routing rules. The original
TradingView regex is exactly that shape. A 255-group cap turns a valid bundle
into an unparseable module.

## Upstream status (checked 2026-11-30)

- **No matching quickjs-ng issue found.** GitHub issue search for
  `"too many captures"` returned 0 results.
- Related but not the same: [#1548 Port Bellard's register-based regexp
  engine](https://github.com/quickjs-ng/quickjs/issues/1548) (closed) replaced
  the regexp engine and mentions capture reset fixes, but does not discuss the
  255-capture literal limit.
- **No known-failure entry.** `test262_errors.txt` (the `errorfile` in
  `test262.conf`) contains no capture-limit entry.
- **test262 does not cover this shape.** The published results at
  [test262.fyi](https://test262.fyi/#|qjs_ng) show qjs_ng passing
  `built-ins/RegExp` **1,879/1,879** and
  `language/literals/regexp` **240/240**; a generated literal with 255+
  capturing groups is a coverage gap, not a known failure.

## Suggested fix

- Raise `CAPTURE_COUNT_MAX` substantially, or make the capture/register storage
  dynamically sized instead of a fixed 255-entry limit.
- If a fixed limit is kept for engine reasons, report it as a clear
  implementation limit rather than a generic `SyntaxError`, and document the
  exact threshold.
- Add a regression test for 255, 256, and 1000 capturing groups; Node accepts
  all three.

## Workarounds

- Convert unnecessary capturing groups to non-capturing `(?:...)`.
- Split a generated alternation into smaller regexes.
- Use a parser/table instead of one giant generated regex.
