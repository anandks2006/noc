# Parser rejects a bare `-` outside a character class in a `v`-mode regex (`invalid character in class`)

## Summary

QuickJS-NG rejects a valid `v`-mode (Unicode sets) regex literal when a literal
hyphen appears outside a character class:

```js
var r = /-/v;
```

```text
SyntaxError: invalid character in class in regular expression
```

Node 24.22.1 accepts the same source. The hyphen is a literal outside a
character class in ECMAScript; `v` mode changes character-class syntax, not
bare-hyphen syntax.

## Environment

- quickjs-ng **v0.18.0** (also reproduced through rquickjs 0.15.0 /
  rquickjs-sys 0.15.0, which bundles QuickJS-NG 0.18.0)
- Windows x86_64
- Node v24.22.1 as the reference parser
- Reproduced with both `Module::declare` (rquickjs) and `node --check`

## Reproducer

Minimal form:

```js
var r = /-/v;
```

```text
rquickjs Module::declare -> SyntaxError: invalid character in class in regular expression
node --check              -> exit 0
```

A slightly more realistic form, still minimal:

```js
var r = /(?:-)/v;
```

The original occurrence is in Vaadin's `template_main.min.js`, line 2,
column 149044:

```js
e.toLowerCase().replace(/^(?:no|nn)(?<suffix>-|$)/v,"nb$<suffix>")
```

The failing token is the unbracketed `-` in the `-|$` alternation.

## Expected behavior

The source is valid JavaScript:

- `-` outside a character class is a literal hyphen.
- `/v` enables Unicode sets only for character-class parsing.
- `/-/v` should match the string `"-"`.

Expected: parse and evaluate normally.

## Actual behavior

QuickJS-NG reports `invalid character in class in regular expression` even
though the hyphen is not inside a class. The parser enters its class-set
validation path for `-` whenever `s->unicode_sets` is true.

Relevant code in `libregexp.c`:

```c
case ']':
case '{':
case '}':
case '/':
case '-':
case '|':
    if (s->unicode_sets) {
        /* invalid characters in unicode sets */
        return re_parse_error(s, "invalid character in class in regular expression");
    }
    goto normal_char;
```

The `unicode_sets` flag is set by the `v` flag, not by being inside `[...]`.
Consequently a bare `-` outside a class is rejected.

## Reduced controls

| Variant | QuickJS-NG 0.18.0 | Node `--check` |
|---|---|---|
| `/-/v` | **invalid character in class** | OK |
| `/a-/v` | **invalid character in class** | OK |
| `/(?:-)/v` | **invalid character in class** | OK |
| `/-|$/v` | **invalid character in class** | OK |
| `/-/u` | OK | OK |
| `/-/` | OK | OK |
| `/!/v` | OK | OK |
| `/,/v` | OK | OK |
| `/[-]/v` | invalid character in class | invalid (hyphen must be escaped in a `v`-mode class) |

The last row is not a reproducer: an unescaped hyphen inside a `v`-mode class
is invalid in Node too. The bug is specifically the bare hyphen outside a
class.

## Upstream status (checked 2026-11-30)

- **No matching quickjs-ng issue found.** GitHub issue search for
  `"invalid character in class"` returned 0 results.
- Related but not the same:
  - [#228 RegExp v flag tracking issue](https://github.com/quickjs-ng/quickjs/issues/228)
    (closed) explicitly calls out early SyntaxErrors such as `/[a-]/v` — an
    unescaped hyphen **inside** a class. Our bug is a bare hyphen **outside** a
    class.
  - [#1598 `v`-flag `\q{...}` incorrectly rejects escaped dash `\-`](https://github.com/quickjs-ng/quickjs/issues/1598)
    (closed) is about `\q{...}`, not a bare hyphen.
  - [#1354 incomplete check in `re_parse_char_class()`](https://github.com/quickjs-ng/quickjs/issues/1354)
    (closed) is a different character-class issue.
- **No known-failure entry.** `test262_errors.txt` (the `errorfile` in
  `test262.conf`) contains no regexp/v-flag/capture entries.
- **test262 does not cover this shape.** The published results at
  [test262.fyi](https://test262.fyi/#|qjs_ng) show qjs_ng passing
  `built-ins/RegExp/unicodeSets` **114/114** and
  `language/literals/regexp` **240/240**, so a bare `-` outside a class in
  `v`-mode is a coverage gap, not a known failure.

## Suggested fix

- Track whether the parser is actually inside a character class. Apply the
  `unicode_sets` reserved-character check only there; outside `[...]`, parse
  `-` as `normal_char`.
- Add a regression test for `/-/v`, `/(?:-)/v`, and `/-|$/v`, plus the original
  `(?<suffix>-|$)` shape.
- Keep the existing rejection for unescaped `-` inside a `v`-mode class
  (`/[-]/v`), which is required by the spec.

## Workarounds

- Escape the hyphen: `/\-/v` or `/[\-]/v`.
- Avoid the `v` flag when Unicode set operations are not needed: `/-/u`.
- Rewrite the alternation so the hyphen is inside an escaped class:
  `/(?<suffix>[\-]|$)/v`.
